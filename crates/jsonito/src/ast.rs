use rowan::TextRange;

use crate::comment;
use crate::error::AmbiguousKey;
pub use crate::error::{CommentError, CommentErrorKind, CommentSlot, KeyError, PathError};
use crate::path::{self, Seg, SegBuf, find_member, key_matches, key_token};
use crate::quoting::decode_string;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree};
use crate::trivia::{self, Slot as TriviaSlot};
use itocore::{Children, NodeKind};

itocore::ast_node_trait!();

itocore::ast_node!(
    #[derive(Debug, Clone)]
    Stream,
    STREAM
);
itocore::ast_node!(
    #[derive(Debug, Clone)]
    Document,
    DOCUMENT
);
itocore::ast_node!(
    #[derive(Debug, Clone)]
    Object,
    OBJECT
);
itocore::ast_node!(
    #[derive(Debug, Clone)]
    Member,
    MEMBER
);
itocore::ast_node!(
    #[derive(Debug, Clone)]
    Array,
    ARRAY
);
itocore::ast_node!(
    #[derive(Debug, Clone)]
    Scalar,
    SCALAR
);

impl Stream {
    pub fn documents(&self) -> impl Iterator<Item = Document> + use<> {
        self.0.children().filter_map(Document::cast)
    }

    pub fn len(&self) -> usize {
        self.documents().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Document {
    pub fn value(&self) -> Option<Node> {
        self.0.children().find_map(Node::cast)
    }
}

pub fn root(tree: &SyntaxTree) -> Stream {
    Stream(tree.root().clone())
}

pub fn leading_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    comment_at(tree, path, CommentSlot::Leading)
}

pub fn key_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    comment_at(tree, path, CommentSlot::Key)
}

pub fn trailing_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    comment_at(tree, path, CommentSlot::Trailing)
}

fn comment_at(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
) -> Result<Option<String>, PathError> {
    let item = path::resolve(tree.root(), path)?.item;
    Ok(comment::read(&item, slot))
}

