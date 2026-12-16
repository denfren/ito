use std::collections::HashMap;

use super::{Block, Body, Item, Label, root};
use crate::path::SegBuf;
use crate::syntax::{SyntaxTree, TextRange};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    pub path: Vec<SegBuf>,

    pub ranges: Vec<TextRange>,
}

pub fn duplicates(tree: &SyntaxTree) -> Vec<Duplicate> {
    let mut out = Vec::new();

    let mut stack: Vec<(Vec<SegBuf>, Body)> = vec![(Vec::new(), root(tree).body())];
    while let Some((prefix, body)) = stack.pop() {
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut groups: Vec<(String, Vec<TextRange>)> = Vec::new();

        let mut totals: HashMap<(String, Vec<String>), usize> = HashMap::new();
        let mut blocks: Vec<(Block, (String, Vec<String>))> = Vec::new();
        for item in body.items() {
            match item {
                Item::Attribute(a) => {
                    let name = a.name();

                    let range = a.name_token().text_range();
                    match seen.get(&name) {
                        Some(&i) => groups[i].1.push(range),
                        None => {
                            seen.insert(name.clone(), groups.len());
                            groups.push((name, vec![range]));
                        }
                    }
                }
                Item::Block(b) => {
                    let key = (
                        b.ident(),
                        b.labels()
                            .map(|l: Label| l.key_text().unwrap_or_else(|| l.text().to_string()))
                            .collect::<Vec<_>>(),
                    );
                    *totals.entry(key.clone()).or_default() += 1;
                    blocks.push((b, key));
                }
            }
        }
        for (name, ranges) in groups {
            if ranges.len() > 1 {
                let mut path = prefix.clone();
                path.push(SegBuf::from(name.as_str()));
                out.push(Duplicate { path, ranges });
            }
        }
        let mut next: HashMap<(String, Vec<String>), usize> = HashMap::new();
        let mut children = Vec::new();
        for (b, key) in blocks {
            let mut path = prefix.clone();
            path.push(SegBuf::from(key.0.as_str()));
            path.extend(key.1.iter().map(|l| SegBuf::from(l.as_str())));
            if totals[&key] > 1 {
                let n = next.entry(key).or_default();
                path.push(SegBuf::Index(*n));
                *n += 1;
            }
            if let Some(inner) = b.body() {
                children.push((path, inner));
            }
        }

        stack.extend(children.into_iter().rev());
    }
    out
}
