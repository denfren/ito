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
    assert_eq!(
        out.len(),
        402,
        "tests/yaml-test-suite has the wrong number of cases; re-vendor or update this guard"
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

pub fn same_value(a: &[Value], b: &[Value]) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

/// Find the syntax node addressed by a `collections`-style value path
/// `[document, index, ...]`.
pub fn node_at_path(tree: &SyntaxTree, path: &[usize]) -> Option<SyntaxNode> {
    fn value_child(node: &Node, index: usize) -> Option<Node> {
        match node {
            Node::BlockMapping(_) | Node::FlowMapping(_) => {
                let map = node.as_mapping()?;
                map.pairs().nth(index).and_then(|(_, value)| value)
            }
            Node::BlockSequence(_) | Node::FlowSequence(_) => {
                let seq = node.as_sequence()?;
                seq.iter().nth(index)
            }
            Node::Scalar(_) | Node::Alias(_) => None,
        }
    }

    let stream = Stream::cast(tree.root().clone())?;
    let document = stream.documents().nth(*path.first()?)?;
    let mut node = document.root_node()?;
    for &index in &path[1..] {
        node = value_child(&node, index)?;
    }
    Some(node.syntax().clone())
}

/// Non-trivia tokens, used to check that an edit left the surrounding CST intact.
pub fn content_tokens(tree: &SyntaxTree) -> Vec<(SyntaxKind, String)> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| !token.kind().is_trivia())
        .map(|token| (token.kind(), token.text().to_string()))
        .collect()
}

fn outside_tokens(tree: &SyntaxTree, ranges: &[(usize, usize)]) -> Vec<(SyntaxKind, String)> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| {
            let start = usize::from(token.text_range().start());
            let end = usize::from(token.text_range().end());
            ranges
                .iter()
                .all(|&(range_start, range_end)| end <= range_start || start >= range_end)
        })
        .map(|token| (token.kind(), token.text().to_string()))
        .collect()
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = out.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            out.push((start, end));
        }
    }
    out
}

fn line_start(source: &str, offset: usize) -> usize {
    source[..offset.min(source.len())]
        .rfind('\n')
        .map_or(0, |at| at + 1)
}

fn line_end(source: &str, offset: usize) -> usize {
    let offset = offset.min(source.len());
    if offset == source.len() || (offset > 0 && source.as_bytes()[offset - 1] == b'\n') {
        return offset;
    }
    line_content_end(source, offset)
}

/// End of the line starting at or containing `offset`, always advancing past
/// its newline (used when walking to the next line).
fn line_content_end(source: &str, offset: usize) -> usize {
    let offset = offset.min(source.len());
    source[offset..]
        .find('\n')
        .map_or(source.len(), |at| offset + at + 1)
}

fn is_trivia_line(line: &str) -> bool {
    let text = line.trim().trim_start_matches('\u{feff}').trim_start();
    text.is_empty() || text.starts_with('#')
}

fn expand_to_lines(source: &str, start: usize, end: usize) -> (usize, usize) {
    let mut start = line_start(source, start);
    let end = end.min(source.len());
    let end_line = line_start(source, end);
    let trailing_indent =
        end > end_line && source[end_line..end].chars().all(|c| c == ' ' || c == '\t');
    let mut end = if trailing_indent {
        end_line
    } else {
        line_end(source, end)
    };
    // Allow edits that add/remove/move comments or blank lines adjacent to the
    // edited collection, while still pinning every non-trivia byte outside it.
    while start > 0 {
        let previous = line_start(source, start - 1);
        if !is_trivia_line(&source[previous..start]) {
            break;
        }
        start = previous;
    }
    while end < source.len() {
        let next_end = line_content_end(source, end);
        if !is_trivia_line(&source[end..next_end]) {
            break;
        }
        end = next_end;
    }
    (start, end)
}

/// Check locality between an old tree and an edited tree whose only permitted
/// changes are inside the given paired node ranges (expanded to whole lines so
/// that trailing-newline ownership differences do not count as edits). This
/// can fail when an edit reaches outside its own span or re-parses surrounding
/// structure.
pub fn check_locality_ranges(
    old_tree: &SyntaxTree,
    old_ranges: &[(usize, usize)],
    new_tree: &SyntaxTree,
    new_ranges: &[(usize, usize)],
) -> Result<(), String> {
    let old_source = old_tree.emit();
    let new_source = new_tree.emit();
    let old_ranges: Vec<(usize, usize)> = old_ranges
        .iter()
        .map(|&(start, end)| expand_to_lines(&old_source, start, end))
        .collect();
    let new_ranges: Vec<(usize, usize)> = new_ranges
        .iter()
        .map(|&(start, end)| expand_to_lines(&new_source, start, end))
        .collect();
    let old_merged = merge_ranges(old_ranges);
    let new_merged = merge_ranges(new_ranges);
    if old_merged.len() != new_merged.len() {
        return Err(format!(
            "edited ranges overlap differently: old {old_merged:?}, new {new_merged:?}"
        ));
    }
    let mut old_at = 0usize;
    let mut new_at = 0usize;
    for (&(old_start, old_end), &(new_start, new_end)) in old_merged.iter().zip(&new_merged) {
        if old_source.get(old_at..old_start) != new_source.get(new_at..new_start) {
            let old_part = old_source.get(old_at..old_start).unwrap_or("<bad>");
            let new_part = new_source.get(new_at..new_start).unwrap_or("<bad>");
            return Err(format!(
                "bytes outside the edited range changed before offset {old_start} (old) / \
                 {new_start} (new), merged old={old_merged:?} new={new_merged:?}: old={old_part:?} new={new_part:?}"
            ));
        }
        old_at = old_end;
        new_at = new_end;
    }
    if old_source.get(old_at..) != new_source.get(new_at..) {
        let old_tail = old_source.get(old_at..).unwrap_or("<bad>");
        let new_tail = new_source.get(new_at..).unwrap_or("<bad>");
        return Err(format!(
            "bytes outside the edited range changed after it (old {old_at}..{}, new {new_at}..{}): old={old_tail:?} new={new_tail:?}",
            old_source.len(),
            new_source.len()
        ));
    }
    let old_tokens = outside_tokens(old_tree, &old_merged);
    let new_tokens = outside_tokens(new_tree, &new_merged);
    if old_tokens != new_tokens {
        return Err("CST tokens outside the edited collection changed".to_string());
    }
    Ok(())
}

