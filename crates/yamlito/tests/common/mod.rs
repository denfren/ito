#![allow(dead_code)]

pub mod corpus;

use std::path::{Path, PathBuf};

use yamlito::ast::{AstNode, Node, Stream};
use yamlito::{SyntaxKind, SyntaxNode, SyntaxTree, Value};

pub fn tests_dir() -> PathBuf {
    ito_testkit::tests_dir!()
}

pub struct SuiteCase {
    pub id: String,
    pub title: String,
    pub input: String,

    pub invalid: bool,

    pub json: Option<String>,
}

pub fn suite_cases() -> Vec<SuiteCase> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<SuiteCase>) {
        if dir.join("in.yaml").exists() {
            let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
            out.push(SuiteCase {
                id: dir
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                title: read("===").unwrap_or_default().trim().to_string(),
                input: read("in.yaml").expect("in.yaml is UTF-8"),
                invalid: dir.join("error").exists(),
                json: read("in.json"),
            });
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                walk(root, &entry.path(), out);
            }
        }
    }
    let root = tests_dir().join("yaml-test-suite");
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    assert!(
        !out.is_empty(),
        "tests/yaml-test-suite is empty (see vendor-suite.sh)"
    );
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn corpus() -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "yml")
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                out.push(text);
            }
        }
    }
    let mut out: Vec<String> = suite_cases().into_iter().map(|c| c.input).collect();
    walk(&tests_dir().join("yaml"), &mut out);
    out.sort();
    out.dedup();
    out
}

pub struct Doc {
    pub source: String,
    pub tree: SyntaxTree,

    pub value: Vec<Value>,
}

pub fn structure(tree: &SyntaxTree) -> Result<Vec<Value>, yamlito::ValueError> {
    yamlito::value::document_shapes(tree)
}

pub fn decodable_corpus() -> Vec<Doc> {
    corpus()
        .into_iter()
        .filter_map(|source| {
            let tree = yamlito::parse(&source).ok()?;
            let value = structure(&tree).ok()?;
            Some(Doc {
                source,
                tree,
                value,
            })
        })
        .collect()
}

#[allow(unused_imports)]
pub use ito_testkit::{Report, catch};

pub fn reparse(text: &str) -> Result<(SyntaxTree, Vec<Value>), String> {
    let tree = yamlito::parse(text).map_err(|e| format!("output unparseable ({})", e.message))?;
    let value = structure(&tree).map_err(|e| format!("output undecodable ({e})"))?;
    Ok((tree, value))
}

pub fn same_shape(edited: &SyntaxTree, reparsed: &SyntaxTree) -> bool {
    yamlito::debug::cst_string(edited) == yamlito::debug::cst_string(reparsed)
}

pub fn same_value(a: &[Value], b: &[Value]) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

pub struct Collection {
    pub path: Vec<usize>,
    pub node: SyntaxNode,
}

impl Collection {
    pub fn is_mapping(&self) -> bool {
        matches!(
            self.node.kind(),
            SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING
        )
    }
}

pub fn collections(doc: &Doc) -> Option<Vec<Collection>> {
    fn walk(node: &Node, path: &mut Vec<usize>, out: &mut Vec<Collection>) -> Option<()> {
        match node {
            Node::Scalar(_) | Node::Alias(_) => {}
            Node::BlockSequence(_) | Node::FlowSequence(_) => {
                let seq = node.as_sequence()?;
                let items: Vec<Node> = seq.iter().collect();
                if items.len() != seq.len() {
                    return None;
                }
                out.push(Collection {
                    path: path.clone(),
                    node: node.syntax().clone(),
                });
                for (i, item) in items.iter().enumerate() {
                    path.push(i);
                    walk(item, path, out)?;
                    path.pop();
                }
            }
            Node::BlockMapping(_) | Node::FlowMapping(_) => {
                let map = node.as_mapping()?;
                let pairs: Vec<(Option<Node>, Option<Node>)> = map.pairs().collect();
                if pairs.len() != map.len() {
                    return None;
                }
                out.push(Collection {
                    path: path.clone(),
                    node: node.syntax().clone(),
                });

                for (i, (_, value)) in pairs.iter().enumerate() {
                    if let Some(value) = value {
                        path.push(i);
                        walk(value, path, out)?;
                        path.pop();
                    }
                }
            }
        }
        Some(())
    }

    let stream = Stream::cast(doc.tree.root().clone())?;
    let documents: Vec<_> = stream.documents().collect();
    if documents.len() != doc.value.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, document) in documents.iter().enumerate() {
        if let Some(root) = document.root_node() {
            walk(&root, &mut vec![i], &mut out)?;
        }
    }
    Some(out)
}

pub fn value_at<'a>(docs: &'a mut [Value], path: &[usize]) -> &'a mut Value {
    fn bare(value: &mut Value) -> &mut Value {
        let value = match value {
            Value::Anchored(_, inner) => &mut **inner,
            other => other,
        };
        match value {
            Value::Tagged(_, inner) => inner,
            other => other,
        }
    }
    let mut cur = bare(&mut docs[path[0]]);
    for &i in &path[1..] {
        cur = match cur {
            Value::Array(items) => bare(&mut items[i]),
            Value::Object(pairs) => bare(&mut pairs[i].1),
            other => panic!("value path leaves a collection at {other:?}"),
        };
    }
    cur
}

#[allow(unused_imports)]
pub use ito_testkit::Rng;

pub const FUZZ_TOKENS: &[&str] = &[
    "\n",
    " ",
    "  ",
    "\t",
    ":",
    ": ",
    "- ",
    "-",
    "?",
    "? ",
    ",",
    "[",
    "]",
    "{",
    "}",
    "#",
    " #",
    "'",
    "\"",
    "|",
    ">",
    "|-",
    ">+2",
    "&a ",
    "*a",
    "!t ",
    "!!str ",
    "---",
    "...",
    "---\n",
    "%YAML 1.2\n",
    "\r\n",
    "\r",
    "\\",
    "a",
    "\u{FEFF}",
    "é",
    "\u{85}",
    "<<: ",
];

pub fn fuzz_mutate_n(rng: &mut ito_testkit::Rng, source: &str, max: usize) -> String {
    let mut chars: Vec<char> = source.chars().collect();
    for _ in 0..1 + rng.below(max) {
        let at = rng.below(chars.len() + 1);
        match rng.below(4) {
            0 if at < chars.len() => {
                chars.remove(at);
            }
            1 => {
                let token: Vec<char> = FUZZ_TOKENS[rng.below(FUZZ_TOKENS.len())].chars().collect();
                chars.splice(at..at, token);
            }
            2 if at < chars.len() => {
                let end = (at + 1 + rng.below(8)).min(chars.len());
                chars.drain(at..end);
            }
            3 if at < chars.len() => {
                let end = (at + 1 + rng.below(12)).min(chars.len());
                let segment: Vec<char> = chars[at..end].to_vec();
                let to = rng.below(chars.len() + 1);
                chars.splice(to..to, segment);
            }
            _ => {}
        }
    }
    chars.into_iter().collect()
}
