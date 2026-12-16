use std::cmp::Ordering;

use itocore::{Fragment, NodeKind, RemoveOptions};

use crate::ast::{
    AstNode, BlockMappingEntry, BlockSequenceEntry, Document, Entry, FlowMappingEntry,
    FlowSequenceEntry, Located, Missing, Node, ScalarStyle, entries, is_mapping, is_sequence,
    locate,
};
use crate::edit::reparse::{Slot, ensure_readable, line_ending, parse_edited, slot_of, text_of};
use crate::edit::written::{append_indented, indent_rest};
use crate::edit::{
    CollectionStyle, EditError, SortItem, SortOrder, ValuePlacement, document, node, path_of,
};
use crate::layout::LayoutOptions;
use crate::path::{segs, to_bufs};
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::value::{self, Value, decode};
use crate::{Seg, SyntaxTree};

pub(crate) fn missing(error: Missing, path: &[Seg<'_>]) -> EditError {
    let upto = |n: usize| to_bufs(&path[..n.min(path.len())]);
    match error {
        Missing::NoDocument { index, count } => {
            EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(Vec::new(), index, count))
        }
        Missing::NoKey { at } => EditError::NotFound(itocore::NotFound::new(upto(at + 1))),
        Missing::NoValue { at } => EditError::NotFound(itocore::NotFound::new(upto(at))),
        Missing::PastEnd { at, len } => {
            let index = match path[at] {
                Seg::Index(i) => i,
                _ => len,
            };
            EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(upto(at), index, len))
        }
        Missing::WrongKind { at, found } => EditError::WrongKind(itocore::WrongKind::new(
            upto(at),
            match path[at] {
                Seg::Key(_) => &[NodeKind::Mapping],
                _ => &[NodeKind::Mapping, NodeKind::Sequence],
            },
            found,
        )),
        Missing::Ambiguous {
            at,
            key,
            first,
            second,
        } => EditError::from(crate::AmbiguousKey::with_key(
            upto(at),
            Value::from(key),
            itocore::Occurrence::new(first.0, first.1),
            itocore::Occurrence::new(second.0, second.1),
        )),
        Missing::TypeMismatch { at, found, index } => {
            let wanted = path[at].as_key().map(|k| k.to_buf());
            EditError::KeyTypeMismatch(
                itocore::KeyTypeMismatch::new(
                    upto(at),
                    wanted.unwrap_or(crate::KeyBuf::Null),
                    found,
                )
                .at_index(index),
            )
        }
        Missing::MisplacedDocument { at } => EditError::InvalidInput(
            itocore::InvalidInput::path(format!(
                "a document step is only valid as the first segment, not at segment {at}"
            ))
            .with_text(crate::path::describe(path)),
        ),
    }
}

