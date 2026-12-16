use std::collections::HashMap;

use crate::ast;
use itocore::{InvalidInput, KeyBuf, path::StrStep};

use crate::error::EditError;
use crate::path::{Seg, SegBuf};
use crate::scalar::decode_key_part;
use crate::syntax::SyntaxKind::*;
use crate::syntax::SyntaxNode;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum P {
    Key(String),
    Index(usize),
}

impl P {
    pub(crate) fn to_buf(&self) -> SegBuf {
        match self {
            P::Key(k) => SegBuf::Key(KeyBuf::String(k.clone())),
            P::Index(i) => SegBuf::Index(*i),
        }
    }
}

pub(crate) fn bufs(path: &[P]) -> Vec<SegBuf> {
    path.iter().map(P::to_buf).collect()
}

pub(crate) fn to_p(path: &[Seg<'_>]) -> Result<Vec<P>, EditError> {
    path.iter()
        .map(|s| match s.str_step("TOML")? {
            Some(StrStep::Key(k)) => Ok(P::Key(k.to_string())),
            Some(StrStep::Index(i)) => Ok(P::Index(i)),
            None => Err(EditError::InvalidInput(InvalidInput::path(
                "a TOML document is not a stream, so a path has no document step",
            ))),
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct Trie {
    parent: Vec<u32>,
    seg: Vec<Option<P>>,
    children: HashMap<(u32, P), u32>,
}

impl Trie {
    pub(crate) const ROOT: u32 = 0;

    pub(crate) fn new() -> Self {
        Self {
            parent: vec![0],
            seg: vec![None],
            children: HashMap::new(),
        }
    }

    #[allow(clippy::len_without_is_empty)]
    pub(crate) fn len(&self) -> usize {
        self.parent.len()
    }

    pub(crate) fn child(&mut self, id: u32, seg: &P) -> u32 {
        if let Some(&c) = self.children.get(&(id, seg.clone())) {
            return c;
        }
        let c = self.parent.len() as u32;
        self.parent.push(id);
        self.seg.push(Some(seg.clone()));
        self.children.insert((id, seg.clone()), c);
        c
    }

    pub(crate) fn parent(&self, id: u32) -> u32 {
        self.parent[id as usize]
    }

    pub(crate) fn walk(&mut self, path: &[P]) -> Vec<u32> {
        let mut ids = Vec::with_capacity(path.len() + 1);
        let mut cur = Self::ROOT;
        ids.push(cur);
        for p in path {
            cur = self.child(cur, p);
            ids.push(cur);
        }
        ids
    }

    pub(crate) fn path(&self, mut id: u32) -> Vec<P> {
        let mut out = Vec::new();
        while let Some(p) = &self.seg[id as usize] {
            out.push(p.clone());
            id = self.parent[id as usize];
        }
        out.reverse();
        out
    }
}

#[derive(Debug)]
pub(crate) struct Item {
    pub(crate) path: Vec<P>,
    pub(crate) kind: IKind,
}

#[derive(Debug)]
pub(crate) enum IKind {
    Table {
        node: SyntaxNode,
    },
    Entry {
        node: SyntaxNode,
        section: Option<usize>,
    },
}

pub(crate) fn entry_keys(entry: &SyntaxNode) -> Vec<String> {
    entry
        .children()
        .find(|n| n.kind() == KEY)
        .map(|k| {
            k.children_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| t.kind().is_key_part())
                .map(|t| decode_key_part(&t))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn outline(root: &SyntaxNode) -> Vec<Item> {
    let mut items = Vec::new();
    let mut trie = Trie::new();

    let mut counts: Vec<usize> = Vec::new();
    for child in root.children() {
        match child.kind() {
            ENTRY => {
                let keys = entry_keys(&child);
                items.push(Item {
                    path: keys.into_iter().map(P::Key).collect(),
                    kind: IKind::Entry {
                        node: child,
                        section: None,
                    },
                });
            }
            TABLE => {
                let table = ast::Table(child.clone());
                let Some(key) = table.key() else { continue };
                let aot = table.is_array_of_tables();
                let keys = crate::scalar::key_path(&key);
                let mut cur: Vec<P> = Vec::with_capacity(keys.len() + 1);
                let mut id = Trie::ROOT;
                for (i, k) in keys.iter().enumerate() {
                    let seg = P::Key(k.clone());
                    id = trie.child(id, &seg);
                    cur.push(seg);
                    counts.resize(trie.len(), 0);
                    if i + 1 == keys.len() {
                        if aot {
                            counts[id as usize] += 1;
                            cur.push(P::Index(counts[id as usize] - 1));
                        }
                    } else if counts[id as usize] > 0 {
                        let seg = P::Index(counts[id as usize] - 1);
                        id = trie.child(id, &seg);
                        cur.push(seg);
                    }
                }
                let idx = items.len();
                items.push(Item {
                    path: cur.clone(),
                    kind: IKind::Table {
                        node: child.clone(),
                    },
                });
                for e in child.children().filter(|n| n.kind() == ENTRY) {
                    let mut p = cur.clone();
                    p.extend(entry_keys(&e).into_iter().map(P::Key));
                    items.push(Item {
                        path: p,
                        kind: IKind::Entry {
                            node: e,
                            section: Some(idx),
                        },
                    });
                }
            }
            _ => {}
        }
    }
    items
}
