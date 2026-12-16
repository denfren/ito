use std::collections::HashMap;

use rowan::TextRange;

use crate::SyntaxTree;
use crate::ast::nodes::{Node, documents, entry_pair};
use crate::ast::path::entries;
use crate::keymatch::scalar_key_id;
use crate::path::{KeyBuf, SegBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    pub path: Vec<SegBuf>,

    pub key: String,

    pub ranges: Vec<TextRange>,
}

pub fn duplicates(tree: &SyntaxTree) -> Vec<Duplicate> {
    let mut out = Vec::new();
    for (i, doc) in documents(tree).enumerate() {
        let mut path = Vec::new();
        if i > 0 {
            path.push(SegBuf::Document(i));
        }
        if let Some(root) = doc.root_node() {
            visit(&root, &mut path, &mut out);
        }
    }
    out.sort_by_key(|d| d.ranges[0].start());
    out
}

fn visit(node: &Node, path: &mut Vec<SegBuf>, out: &mut Vec<Duplicate>) {
    match node {
        Node::BlockMapping(_) | Node::FlowMapping(_) => mapping(node, path, out),
        Node::BlockSequence(_) | Node::FlowSequence(_) => {
            for (i, entry) in entries(node.syntax()).enumerate() {
                let Some(value) = entry.children().find_map(Node::cast) else {
                    continue;
                };
                path.push(SegBuf::Index(i));
                visit(&value, path, out);
                path.pop();
            }
        }
        Node::Scalar(_) | Node::Alias(_) => {}
    }
}

struct Occurrences {
    first_text: String,
    ranges: Vec<TextRange>,
}

fn mapping(node: &Node, path: &mut Vec<SegBuf>, out: &mut Vec<Duplicate>) {
    let items: Vec<(Option<KeyBuf>, Option<Node>, TextRange, String)> = entries(node.syntax())
        .map(|entry| {
            let (key, value) = entry_pair(&entry);
            let (id, range, text) = match &key {
                None => (Some(KeyBuf::Null), entry.text_range(), String::new()),
                Some(k) => (
                    scalar_key_id(k),
                    k.syntax().text_range(),
                    k.syntax().text().to_string(),
                ),
            };
            (id, value, range, text)
        })
        .collect();

    let mut seen: HashMap<&KeyBuf, usize> = HashMap::new();
    let mut groups: Vec<Occurrences> = Vec::new();
    let mut counts: HashMap<&KeyBuf, usize> = HashMap::new();
    for (id, _, range, text) in &items {
        let Some(id) = id else { continue };
        *counts.entry(id).or_default() += 1;
        match seen.get(id) {
            Some(&g) => groups[g].ranges.push(*range),
            None => {
                seen.insert(id, groups.len());
                groups.push(Occurrences {
                    first_text: text.clone(),
                    ranges: vec![*range],
                });
            }
        }
    }
    for g in groups {
        if g.ranges.len() > 1 {
            out.push(Duplicate {
                path: path.clone(),
                key: g.first_text,
                ranges: g.ranges,
            });
        }
    }
    for (i, (id, value, _, _)) in items.iter().enumerate() {
        let Some(value) = value else { continue };
        let seg = match id {
            Some(k) if counts.get(k) == Some(&1) => SegBuf::Key(k.clone()),
            _ => SegBuf::Index(i),
        };
        path.push(seg);
        visit(value, path, out);
        path.pop();
    }
}