fn not_found(path: &[Seg<'_>]) -> EditError {
    EditError::NotFound(itocore::NotFound::new(to_bufs(path)))
}

fn find(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Located, EditError> {
    locate(tree, path).map_err(|e| missing(e, path))
}

fn value_node(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<(Located, SyntaxNode), EditError> {
    let found = find(tree, path)?;
    let node = found
        .node
        .as_ref()
        .map(|n| n.syntax().clone())
        .ok_or_else(|| not_found(path))?;
    Ok((found, node))
}

fn collection(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    expected: &'static [NodeKind],
    want: fn(SyntaxKind) -> bool,
) -> Result<SyntaxNode, EditError> {
    let (_, node) = value_node(tree, path)?;
    if want(node.kind()) {
        Ok(node)
    } else {
        Err(EditError::WrongKind(itocore::WrongKind::new(
            to_bufs(path),
            expected,
            crate::shared::node_kind(node.kind()),
        )))
    }
}

fn member(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    expected: &'static [NodeKind],
    want: fn(SyntaxKind) -> bool,
) -> Result<(SyntaxNode, usize), EditError> {
    let found = find(tree, path)?;
    let parent_path = to_bufs(&path[..path.len().saturating_sub(1)]);
    match found.parent {
        Some(parent) if want(parent.kind()) => Ok((parent, found.index)),
        Some(parent) => Err(EditError::WrongKind(itocore::WrongKind::new(
            parent_path,
            expected,
            crate::shared::node_kind(parent.kind()),
        ))),
        None => Err(EditError::WrongKind(itocore::WrongKind::new(
            to_bufs(path),
            expected,
            NodeKind::Document,
        ))),
    }
}

fn as_asked(error: EditError, node: &SyntaxNode, path: &[Seg<'_>]) -> EditError {
    let positional = path_of(node);
    let asked = || to_bufs(path);
    match error {
        EditError::IndexOutOfRange(mut e) if e.path == positional => {
            e.path = asked();
            EditError::IndexOutOfRange(e)
        }
        EditError::WrongKind(mut e) if e.path == positional => {
            e.path = asked();
            EditError::WrongKind(e)
        }
        EditError::KeyExists(mut e) if e.path == positional => {
            e.path = asked();
            EditError::KeyExists(e)
        }
        EditError::ComplexKeyExists { path: p, key } if p == positional => {
            EditError::ComplexKeyExists { path: asked(), key }
        }
        other => other,
    }
}

fn live_path(tree: &SyntaxTree, node: &SyntaxNode) -> Result<Vec<crate::SegBuf>, EditError> {
    if node.ancestors().last().as_ref() != Some(tree.root()) {
        return Err(EditError::StaleTarget);
    }
    Ok(path_of(node))
}

struct TextValue {
    text: String,

    shape: Value,

    comments: Vec<String>,

    has_properties: bool,
}

impl TextValue {
    fn new(text: &str) -> Result<Self, EditError> {
        let invalid = |reason: &str| {
            EditError::InvalidInput(itocore::InvalidInput::value(format!(
                "the text is not exactly one YAML node: {reason}"
            )))
        };
        let tree = crate::parse(text).map_err(|e| {
            EditError::InvalidInput(itocore::InvalidInput::value(e.message.clone()).at(e.offset))
        })?;
        let stream = crate::ast::Stream::cast(tree.root().clone())
            .ok_or_else(|| invalid("not a YAML stream"))?;
        let mut documents = stream.documents();
        let document = documents.next().ok_or_else(|| invalid("no value"))?;
        if documents.next().is_some() {
            return Err(invalid("more than one document"));
        }
        let document_node = document.syntax().clone();
        if document_node.children_with_tokens().any(|el| {
            matches!(
                el.kind(),
                SyntaxKind::DIRECTIVES | SyntaxKind::DIRECTIVES_END | SyntaxKind::DOCUMENT_END
            )
        }) {
            return Err(invalid("a directive or document marker"));
        }
        let (properties, node) =
            slot_of(&document_node, Slot::Value).ok_or_else(|| invalid("no value"))?;
        let start = content_start(&properties, &node);
        let end = usize::from(node.text_range().end());
        let source = text_of(&tree);
        if !source[..start].trim().is_empty() || !source[end..].trim().is_empty() {
            return Err(invalid("text or a comment around the node"));
        }
        let shape = decode::fragment_value(&tree).map_err(|e| {
            EditError::InvalidInput(itocore::InvalidInput::value(e.message.clone()).at(e.offset))
        })?;
        let comments = comments_of(tree.root());
        let text = source[start..end].replace("\r\n", "\n").replace('\r', "\n");
        Ok(TextValue {
            text: dedent_block_scalar(text),
            shape,
            comments,
            has_properties: !properties.is_empty(),
        })
    }

    fn multiline(&self) -> bool {
        self.text.trim_end_matches('\n').contains('\n')
    }
}

fn dedent_block_scalar(text: String) -> String {
    let Some((header, content)) = block_header_split(text.trim_end_matches('\n')) else {
        return text;
    };
    let explicit = header
        .split_whitespace()
        .last()
        .is_some_and(|h| h.chars().any(|c| c.is_ascii_digit()));
    let indent = content
        .split('\n')
        .find(|l| !l.trim().is_empty())
        .map_or(0, |l| l.len() - l.trim_start_matches(' ').len());
    if explicit || indent == 0 {
        return text;
    }
    let trailing = &text[text.trim_end_matches('\n').len()..];
    let mut out = String::from(header);
    for line in content.split('\n') {
        out.push('\n');
        let strip = line.len() - line.trim_start_matches(' ').len();
        out.push_str(&line[strip.min(indent)..]);
    }
    out.push_str(trailing);
    out
}

fn content_start(properties: &[SyntaxNode], node: &SyntaxNode) -> usize {
    let first = properties.first().unwrap_or(node);
    let start = first
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| !matches!(t.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE))
        .map_or(first.text_range().start(), |t| t.text_range().start());
    usize::from(start)
}

fn comments_of(node: &SyntaxNode) -> Vec<String> {
    node.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| t.kind() == SyntaxKind::COMMENT)
        .map(|t| t.text().to_string())
        .collect()
}

fn with_text(
    tree: &mut SyntaxTree,
    fragment: &TextValue,
    landed: &[Seg<'_>],
    layout: &LayoutOptions,
    edit: impl FnOnce(&mut SyntaxTree, &Value) -> Result<(), EditError>,
) -> Result<(), EditError> {
    let mut work = tree.clone();
    edit(&mut work, &fragment.shape)?;
    respell(&mut work, landed, fragment, layout)?;
    *tree = work;
    Ok(())
}

fn respell(
    work: &mut SyntaxTree,
    landed: &[Seg<'_>],
    fragment: &TextValue,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let found = find(work, landed)?;
    let in_flow = found.holder.ancestors().any(|a| {
        matches!(
            a.kind(),
            SyntaxKind::FLOW_MAPPING | SyntaxKind::FLOW_SEQUENCE
        )
    });
    let cannot = || {
        if in_flow && block_header_split(fragment.text.trim_end_matches('\n')).is_some() {
            EditError::unrepresentable(
                "set",
                "a block scalar cannot be written inside a flow collection",
            )
        } else {
            EditError::unrepresentable(
                "set",
                "the text cannot be placed there so that the document reads as the old one plus \
                 it (write it as a value, or in another style)",
            )
        }
    };
    let (properties, node) = slot_of(&found.holder, Slot::Value).ok_or_else(cannot)?;
    ensure_readable(&node)?;

    let start = if fragment.has_properties {
        content_start(&properties, &node)
    } else {
        content_start(&[], &node)
    };
    let end = usize::from(node.text_range().end());
    let source = text_of(work);
    let nl = line_ending(&source);
    let old = &source[start..end];
    let new_plain = fragment.text.replace('\n', nl);
    if old == new_plain {
        return Ok(());
    }
    let expected_shape = decode::shape_of_stream(work).map_err(|_| cannot())?;

    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_indent = source[line_start..]
        .chars()
        .take_while(|c| *c == ' ')
        .count();
    let column = source[line_start..start].chars().count();
    let block_collection = matches!(
        node.kind(),
        SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
    );
    let mut prefixes: Vec<usize> = Vec::new();
    if fragment.multiline() {
        if block_collection {
            prefixes.push(column);
        }
        if let Some(indent) = layout.indent {
            prefixes.push(line_indent + indent);
        }
        prefixes.extend([
            line_indent + 2,
            line_indent + 4,
            line_indent + 1,
            line_indent + 3,
        ]);
        prefixes.push(column);
        prefixes.push(line_indent);
        prefixes.extend(0..=12);
    } else {
        prefixes.push(0);
    }
    let old_ends_in_break = old.ends_with('\n') || old.ends_with('\r');
    let before_comments = comments_before(work.root(), start);
    let after_comments = comments_after(work.root(), end);

    let pulled_up = if !block_collection_text(&fragment.text) && !fragment.multiline() {
        pull_up_start(work.root(), start)
    } else {
        None
    };
    let mut starts: Vec<(usize, &str)> = Vec::new();
    if let Some(at) = pulled_up {
        starts.push((at, " "));
    }
    starts.push((start, ""));

    for (from, lead) in starts {
        let mut seen = Vec::new();
        for &prefix in &prefixes {
            if seen.contains(&prefix) {
                continue;
            }
            seen.push(prefix);
            let body = fragment.text.trim_end_matches('\n');
            let indent = " ".repeat(prefix);
            let mut piece = String::from(lead);
            piece.push_str(&indent_rest(body.split('\n'), &indent, nl));
            if old_ends_in_break {
                piece.push_str(nl);
            }
            let mut candidates = vec![(
                format!("{}{}{}", &source[..from], piece, &source[end..]),
                false,
            )];

            if let Some((header, content)) = block_header_split(body)
                && let Some(comment_len) = line_comment_len(&source[end..])
            {
                let mut moved = format!("{}{}{}", &source[..from], lead, header);
                moved.push_str(&source[end..end + comment_len]);
                append_indented(&mut moved, content.split('\n'), &indent, nl);
                moved.push_str(&source[end + comment_len..]);
                candidates.push((moved, true));
            }
            for (candidate, moved_comment) in candidates {
                let Ok(new_tree) = parse_edited(&source, &candidate) else {
                    continue;
                };
                let Ok(shapes) = decode::shape_of_stream(&new_tree) else {
                    continue;
                };
                if !crate::value::same_shapes(&shapes, &expected_shape) {
                    continue;
                }
                let mut wanted = before_comments.clone();
                if moved_comment {
                    wanted.extend(after_comments.iter().take(1).cloned());
                    wanted.extend(fragment.comments.iter().cloned());
                    wanted.extend(after_comments.iter().skip(1).cloned());
                } else {
                    wanted.extend(fragment.comments.iter().cloned());
                    wanted.extend(after_comments.iter().cloned());
                }
                if comments_of(new_tree.root()) != wanted {
                    continue;
                }
                work.set_root(new_tree.root().clone());
                return Ok(());
            }
        }
    }
    Err(cannot())
}

fn block_header_split(body: &str) -> Option<(&str, &str)> {
    let (first, content) = body.split_once('\n')?;
    let last = first.split_whitespace().last()?;
    last.starts_with(['|', '>']).then_some((first, content))
}

fn line_comment_len(rest: &str) -> Option<usize> {
    let trimmed = rest.trim_start_matches([' ', '\t']);
    if !trimmed.starts_with('#') {
        return None;
    }
    let end = trimmed.find(['\n', '\r']).unwrap_or(trimmed.len());
    Some(rest.len() - trimmed.len() + end)
}

fn block_collection_text(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("- ") || t == "-" || t.starts_with("? ") || {
        let first = t.lines().next().unwrap_or("");
        !first.starts_with(['{', '[', '"', '\'', '|', '>', '&', '*', '!']) && first.contains(": ")
            || first.ends_with(':')
    }
}

fn pull_up_start(root: &SyntaxNode, start: usize) -> Option<usize> {
    let offset = rowan::TextSize::from(start as u32);
    let mut token = root.token_at_offset(offset).left_biased()?;
    if usize::from(token.text_range().end()) > start {
        token = token.prev_token()?;
    }
    let mut broke = false;
    while matches!(token.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) {
        broke |= token.text().contains(['\n', '\r']);
        token = token.prev_token()?;
    }
    (broke
        && matches!(
            token.kind(),
            SyntaxKind::COLON | SyntaxKind::DASH | SyntaxKind::DIRECTIVES_END
        ))
    .then(|| usize::from(token.text_range().end()))
}

fn comments_before(root: &SyntaxNode, offset: usize) -> Vec<String> {
    comments_where(root, |end, _| end <= offset)
}

fn comments_after(root: &SyntaxNode, offset: usize) -> Vec<String> {
    comments_where(root, |_, start| start >= offset)
}

fn comments_where(root: &SyntaxNode, keep: impl Fn(usize, usize) -> bool) -> Vec<String> {
    root.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| t.kind() == SyntaxKind::COMMENT)
        .filter(|t| {
            let r = t.text_range();
            keep(usize::from(r.end()), usize::from(r.start()))
        })
        .map(|t| t.text().to_string())
        .collect()
}

pub fn set<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    match value.into() {
        Fragment::Value(v) => set_value(tree, path, v, layout),
        Fragment::Text(text) => {
            let fragment = TextValue::new(text)?;
            with_text(tree, &fragment, path, layout, |tree, shape| {
                set_value(tree, path, shape, layout)
            })
        }
    }
}

fn set_value(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: &Value,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    match locate(tree, path) {
        Ok(found) => match found.node {
            Some(node) => {
                node::replace_value(tree, node.syntax(), value, layout)?;
                Ok(())
            }
            None if found.holder.kind() == SyntaxKind::DOCUMENT => {
                document::set_document_root(tree, found.index, value, layout)?;
                Ok(())
            }
            None => Err(not_found(path)),
        },
        Err(Missing::NoDocument { index, count })
            if (path.is_empty() || matches!(path, [Seg::Document(_)])) && index == count =>
        {
            document::insert_document(tree, index, value, layout)?;
            Ok(())
        }
        Err(Missing::NoKey { at }) if at + 1 == path.len() => {
            let (_, holder) = value_node(tree, &path[..at])?;
            let len = entries(&holder).count();
            match path[at] {
                Seg::Key(key) => {
                    node::insert_member(tree, &holder, len, Value::from(key), value, layout)?;
                    Ok(())
                }
                _ => Err(not_found(path)),
            }
        }
        Err(Missing::PastEnd { at, len }) if at + 1 == path.len() => {
            let (_, holder) = value_node(tree, &path[..at])?;
            match path[at] {
                Seg::Index(i) if is_sequence(holder.kind()) && i == len => {
                    node::push_element(tree, &holder, value, layout)?;
                    Ok(())
                }
                _ => Err(missing(Missing::PastEnd { at, len }, path)),
            }
        }
        Err(e) => Err(missing(e, path)),
    }
}

pub fn insert_member<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    key: impl Into<Value>,
    value: impl Into<Fragment<'v, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    insert_member_at(tree, path, key.into(), value.into(), at, layout, true)
}

#[allow(clippy::too_many_arguments)]
fn insert_member_at(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    key: Value,
    value: Fragment<'_, Value>,
    at: Option<usize>,
    layout: &LayoutOptions,
    check_key: bool,
) -> Result<(), EditError> {
    layout.check()?;
    let mapping = collection(tree, path, &[NodeKind::Mapping], is_mapping)?;
    if check_key {
        ensure_new_key(&mapping, &key)?;
    }
    let index = at.unwrap_or_else(|| entries(&mapping).count());
    match value {
        Fragment::Value(v) => {
            node::insert_member(tree, &mapping, index, key, v, layout)
                .map_err(|e| as_asked(e, &mapping, path))?;
            Ok(())
        }
        Fragment::Text(text) => {
            let fragment = TextValue::new(text)?;
            let mut landed: Vec<Seg<'_>> = path.to_vec();
            landed.push(Seg::Index(index));
            with_text(tree, &fragment, &landed, layout, |tree, shape| {
                node::insert_member(tree, &mapping, index, key, shape, layout)
                    .map_err(|e| as_asked(e, &mapping, path))?;
                Ok(())
            })
        }
    }
}

fn ensure_new_key(mapping: &SyntaxNode, key: &Value) -> Result<(), EditError> {
    let node = Node::cast(mapping.clone()).expect("a mapping node");
    let map = node.as_mapping().expect("a mapping");
    match value::get_entry(map, key) {
        Ok(None) => Ok(()),
        Ok(Some(_)) | Err(value::LookupError::Ambiguous(_)) => {
            Err(EditError::key_exists(mapping, key))
        }
        Err(e) => Err(EditError::unrepresentable(
            "insert_member",
            format!("whether the mapping has the key already is unknown: {e}"),
        )),
    }
}

pub fn insert_element<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let sequence = collection(tree, path, &[NodeKind::Sequence], is_sequence)?;
    let index = at.unwrap_or_else(|| entries(&sequence).count());
    match value.into() {
        Fragment::Value(v) => {
            node::insert_element(tree, &sequence, index, v, layout)
                .map_err(|e| as_asked(e, &sequence, path))?;
            Ok(())
        }
        Fragment::Text(text) => {
            let fragment = TextValue::new(text)?;
            let mut landed: Vec<Seg<'_>> = path.to_vec();
            landed.push(Seg::Index(index));
            with_text(tree, &fragment, &landed, layout, |tree, shape| {
                node::insert_element(tree, &sequence, index, shape, layout)
                    .map_err(|e| as_asked(e, &sequence, path))?;
                Ok(())
            })
        }
    }
}

