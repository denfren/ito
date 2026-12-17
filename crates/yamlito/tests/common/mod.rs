#![allow(dead_code)]

pub mod corpus;

use std::path::{Path, PathBuf};

use yamlito::ast::{AstNode, Document, Mapping, Node, ScalarStyle, Sequence, Stream};
use yamlito::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxTree, Value};

pub fn tests_dir() -> PathBuf {
    ito_testkit::tests_dir!()
}

pub struct SuiteCase {
    pub id: String,
    pub title: String,
    pub input: String,

    pub invalid: bool,

    pub json: Option<String>,
    pub event: Option<String>,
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
                event: read("test.event"),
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

/// Render a syntax tree as the yaml-test-suite `test.event` stream.
///
/// The event stream is an independent oracle for structure, mapping order,
/// scalar text/styles, explicit tags (resolved through `%TAG` directives) and
/// anchors/aliases. `test.event` escapes `\`, LF, CR, tab, backspace and form
/// feed the way libyaml does; everything else is written verbatim.
pub fn render_events(tree: &SyntaxTree) -> String {
    let mut out = String::from("+STR\n");
    let Some(stream) = Stream::cast(tree.root().clone()) else {
        out.push_str("-STR\n");
        return out;
    };
    for doc in stream.documents() {
        let has_props = doc
            .syntax()
            .children_with_tokens()
            .any(|e| e.kind() == SyntaxKind::NODE_PROPERTIES);
        // `...` alone is an empty marker document in the CST, not a document
        // event in the suite. `Value::from_stream` skips the same shape.
        if doc.root_node().is_none()
            && doc.directives().is_none()
            && doc.directives_end_token().is_none()
            && !has_props
        {
            continue;
        }
        if doc.directives_end_token().is_some() {
            out.push_str("+DOC ---\n");
        } else {
            out.push_str("+DOC\n");
        }
        if let Some(root) = doc.root_node() {
            render_event_node(&root, &doc, &mut out);
        } else {
            out.push_str("=VAL :\n");
        }
        if doc.document_end_token().is_some() {
            out.push_str("-DOC ...\n");
        } else {
            out.push_str("-DOC\n");
        }
    }
    out.push_str("-STR\n");
    out
}

fn render_event_node(node: &Node, doc: &Document, out: &mut String) {
    match node {
        Node::Scalar(s) => {
            out.push_str("=VAL");
            render_event_props(node, doc, out);
            let style = match s.style() {
                Some(ScalarStyle::Plain) | None => ':',
                Some(ScalarStyle::SingleQuoted) => '\'',
                Some(ScalarStyle::DoubleQuoted) => '"',
                Some(ScalarStyle::Literal) => '|',
                Some(ScalarStyle::Folded) => '>',
            };
            let text = if s.is_null() {
                String::new()
            } else {
                yamlito::quoting::decoded_text(s)
                    .unwrap_or_else(|error| format!("<decode error: {error}>"))
            };
            out.push(' ');
            out.push(style);
            out.push_str(&escape_event_scalar(&text));
            out.push('\n');
        }
        Node::Alias(a) => {
            out.push_str(&format!("=ALI *{}\n", a.name().unwrap_or_default()));
        }
        Node::BlockMapping(m) => render_event_map(m, node, false, doc, out),
        Node::FlowMapping(m) => render_event_map(m, node, true, doc, out),
        Node::BlockSequence(s) => render_event_seq(s, node, false, doc, out),
        Node::FlowSequence(s) => render_event_seq(s, node, true, doc, out),
    }
}

fn render_event_map(m: &dyn Mapping, node: &Node, flow: bool, doc: &Document, out: &mut String) {
    out.push_str(if flow { "+MAP {}" } else { "+MAP" });
    render_event_props(node, doc, out);
    out.push('\n');
    for (key, value) in m.pairs() {
        match key {
            Some(node) => render_event_node(&node, doc, out),
            None => out.push_str("=VAL :\n"),
        }
        match value {
            Some(node) => render_event_node(&node, doc, out),
            None => out.push_str("=VAL :\n"),
        }
    }
    out.push_str("-MAP\n");
}

fn render_event_seq(s: &dyn Sequence, node: &Node, flow: bool, doc: &Document, out: &mut String) {
    out.push_str(if flow { "+SEQ []" } else { "+SEQ" });
    render_event_props(node, doc, out);
    out.push('\n');
    for item in s.iter() {
        render_event_node(&item, doc, out);
    }
    out.push_str("-SEQ\n");
}

/// Gather anchor and tag tokens from every `NODE_PROPERTIES` node that
/// immediately precedes `node`. The parser may split properties written on
/// separate lines into several property nodes.
fn event_node_props(node: &Node) -> (Option<String>, Option<String>) {
    let mut anchor = None;
    let mut tag = None;
    let mut cur = node.syntax().prev_sibling_or_token();
    while let Some(element) = cur {
        match element {
            SyntaxElement::Token(t) if t.kind().is_trivia() => {
                cur = t.prev_sibling_or_token();
            }
            SyntaxElement::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => {
                for token in n.children_with_tokens().filter_map(|e| e.into_token()) {
                    match token.kind() {
                        SyntaxKind::ANCHOR => {
                            anchor = Some(token.text().trim_start_matches('&').to_string());
                        }
                        SyntaxKind::TAG => tag = Some(token.text().to_string()),
                        _ => {}
                    }
                }
                cur = n.prev_sibling_or_token();
            }
            _ => break,
        }
    }
    (anchor, tag)
}

fn render_event_props(node: &Node, doc: &Document, out: &mut String) {
    let (anchor, tag) = event_node_props(node);
    if let Some(anchor) = anchor {
        out.push_str(&format!(" &{anchor}"));
    }
    if let Some(tag) = tag {
        out.push_str(&format!(" <{}>", resolve_event_tag(&tag, doc)));
    }
}

fn resolve_event_tag(raw: &str, doc: &Document) -> String {
    if raw == "!" {
        return "!".to_string();
    }
    let mut handles = std::collections::HashMap::new();
    if let Some(directives) = doc.directives() {
        for directive in directives.directives() {
            let mut words = directive.text().split_whitespace();
            if words.next() != Some("%TAG") {
                continue;
            }
            if let (Some(handle), Some(prefix)) = (words.next(), words.next()) {
                handles
                    .entry(handle.to_string())
                    .or_insert_with(|| prefix.to_string());
            }
        }
    }
    let (prefix, suffix) = if let Some(rest) = raw.strip_prefix("!<") {
        let uri = rest.strip_suffix('>').unwrap_or(rest);
        (String::new(), uri.to_string())
    } else if let Some(rest) = raw.strip_prefix("!!") {
        (
            handles
                .get("!!")
                .cloned()
                .unwrap_or_else(|| "tag:yaml.org,2002:".to_string()),
            rest.to_string(),
        )
    } else if let Some(rest) = raw.strip_prefix('!') {
        if let Some(bang) = rest.find('!') {
            let (handle, suffix) = rest.split_at(bang);
            let key = format!("!{handle}!");
            (
                handles.get(&key).cloned().unwrap_or_default(),
                suffix[1..].to_string(),
            )
        } else {
            (
                handles.get("!").cloned().unwrap_or_else(|| "!".to_string()),
                rest.to_string(),
            )
        }
    } else {
        (String::new(), raw.to_string())
    };
    percent_decode(&format!("{prefix}{suffix}"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

fn escape_event_scalar(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c => out.push(c),
        }
    }
    out
}