pub fn trivia_before(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<Vec<String>>, PathError> {
    trivia_at(tree, path, TriviaSlot::Before)
}

pub fn trivia_after(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, PathError> {
    trivia_at(tree, path, TriviaSlot::After)
}

pub fn trivia_inside(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<Vec<String>>, PathError> {
    trivia_at(tree, path, TriviaSlot::Inside)
}

pub fn trivia_comma(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, PathError> {
    trivia_at(tree, path, TriviaSlot::Comma)
}

fn trivia_at(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    slot: TriviaSlot,
) -> Result<Option<Vec<String>>, PathError> {
    let r = path::resolve(tree.root(), path)?;
    let node = if slot == TriviaSlot::Inside {
        r.value
    } else {
        r.item
    };
    Ok(trivia::find(&node, slot, "read")
        .ok()
        .map(|gap| trivia::read_gap(&gap)))
}

pub fn documents(tree: &SyntaxTree) -> impl Iterator<Item = Document> + use<> {
    root(tree).documents()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    pub path: Vec<SegBuf>,

    pub key: String,

    pub ranges: Vec<TextRange>,
}

pub fn duplicates(tree: &SyntaxTree) -> Vec<Duplicate> {
    enum Step {
        Visit(SyntaxNode, Option<SegBuf>),
        Pop,
    }
    let docs: Vec<SyntaxNode> = tree
        .root()
        .children()
        .filter(|n| n.kind() == SyntaxKind::DOCUMENT)
        .collect();
    let several = docs.len() > 1;
    let mut work: Vec<Step> = docs
        .into_iter()
        .enumerate()
        .rev()
        .map(|(i, d)| Step::Visit(d, several.then_some(SegBuf::Document(i))))
        .collect();
    let mut path: Vec<SegBuf> = Vec::new();
    let mut out: Vec<Duplicate> = Vec::new();
    while let Some(step) = work.pop() {
        let (node, seg) = match step {
            Step::Pop => {
                path.pop();
                continue;
            }
            Step::Visit(node, seg) => (node, seg),
        };
        if let Some(seg) = seg {
            path.push(seg);
            work.push(Step::Pop);
        }
        let mut kids: Vec<Step> = Vec::new();
        match node.kind() {
            SyntaxKind::DOCUMENT => {
                kids.extend(
                    node.children()
                        .filter(|c| Node::cast(c.clone()).is_some())
                        .map(|c| Step::Visit(c, None)),
                );
            }
            SyntaxKind::ARRAY => {
                kids.extend(
                    node.children()
                        .filter(|c| Node::cast(c.clone()).is_some())
                        .enumerate()
                        .map(|(i, c)| Step::Visit(c, Some(SegBuf::Index(i)))),
                );
            }
            SyntaxKind::OBJECT => {
                let mut index: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                let mut groups: Vec<(String, Vec<TextRange>)> = Vec::new();
                for m in node.children().filter(|m| m.kind() == SyntaxKind::MEMBER) {
                    let Some(tok) = key_token(&m) else { continue };
                    let Some(key) = decode_string(tok.text()) else {
                        continue;
                    };
                    let i = match index.get(&key) {
                        Some(&i) => i,
                        None => {
                            groups.push((key.clone(), Vec::new()));
                            index.insert(key.clone(), groups.len() - 1);
                            groups.len() - 1
                        }
                    };
                    groups[i].1.push(tok.text_range());
                    if let Some(v) = m.children().find(|c| Node::cast(c.clone()).is_some()) {
                        kids.push(Step::Visit(v, Some(SegBuf::Key(key.into()))));
                    }
                }
                for (key, ranges) in groups {
                    if ranges.len() > 1 {
                        out.push(Duplicate {
                            path: path.clone(),
                            key,
                            ranges,
                        });
                    }
                }
            }
            _ => {}
        }
        work.extend(kids.into_iter().rev());
    }
    out.sort_by_key(|d| d.ranges[0].start());
    out
}

#[derive(Debug, Clone)]
pub enum Node {
    Object(Object),

    Array(Array),

    Scalar(Scalar),
}

impl AstNode for Node {
    fn cast(n: SyntaxNode) -> Option<Self> {
        match n.kind() {
            SyntaxKind::OBJECT => Some(Node::Object(Object(n))),
            SyntaxKind::ARRAY => Some(Node::Array(Array(n))),
            SyntaxKind::SCALAR => Some(Node::Scalar(Scalar(n))),
            _ => None,
        }
    }

    fn syntax(&self) -> &SyntaxNode {
        match self {
            Node::Object(x) => &x.0,
            Node::Array(x) => &x.0,
            Node::Scalar(x) => &x.0,
        }
    }
}

pub fn get(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Node>, KeyError> {
    match path::resolve(tree.root(), path) {
        Ok(r) => Ok(Node::cast(r.value)),
        Err(PathError::NotFound(_) | PathError::IndexOutOfRange(_) | PathError::WrongKind(_)) => {
            Ok(None)
        }
        Err(PathError::AmbiguousKey(e)) => Err(e.into()),
        Err(PathError::UnsupportedKey(e)) => Err(e.into()),
        Err(PathError::InvalidInput(e)) => Err(e.into()),
    }
}

impl Node {
    pub fn leading_comment(&self) -> Option<String> {
        comment::read(self.syntax(), CommentSlot::Leading)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment::read(self.syntax(), CommentSlot::Trailing)
    }

    pub fn set_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment::write(tree, self.syntax(), CommentSlot::Leading, Some(text))
    }

    pub fn remove_leading_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment::write(tree, self.syntax(), CommentSlot::Leading, None)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment::write(tree, self.syntax(), CommentSlot::Trailing, Some(text))
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment::write(tree, self.syntax(), CommentSlot::Trailing, None)
    }
}

impl Object {
    pub fn entries(&self) -> impl Iterator<Item = Member> + use<> {
        self.0.children().filter_map(Member::cast)
    }

    pub fn get(&self, key: &str) -> Result<Option<Member>, AmbiguousKey> {
        Ok(find_member(&self.0, key, &[])?.map(|(_, m)| Member(m)))
    }
}

impl Member {
    pub fn key_token(&self) -> Option<SyntaxToken> {
        key_token(&self.0)
    }

    pub fn key_text(&self) -> Option<String> {
        self.key_token().map(|t| t.text().to_string())
    }

    pub fn key(&self) -> Option<String> {
        self.key_token().and_then(|t| decode_string(t.text()))
    }

    pub fn key_matches(&self, key: &str) -> bool {
        key_matches(&self.0, key)
    }

    pub fn value(&self) -> Option<Node> {
        self.0.children().find_map(Node::cast)
    }

    pub fn leading_comment(&self) -> Option<String> {
        comment::read(&self.0, CommentSlot::Leading)
    }

    pub fn key_comment(&self) -> Option<String> {
        comment::read(&self.0, CommentSlot::Key)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment::read(&self.0, CommentSlot::Trailing)
    }

    pub fn set_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Leading, Some(text))
    }

    pub fn remove_leading_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Leading, None)
    }

    pub fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Key, Some(text))
    }

    pub fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Key, None)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Trailing, Some(text))
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment::write(tree, &self.0, CommentSlot::Trailing, None)
    }
}