pub(crate) fn insert_text_at(
    tree: &mut SyntaxTree,
    collection_node: &SyntaxNode,
    index: Option<usize>,
    key: Option<Value>,
    text: &str,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    let path = live_path(tree, collection_node)?;
    let path = segs(&path);
    match key {
        Some(key) => {
            if !is_mapping(collection_node.kind()) {
                return Err(EditError::wrong_kind(collection_node, &[NodeKind::Mapping]));
            }
            if let Some(i) = index {
                let len = entries(collection_node).count();
                if i > len {
                    return Err(EditError::out_of_range(collection_node, i, len));
                }
            }
            insert_member_at(tree, &path, key, Fragment::Text(text), index, layout, false)?;
        }
        None => {
            if !is_sequence(collection_node.kind()) {
                return Err(EditError::wrong_kind(
                    collection_node,
                    &[NodeKind::Sequence],
                ));
            }
            if let Some(i) = index {
                let len = entries(collection_node).count();
                if i > len {
                    return Err(EditError::out_of_range(collection_node, i, len));
                }
            }
            insert_element(tree, &path, text, index, layout)?;
        }
    }
    let (_, node) = value_node(tree, &path)?;
    Ok(node)
}

pub(crate) fn replace_text_at(
    tree: &mut SyntaxTree,
    value: &SyntaxNode,
    text: &str,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    let path = live_path(tree, value)?;
    let path = segs(&path);

    match find(tree, &path)?.node {
        Some(n) if n.syntax() == value => {}
        _ => {
            return Err(EditError::wrong_kind(
                value,
                &[
                    NodeKind::Scalar,
                    NodeKind::Alias,
                    NodeKind::Mapping,
                    NodeKind::Sequence,
                ],
            ));
        }
    }
    set(tree, &path, text, layout)?;
    let (_, node) = value_node(tree, &path)?;
    Ok(node)
}

