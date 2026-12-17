use itocore::{
    AmbiguousKey, IndexOutOfRange, InvalidInput, KeyTypeMismatch, NodeKind, NotFound, Occurrence,
    WrongKind,
};
use rowan::TextRange;

use crate::ast::collections::Entry;
use crate::ast::nodes::{
    AstNode, BlockMappingEntry, BlockSequenceEntry, Document, FlowMappingEntry, FlowSequenceEntry,
    Node, Stream, entry_pair,
};
use crate::keymatch::{Found, find_key};
use crate::path::{Key, KeyBuf, SegBuf, describe, to_bufs};
use crate::shared::node_kind;
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::{Seg, SyntaxTree};
use itocore::Children;

pub fn get(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Node>, PathError> {
    match locate(tree, path) {
        Ok(found) => Ok(found.node),
        Err(missing) => match missing.path_error(path) {
            Some(e) => Err(e),
            None => Ok(None),
        },
    }
}

pub fn children(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Children, PathError> {
    if path.is_empty()
        && let Some(stream) = Stream::cast(tree.root().clone())
        && stream.len() > 1
    {
        return Ok(Children::Paths(
            (0..stream.len())
                .map(|i| vec![SegBuf::Document(i)])
                .collect(),
        ));
    }
    let located = match locate(tree, path) {
        Ok(l) => l,
        Err(missing) => {
            return match missing.path_error(path) {
                Some(e) => Err(e),
                None => Ok(Children::Missing),
            };
        }
    };
    let Some(node) = located.node else {
        return Ok(Children::Missing);
    };
    Ok(match &node {
        Node::BlockMapping(_) | Node::FlowMapping(_) => {
            let keys = crate::keymatch::entry_keys(node.syntax());
            let mut seen: std::collections::HashMap<Key<'_>, usize> = Default::default();
            for k in keys.iter().flatten() {
                *seen.entry(k.as_key()).or_default() += 1;
            }
            Children::Paths(
                keys.iter()
                    .enumerate()
                    .map(|(i, k)| match k {
                        Some(k) if seen.get(&k.as_key()) == Some(&1) => {
                            vec![SegBuf::Key(k.clone())]
                        }
                        _ => vec![SegBuf::Index(i)],
                    })
                    .collect(),
            )
        }
        Node::BlockSequence(_) | Node::FlowSequence(_) => Children::Paths(
            (0..entries(node.syntax()).count())
                .map(|i| vec![SegBuf::Index(i)])
                .collect(),
        ),
        other => Children::Leaf(node_kind(other.syntax().kind())),
    })
}

pub fn leading_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    read_comment(
        tree,
        path,
        |entry| entry.leading_comment(),
        |doc| {
            if doc.shares_leading_block_with_first_entry() {
                None
            } else {
                doc.leading_comment()
            }
        },
    )
}

pub fn key_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    read_comment(tree, path, |entry| entry.key_comment(), |_| None)
}

pub fn trailing_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, PathError> {
    read_comment(tree, path, |entry| entry.trailing_comment(), |_| None)
}