impl Array {
    pub fn elements(&self) -> impl Iterator<Item = Node> + use<> {
        self.0.children().filter_map(Node::cast)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarKind {
    String,

    Number,

    True,

    False,

    Null,
}

impl Scalar {
    pub fn token(&self) -> SyntaxToken {
        self.0
            .first_token()
            .expect("a SCALAR node always holds its token")
    }

    pub fn kind(&self) -> ScalarKind {
        match self.token().kind() {
            SyntaxKind::STRING => ScalarKind::String,
            SyntaxKind::NUMBER => ScalarKind::Number,
            SyntaxKind::TRUE_KW => ScalarKind::True,
            SyntaxKind::FALSE_KW => ScalarKind::False,
            SyntaxKind::NULL_KW => ScalarKind::Null,
            k => unreachable!("SCALAR holds {k:?}"),
        }
    }

    pub fn text(&self) -> String {
        self.token().text().to_string()
    }
}

pub fn children(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Children, KeyError> {
    Ok(match get(tree, path)? {
        None => Children::Missing,
        Some(Node::Scalar(_)) => Children::Leaf(NodeKind::Scalar),
        Some(Node::Array(a)) => Children::Paths(
            (0..a.elements().count())
                .map(|i| vec![SegBuf::Index(i)])
                .collect(),
        ),
        Some(Node::Object(o)) => {
            let keys: Vec<Option<String>> = o.entries().map(|m| m.key()).collect();
            let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
            for k in keys.iter().flatten() {
                *seen.entry(k.as_str()).or_default() += 1;
            }
            Children::Paths(
                keys.iter()
                    .enumerate()
                    .map(|(i, k)| match k {
                        Some(k) if seen[k.as_str()] == 1 => {
                            vec![SegBuf::from(k.as_str())]
                        }
                        _ => vec![SegBuf::Index(i)],
                    })
                    .collect(),
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    #[test]
    fn navigate_and_read() {
        let t = parse(r#"{"a": [1, {"b": "x"}], "c": 7, "c": 8}"#).unwrap();
        use Seg::Index;
        let Some(Node::Scalar(s)) = get(&t, &["a".into(), Index(0)]).unwrap() else {
            panic!()
        };
        assert_eq!(s.text(), "1");
        assert_eq!(s.kind(), ScalarKind::Number);
        assert!(get(&t, &["zz".into()]).unwrap().is_none());

        assert!(get(&t, &[Index(0)]).unwrap().is_some());
        assert!(get(&t, &[Index(3)]).unwrap().is_none());
        let Some(Node::Object(o)) = get(&t, &[]).unwrap() else {
            panic!()
        };
        assert_eq!(o.entries().count(), 3);
        assert_eq!(o.get("a").unwrap().unwrap().key_text().unwrap(), "\"a\"");

        let want = AmbiguousKey::new(
            vec![],
            "c",
            itocore::Occurrence::new(1, TextRange::new(23.into(), 26.into())),
            itocore::Occurrence::new(2, TextRange::new(31.into(), 34.into())),
        );
        assert_eq!(
            get(&t, &["c".into()]).unwrap_err(),
            KeyError::Ambiguous(want.clone())
        );
        assert_eq!(o.get("c").unwrap_err(), want);
        assert!(want.to_string().contains("more than once"), "{want}");
    }

    #[test]
    fn scalar_kinds() {
        let t = parse("[\"s\", 1.0, true, false, null]").unwrap();
        let Some(Node::Array(a)) = get(&t, &[]).unwrap() else {
            panic!()
        };
        let kinds: Vec<_> = a
            .elements()
            .map(|n| match n {
                Node::Scalar(s) => s.kind(),
                _ => panic!(),
            })
            .collect();
        use ScalarKind::*;
        assert_eq!(kinds, [String, Number, True, False, Null]);
    }

    #[test]
    fn stream_and_documents() {
        let t = parse("// c\n[1]\n").unwrap();
        let s = root(&t);
        assert_eq!(s.len(), 1);
        assert!(!s.is_empty());
        let d = documents(&t).next().unwrap();
        assert!(matches!(d.value(), Some(Node::Array(_))));
        assert_eq!(d.text_range(), t.root().text_range());
        assert!(Stream::cast(t.root().clone()).is_some());
        assert!(Document::cast(t.root().clone()).is_none());
    }

    #[test]
    fn multi_document_paths_start_with_the_document_segment() {
        use Seg::{Document, Index};
        let opts = crate::ParseOptions::default().with_multiple_documents(true);
        let t = crate::parse_with("{\"a\": 1}\n{\"a\": 2}\n[3]", &opts).unwrap();
        let text = |p: &[Seg]| get(&t, p).unwrap().map(|n| n.syntax().text().to_string());
        assert_eq!(text(&[Document(0), "a".into()]).as_deref(), Some("1"));
        assert_eq!(text(&[Document(1), "a".into()]).as_deref(), Some("2"));
        assert_eq!(text(&[Document(2), Index(0)]).as_deref(), Some("3"));
        assert_eq!(text(&[Document(3)]), None);

        assert_eq!(text(&["a".into()]).as_deref(), Some("1"));

        assert_eq!(text(&[Index(0)]).as_deref(), Some("1"));
        assert_eq!(text(&[]).as_deref(), Some("{\"a\": 1}"));

        assert!(matches!(
            get(&t, &[Document(0), Document(1)]),
            Err(KeyError::InvalidPath(_))
        ));
    }

    #[test]
    fn children_table() {
        let t =
            parse(r#"{"a": {"x": 1, "y": 2}, "arr": [1, 2, 3], "s": 1, "d": 1, "d": 2}"#).unwrap();
        let key = |s: &str| vec![SegBuf::from(s)];
        let cases: Vec<(Vec<Seg<'_>>, Children)> = vec![
            (
                vec![],
                Children::Paths(vec![
                    key("a"),
                    key("arr"),
                    key("s"),
                    vec![SegBuf::Index(3)],
                    vec![SegBuf::Index(4)],
                ]),
            ),
            (
                vec![Seg::key("a")],
                Children::Paths(vec![key("x"), key("y")]),
            ),
            (
                vec![Seg::key("arr")],
                Children::Paths(vec![
                    vec![SegBuf::Index(0)],
                    vec![SegBuf::Index(1)],
                    vec![SegBuf::Index(2)],
                ]),
            ),
            (vec![Seg::key("s")], Children::Leaf(crate::NodeKind::Scalar)),
            (vec![Seg::key("s"), Seg::key("x")], Children::Missing),
            (vec![Seg::key("nope")], Children::Missing),
        ];

        for (path, want) in cases {
            assert_eq!(children(&t, &path), Ok(want), "{path:?}");
        }
    }

    #[test]
    fn typed_views_cast_by_kind() {
        let t = parse("{\"a\": 1}").unwrap();
        let o = documents(&t).next().unwrap().value().unwrap();
        assert!(Object::cast(o.syntax().clone()).is_some());
        assert!(Array::cast(o.syntax().clone()).is_none());
        let m = Object::cast(o.syntax().clone())
            .unwrap()
            .entries()
            .next()
            .unwrap();
        assert!(Member::cast(m.syntax().clone()).is_some());
        assert!(Scalar::cast(m.syntax().clone()).is_none());
        assert_eq!(m.text_range(), rowan::TextRange::new(1.into(), 7.into()));
    }
}