pub fn remove(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    remove_with(tree, path, &RemoveOptions::default())
}

pub fn remove_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    options: &RemoveOptions,
) -> Result<(), EditError> {
    if path.is_empty() || matches!(path, [Seg::Document(_)]) {
        return Err(EditError::RemoveRoot);
    }
    let found = find(tree, path)?;
    let parent = found.parent.ok_or_else(|| not_found(path))?;
    if is_mapping(parent.kind()) {
        node::remove_member_with(tree, &parent, found.index, options)?;
    } else {
        node::remove_element_with(tree, &parent, found.index, options)?;
    }
    Ok(())
}

pub fn move_member(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    let (mapping, from) = member(tree, path, &[NodeKind::Mapping], is_mapping)?;
    node::move_entry(tree, &mapping, from, to)
        .map_err(|e| as_asked(e, &mapping, &path[..path.len() - 1]))?;
    Ok(())
}

pub fn move_element(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    let (sequence, from) = member(tree, path, &[NodeKind::Sequence], is_sequence)?;
    node::move_entry(tree, &sequence, from, to)
        .map_err(|e| as_asked(e, &sequence, &path[..path.len() - 1]))?;
    Ok(())
}

pub fn move_entry_to(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    target: &[Seg<'_>],
    to: usize,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let found = find(tree, path)?;
    let source = found.parent.ok_or_else(|| not_found(path))?;
    let (_, destination) = value_node(tree, target)?;
    node::move_entry_to(tree, &source, found.index, &destination, to, layout)?;
    Ok(())
}

pub fn reorder_entries(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    order: &[usize],
) -> Result<(), EditError> {
    let (_, node) = value_node(tree, path)?;
    node::reorder_entries(tree, &node, order)?;
    Ok(())
}

pub fn sort_members(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    order: SortOrder,
) -> Result<(), EditError> {
    let (_, node) = value_node(tree, path)?;
    node::sort_members(tree, &node, order)?;
    Ok(())
}

pub fn sort_members_by(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    compare: impl FnMut(&SortItem, &SortItem) -> Ordering,
) -> Result<(), EditError> {
    let (_, node) = value_node(tree, path)?;
    node::sort_members_by(tree, &node, compare)?;
    Ok(())
}

pub fn rename_key(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    new: impl Into<Value>,
) -> Result<(), EditError> {
    let (mapping, index) = member(tree, path, &[NodeKind::Mapping], is_mapping)?;
    node::rename_key_at(tree, &mapping, index, new)
        .map_err(|e| as_asked(e, &mapping, &path[..path.len() - 1]))?;
    Ok(())
}

pub fn set_anchor(tree: &mut SyntaxTree, path: &[Seg<'_>], name: &str) -> Result<(), EditError> {
    let (_, n) = value_node(tree, path)?;
    node::set_anchor(tree, &n, name)
}

pub fn remove_anchor(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    let (_, n) = value_node(tree, path)?;
    node::remove_anchor(tree, &n)
}

pub fn set_scalar_style(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    style: ScalarStyle,
) -> Result<(), EditError> {
    let (_, n) = value_node(tree, path)?;
    if n.kind() == SyntaxKind::NULL_SCALAR {
        // An implicit null has no text to restyle; give it the empty string
        // and then write that in the requested style.
        set_value(
            tree,
            path,
            &Value::String(String::new()),
            &LayoutOptions::default(),
        )?;
        let (_, n) = value_node(tree, path)?;
        node::set_scalar_style(tree, &n, style)?;
        return Ok(());
    }
    node::set_scalar_style(tree, &n, style)?;
    Ok(())
}

pub fn set_collection_style(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    style: CollectionStyle,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let (_, n) = value_node(tree, path)?;
    node::set_collection_style(tree, &n, style, layout)?;
    Ok(())
}

pub fn value_placement(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<ValuePlacement>, EditError> {
    let found = find(tree, path)?;
    Ok(node::value_placement(&found.holder))
}

pub fn set_value_placement(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    placement: ValuePlacement,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let found = find(tree, path)?;
    node::set_value_placement(tree, &found.holder, placement, layout)?;
    Ok(())
}

pub fn set_leading_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.set_leading_comment(t, text),
        Some(|d: &Document, t: &mut SyntaxTree| {
            if d.shares_leading_block_with_first_entry() {
                return Err(first_entry_owns_it());
            }
            d.set_leading_comment(t, text)
        }),
    )
}

pub fn remove_leading_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.remove_leading_comment(t),
        Some(|d: &Document, t: &mut SyntaxTree| {
            if d.shares_leading_block_with_first_entry() {
                return Ok(());
            }
            d.remove_leading_comment(t)
        }),
    )
}