/// The span a caller edit on `node` may legitimately touch: a collection edit
/// can collapse onto (or re-wrap) its containing entry's key line, and a
/// document-root edit can move properties onto the `---` marker line.
pub fn context_range(node: &SyntaxNode) -> (usize, usize) {
    if node.kind().is_entry() {
        let range = node.text_range();
        return (usize::from(range.start()), usize::from(range.end()));
    }
    let mut cur = node.clone();
    loop {
        let Some(parent) = cur.parent() else { break };
        if parent.kind().is_entry() || parent.kind() == SyntaxKind::DOCUMENT {
            let range = parent.text_range();
            return (usize::from(range.start()), usize::from(range.end()));
        }
        if parent.kind() == SyntaxKind::STREAM {
            break;
        }
        cur = parent;
    }
    let range = cur.text_range();
    (usize::from(range.start()), usize::from(range.end()))
}

pub fn check_locality(
    old_tree: &SyntaxTree,
    old_node: &SyntaxNode,
    new_tree: &SyntaxTree,
    new_node: &SyntaxNode,
) -> Result<(), String> {
    check_locality_ranges(
        old_tree,
        &[context_range(old_node)],
        new_tree,
        &[context_range(new_node)],
    )
}

#[allow(unreachable_patterns)]
pub fn parse_error_kind_name(kind: &yamlito::ParseErrorKind) -> &'static str {
    match kind {
        yamlito::ParseErrorKind::Syntax => "Syntax",
        yamlito::ParseErrorKind::TabIndent => "TabIndent",
        yamlito::ParseErrorKind::InvalidEscape => "InvalidEscape",
        yamlito::ParseErrorKind::UnsupportedVersion => "UnsupportedVersion",
        yamlito::ParseErrorKind::Unterminated => "Unterminated",
        yamlito::ParseErrorKind::DepthLimit { .. } => "DepthLimit",
        yamlito::ParseErrorKind::TooManyErrors => "TooManyErrors",
        _ => "Unknown",
    }
}

/// Check a golden `<id> <line>:<col> <kind>` table exactly in both directions.
pub fn check_error_golden(
    name: &str,
    header: &str,
    actual: &std::collections::BTreeMap<String, String>,
) {
    let path = tests_dir().join(name);
    if std::env::var_os("YAMLITO_BLESS").is_some_and(|v| v == "1") {
        let mut text = String::from(header);
        for (id, outcome) in actual {
            text.push_str(&format!("{id}\t{outcome}\n"));
        }
        std::fs::write(&path, text).expect("write golden errors");
        panic!(
            "rewrote {} from YAMLITO_BLESS=1; review the diff and re-run without it",
            path.display()
        );
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut expected = std::collections::BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let id = fields.next().unwrap_or_default().trim();
        let outcome = fields.next().unwrap_or_default().trim();
        assert!(
            !id.is_empty() && !outcome.is_empty() && fields.next().is_none(),
            "{}:{}: expected `<id>\\t<line>:<col> <kind>`: {line}",
            path.display(),
            n + 1
        );
        assert!(
            expected
                .insert(id.to_string(), outcome.to_string())
                .is_none(),
            "{}:{}: duplicate id {id}",
            path.display(),
            n + 1
        );
    }
    let new: Vec<&String> = actual
        .keys()
        .filter(|id| !expected.contains_key(*id))
        .collect();
    let stale: Vec<&String> = expected
        .keys()
        .filter(|id| !actual.contains_key(*id))
        .collect();
    let changed: Vec<&String> = actual
        .iter()
        .filter(|(id, outcome)| expected.get(*id).is_some_and(|old| old != *outcome))
        .map(|(id, _)| id)
        .collect();
    let mut problems = Vec::new();
    if !new.is_empty() {
        problems.push(format!("new error goldens: {new:?}"));
    }
    if !stale.is_empty() {
        problems.push(format!("golden errors no longer occur: {stale:?}"));
    }
    if !changed.is_empty() {
        let details: Vec<String> = changed
            .iter()
            .map(|id| {
                format!(
                    "{id}: expected {:?}, got {:?}",
                    expected.get(*id),
                    actual.get(*id)
                )
            })
            .collect();
        problems.push(format!(
            "error goldens changed:\n  {}",
            details.join("\n  ")
        ));
    }
    assert!(
        problems.is_empty(),
        "{}\n{}",
        problems.join("\n"),
        path.display()
    );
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
