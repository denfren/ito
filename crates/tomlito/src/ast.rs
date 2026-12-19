use std::collections::{HashMap, HashSet};

use rowan::TextRange;

use crate::comments;
use crate::outline::{IKind, P, Trie, outline};
use itocore::{AmbiguousKey, IndexOutOfRange, InvalidInput, NotFound, UnsupportedKey, WrongKind};

use crate::path::{Seg, SegBuf};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree};

itocore::ast_node_trait!();

itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Document,
    DOCUMENT
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Table,
    TABLE
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Header,
    HEADER
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Entry,
    ENTRY
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Key,
    KEY
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Scalar,
    SCALAR
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    Array,
    ARRAY
);
itocore::ast_node!(
    #[derive(Debug, Clone, PartialEq, Eq)]
    InlineTable,
    INLINE_TABLE
);

pub fn root(tree: &SyntaxTree) -> Document {
    Document(tree.root().clone())
}

impl Document {
    pub fn entries(&self) -> impl Iterator<Item = Entry> {
        self.0.children().filter_map(Entry::cast)
    }

    pub fn tables(&self) -> impl Iterator<Item = Table> {
        self.0.children().filter_map(Table::cast)
    }
}

impl Table {
    pub fn leading_comment(&self) -> Option<String> {
        comments::read_leading(&self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comments::read_trailing(&self.0)
    }

    pub fn header(&self) -> Option<Header> {
        self.0.children().find_map(Header::cast)
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry> {
        self.0.children().filter_map(Entry::cast)
    }

    pub fn is_array_of_tables(&self) -> bool {
        self.header().is_some_and(|h| h.is_array_of_tables())
    }

    pub fn key(&self) -> Option<Key> {
        self.header().and_then(|h| h.key())
    }
}

impl Header {
    pub fn key(&self) -> Option<Key> {
        self.0.children().find_map(Key::cast)
    }

    pub fn is_array_of_tables(&self) -> bool {
        self.0
            .children_with_tokens()
            .filter(|e| e.kind() == SyntaxKind::L_BRACKET)
            .count()
            == 2
    }
}

impl Entry {
    pub fn leading_comment(&self) -> Option<String> {
        comments::read_leading(&self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comments::read_trailing(&self.0)
    }

    pub fn key(&self) -> Option<Key> {
        self.0.children().find_map(Key::cast)
    }

    pub fn value(&self) -> Option<Node> {
        self.0.children().find_map(Node::cast)
    }
}

impl Key {
    pub fn parts(&self) -> impl Iterator<Item = SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind().is_key_part())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Scalar(Scalar),

    Array(Array),

    InlineTable(InlineTable),
}

impl AstNode for Node {
    fn cast(n: SyntaxNode) -> Option<Self> {
        match n.kind() {
            SyntaxKind::SCALAR => Some(Self::Scalar(Scalar(n))),
            SyntaxKind::ARRAY => Some(Self::Array(Array(n))),
            SyntaxKind::INLINE_TABLE => Some(Self::InlineTable(InlineTable(n))),
            _ => None,
        }
    }

    fn syntax(&self) -> &SyntaxNode {
        match self {
            Self::Scalar(s) => &s.0,
            Self::Array(a) => &a.0,
            Self::InlineTable(t) => &t.0,
        }
    }
}

impl Node {
    pub fn leading_comment(&self) -> Option<String> {
        comments::read_leading(self.syntax())
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comments::read_trailing(self.syntax())
    }
}

impl Array {
    pub fn elements(&self) -> impl Iterator<Item = Node> {
        self.0.children().filter_map(Node::cast)
    }
}

impl InlineTable {
    pub fn entries(&self) -> impl Iterator<Item = Entry> {
        self.0.children().filter_map(Entry::cast)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarKind {
    String,

    Integer,

    Float,

    Bool,

    Datetime,
}

impl Scalar {
    pub fn token(&self) -> SyntaxToken {
        self.0
            .children_with_tokens()
            .find_map(|e| e.into_token())
            .expect("a SCALAR holds one token")
    }

    pub fn kind(&self) -> ScalarKind {
        match self.token().kind() {
            SyntaxKind::INTEGER => ScalarKind::Integer,
            SyntaxKind::FLOAT => ScalarKind::Float,
            SyntaxKind::BOOL => ScalarKind::Bool,
            SyntaxKind::DATETIME => ScalarKind::Datetime,
            _ => ScalarKind::String,
        }
    }

    pub fn text(&self) -> String {
        self.token().text().to_string()
    }
}

pub fn get(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Node>, KeyError> {
    crate::edit::get_node(tree, path)
}

pub fn children(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<itocore::Children, KeyError> {
    crate::edit::children_of(tree, path)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    Ambiguous(#[from] AmbiguousKey),

    #[error(transparent)]
    UnsupportedKey(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidPath(#[from] InvalidInput),
}

impl KeyError {
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            KeyError::NotFound(_) | KeyError::IndexOutOfRange(_) | KeyError::WrongKind(_)
        )
    }
}

itocore::delegate_classify!(KeyError {
    NotFound, IndexOutOfRange, WrongKind, Ambiguous, UnsupportedKey, InvalidPath;
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub path: Vec<SegBuf>,

    pub ranges: Vec<TextRange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DefKind {
    Value,
    Dotted,
    Header,
    Aot,

    Implicit,
}

struct Def {
    path: u32,
    kind: DefKind,
    range: TextRange,

    seq: usize,
}

pub fn duplicates(tree: &SyntaxTree) -> Vec<Definition> {
    let mut trie = Trie::new();
    let mut defs: Vec<Def> = Vec::new();
    let mut inner: Vec<Definition> = Vec::new();

    let mut explicit: HashSet<u32> = HashSet::new();
    for item in outline(tree.root()) {
        match &item.kind {
            IKind::Table { node } => {
                let table = Table(node.clone());
                let Some(key) = table.key() else { continue };
                let range = key.text_range();
                let aot = table.is_array_of_tables();
                let own = if aot {
                    &item.path[..item.path.len() - 1]
                } else {
                    &item.path[..]
                };
                let ids = trie.walk(own);
                for j in 1..own.len() {
                    if matches!(own[j - 1], P::Index(_)) || explicit.contains(&ids[j]) {
                        continue;
                    }
                    defs.push(Def {
                        path: ids[j],
                        kind: DefKind::Implicit,
                        range,
                        seq: defs.len(),
                    });
                }
                let own_id = ids[own.len()];
                explicit.insert(own_id);
                defs.push(Def {
                    path: own_id,
                    kind: if aot { DefKind::Aot } else { DefKind::Header },
                    range,
                    seq: defs.len(),
                });
            }
            IKind::Entry { node, .. } => {
                let entry = Entry(node.clone());
                let Some(key) = entry.key() else { continue };
                let range = key.text_range();
                let nkeys = crate::outline::entry_keys(node).len();
                let section_len = item.path.len() - nkeys;
                let ids = trie.walk(&item.path);
                entry_defs(&mut defs, &ids, section_len, range);
                if let Some(v) = entry.value() {
                    inline_scopes(&v, &item.path, &mut inner);
                }
            }
        }
    }
    let mut out = clashes(&defs, &trie, &[]);
    out.extend(inner);
    out.sort_by_key(|d| d.ranges.first().map(|r| r.start()));
    out
}

fn entry_defs(defs: &mut Vec<Def>, ids: &[u32], section_len: usize, range: TextRange) {
    let last = ids.len() - 1;
    for &id in &ids[section_len + 1..last] {
        defs.push(Def {
            path: id,
            kind: DefKind::Dotted,
            range,
            seq: defs.len(),
        });
    }
    defs.push(Def {
        path: ids[last],
        kind: DefKind::Value,
        range,
        seq: defs.len(),
    });
}

fn inline_scopes(v: &Node, base: &[P], out: &mut Vec<Definition>) {
    match v {
        Node::Scalar(_) => {}
        Node::Array(a) => {
            for (i, e) in a.elements().enumerate() {
                let mut p = base.to_vec();
                p.push(P::Index(i));
                inline_scopes(&e, &p, out);
            }
        }
        Node::InlineTable(t) => {
            let mut trie = Trie::new();
            let mut defs = Vec::new();
            for e in t.entries() {
                let Some(key) = e.key() else { continue };
                let path: Vec<P> = crate::scalar::key_path(&key)
                    .into_iter()
                    .map(P::Key)
                    .collect();
                let range = key.text_range();
                let ids = trie.walk(&path);
                entry_defs(&mut defs, &ids, 0, range);
                if let Some(val) = e.value() {
                    let mut full = base.to_vec();
                    full.extend(path);
                    inline_scopes(&val, &full, out);
                }
            }
            out.extend(clashes(&defs, &trie, base));
        }
    }
}

fn clashes(defs: &[Def], trie: &Trie, base: &[P]) -> Vec<Definition> {
    let mut at: HashMap<u32, Vec<&Def>> = HashMap::new();
    let mut below: HashMap<u32, &Def> = HashMap::new();
    let mut order: Vec<u32> = Vec::new();
    for d in defs {
        let e = at.entry(d.path).or_default();
        if e.is_empty() {
            order.push(d.path);
        }
        e.push(d);

        let mut up = trie.parent(d.path);
        while up != Trie::ROOT && !below.contains_key(&up) {
            below.insert(up, d);
            up = trie.parent(up);
        }
    }
    let mut out = Vec::new();
    for p in order {
        let at = &at[&p];
        let count = |k: DefKind| at.iter().filter(|d| d.kind == k).count();
        let values = count(DefKind::Value);
        let headers = count(DefKind::Header);
        let dotted = count(DefKind::Dotted);
        let aots = count(DefKind::Aot);

        let first_implicit = at
            .iter()
            .filter(|d| d.kind == DefKind::Implicit)
            .map(|d| d.seq)
            .min();
        let implicit_first = first_implicit.is_some_and(|i| {
            at.iter()
                .any(|a| matches!(a.kind, DefKind::Aot | DefKind::Dotted) && i < a.seq)
        });
        let below = below.get(&p).copied();
        let clash = values > 1
            || headers > 1
            || (headers > 0 && (dotted > 0 || aots > 0 || values > 0))
            || (aots > 0 && (dotted > 0 || values > 0))
            || implicit_first
            || (values > 0 && (dotted > 0 || below.is_some()));
        if !clash {
            continue;
        }
        let mut ranges: Vec<TextRange> = at
            .iter()
            .filter(|d| d.kind != DefKind::Implicit || implicit_first)
            .map(|d| d.range)
            .collect();
        if values > 0
            && let Some(b) = below
        {
            ranges.push(b.range);
        }
        ranges.sort_by_key(|r| r.start());
        ranges.dedup();
        let mut path: Vec<SegBuf> = base.iter().map(P::to_buf).collect();
        path.extend(trie.path(p).iter().map(P::to_buf));
        out.push(Definition { path, ranges });
    }
    out
}

pub fn leading_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    Ok(crate::edit::comment_node(tree, path)?.and_then(|n| comments::read_leading(&n)))
}

pub fn key_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    crate::edit::comment_node(tree, path)?;
    Ok(None)
}

pub fn trailing_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    Ok(crate::edit::comment_node(tree, path)?.and_then(|n| comments::read_trailing(&n)))
}

pub fn trivia_before(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    crate::edit::read_trivia(tree, path, crate::edit::Side::Before)
}

pub fn trivia_after(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    crate::edit::read_trivia(tree, path, crate::edit::Side::After)
}

pub fn trivia_inside(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    crate::edit::read_trivia(tree, path, crate::edit::Side::Inside)
}

#[cfg(test)]
mod children_tests {
    use super::*;
    use crate::{Children, NodeKind, parse};

    #[test]
    fn children_table() {
        let tree = parse(
            "a = 1\narr = [10, 20, 30]\ninline = { x = 1, y = 2 }\n[sec]\nb = 2\n[sec.sub]\nc = 3\n[[aot]]\nn = 1\n[[aot]]\nn = 2\n",
        )
        .unwrap();
        let key = |s: &str| vec![SegBuf::from(s)];
        let cases: Vec<(Vec<Seg<'_>>, Children)> = vec![
            (
                vec![],
                Children::Paths(vec![
                    key("a"),
                    key("arr"),
                    key("inline"),
                    key("sec"),
                    key("aot"),
                ]),
            ),
            (
                vec![Seg::key("inline")],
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
            (vec![Seg::key("a")], Children::Leaf(NodeKind::Scalar)),
            (vec![Seg::key("a"), Seg::key("x")], Children::Missing),
            (vec![Seg::key("nope")], Children::Missing),
            (
                vec![Seg::key("sec")],
                Children::Paths(vec![key("b"), key("sub")]),
            ),
            (
                vec![Seg::key("sec"), Seg::key("sub")],
                Children::Paths(vec![key("c")]),
            ),
            (
                vec![Seg::key("aot")],
                Children::Paths(vec![vec![SegBuf::Index(0)], vec![SegBuf::Index(1)]]),
            ),
        ];

        for (path, want) in cases {
            assert_eq!(children(&tree, &path), Ok(want), "{path:?}");
        }
    }
}