pub fn set_key_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.set_key_comment(t, text),
        no_document_slot(itocore::CommentSlot::Key),
    )
}

pub fn remove_key_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.remove_key_comment(t),
        nothing_to_remove(),
    )
}

pub fn set_trailing_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.set_trailing_comment(t, text),
        no_document_slot(itocore::CommentSlot::Trailing),
    )
}

pub fn remove_trailing_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    let found = find(tree, path)?;
    write_comment(
        tree,
        found.holder,
        |e, t| e.remove_trailing_comment(t),
        nothing_to_remove(),
    )
}

fn no_document_slot(
    slot: itocore::CommentSlot,
) -> Option<impl FnOnce(&Document, &mut SyntaxTree) -> Result<(), crate::ast::CommentError>> {
    Some(move |_: &Document, _: &mut SyntaxTree| {
        Err(itocore::CommentError::new(
            slot,
            itocore::CommentErrorKind::NoSlot {
                instead: Some(itocore::CommentSlot::Leading),
            },
            "the root of a document has only a leading comment",
        ))
    })
}

fn first_entry_owns_it() -> itocore::CommentError {
    itocore::CommentError::new(
        itocore::CommentSlot::Leading,
        itocore::CommentErrorKind::NoSlot { instead: None },
        "the comment lines above the first entry belong to that entry, not to the \
         document: set the leading comment of the first entry instead",
    )
}