fn read_comment(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    entry: impl FnOnce(&dyn Entry) -> Option<String>,
    document: impl FnOnce(&Document) -> Option<String>,
) -> Result<Option<String>, PathError> {
    let holder = match locate(tree, path) {
        Ok(located) => located.holder,

        Err(Missing::NoDocument { index: 0, .. }) if matches!(path, [] | [Seg::Document(0)]) => {
            return Ok(None);
        }
        Err(missing) => return Err(missing.error(path)),
    };
    Ok(match holder.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY => BlockMappingEntry::cast(holder).and_then(|e| entry(&e)),
        SyntaxKind::FLOW_MAPPING_ENTRY => FlowMappingEntry::cast(holder).and_then(|e| entry(&e)),
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => {
            BlockSequenceEntry::cast(holder).and_then(|e| entry(&e))
        }
        SyntaxKind::FLOW_SEQUENCE_ENTRY => FlowSequenceEntry::cast(holder).and_then(|e| entry(&e)),
        SyntaxKind::DOCUMENT => Document::cast(holder).and_then(|d| document(&d)),
        _ => None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Missing {
    NoDocument {
        index: usize,
        count: usize,
    },

    NoKey {
        at: usize,
    },

    PastEnd {
        at: usize,
        len: usize,
    },

    WrongKind {
        at: usize,
        found: NodeKind,
    },

    NoValue {
        at: usize,
    },

    Ambiguous {
        at: usize,
        key: KeyBuf,
        first: (usize, TextRange),
        second: (usize, TextRange),
    },

    TypeMismatch {
        at: usize,
        found: KeyBuf,
        index: usize,
    },

    MisplacedDocument {
        at: usize,
    },
}

impl Missing {
    pub(crate) fn error(self, path: &[Seg<'_>]) -> PathError {
        let bufs = |n: usize| to_bufs(&path[..n.min(path.len())]);
        match self {
            Missing::NoDocument { .. } => PathError::NotFound(NotFound::new(bufs(usize::from(
                matches!(path.first(), Some(Seg::Document(_))),
            )))),
            Missing::NoKey { at } | Missing::NoValue { at } => {
                PathError::NotFound(NotFound::new(bufs(at + 1)))
            }
            Missing::PastEnd { at, len } => {
                let index = match path.get(at) {
                    Some(Seg::Index(i)) => *i,
                    _ => len,
                };
                PathError::IndexOutOfRange(IndexOutOfRange::new(bufs(at), index, len))
            }
            Missing::WrongKind { at, found } => {
                let expected: &'static [NodeKind] = match path.get(at) {
                    Some(Seg::Index(_)) => &[NodeKind::Mapping, NodeKind::Sequence],
                    _ => &[NodeKind::Mapping],
                };
                PathError::WrongKind(WrongKind::new(bufs(at), expected, found))
            }
            other => other
                .path_error(path)
                .expect("an ambiguous, mistyped or misplaced step is an error"),
        }
    }

    pub(crate) fn path_error(self, path: &[Seg<'_>]) -> Option<PathError> {
        let bufs = |n: usize| to_bufs(&path[..n.min(path.len())]);
        match self {
            Missing::Ambiguous {
                at,
                key,
                first,
                second,
                ..
            } => Some(PathError::AmbiguousKey(AmbiguousKey::new(
                bufs(at),
                key,
                Occurrence::new(first.0, first.1),
                Occurrence::new(second.0, second.1),
            ))),
            Missing::TypeMismatch { at, found, index } => {
                let wanted = path[at]
                    .as_key()
                    .map(|k| k.to_buf())
                    .unwrap_or(KeyBuf::Null);
                Some(PathError::KeyTypeMismatch(
                    KeyTypeMismatch::new(bufs(at), wanted, found).at_index(index),
                ))
            }
            Missing::MisplacedDocument { at } => Some(PathError::InvalidInput(
                InvalidInput::path(format!(
                    "a document step is only valid as the first segment, not at segment {at}"
                ))
                .with_text(describe(path)),
            )),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    AmbiguousKey(#[from] AmbiguousKey),

    #[error(transparent)]
    KeyTypeMismatch(#[from] KeyTypeMismatch),

    #[error(transparent)]
    InvalidInput(#[from] InvalidInput),
}

impl PathError {
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            PathError::NotFound(_) | PathError::IndexOutOfRange(_) | PathError::WrongKind(_)
        )
    }
}

itocore::delegate_classify!(PathError {
    NotFound, IndexOutOfRange, WrongKind, AmbiguousKey, KeyTypeMismatch, InvalidInput;
});

#[derive(Debug, Clone)]
pub(crate) struct Located {
    pub(crate) node: Option<Node>,

    pub(crate) holder: SyntaxNode,

    pub(crate) parent: Option<SyntaxNode>,

    pub(crate) index: usize,
}

pub(crate) use crate::shared::{is_mapping, is_sequence};

pub(crate) fn entries(collection: &SyntaxNode) -> impl Iterator<Item = SyntaxNode> + use<> {
    collection.children().filter(|c| {
        matches!(
            c.kind(),
            SyntaxKind::BLOCK_MAPPING_ENTRY
                | SyntaxKind::FLOW_MAPPING_ENTRY
                | SyntaxKind::BLOCK_SEQUENCE_ENTRY
                | SyntaxKind::FLOW_SEQUENCE_ENTRY
        )
    })
}

fn entry_value(entry: &SyntaxNode) -> Option<Node> {
    match entry.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY => entry_pair(entry).1,
        _ => entry.children().find_map(Node::cast),
    }
}

pub(crate) fn locate(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Located, Missing> {
    let Some(stream) = Stream::cast(tree.root().clone()) else {
        return Err(Missing::NoDocument { index: 0, count: 0 });
    };
    let (index, rest, skipped) = match path.first() {
        Some(Seg::Document(i)) => (*i, &path[1..], 1),
        _ => (0, path, 0),
    };
    let document: Document = match stream.documents().nth(index) {
        Some(d) => d,
        None => {
            return Err(Missing::NoDocument {
                index,
                count: stream.documents().count(),
            });
        }
    };
    let mut located = Located {
        node: document.root_node(),
        holder: document.syntax().clone(),
        parent: None,
        index,
    };
    for (at, seg) in rest.iter().enumerate() {
        let at = at + skipped;
        let Some(node) = &located.node else {
            return Err(Missing::NoValue { at });
        };
        let collection = node.syntax().clone();
        let kind = collection.kind();
        let (index, entry) = match seg {
            Seg::Key(key) if is_mapping(kind) => match find_key(&collection, *key) {
                Found::One(i, e) => (i, e),
                Found::None => return Err(Missing::NoKey { at }),
                Found::Mismatch { key, index } => {
                    return Err(Missing::TypeMismatch {
                        at,
                        found: key,
                        index,
                    });
                }
                Found::Two { first, second } => {
                    return Err(Missing::Ambiguous {
                        at,
                        key: key.to_buf(),
                        first,
                        second,
                    });
                }
            },
            Seg::Index(i) if is_mapping(kind) || is_sequence(kind) => {
                match entries(&collection).nth(*i) {
                    Some(e) => (*i, e),
                    None => {
                        return Err(Missing::PastEnd {
                            at,
                            len: entries(&collection).count(),
                        });
                    }
                }
            }
            Seg::Document(_) => return Err(Missing::MisplacedDocument { at }),
            _ => {
                return Err(Missing::WrongKind {
                    at,
                    found: node_kind(kind),
                });
            }
        };
        located = Located {
            node: entry_value(&entry),
            holder: entry,
            parent: Some(collection),
            index,
        };
    }
    Ok(located)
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
    }

    #[test]
    fn children_table() {
        let tree = parse(
            "a:\n  x: 1\n  y: 2\narr: [1, 2, 3]\ns: 1\nanchored: &anc {b: 2}\naliased: *anc\n",
        )
        .unwrap();

        let key = |s: &str| vec![SegBuf::from(s)];
        let cases: Vec<(Vec<Seg<'_>>, Want)> = vec![
            (
                vec![],
                Want::Paths(vec![
                    key("a"),
                    key("arr"),
                    key("s"),
                    key("anchored"),
                    key("aliased"),
                ]),
            ),
            (vec![Seg::key("a")], Want::Paths(vec![key("x"), key("y")])),
            (vec![Seg::key("anchored")], Want::Paths(vec![key("b")])),
            (
                vec![Seg::key("arr")],
                Want::Paths(vec![
                    vec![SegBuf::Index(0)],
                    vec![SegBuf::Index(1)],
                    vec![SegBuf::Index(2)],
                ]),
            ),
            (vec![Seg::key("s")], Want::Leaf(NodeKind::Scalar)),
            (vec![Seg::key("aliased")], Want::Leaf(NodeKind::Alias)),
            (vec![Seg::key("s"), Seg::key("x")], Want::Missing),
            (vec![Seg::key("aliased"), Seg::key("b")], Want::Missing),
            (vec![Seg::key("nope")], Want::Missing),
            (vec![Seg::key("nope"), Seg::key("x")], Want::Missing),
        ];

        for (path, want) in cases {
            let got = children(&tree, &path);
            match want {
                Want::Paths(want) => assert_eq!(got, Ok(Children::Paths(want)), "{path:?}"),
                Want::Leaf(kind) => assert_eq!(got, Ok(Children::Leaf(kind)), "{path:?}"),
                Want::Missing => assert_eq!(got, Ok(Children::Missing), "{path:?}"),
            }
        }

        let dup = parse("k: 1\nk: 2\n").unwrap();
        assert!(matches!(
            children(&dup, &[Seg::key("k")]),
            Err(PathError::AmbiguousKey(_))
        ));
    }
}
