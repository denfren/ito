use super::*;
use crate::error::{
    AmbiguousKey, InvalidInput, KeyError, NodeKind, Occurrence, ParseError, UnsupportedKey,
    node_kind,
};
use crate::path::{BadSeg, Seg, Step, segs, to_bufs};
use itocore::{Children, IndexOutOfRange, NotFound, SegBuf, WrongKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Body(Body),

    Attribute(Attribute),

    Block(Block),

    ObjectItem(ObjectItem),

    Expr(Expr),
}

impl Node {
    pub fn range(&self) -> Range<usize> {
        match self {
            Node::Body(n) => n.range(),
            Node::Attribute(n) => n.range(),
            Node::Block(n) => n.range(),
            Node::ObjectItem(n) => n.range(),
            Node::Expr(n) => n.range(),
        }
    }

    pub fn text_range(&self) -> TextRange {
        super::text_range_of(self.range())
    }

    pub fn leading_comment(&self) -> Option<String> {
        match self {
            Node::Body(_) => None,
            Node::Attribute(n) => n.leading_comment(),
            Node::Block(n) => n.leading_comment(),
            Node::ObjectItem(n) => n.leading_comment(),
            Node::Expr(n) => n.leading_comment(),
        }
    }

    pub fn trailing_comment(&self) -> Option<String> {
        match self {
            Node::Body(_) => None,
            Node::Attribute(n) => n.trailing_comment(),
            Node::Block(n) => n.trailing_comment(),
            Node::ObjectItem(n) => n.trailing_comment(),
            Node::Expr(n) => n.trailing_comment(),
        }
    }
}