fn nothing_to_remove()
-> Option<impl FnOnce(&Document, &mut SyntaxTree) -> Result<(), crate::ast::CommentError>> {
    Some(|_: &Document, _: &mut SyntaxTree| Ok(()))
}

fn write_comment(
    tree: &mut SyntaxTree,
    holder: SyntaxNode,
    write: impl FnOnce(&dyn Entry, &mut SyntaxTree) -> Result<(), crate::ast::CommentError>,
    document: Option<
        impl FnOnce(&Document, &mut SyntaxTree) -> Result<(), crate::ast::CommentError>,
    >,
) -> Result<(), EditError> {
    let result = match holder.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY => BlockMappingEntry::cast(holder).map(|e| write(&e, tree)),
        SyntaxKind::FLOW_MAPPING_ENTRY => FlowMappingEntry::cast(holder).map(|e| write(&e, tree)),
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => {
            BlockSequenceEntry::cast(holder).map(|e| write(&e, tree))
        }
        SyntaxKind::FLOW_SEQUENCE_ENTRY => FlowSequenceEntry::cast(holder).map(|e| write(&e, tree)),
        SyntaxKind::DOCUMENT => match (Document::cast(holder), document) {
            (Some(d), Some(f)) => Some(f(&d, tree)),
            _ => None,
        },
        _ => None,
    };
    match result {
        Some(r) => r.map_err(EditError::Comment),
        None => Err(EditError::internal(
            "a comment write found no entry or document",
        )),
    }
}