pub fn get(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Node>, KeyError> {
    get_with(tree, path, Pick::Error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Pick {
    #[default]
    Error,

    First,

    Last,
}

pub fn get_with(tree: &SyntaxTree, path: &[Seg<'_>], pick: Pick) -> Result<Option<Node>, KeyError> {
    match resolve_at_with(tree, path, pick) {
        Ok(t) => Ok(Some(t)),
        Err((at, Fail::Ambiguous { key, first, second })) => Err(KeyError::Ambiguous(
            AmbiguousKey::new(ambiguous_at(path, at), key, first, second),
        )),
        Err((_, f)) => from_fail(f),
    }
}

pub(crate) fn ambiguous_at(path: &[Seg<'_>], at: usize) -> Vec<crate::SegBuf> {
    let upto = at
        .min(path.len())
        .saturating_sub(usize::from(at >= path.len()));
    itocore::to_bufs(&path[..upto])
}

pub(crate) fn resolve_item(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Node, KeyError> {
    resolve_at(tree, path).map_err(|(at, f)| key_error(f, path, at))
}

pub(crate) fn key_error(f: Fail, path: &[Seg<'_>], at: usize) -> KeyError {
    let upto = &path[..at.min(path.len())];
    let through = &path[..(at + 1).min(path.len())];
    match f {
        Fail::NotFound => KeyError::NotFound(NotFound::new(to_bufs(through))),
        Fail::Ambiguous { key, first, second } => KeyError::Ambiguous(AmbiguousKey::new(
            ambiguous_at(path, at),
            key,
            first,
            second,
        )),
        Fail::IndexOutOfRange { index, len } => {
            KeyError::IndexOutOfRange(IndexOutOfRange::new(to_bufs(upto), index, len))
        }
        Fail::WrongKind(expected, found) => {
            KeyError::WrongKind(WrongKind::new(to_bufs(upto), expected, found))
        }
        Fail::Parse(e) => KeyError::UnparsableValue { source: e },
        Fail::Unsupported(e) => KeyError::Unsupported(e),
        Fail::Invalid(e) => KeyError::InvalidPath(e),
    }
}

fn from_fail(f: Fail) -> Result<Option<Node>, KeyError> {
    match f {
        Fail::Ambiguous { .. } => unreachable!("handled by the caller"),
        Fail::Parse(e) => Err(KeyError::UnparsableValue { source: e }),
        Fail::Unsupported(e) => Err(KeyError::Unsupported(e)),
        Fail::Invalid(e) => Err(KeyError::InvalidPath(e)),
        Fail::NotFound | Fail::IndexOutOfRange { .. } | Fail::WrongKind(..) => Ok(None),
    }
}

fn hits(nodes: &[(SyntaxNode, Ctx)]) -> (Occurrence, Occurrence) {
    let hit = |(n, c): &(SyntaxNode, Ctx)| {
        Occurrence::new(
            n.siblings(rowan::Direction::Prev)
                .skip(1)
                .filter(|s| matches!(s.kind(), ATTRIBUTE | BLOCK | OBJECT_ITEM))
                .count(),
            abs_text_range(c, n.text_range()),
        )
    };
    (hit(&nodes[0]), hit(&nodes[1]))
}

fn ambiguous_items(items: &[Item], key: String) -> Fail {
    let nodes: Vec<_> = items
        .iter()
        .take(2)
        .map(|i| match i {
            Item::Attribute(a) => (a.syntax().clone(), *a.ctx()),
            Item::Block(b) => (b.syntax().clone(), *b.ctx()),
        })
        .collect();
    let (first, second) = hits(&nodes);
    Fail::Ambiguous { key, first, second }
}

fn ambiguous_blocks(blocks: &[Block], key: String) -> Fail {
    let nodes: Vec<_> = blocks
        .iter()
        .take(2)
        .map(|b| (b.syntax().clone(), *b.ctx()))
        .collect();
    let (first, second) = hits(&nodes);
    Fail::Ambiguous { key, first, second }
}

impl Node {
    pub(crate) fn kind(&self) -> NodeKind {
        node_kind(match self {
            Node::Body(b) => b.syntax().kind(),
            Node::Attribute(a) => a.syntax().kind(),
            Node::Block(b) => b.syntax().kind(),
            Node::ObjectItem(e) => e.syntax().kind(),
            Node::Expr(x) => x.syntax().kind(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fail {
    NotFound,
    Ambiguous {
        key: String,
        first: Occurrence,
        second: Occurrence,
    },
    IndexOutOfRange {
        index: usize,
        len: usize,
    },

    WrongKind(&'static [NodeKind], NodeKind),

    Parse(ParseError),

    Unsupported(UnsupportedKey),

    Invalid(InvalidInput),
}

const LABEL: &[NodeKind] = &[NodeKind::Block];
const CONTAINER: &[NodeKind] = &[NodeKind::Mapping, NodeKind::Sequence];

enum Cur {
    Body(Body),
    Attr(Attribute),

    Group {
        blocks: Vec<Block>,
        depth: usize,
        key: String,
    },

    Multi {
        items: Vec<Item>,
        key: String,
    },
    Block(Block),
    Entry(ObjectItem),
    Expr(Expr),
}

fn complete(b: &Block, depth: usize) -> bool {
    b.labels().count() == depth
}

fn label_is(b: &Block, depth: usize, want: &str) -> bool {
    b.labels()
        .nth(depth)
        .is_some_and(|l| l.key_text().as_deref() == Some(want))
}

fn from_item(i: Item) -> Cur {
    match i {
        Item::Attribute(a) => Cur::Attr(a),
        Item::Block(b) => Cur::Block(b),
    }
}

fn step(cur: Cur, seg: Seg<'_>, pick: Pick) -> Result<Cur, Fail> {
    let seg = match crate::path::step(seg) {
        Ok(s) => s,
        Err(BadSeg::Unsupported(e)) => return Err(Fail::Unsupported(e)),
        Err(BadSeg::Invalid(e)) => return Err(Fail::Invalid(e)),
    };
    step_hcl(cur, seg, pick)
}

fn step_hcl(cur: Cur, seg: Step<'_>, pick: Pick) -> Result<Cur, Fail> {
    match cur {
        Cur::Body(body) => match seg {
            Step::Key(k) => {
                let items: Vec<Item> = body
                    .items()
                    .filter(|i| match i {
                        Item::Attribute(a) => a.name() == k,
                        Item::Block(b) => b.ident() == k,
                    })
                    .collect();
                let all_blocks = items.iter().all(|i| matches!(i, Item::Block(_)));
                match items.len() {
                    0 => Err(Fail::NotFound),
                    1 if !all_blocks => Ok(from_item(items.into_iter().next().unwrap())),
                    _ if all_blocks => Ok(Cur::Group {
                        blocks: items
                            .into_iter()
                            .filter_map(|i| match i {
                                Item::Block(b) => Some(b),
                                _ => None,
                            })
                            .collect(),
                        depth: 0,
                        key: k.to_string(),
                    }),
                    _ if pick != Pick::Error => {
                        let chosen = match pick {
                            Pick::First => items.into_iter().next(),
                            _ => items.into_iter().next_back(),
                        };
                        Ok(from_item(chosen.expect("two or more items")))
                    }
                    _ => Ok(Cur::Multi {
                        items,
                        key: k.to_string(),
                    }),
                }
            }
            Step::Index(i) => {
                let items: Vec<Item> = body.items().collect();
                let len = items.len();
                items
                    .into_iter()
                    .nth(i)
                    .map(from_item)
                    .ok_or(Fail::IndexOutOfRange { index: i, len })
            }
        },
        Cur::Multi { items, key } => match seg {
            Step::Key(_) => Err(ambiguous_items(&items, key)),
            Step::Index(i) => {
                let len = items.len();
                items
                    .into_iter()
                    .nth(i)
                    .map(from_item)
                    .ok_or(Fail::IndexOutOfRange { index: i, len })
            }
        },
        Cur::Group { blocks, depth, key } => {
            if blocks.len() == 1 && complete(&blocks[0], depth) {
                return step_hcl(Cur::Block(blocks.into_iter().next().unwrap()), seg, pick);
            }
            match seg {
                Step::Key(l) => {
                    let next: Vec<Block> = blocks
                        .iter()
                        .filter(|b| !complete(b, depth) && label_is(b, depth, l))
                        .cloned()
                        .collect();
                    if next.is_empty() {
                        let done: Vec<Block> = blocks
                            .iter()
                            .filter(|b| complete(b, depth))
                            .cloned()
                            .collect();
                        if done.len() > 1 {
                            return Err(ambiguous_blocks(&done, key));
                        }
                        return Err(Fail::NotFound);
                    }
                    Ok(Cur::Group {
                        blocks: next,
                        depth: depth + 1,
                        key,
                    })
                }
                Step::Index(i) => {
                    let done: Vec<Block> = blocks
                        .iter()
                        .filter(|b| complete(b, depth))
                        .cloned()
                        .collect();
                    if !done.is_empty() {
                        let len = done.len();
                        return done
                            .into_iter()
                            .nth(i)
                            .map(Cur::Block)
                            .ok_or(Fail::IndexOutOfRange { index: i, len });
                    }

                    let mut seen = std::collections::HashSet::new();
                    let mut labels = Vec::new();
                    for b in &blocks {
                        if let Some(t) = b.labels().nth(depth).and_then(|l| l.key_text())
                            && seen.insert(t.clone())
                        {
                            labels.push(t);
                        }
                    }
                    let Some(l) = labels.get(i) else {
                        return Err(if labels.is_empty() {
                            Fail::WrongKind(LABEL, NodeKind::Mapping)
                        } else {
                            Fail::IndexOutOfRange {
                                index: i,
                                len: labels.len(),
                            }
                        });
                    };
                    let next: Vec<Block> = blocks
                        .into_iter()
                        .filter(|b| label_is(b, depth, l))
                        .collect();
                    Ok(Cur::Group {
                        blocks: next,
                        depth: depth + 1,
                        key,
                    })
                }
            }
        }
        Cur::Block(b) => match b.body() {
            Some(body) => step_hcl(Cur::Body(body), seg, pick),
            None => Err(Fail::NotFound),
        },
        Cur::Attr(a) => {
            let raw = a.value().ok_or(Fail::NotFound)?;
            let et = raw.parse();
            if let Some(e) = et.errors().first() {
                return Err(Fail::Parse(e.clone()));
            }
            let e = et.expr().ok_or(Fail::NotFound)?;
            step_hcl(Cur::Expr(e), seg, pick)
        }
        Cur::Entry(item) => {
            let v = item.value().ok_or(Fail::NotFound)?;
            step_hcl(Cur::Expr(v), seg, pick)
        }
        Cur::Expr(Expr::Paren(p)) => match p.inner() {
            Some(i) => step_hcl(Cur::Expr(i), seg, pick),
            None => Err(Fail::NotFound),
        },
        Cur::Expr(Expr::Tuple(t)) => match seg {
            Step::Index(i) => {
                let els: Vec<Expr> = t.elements().collect();
                let len = els.len();
                els.into_iter()
                    .nth(i)
                    .map(Cur::Expr)
                    .ok_or(Fail::IndexOutOfRange { index: i, len })
            }
            Step::Key(_) => Err(Fail::WrongKind(&[NodeKind::Mapping], NodeKind::Sequence)),
        },
        Cur::Expr(Expr::Object(ob)) => {
            let items: Vec<ObjectItem> = ob.items().collect();
            match seg {
                Step::Index(i) => {
                    let len = items.len();
                    items
                        .into_iter()
                        .nth(i)
                        .map(Cur::Entry)
                        .ok_or(Fail::IndexOutOfRange { index: i, len })
                }
                Step::Key(k) => {
                    let found: Vec<ObjectItem> = items
                        .into_iter()
                        .filter(|i| i.key_string().as_deref() == Some(k))
                        .collect();
                    match found.len() {
                        0 => Err(Fail::NotFound),
                        1 => Ok(Cur::Entry(found.into_iter().next().unwrap())),
                        _ if pick == Pick::First => {
                            Ok(Cur::Entry(found.into_iter().next().unwrap()))
                        }
                        _ if pick == Pick::Last => {
                            Ok(Cur::Entry(found.into_iter().next_back().unwrap()))
                        }
                        _ => {
                            let nodes: Vec<_> = found
                                .iter()
                                .take(2)
                                .map(|e| (e.syntax().clone(), *e.ctx()))
                                .collect();
                            let (first, second) = hits(&nodes);
                            Err(Fail::Ambiguous {
                                key: k.to_string(),
                                first,
                                second,
                            })
                        }
                    }
                }
            }
        }
        Cur::Expr(e) => Err(Fail::WrongKind(CONTAINER, node_kind(e.syntax().kind()))),
    }
}

fn finish(cur: Cur) -> Result<Node, Fail> {
    match cur {
        Cur::Body(b) => Ok(Node::Body(b)),
        Cur::Attr(a) => Ok(Node::Attribute(a)),
        Cur::Block(b) => Ok(Node::Block(b)),
        Cur::Entry(e) => Ok(Node::ObjectItem(e)),
        Cur::Expr(e) => Ok(Node::Expr(e)),
        Cur::Multi { items, key } => Err(ambiguous_items(&items, key)),
        Cur::Group { blocks, depth, key } => {
            let done: Vec<Block> = blocks.into_iter().filter(|b| complete(b, depth)).collect();
            match done.len() {
                0 => Err(Fail::WrongKind(LABEL, NodeKind::Mapping)),
                1 => Ok(Node::Block(done.into_iter().next().unwrap())),
                _ => Err(ambiguous_blocks(&done, key)),
            }
        }
    }
}

pub(crate) fn resolve_at(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Node, (usize, Fail)> {
    resolve_at_with(tree, path, Pick::Error)
}

fn resolve_at_with(tree: &SyntaxTree, path: &[Seg<'_>], pick: Pick) -> Result<Node, (usize, Fail)> {
    let mut cur = Cur::Body(Root::new(tree).body());
    for (i, seg) in path.iter().enumerate() {
        cur = step(cur, *seg, pick).map_err(|f| (i, f))?;
    }
    finish(cur).map_err(|f| (path.len(), f))
}

pub fn children(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Children, KeyError> {
    let target = match resolve_at(tree, path) {
        Ok(t) => t,
        Err((at, Fail::Ambiguous { key, first, second })) => {
            return Err(KeyError::Ambiguous(AmbiguousKey::new(
                ambiguous_at(path, at),
                key,
                first,
                second,
            )));
        }
        Err((_, f)) => return from_fail(f).map(|_| Children::Missing),
    };
    match target {
        Node::Body(body) => Ok(body_children(tree, path, &body)),
        Node::Block(b) => Ok(b
            .body()
            .map(|body| body_children(tree, path, &body))
            .unwrap_or(Children::Paths(Vec::new()))),
        Node::Attribute(a) => match a.value() {
            None => Ok(Children::Missing),
            Some(raw) => expr_children(raw.parse()),
        },
        Node::ObjectItem(item) => match item.value() {
            None => Ok(Children::Missing),
            Some(e) => Ok(expr_children_of(e)),
        },
        Node::Expr(e) => Ok(expr_children_of(e)),
    }
}

fn expr_children(et: ExprTree) -> Result<Children, KeyError> {
    if let Some(e) = et.errors().first() {
        return Err(KeyError::UnparsableValue { source: e.clone() });
    }
    Ok(et.expr().map(expr_children_of).unwrap_or(Children::Missing))
}

fn expr_children_of(e: Expr) -> Children {
    match e {
        Expr::Paren(p) => p.inner().map(expr_children_of).unwrap_or(Children::Missing),
        Expr::Tuple(t) => Children::Paths(
            (0..t.elements().count())
                .map(|i| vec![SegBuf::Index(i)])
                .collect(),
        ),
        Expr::Object(o) => {
            let keys: Vec<Option<String>> = o.items().map(|i| i.key_string()).collect();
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
        other => Children::Leaf(node_kind(other.syntax().kind())),
    }
}

fn body_children(tree: &SyntaxTree, path: &[Seg<'_>], body: &Body) -> Children {
    let items: Vec<Item> = body.items().collect();
    let name = |i: &Item| match i {
        Item::Attribute(a) => a.name(),
        Item::Block(b) => b.ident(),
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let n = name(item);
        let mut rel = vec![SegBuf::from(n.as_str())];
        let mut by_name = items.iter().filter(|o| name(o) == n).count() == 1;
        if let Item::Block(b) = item {
            let labels: Option<Vec<String>> = b.labels().map(|l| l.key_text()).collect();
            by_name = match labels {
                Some(labels) => {
                    rel.extend(labels.iter().map(|l| SegBuf::from(l.as_str())));
                    let abs: Vec<SegBuf> = to_bufs(path).into_iter().chain(rel.clone()).collect();
                    matches!(
                        resolve_at(tree, &segs(&abs)),
                        Ok(Node::Block(found)) if found.range() == b.range()
                    )
                }
                None => false,
            };
        }
        out.push(if by_name { rel } else { vec![SegBuf::Index(i)] });
    }
    Children::Paths(out)
}

#[cfg(test)]
mod children_tests {
    use super::*;
    use crate::parse;

    #[derive(Debug)]
    enum Want {
        Paths(Vec<Vec<SegBuf>>),
        Leaf(NodeKind),
        Missing,
        Ambiguous,
    }

    fn path(parts: &[&str]) -> Vec<SegBuf> {
        parts.iter().map(|part| SegBuf::from(*part)).collect()
    }

    #[test]
    fn children_table() {
        let tree = parse(
            "a = 1\nb = [1, 2, 3]\nc = { x = 1, y = 2 }\nsolo {\n  q = 1\n}\nsvc \"api\" \"v1\" {\n  port = 1\n}\nsvc \"api\" \"v2\" {\n  port = 2\n}\nrule {\n  id = 1\n}\nrule {\n  id = 2\n}\n",
        )
        .unwrap();
        let cases: Vec<(Vec<Seg<'_>>, Want)> = vec![
            (
                vec![],
                Want::Paths(vec![
                    path(&["a"]),
                    path(&["b"]),
                    path(&["c"]),
                    path(&["solo"]),
                    path(&["svc", "api", "v1"]),
                    path(&["svc", "api", "v2"]),
                    vec![SegBuf::Index(6)],
                    vec![SegBuf::Index(7)],
                ]),
            ),
            (
                vec![Seg::key("c")],
                Want::Paths(vec![path(&["x"]), path(&["y"])]),
            ),
            (
                vec![Seg::key("b")],
                Want::Paths(vec![
                    vec![SegBuf::Index(0)],
                    vec![SegBuf::Index(1)],
                    vec![SegBuf::Index(2)],
                ]),
            ),
            (vec![Seg::key("a")], Want::Leaf(NodeKind::Scalar)),
            (vec![Seg::key("a"), Seg::key("x")], Want::Missing),
            (vec![Seg::key("nope")], Want::Missing),
            (vec![Seg::key("solo")], Want::Paths(vec![path(&["q"])])),
            (
                vec![Seg::key("svc"), Seg::key("api"), Seg::key("v1")],
                Want::Paths(vec![path(&["port"])]),
            ),
            (
                vec![Seg::key("svc"), Seg::key("api"), Seg::key("v2")],
                Want::Paths(vec![path(&["port"])]),
            ),
            (vec![Seg::key("rule")], Want::Ambiguous),
            (vec![Seg::Index(6)], Want::Paths(vec![path(&["id"])])),
        ];

        for (path, want) in cases {
            let got = children(&tree, &path);
            match want {
                Want::Paths(want) => assert_eq!(got, Ok(Children::Paths(want)), "{path:?}"),
                Want::Leaf(kind) => assert_eq!(got, Ok(Children::Leaf(kind)), "{path:?}"),
                Want::Missing => assert_eq!(got, Ok(Children::Missing), "{path:?}"),
                Want::Ambiguous => assert!(
                    matches!(got, Err(KeyError::Ambiguous { .. })),
                    "{path:?}: {got:?}"
                ),
            }
        }
    }
}
