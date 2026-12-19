use super::gap::in_flow;
use crate::SyntaxTree;
use crate::edit::EditError;
use crate::edit::handle::{node_at_node_path, node_path};
use crate::edit::reparse::{Patch, replace_text, same_tokens};
use crate::shared::{end_of, start_of};
use crate::syntax::tree_utils::{first_token, last_token, next_token, prev_token};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

use itocore::comment::{CommentStyle, Marker};
pub use itocore::{CommentError, CommentErrorKind, CommentSlot};

fn cerr(
    slot: CommentSlot,
    kind: CommentErrorKind,
    verb: &str,
    reason: impl std::fmt::Display,
) -> CommentError {
    CommentError::of(verb, slot, kind, reason)
}

pub(crate) fn no_stream_position(reason: &str) -> CommentError {
    cerr(
        CommentSlot::Leading,
        CommentErrorKind::NoSlot { instead: None },
        "set",
        reason,
    )
}

pub(crate) fn read_leading(anchor: &SyntaxNode) -> Option<String> {
    let line = first_significant(anchor).and_then(|t| line_start(&t))?;
    let (_, comments) = leading_block(&line);
    if comments.is_empty() {
        return None;
    }
    let lines: Vec<&str> = comments.iter().map(|t| payload(t.text())).collect();
    Some(lines.join("\n"))
}

pub(crate) fn write_leading(
    tree: &mut SyntaxTree,
    anchor: &SyntaxNode,
    text: Option<&str>,
) -> Result<(), super::CommentError> {
    const WHAT: &str = "set";
    const POSITION: CommentSlot = CommentSlot::Leading;
    belongs_to(tree, anchor, POSITION, WHAT)?;
    let line = first_significant(anchor).and_then(|t| line_start(&t).map(|line| (t, line)));
    let Some((first, line)) = line else {
        return match text {
            None => Ok(()),
            Some(_) => Err(cerr(
                POSITION,
                CommentErrorKind::NoSlot { instead: None },
                WHAT,
                "the node does not start its line, so no line above it would \
                 be its own (the first entry of a compact collection such as `- a: b`, or \
                 an item of a single-line flow collection); set the comment on the \
                 enclosing entry instead",
            )),
        };
    };
    let (block, comments) = leading_block(&line);
    let block_range = start_of(&block)..start_of(&line);
    let Some(text) = text else {
        if comments.is_empty() {
            return Ok(());
        }
        let patch = Patch::replace_range(block_range, "");
        return commit(tree, anchor, patch, read_leading, None, POSITION, WHAT);
    };

    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if lines.iter().any(|l| l.contains('\r')) {
        return Err(cerr(
            POSITION,
            CommentErrorKind::LineBreak,
            WHAT,
            "the text contains a carriage return that is not part of a line break",
        ));
    }
    let indent = text_between(&line, &first);
    let eol = line_break_before(&block);

    let style = CommentStyle::first(comments.iter().map(|c| c.text()), Marker::Hash);
    let mut rendered = String::new();
    for l in &lines {
        rendered.push_str(&indent);
        rendered.push_str(&style.line(WHAT, POSITION, l)?);
        rendered.push_str(eol);
    }
    let patch = Patch::replace_range(block_range, rendered);
    commit(
        tree,
        anchor,
        patch,
        read_leading,
        Some(&lines.join("\n")),
        POSITION,
        WHAT,
    )
}

pub(crate) fn leading_span(anchor: &SyntaxNode) -> Option<(usize, usize)> {
    let line = first_significant(anchor).and_then(|t| line_start(&t))?;
    let (block, _) = leading_block(&line);
    Some((start_of(&block), start_of(&line)))
}

pub(crate) fn trailing_span(entry: &SyntaxNode) -> Option<std::ops::Range<usize>> {
    match trailing_position(entry) {
        Position::Room {
            content_end,
            line_end,
            ..
        } => Some(content_end..line_end),
        Position::Absent(_) => None,
    }
}

pub(crate) fn read_trailing(entry: &SyntaxNode) -> Option<String> {
    read_at(trailing_position(entry))
}

pub(crate) fn write_trailing(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    text: &str,
) -> Result<(), super::CommentError> {
    write_at(tree, entry, text, &TRAILING)
}

pub(crate) fn clear_trailing(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
) -> Result<(), super::CommentError> {
    clear_at(tree, entry, &TRAILING)
}

pub(crate) fn read_key(entry: &SyntaxNode) -> Option<String> {
    read_at(key_position(entry))
}

pub(crate) fn write_key(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    text: &str,
) -> Result<(), super::CommentError> {
    write_at(tree, entry, text, &KEY)
}

pub(crate) fn clear_key(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
) -> Result<(), super::CommentError> {
    clear_at(tree, entry, &KEY)
}

struct Kind {
    which: CommentSlot,
    position: fn(&SyntaxNode) -> Position,
    read: fn(&SyntaxNode) -> Option<String>,
}

const TRAILING: Kind = Kind {
    which: CommentSlot::Trailing,
    position: trailing_position,
    read: read_trailing,
};

const KEY: Kind = Kind {
    which: CommentSlot::Key,
    position: key_position,
    read: read_key,
};

fn read_at(position: Position) -> Option<String> {
    match position {
        Position::Room {
            comment: Some(t), ..
        } => Some(payload(t.text()).to_string()),
        _ => None,
    }
}

fn write_at(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    text: &str,
    kind: &Kind,
) -> Result<(), super::CommentError> {
    let what = "set";
    if text.contains('\n') || text.contains('\r') {
        return Err(cerr(
            kind.which,
            CommentErrorKind::LineBreak,
            what,
            "the text contains a line break",
        ));
    }
    belongs_to(tree, entry, kind.which, what)?;
    let (content_end, line_end, comment) = match (kind.position)(entry) {
        Position::Room {
            content_end,
            line_end,
            comment,
        } => (content_end, line_end, comment),
        Position::Absent(why) => {
            let mut e = cerr(
                kind.which,
                CommentErrorKind::NoSlot {
                    instead: why.instead(),
                },
                what,
                why.reason(),
            );
            e.hint = why.hint();
            return Err(e);
        }
    };

    let (pad, style) = match &comment {
        Some(c) => (
            padding_before(c, content_end),
            CommentStyle::first([c.text()], Marker::Hash),
        ),
        None => (" ".to_string(), CommentStyle::new(Marker::Hash)),
    };
    let rendered = format!("{pad}{}", style.line(what, kind.which, text)?);
    let patch = Patch::replace_range(content_end..line_end, rendered);
    commit(tree, entry, patch, kind.read, Some(text), kind.which, what)
}

fn clear_at(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    kind: &Kind,
) -> Result<(), super::CommentError> {
    let what = "remove";
    belongs_to(tree, entry, kind.which, what)?;
    let Position::Room {
        content_end,
        line_end,
        comment: Some(_),
    } = (kind.position)(entry)
    else {
        return Ok(());
    };
    let patch = Patch::replace_range(content_end..line_end, "");
    commit(tree, entry, patch, kind.read, None, kind.which, what)
}

enum Position {
    Room {
        content_end: usize,
        line_end: usize,
        comment: Option<SyntaxToken>,
    },

    Absent(Absent),
}

enum Absent {
    Empty,

    Shared,

    InsideScalar,

    BlockScalar,

    BlockCollection,

    Compact(Box<Absent>),

    NoIndicator,

    NoValue,

    SameLine,

    CompactValue,
}

impl Absent {
    fn instead(&self) -> Option<CommentSlot> {
        match self {
            Absent::BlockScalar | Absent::BlockCollection => Some(CommentSlot::Key),
            Absent::NoIndicator | Absent::NoValue | Absent::SameLine => Some(CommentSlot::Trailing),
            Absent::Empty
            | Absent::Shared
            | Absent::InsideScalar
            | Absent::Compact(_)
            | Absent::CompactValue => None,
        }
    }

    fn hint(&self) -> Option<itocore::CommentHint> {
        match self {
            Absent::SameLine | Absent::CompactValue => Some(itocore::CommentHint::ValueOnNextLine),
            _ => None,
        }
    }

    fn reason(&self) -> String {
        let text = match self {
            Absent::Empty => "the entry is empty",
            Absent::Shared => {
                "more content follows the entry on its line, so a comment there would not be \
                 this entry's (e.g. an item of a single-line flow collection)"
            }
            Absent::InsideScalar => {
                "the entry ends inside a multi-line scalar (a block scalar as its key), which \
                 leaves no room for a comment"
            }
            Absent::BlockScalar => {
                "the entry's value is a block scalar (`key: |`): nothing can follow its \
                 content, where a comment would be content; set the key comment instead \
                 (after the scalar's header, `key: | # comment`, or after the `key:` or `- ` \
                 when the header is on a later line)"
            }
            Absent::BlockCollection => {
                "the entry's value is a block mapping or sequence, which ends with its last \
                 entry, so no line ends with the value alone; set the key comment (after the \
                 `key:` or `- `) instead, or the trailing comment of the last nested entry"
            }
            Absent::Compact(inner) => {
                return format!(
                    "the entry's value is a block collection that starts on the entry's own \
                     line (`- a: 1`), so the entry shares its trailing comment with the first \
                     nested entry, and that entry has none. For the nested entry: {}",
                    inner.reason()
                );
            }
            Absent::NoIndicator => {
                "a flow sequence item has no `key:` or `- ` for a comment to follow; set the \
                 trailing comment instead"
            }
            Absent::NoValue => {
                "the entry has no value, so the comment after its `key:` or `- ` is its \
                 trailing comment; set the trailing comment instead"
            }
            Absent::SameLine => {
                "the value starts on the line of its `key:` or `- `, so the comment that ends \
                 that line comes after the value; set the trailing comment instead, or move \
                 the value to the next line first, which gives the entry a key comment"
            }
            Absent::CompactValue => {
                "the entry's value is a block collection that starts on the entry's own line \
                 (`- a: 1`), so that line belongs to the first nested entry; set the comment \
                 on that entry instead; moving the collection to the lines below first would \
                 give the entry a key comment"
            }
        };
        text.to_string()
    }
}

fn text_between(from: &SyntaxToken, to: &SyntaxToken) -> String {
    let mut out = String::new();
    let mut cur = Some(from.clone());
    while let Some(t) = cur.filter(|t| t != to) {
        out.push_str(t.text());
        cur = next_token(&t);
    }
    out
}

fn first_significant(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| !t.kind().is_trivia())
}

fn last_significant(node: &SyntaxNode) -> Option<SyntaxToken> {
    let start = node.text_range().start();
    let mut cur = last_token(node);
    while let Some(t) = cur {
        if !t.kind().is_trivia() {
            return Some(t);
        }
        cur = prev_token(&t).filter(|p| p.text_range().start() >= start);
    }
    None
}

fn ends_line(token: &SyntaxToken) -> bool {
    token.text().ends_with(['\n', '\r'])
}

fn line_start(token: &SyntaxToken) -> Option<SyntaxToken> {
    let mut first = token.clone();
    loop {
        match prev_token(&first) {
            Some(prev) if prev.kind() == SyntaxKind::WHITESPACE => first = prev,
            Some(prev) if ends_line(&prev) || prev.kind() == SyntaxKind::BOM => return Some(first),
            Some(_) => return None,
            None => return Some(first),
        }
    }
}

fn leading_block(line: &SyntaxToken) -> (SyntaxToken, Vec<SyntaxToken>) {
    let mut first = line.clone();
    let mut comments = Vec::new();

    loop {
        let Some(newline) = prev_token(&first).filter(|t| t.kind() == SyntaxKind::NEWLINE) else {
            break;
        };
        let Some(comment) = prev_token(&newline).filter(|t| t.kind() == SyntaxKind::COMMENT) else {
            break;
        };
        let Some(start) = line_start(&comment) else {
            break;
        };
        comments.push(comment);
        first = start;
    }
    comments.reverse();
    (first, comments)
}

fn line_break_before(token: &SyntaxToken) -> &'static str {
    fn break_of(s: &str) -> Option<&'static str> {
        if s.ends_with("\r\n") {
            Some("\r\n")
        } else if s.ends_with('\n') {
            Some("\n")
        } else if s.ends_with('\r') {
            Some("\r")
        } else {
            None
        }
    }
    prev_token(token)
        .and_then(|prev| break_of(prev.text()))
        .or_else(|| {
            let mut cur = first_token(&token.parent_ancestors().last()?);
            while let Some(t) = cur {
                if t.kind() == SyntaxKind::NEWLINE {
                    return break_of(t.text());
                }
                cur = next_token(&t);
            }
            None
        })
        .unwrap_or("\n")
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Inline,

    BlockScalar,

    BlockCollection,
}

struct Value {
    node: SyntaxNode,
    shape: Shape,

    first: SyntaxToken,
    last: SyntaxToken,
}

fn indicator(entry: &SyntaxNode) -> Option<SyntaxToken> {
    let kind = match entry.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY => SyntaxKind::COLON,
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => SyntaxKind::DASH,
        _ => return None,
    };
    entry
        .children_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| t.kind() == kind)
}

fn value_of(entry: &SyntaxNode, indicator: Option<&SyntaxToken>) -> Option<Value> {
    let after = match (entry.kind(), indicator) {
        (SyntaxKind::FLOW_SEQUENCE_ENTRY, _) => entry.text_range().start(),
        (_, Some(indicator)) => indicator.text_range().end(),
        (_, None) => return None,
    };
    let node = entry
        .children()
        .find(|c| c.kind() != SyntaxKind::NODE_PROPERTIES && c.text_range().start() >= after)?;
    let first = first_significant(&node)?;
    let last = last_significant(&node)?;
    let shape = match node.kind() {
        SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE => Shape::BlockCollection,
        SyntaxKind::SCALAR if last.kind().is_block_scalar() => Shape::BlockScalar,
        _ => Shape::Inline,
    };
    Some(Value {
        node,
        shape,
        first,
        last,
    })
}

fn break_between(from: &SyntaxToken, to: &SyntaxToken) -> bool {
    let mut cur = next_token(from);
    while let Some(t) = cur.filter(|t| t != to) {
        if t.text().contains(['\n', '\r']) {
            return true;
        }
        cur = next_token(&t);
    }
    false
}

fn trailing_position(entry: &SyntaxNode) -> Position {
    let Some(last) = last_significant(entry) else {
        return Position::Absent(Absent::Empty);
    };
    let indicator = indicator(entry);
    let Some(value) = value_of(entry, indicator.as_ref()) else {
        return rest_of_line(entry, &last);
    };
    match value.shape {
        Shape::Inline => rest_of_line(entry, &value.last),

        Shape::BlockScalar => Position::Absent(Absent::BlockScalar),
        Shape::BlockCollection => {
            let compact = indicator.is_some_and(|i| !break_between(&i, &value.first));
            let nested = value
                .node
                .children()
                .find(|n| n.kind().is_entry())
                .filter(|_| compact);

            match nested.as_ref().map(trailing_position) {
                None => Position::Absent(Absent::BlockCollection),
                Some(Position::Absent(why @ Absent::Compact(_))) => Position::Absent(why),
                Some(Position::Absent(why)) => Position::Absent(Absent::Compact(Box::new(why))),
                Some(room) => room,
            }
        }
    }
}

fn key_position(entry: &SyntaxNode) -> Position {
    if first_significant(entry).is_none() {
        return Position::Absent(Absent::Empty);
    }
    let Some(indicator) = indicator(entry) else {
        return Position::Absent(match entry.kind() {
            SyntaxKind::FLOW_SEQUENCE_ENTRY => Absent::NoIndicator,
            _ => Absent::NoValue,
        });
    };
    let Some(value) = value_of(entry, Some(&indicator)) else {
        return Position::Absent(Absent::NoValue);
    };
    if !break_between(&indicator, &value.first) {
        return match value.shape {
            Shape::Inline => Position::Absent(Absent::SameLine),
            Shape::BlockScalar => header_position(entry, &value.first),
            Shape::BlockCollection => Position::Absent(Absent::CompactValue),
        };
    }
    rest_of_line(entry, &indicator)
}

fn header_position(entry: &SyntaxNode, header: &SyntaxToken) -> Position {
    let text = header.text();

    let content_end = start_of(header) + crate::lexer::block_scalar_indicators_len(text);
    if let Some(line_break) = text.find(['\n', '\r']) {
        return Position::Room {
            content_end,
            line_end: start_of(header) + line_break,
            comment: None,
        };
    }
    match rest_of_line(entry, header) {
        Position::Room {
            line_end, comment, ..
        } => Position::Room {
            content_end,
            line_end,
            comment,
        },
        absent => absent,
    }
}

fn rest_of_line(entry: &SyntaxNode, after: &SyntaxToken) -> Position {
    if ends_line(after) {
        return Position::Absent(Absent::InsideScalar);
    }
    let entry_end: usize = entry.text_range().end().into();
    let flow = in_flow(entry);
    let mut content_end = end_of(after);
    let mut line_end = content_end;
    let mut cur = next_token(after);
    let mut comment = None;
    let mut seen_comma = false;
    while let Some(tok) = cur {
        match tok.kind() {
            SyntaxKind::NEWLINE => {
                return Position::Room {
                    content_end,
                    line_end: start_of(&tok),
                    comment,
                };
            }
            SyntaxKind::WHITESPACE => {}
            SyntaxKind::COMMENT => comment = Some(tok.clone()),
            _ if start_of(&tok) >= entry_end => {
                if flow && !seen_comma && tok.kind() == SyntaxKind::COMMA {
                    seen_comma = true;
                    content_end = end_of(&tok);
                } else {
                    return Position::Absent(Absent::Shared);
                }
            }

            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
                if tok.text().starts_with(['\n', '\r']) =>
            {
                return Position::Room {
                    content_end,
                    line_end: start_of(&tok),
                    comment,
                };
            }
            _ if tok.text().contains(['\n', '\r']) => {
                return Position::Absent(Absent::InsideScalar);
            }

            _ => content_end = end_of(&tok),
        }
        line_end = end_of(&tok);
        cur = next_token(&tok);
    }

    Position::Room {
        content_end,
        line_end,
        comment,
    }
}

fn padding_before(comment: &SyntaxToken, content_end: usize) -> String {
    let mut pad = String::new();
    let mut cur = prev_token(comment);
    while let Some(t) = cur {
        if t.kind() != SyntaxKind::WHITESPACE || start_of(&t) < content_end {
            break;
        }
        pad.insert_str(0, t.text());
        cur = prev_token(&t);
    }
    if pad.is_empty() { " ".to_string() } else { pad }
}

fn payload(raw: &str) -> &str {
    itocore::comment::payload(raw)
}

fn root_of(node: &SyntaxNode) -> SyntaxNode {
    node.ancestors().last().unwrap_or_else(|| node.clone())
}

fn belongs_to(
    tree: &SyntaxTree,
    node: &SyntaxNode,
    position: CommentSlot,
    what: &str,
) -> Result<(), super::CommentError> {
    if root_of(node) == *tree.root() {
        Ok(())
    } else {
        Err(cerr(
            position,
            CommentErrorKind::StaleHandle,
            what,
            "the node is not part of this tree (a handle from before an \
             earlier edit is stale; resolve it again)",
        ))
    }
}

fn commit(
    tree: &mut SyntaxTree,
    anchor: &SyntaxNode,
    patch: Patch,
    read: fn(&SyntaxNode) -> Option<String>,
    expected: Option<&str>,
    position: CommentSlot,
    what: &str,
) -> Result<(), super::CommentError> {
    let path = node_path(anchor, false);
    replace_text(tree, vec![patch], |old, new| {
        same_tokens(old, new)
            .map_err(|e| format!("the comment would change the document's content ({e})"))?;
        let moved = node_at_node_path(new, &path, false);
        if moved.map(|n| read(&n)).as_ref().map(|r| r.as_deref()) != Some(expected) {
            return Err("the comment would not read back from this node".to_string());
        }
        Ok(())
    })
    .map_err(|e| match e {
        EditError::Internal(e) => cerr(position, CommentErrorKind::Rejected, what, e.message),
        EditError::StaleTarget => cerr(position, CommentErrorKind::StaleHandle, what, e),
        other => cerr(position, CommentErrorKind::Rejected, what, other),
    })
}

#[cfg(test)]
mod tests {
    use crate::SyntaxTree;
    use crate::ast::{
        AstNode, BlockMappingEntry, Entry, FlowMapping, FlowMappingEntry, FlowSequenceEntry, Node,
        Stream,
    };

    fn first_flow_mapping(tree: &SyntaxTree) -> FlowMapping {
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        match doc.root_node().unwrap() {
            Node::FlowMapping(m) => m,
            other => panic!("expected flow mapping, got {other:?}"),
        }
    }

    fn map_entry(tree: &SyntaxTree, nth: usize) -> BlockMappingEntry {
        tree.root()
            .descendants()
            .filter_map(BlockMappingEntry::cast)
            .nth(nth)
            .unwrap()
    }

    const MULTILINE: &str = "{\n  host: localhost,\n  port: 8080\n}\n";

    #[test]
    fn flow_trailing_write_and_read_multiline() {
        let mut tree = crate::parse(MULTILINE).unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        entry.set_trailing_comment(&mut tree, "the host").unwrap();
        assert_eq!(
            tree.emit(),
            "{\n  host: localhost, # the host\n  port: 8080\n}\n"
        );
        let tree2 = crate::parse(&tree.emit()).unwrap();
        let entry2 = first_flow_mapping(&tree2).entries().next().unwrap();
        assert_eq!(entry2.trailing_comment().as_deref(), Some("the host"));
    }

    #[test]
    fn flow_trailing_on_last_entry() {
        let mut tree = crate::parse(MULTILINE).unwrap();
        let entry = first_flow_mapping(&tree).entries().nth(1).unwrap();
        entry.set_trailing_comment(&mut tree, "the port").unwrap();
        assert_eq!(
            tree.emit(),
            "{\n  host: localhost,\n  port: 8080 # the port\n}\n"
        );
    }

    #[test]
    fn flow_trailing_clear() {
        let mut tree = crate::parse(MULTILINE).unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        entry.set_trailing_comment(&mut tree, "x").unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        entry.remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), MULTILINE);
    }

    #[test]
    fn flow_leading_write_and_read() {
        let mut tree = crate::parse(MULTILINE).unwrap();
        let entry = first_flow_mapping(&tree).entries().nth(1).unwrap();
        entry.set_leading_comment(&mut tree, "about port").unwrap();
        assert_eq!(
            tree.emit(),
            "{\n  host: localhost,\n  # about port\n  port: 8080\n}\n"
        );
        let tree2 = crate::parse(&tree.emit()).unwrap();
        let entry2 = first_flow_mapping(&tree2).entries().nth(1).unwrap();
        assert_eq!(entry2.leading_comment().as_deref(), Some("about port"));
    }

    #[test]
    fn flow_trailing_is_not_the_next_entrys_leading() {
        let tree = crate::parse("{\n  host: localhost, # the host\n  port: 8080\n}\n").unwrap();
        let port = first_flow_mapping(&tree).entries().nth(1).unwrap();
        assert_eq!(port.leading_comment(), None);
    }

    #[test]
    fn single_line_flow_trailing_rejected() {
        let mut tree = crate::parse("{a: 1, b: 2}\n").unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        let err = entry.set_trailing_comment(&mut tree, "x").unwrap_err();
        assert!(err.message.contains("more content follows"), "got: {err}");
        assert_eq!(tree.emit(), "{a: 1, b: 2}\n");
    }

    #[test]
    fn single_line_flow_leading_rejected() {
        let mut tree = crate::parse("{a: 1, b: 2}\n").unwrap();
        let entry = first_flow_mapping(&tree).entries().nth(1).unwrap();
        let err = entry.set_leading_comment(&mut tree, "x").unwrap_err();
        assert!(
            err.message.contains("does not start its line"),
            "got: {err}"
        );
        assert_eq!(tree.emit(), "{a: 1, b: 2}\n");
    }

    #[test]
    fn entry_trait_object_reads_key_value() {
        let tree = crate::parse(MULTILINE).unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        let e: &dyn Entry = &entry;
        assert!(e.key().is_some());
        assert!(e.value().is_some());
    }

    #[test]
    fn flow_sequence_trailing() {
        let src = "[\n  1,\n  2\n]\n";
        let mut tree = crate::parse(src).unwrap();
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let seq = match doc.root_node().unwrap() {
            Node::FlowSequence(s) => s,
            other => panic!("expected flow sequence, got {other:?}"),
        };
        let e = seq.entries().next().unwrap();
        e.set_trailing_comment(&mut tree, "one").unwrap();
        assert_eq!(tree.emit(), "[\n  1, # one\n  2\n]\n");
    }

    #[test]
    fn single_line_flow_clear_is_permissive() {
        let mut tree = crate::parse("{a: 1, b: 2}\n").unwrap();
        let entry = first_flow_mapping(&tree).entries().next().unwrap();
        entry.remove_trailing_comment(&mut tree).unwrap();
        entry.remove_leading_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), "{a: 1, b: 2}\n");
    }

    #[test]
    fn leading_keeps_indent_and_line_ending() {
        let mut tree = crate::parse("a:\r\n   b: 1\r\n").unwrap();
        map_entry(&tree, 1)
            .set_leading_comment(&mut tree, "one\n\ntwo")
            .unwrap();
        assert_eq!(
            tree.emit(),
            "a:\r\n   # one\r\n   #\r\n   # two\r\n   b: 1\r\n"
        );
        assert_eq!(
            map_entry(&tree, 1).leading_comment().as_deref(),
            Some("one\n\ntwo")
        );
    }

    #[test]
    fn leading_after_block_scalar() {
        let mut tree = crate::parse("a: |\n  text\nb: 1\n").unwrap();
        map_entry(&tree, 1)
            .set_leading_comment(&mut tree, "x")
            .unwrap();
        assert_eq!(tree.emit(), "a: |\n  text\n# x\nb: 1\n");
        map_entry(&tree, 1)
            .remove_leading_comment(&mut tree)
            .unwrap();
        assert_eq!(tree.emit(), "a: |\n  text\nb: 1\n");
    }

    #[track_caller]
    fn trailing_cycle<E: Entry>(with: &str, without: &str, entry: impl Fn(&SyntaxTree) -> E) {
        let mut tree = crate::parse(with).unwrap();
        assert_eq!(
            entry(&tree).trailing_comment().as_deref(),
            Some("c"),
            "read {with:?}"
        );
        entry(&tree)
            .set_trailing_comment(&mut tree, "other")
            .unwrap();
        assert_eq!(tree.emit(), with.replace("# c", "# other"), "replace");
        assert_eq!(entry(&tree).trailing_comment().as_deref(), Some("other"));
        entry(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), without, "clear");
        assert_eq!(entry(&tree).trailing_comment(), None);
        entry(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), without, "clear twice");
        entry(&tree).set_trailing_comment(&mut tree, "c").unwrap();
        assert_eq!(tree.emit(), with, "set");
        assert_eq!(
            crate::debug::cst_string(&tree),
            crate::debug::cst_string(&crate::parse(with).unwrap())
        );
    }

    #[test]
    fn trailing_follows_a_value_that_ends_on_a_later_line() {
        for (with, without) in [
            ("a: \"x\n  y\" # c\nb: 1\n", "a: \"x\n  y\"\nb: 1\n"),
            ("a: 'x\n  y' # c\n", "a: 'x\n  y'\n"),
            ("a: foo\n  bar # c\nb: 1\n", "a: foo\n  bar\nb: 1\n"),
            ("k: [\n 1\n] # c\n", "k: [\n 1\n]\n"),
            ("k: {\n a: 1\n} # c\nb: 1\n", "k: {\n a: 1\n}\nb: 1\n"),
            ("key:\n  value # c\n", "key:\n  value\n"),
            ("key:\n  *x # c\n", "key:\n  *x\n"),
            ("key: !t\n  [1, 2] # c\n", "key: !t\n  [1, 2]\n"),
            ("? k\n: v # c\n", "? k\n: v\n"),
            (
                "a: foo\r\n  bar # c\r\nb: 1\r\n",
                "a: foo\r\n  bar\r\nb: 1\r\n",
            ),
            ("a: foo\n  bar # c", "a: foo\n  bar"),
        ] {
            trailing_cycle(with, without, |tree| map_entry(tree, 0));
        }
        let item = |tree: &SyntaxTree| {
            tree.root()
                .descendants()
                .find_map(crate::ast::BlockSequenceEntry::cast)
                .unwrap()
        };
        for (with, without) in [
            ("- foo\n  bar # c\n- 1\n", "- foo\n  bar\n- 1\n"),
            ("- &x [1,\n  2] # c\n", "- &x [1,\n  2]\n"),
            ("-\n  \"x\" # c\n", "-\n  \"x\"\n"),
        ] {
            trailing_cycle(with, without, item);
        }
    }

    #[test]
    fn trailing_follows_a_flow_entrys_multi_line_value() {
        let entry = |tree: &SyntaxTree| first_flow_mapping(tree).entries().next().unwrap();
        trailing_cycle(
            "{\n a: [1,\n  2], # c\n b: 2\n}\n",
            "{\n a: [1,\n  2],\n b: 2\n}\n",
            entry,
        );
        trailing_cycle("{\n a: x\n  y # c\n}\n", "{\n a: x\n  y\n}\n", entry);

        let (with, without) = ("[\n? foo\n bar : baz # c\n]\n", "[\n? foo\n bar : baz\n]\n");
        trailing_cycle(with, without, |tree| {
            let mut found = tree.root().descendants();
            found.find_map(FlowMappingEntry::cast).unwrap()
        });
        trailing_cycle(with, without, |tree| {
            let mut found = tree.root().descendants();
            found.find_map(FlowSequenceEntry::cast).unwrap()
        });

        let mut tree = crate::parse("{\n a: [1,\n  2], b: 2 # c\n}\n").unwrap();
        assert_eq!(entry(&tree).trailing_comment(), None);
        let err = entry(&tree)
            .set_trailing_comment(&mut tree, "x")
            .unwrap_err();
        assert!(err.message.contains("more content follows"), "got: {err}");
    }

    #[test]
    fn trailing_leaves_the_other_lines_comment_alone() {
        for (src, set, cleared) in [
            (
                "k: [ # one\n 1\n] # two\n",
                "k: [ # one\n 1\n] # new\n",
                "k: [ # one\n 1\n]\n",
            ),
            (
                "key: # one\n  value # two\n",
                "key: # one\n  value # new\n",
                "key: # one\n  value\n",
            ),
        ] {
            let mut tree = crate::parse(src).unwrap();
            assert_eq!(
                map_entry(&tree, 0).trailing_comment().as_deref(),
                Some("two")
            );
            let key_comment = map_entry(&tree, 0).key_comment();
            map_entry(&tree, 0)
                .set_trailing_comment(&mut tree, "new")
                .unwrap();
            assert_eq!(tree.emit(), set);
            assert_eq!(map_entry(&tree, 0).key_comment(), key_comment);
            map_entry(&tree, 0)
                .remove_trailing_comment(&mut tree)
                .unwrap();
            assert_eq!(tree.emit(), cleared);

            assert_eq!(map_entry(&tree, 0).trailing_comment(), None);
            map_entry(&tree, 0)
                .remove_trailing_comment(&mut tree)
                .unwrap();
            assert_eq!(tree.emit(), cleared);
            map_entry(&tree, 0)
                .set_trailing_comment(&mut tree, "two")
                .unwrap();
            assert_eq!(tree.emit(), src);
        }
    }

    #[test]
    fn block_collection_has_a_key_comment_and_no_trailing_comment() {
        let src = "a: # outer\n  b: x\n    y # inner\n";
        let mut tree = crate::parse(src).unwrap();
        assert_eq!(map_entry(&tree, 0).key_comment().as_deref(), Some("outer"));
        assert_eq!(map_entry(&tree, 0).trailing_comment(), None);
        assert_eq!(
            map_entry(&tree, 1).trailing_comment().as_deref(),
            Some("inner")
        );
        let err = map_entry(&tree, 0)
            .set_trailing_comment(&mut tree, "x")
            .unwrap_err();
        assert!(
            err.message.contains("block mapping or sequence"),
            "got: {err}"
        );
        assert!(err.message.contains("set the key comment"), "got: {err}");
        assert!(err.message.contains("last nested entry"), "got: {err}");
        map_entry(&tree, 0)
            .remove_trailing_comment(&mut tree)
            .unwrap();
        assert_eq!(tree.emit(), src);
        key_cycle("a: # c\n  b: 1\n", "a:\n  b: 1\n", |tree| {
            map_entry(tree, 0)
        });
        key_cycle("a: # c\n- x\n- y\n", "a:\n- x\n- y\n", |tree| {
            map_entry(tree, 0)
        });
    }

    fn block_entry(tree: &SyntaxTree) -> crate::SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| {
                matches!(
                    n.kind(),
                    crate::SyntaxKind::BLOCK_MAPPING_ENTRY
                        | crate::SyntaxKind::BLOCK_SEQUENCE_ENTRY
                )
            })
            .unwrap()
    }

    fn set_key(
        tree: &mut SyntaxTree,
        find: impl Fn(&SyntaxTree) -> crate::SyntaxNode,
        text: &str,
    ) -> Result<(), super::CommentError> {
        let entry = find(tree);
        super::write_key(tree, &entry, text)
    }

    fn clear_key(
        tree: &mut SyntaxTree,
        find: impl Fn(&SyntaxTree) -> crate::SyntaxNode,
    ) -> Result<(), super::CommentError> {
        let entry = find(tree);
        super::clear_key(tree, &entry)
    }

    fn value(tree: &SyntaxTree) -> String {
        format!("{:?}", crate::Value::from_stream(tree).unwrap())
    }

    #[test]
    fn block_scalar_header_takes_the_key_comment() {
        for (with, without) in [
            ("a: | # c\n  text\n", "a: |\n  text\n"),
            (
                "a: > # c\n  one\n  two\nb: 1\n",
                "a: >\n  one\n  two\nb: 1\n",
            ),
            ("a: >- # c\n  text\nb: 1\n", "a: >-\n  text\nb: 1\n"),
            ("a: |2- # c\n   text\n", "a: |2-\n   text\n"),
            ("a: |-2 # c\n   text\n", "a: |-2\n   text\n"),
            ("a: |+ # c\n  text\n\n\n", "a: |+\n  text\n\n\n"),
            ("a: |+ # c\n  text\n\n", "a: |+\n  text\n\n"),
            ("a: |+ # c\n\n\n", "a: |+\n\n\n"),
            ("a: | # c\n", "a: |\n"),
            ("a: | # c\nb: 1\n", "a: |\nb: 1\n"),
            ("a: >- # c", "a: >-"),
            ("a: | # c\n\t\n", "a: |\n\t\n"),
            (
                "a: | # c\r\n  text\r\nb: 1\r\n",
                "a: |\r\n  text\r\nb: 1\r\n",
            ),
            ("a: | # c\r  text\r", "a: |\r  text\r"),
            ("a: | # c\n  text", "a: |\n  text"),
            ("a: !t &x | # c\n  text\n", "a: !t &x |\n  text\n"),
            ("- | # c\n  text\n- x\n", "- |\n  text\n- x\n"),
            ("- >+ # c\n  text\n\n", "- >+\n  text\n\n"),
            ("? k\n: | # c\n  text\n", "? k\n: |\n  text\n"),
            (
                "o:\n  a: | # c\n    text\n  b: 1\n",
                "o:\n  a: |\n    text\n  b: 1\n",
            ),
            ("a: | # c\n  # text\n", "a: |\n  # text\n"),
        ] {
            let last = |tree: &SyntaxTree| {
                let entries = tree.root().descendants();
                let found = entries.filter(|n| {
                    matches!(
                        n.kind(),
                        crate::SyntaxKind::BLOCK_MAPPING_ENTRY
                            | crate::SyntaxKind::BLOCK_SEQUENCE_ENTRY
                    )
                });

                found
                    .filter(|n| n.text().to_string().contains(['|', '>']))
                    .last()
                    .unwrap()
            };
            let expected = value(&crate::parse(without).unwrap());
            let mut tree = crate::parse(with).unwrap();
            assert_eq!(value(&tree), expected, "{with:?}");
            assert_eq!(
                super::read_key(&last(&tree)).as_deref(),
                Some("c"),
                "read {with:?}"
            );
            assert_eq!(super::read_trailing(&last(&tree)), None, "{with:?}");

            set_key(&mut tree, last, "other").unwrap();
            assert_eq!(tree.emit(), with.replace("# c", "# other"), "replace");
            assert_eq!(super::read_key(&last(&tree)).as_deref(), Some("other"));
            assert_eq!(value(&tree), expected, "replace {with:?}");

            clear_key(&mut tree, last).unwrap();
            assert_eq!(tree.emit(), without, "clear");
            assert_eq!(super::read_key(&last(&tree)), None);
            assert_eq!(value(&tree), expected, "clear {with:?}");
            assert_eq!(
                crate::debug::cst_string(&tree),
                crate::debug::cst_string(&crate::parse(without).unwrap())
            );
            clear_key(&mut tree, last).unwrap();
            assert_eq!(tree.emit(), without, "clear twice");

            set_key(&mut tree, last, "c").unwrap();
            assert_eq!(tree.emit(), with, "set");
            assert_eq!(value(&tree), expected, "set {with:?}");
            assert_eq!(
                crate::debug::cst_string(&tree),
                crate::debug::cst_string(&crate::parse(with).unwrap())
            );

            for src in [with, without] {
                let mut tree = crate::parse(src).unwrap();
                let entry = last(&tree);
                let err = super::write_trailing(&mut tree, &entry, "x").unwrap_err();
                assert!(err.message.contains("block scalar"), "{src:?}: {err}");
                assert!(
                    err.message.contains("set the key comment instead"),
                    "{src:?}: {err}"
                );
                super::clear_trailing(&mut tree, &entry).unwrap();
                assert_eq!(tree.emit(), src);
            }
        }
    }

    #[test]
    fn block_scalar_header_white_space() {
        for (src, set, cleared) in [
            ("a: |  \n  text\n", "a: | # c\n  text\n", "a: |\n  text\n"),
            (
                "a: >-\t\n  text\n",
                "a: >- # c\n  text\n",
                "a: >-\n  text\n",
            ),
            (
                "a: |   # old\n  text\n",
                "a: |   # c\n  text\n",
                "a: |\n  text\n",
            ),
            (
                "a: |\t#old  \n  text\n",
                "a: |\t#c\n  text\n",
                "a: |\n  text\n",
            ),
            ("a: |  ", "a: | # c", "a: |"),
            ("- |  \n", "- | # c\n", "- |\n"),
        ] {
            let expected = value(&crate::parse(src).unwrap());
            let mut tree = crate::parse(src).unwrap();
            set_key(&mut tree, block_entry, "c").unwrap();
            assert_eq!(tree.emit(), set, "set {src:?}");
            assert_eq!(super::read_key(&block_entry(&tree)).as_deref(), Some("c"));
            assert_eq!(value(&tree), expected, "{src:?}");
            clear_key(&mut tree, block_entry).unwrap();
            assert_eq!(tree.emit(), cleared, "clear {src:?}");
            assert_eq!(value(&tree), expected, "{src:?}");
        }

        let mut tree = crate::parse("a: |\n  text\n").unwrap();
        set_key(&mut tree, block_entry, "").unwrap();
        assert_eq!(tree.emit(), "a: | #\n  text\n");
        assert_eq!(super::read_key(&block_entry(&tree)).as_deref(), Some(""));
        clear_key(&mut tree, block_entry).unwrap();
        assert_eq!(tree.emit(), "a: |\n  text\n");
        let tree = crate::parse("a: |-\t#c\n  text\n").unwrap();
        assert_eq!(super::read_key(&block_entry(&tree)).as_deref(), Some("c"));

        let mut tree = crate::parse("a: |\n  text\n").unwrap();
        let err = set_key(&mut tree, block_entry, "x\ny").unwrap_err();
        assert!(err.message.contains("line break"), "{err}");
        assert_eq!(tree.emit(), "a: |\n  text\n");
    }

    #[test]
    fn block_scalar_header_on_a_later_line() {
        key_cycle("a: # c\n  |\n  text\n", "a:\n  |\n  text\n", |tree| {
            map_entry(tree, 0)
        });
        key_cycle("- # c\n  >-\n   text\n", "-\n  >-\n   text\n", seq_item);
        let mut tree = crate::parse("a:\n  |\n  text\n").unwrap();
        let err = map_entry(&tree, 0)
            .set_trailing_comment(&mut tree, "x")
            .unwrap_err();
        assert!(
            err.message.contains("set the key comment instead"),
            "got: {err}"
        );

        let src = "a:\n  | # mid\n  text\nb: 1\n";
        let expected = value(&crate::parse(src).unwrap());
        let mut tree = crate::parse(src).unwrap();
        let first = |tree: &SyntaxTree| map_entry(tree, 0);
        assert_eq!(first(&tree).key_comment(), None);
        assert_eq!(first(&tree).trailing_comment(), None);
        first(&tree).remove_key_comment(&mut tree).unwrap();
        first(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), src);
        assert!(first(&tree).set_trailing_comment(&mut tree, "x").is_err());
        assert_eq!(tree.emit(), src);
        first(&tree).set_key_comment(&mut tree, "one").unwrap();
        assert_eq!(tree.emit(), "a: # one\n  | # mid\n  text\nb: 1\n");
        assert_eq!(first(&tree).key_comment().as_deref(), Some("one"));
        first(&tree).set_leading_comment(&mut tree, "top").unwrap();
        map_entry(&tree, 1)
            .set_trailing_comment(&mut tree, "two")
            .unwrap();
        assert_eq!(
            tree.emit(),
            "# top\na: # one\n  | # mid\n  text\nb: 1 # two\n"
        );
        first(&tree).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), "# top\na:\n  | # mid\n  text\nb: 1 # two\n");
        assert_eq!(value(&tree), expected);
    }

    #[test]
    fn block_scalar_header_comment_and_the_other_positions() {
        let src = "# top\na: | # head\n  text\nb: 1 # two\n";
        let mut tree = crate::parse(src).unwrap();
        assert_eq!(
            map_entry(&tree, 0).leading_comment().as_deref(),
            Some("top")
        );
        assert_eq!(map_entry(&tree, 0).key_comment().as_deref(), Some("head"));
        map_entry(&tree, 0)
            .set_leading_comment(&mut tree, "new")
            .unwrap();
        map_entry(&tree, 1)
            .set_trailing_comment(&mut tree, "T")
            .unwrap();
        map_entry(&tree, 1)
            .set_leading_comment(&mut tree, "above b")
            .unwrap();
        assert_eq!(
            tree.emit(),
            "# new\na: | # head\n  text\n# above b\nb: 1 # T\n"
        );
        map_entry(&tree, 0).set_key_comment(&mut tree, "H").unwrap();
        map_entry(&tree, 0)
            .remove_leading_comment(&mut tree)
            .unwrap();
        assert_eq!(tree.emit(), "a: | # H\n  text\n# above b\nb: 1 # T\n");
        assert_eq!(
            map_entry(&tree, 1).leading_comment().as_deref(),
            Some("above b")
        );
        assert_eq!(map_entry(&tree, 1).trailing_comment().as_deref(), Some("T"));
    }

    #[test]
    fn block_scalar_key_header_comment_is_left_alone() {
        let src = "? | # head\n  key\n: v\n";
        let mut tree = crate::parse(src).unwrap();
        let first = |tree: &SyntaxTree| map_entry(tree, 0);
        assert_eq!(first(&tree).key_comment(), None);
        assert_eq!(first(&tree).trailing_comment(), None);
        first(&tree).remove_key_comment(&mut tree).unwrap();
        first(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), src);
        first(&tree).set_trailing_comment(&mut tree, "t").unwrap();
        assert_eq!(tree.emit(), "? | # head\n  key\n: v # t\n");
    }

    #[track_caller]
    fn key_cycle<E: Entry>(with: &str, without: &str, entry: impl Fn(&SyntaxTree) -> E) {
        let mut tree = crate::parse(with).unwrap();
        assert_eq!(
            entry(&tree).key_comment().as_deref(),
            Some("c"),
            "read {with:?}"
        );
        entry(&tree).set_key_comment(&mut tree, "other").unwrap();
        assert_eq!(tree.emit(), with.replace("# c", "# other"), "replace");
        assert_eq!(entry(&tree).key_comment().as_deref(), Some("other"));
        entry(&tree).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), without, "clear");
        assert_eq!(entry(&tree).key_comment(), None);
        entry(&tree).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), without, "clear twice");
        entry(&tree).set_key_comment(&mut tree, "c").unwrap();
        assert_eq!(tree.emit(), with, "set");
        assert_eq!(
            crate::debug::cst_string(&tree),
            crate::debug::cst_string(&crate::parse(with).unwrap())
        );
    }

    fn seq_item(tree: &SyntaxTree) -> crate::ast::BlockSequenceEntry {
        tree.root()
            .descendants()
            .find_map(crate::ast::BlockSequenceEntry::cast)
            .unwrap()
    }

    #[track_caller]
    fn absent<E: Entry>(src: &str, key: bool, reason: &str, entry: impl Fn(&SyntaxTree) -> E) {
        let mut tree = crate::parse(src).unwrap();
        let e = entry(&tree);
        let (read, set) = if key {
            (e.key_comment(), e.set_key_comment(&mut tree, "x"))
        } else {
            (e.trailing_comment(), e.set_trailing_comment(&mut tree, "x"))
        };
        assert_eq!(read, None, "read {src:?}");
        let err = set.unwrap_err();
        assert!(err.message.contains(reason), "{src:?}: {err}");
        assert_eq!(tree.emit(), src, "refused set left the tree");
        let clear = if key {
            e.remove_key_comment(&mut tree)
        } else {
            e.remove_trailing_comment(&mut tree)
        };
        clear.unwrap();
        assert_eq!(tree.emit(), src, "clear of an absent position");
    }

    #[test]
    fn positions_by_value_shape() {
        let first = |tree: &SyntaxTree| map_entry(tree, 0);
        const SAME_LINE: &str = "the value starts on the line of its `key:` or `- `";

        trailing_cycle("k: v # c\n", "k: v\n", first);
        absent("k: v # c\n", true, SAME_LINE, first);

        for (with, without) in [
            ("k: foo\n  bar # c\n", "k: foo\n  bar\n"),
            ("k: \"x\n  y\" # c\n", "k: \"x\n  y\"\n"),
            ("k: [\n 1\n] # c\n", "k: [\n 1\n]\n"),
        ] {
            trailing_cycle(with, without, first);
            absent(with, true, SAME_LINE, first);
            absent(without, true, "set the trailing comment instead", first);
        }

        for (key, trailing, without) in [
            ("k: # c\n  v\n", "k:\n  v # c\n", "k:\n  v\n"),
            ("k: # c\n  *x\n", "k:\n  *x # c\n", "k:\n  *x\n"),
            ("k: # c\n  [1, 2]\n", "k:\n  [1, 2] # c\n", "k:\n  [1, 2]\n"),
            ("k: # c\n  {a: 1}\n", "k:\n  {a: 1} # c\n", "k:\n  {a: 1}\n"),
            (
                "k: # c\n  'x\n  y'\n",
                "k:\n  'x\n  y' # c\n",
                "k:\n  'x\n  y'\n",
            ),
            ("k: # c\r\n  v\r\n", "k:\r\n  v # c\r\n", "k:\r\n  v\r\n"),
            ("k: # c\n  v", "k:\n  v # c", "k:\n  v"),
        ] {
            key_cycle(key, without, first);
            trailing_cycle(trailing, without, first);
        }

        key_cycle("k: # c\n  a: 1\n", "k:\n  a: 1\n", first);
        absent("k: # c\n  a: 1\n", false, "set the key comment", first);
        key_cycle("k: # c\n  - a\n", "k:\n  - a\n", first);
        absent("k:\n  - a\n", false, "last nested entry", first);

        key_cycle("k: | # c\n  text\n", "k: |\n  text\n", first);
        absent(
            "k: |\n  text\n",
            false,
            "set the key comment instead",
            first,
        );
        key_cycle("k: # c\n  |\n  text\n", "k:\n  |\n  text\n", first);
        absent(
            "k:\n  |\n  text\n",
            false,
            "set the key comment instead",
            first,
        );

        trailing_cycle("k: # c\n", "k:\n", first);
        trailing_cycle("k: # c\nb: 1\n", "k:\nb: 1\n", first);
        trailing_cycle("k: !!null # c\n", "k: !!null\n", first);
        absent("k: # c\n", true, "the entry has no value", first);
        absent("k:\n", true, "set the trailing comment instead", first);
    }

    #[test]
    fn key_comment_follows_properties_on_the_key_line() {
        let first = |tree: &SyntaxTree| map_entry(tree, 0);
        key_cycle("base: &base # c\n  a: 1\n", "base: &base\n  a: 1\n", first);
        key_cycle("k: !t &a # c\n  v\n", "k: !t &a\n  v\n", first);
        key_cycle("- !t # c\n  a: 1\n", "- !t\n  a: 1\n", seq_item);

        let src = "k:\n  &a # mid\n  v\n";
        let mut tree = crate::parse(src).unwrap();
        assert_eq!(first(&tree).key_comment(), None);
        assert_eq!(first(&tree).trailing_comment(), None);
        first(&tree).remove_key_comment(&mut tree).unwrap();
        first(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), src);
        first(&tree).set_key_comment(&mut tree, "one").unwrap();
        first(&tree).set_trailing_comment(&mut tree, "two").unwrap();
        assert_eq!(tree.emit(), "k: # one\n  &a # mid\n  v # two\n");
    }

    #[test]
    fn key_and_trailing_are_independent() {
        for (src, item) in [
            ("k: # one\n  v # two\n", false),
            ("k: # one\n  [1,\n   2] # two\n", false),
            ("? k # zero\n: # one\n  v # two\n", false),
            ("- # one\n  v # two\n", true),
        ] {
            let entry = |tree: &SyntaxTree| -> Box<dyn Entry> {
                if item {
                    Box::new(seq_item(tree))
                } else {
                    Box::new(map_entry(tree, 0))
                }
            };
            let mut tree = crate::parse(src).unwrap();
            assert_eq!(
                entry(&tree).key_comment().as_deref(),
                Some("one"),
                "{src:?}"
            );
            assert_eq!(
                entry(&tree).trailing_comment().as_deref(),
                Some("two"),
                "{src:?}"
            );

            entry(&tree).set_key_comment(&mut tree, "K").unwrap();
            assert_eq!(tree.emit(), src.replace("# one", "# K"));
            entry(&tree).set_trailing_comment(&mut tree, "T").unwrap();
            assert_eq!(
                tree.emit(),
                src.replace("# one", "# K").replace("# two", "# T")
            );

            entry(&tree).remove_key_comment(&mut tree).unwrap();
            assert_eq!(
                tree.emit(),
                src.replace(" # one", "").replace("# two", "# T")
            );
            assert_eq!(entry(&tree).key_comment(), None);
            assert_eq!(entry(&tree).trailing_comment().as_deref(), Some("T"));

            let mut tree = crate::parse(src).unwrap();
            entry(&tree).remove_trailing_comment(&mut tree).unwrap();
            assert_eq!(tree.emit(), src.replace(" # two", ""));
            assert_eq!(entry(&tree).key_comment().as_deref(), Some("one"));
            assert_eq!(entry(&tree).trailing_comment(), None);

            entry(&tree).remove_trailing_comment(&mut tree).unwrap();
            assert_eq!(tree.emit(), src.replace(" # two", ""));
        }
    }

    #[test]
    fn comment_inside_a_flow_collection_is_neither_position() {
        let src = "k: [ # one\n 1\n] # two\n";
        let mut tree = crate::parse(src).unwrap();
        assert_eq!(map_entry(&tree, 0).key_comment(), None);
        assert_eq!(
            map_entry(&tree, 0).trailing_comment().as_deref(),
            Some("two")
        );
        map_entry(&tree, 0).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), src);
        let err = map_entry(&tree, 0)
            .set_key_comment(&mut tree, "x")
            .unwrap_err();
        assert!(
            err.message.contains("set the trailing comment instead"),
            "got: {err}"
        );
        assert_eq!(tree.emit(), src);
    }

    #[test]
    fn compact_entries_share_the_first_nested_trailing_comment() {
        const COMPACT: &str = "starts on the entry's own line";
        for (with, without) in [
            ("- a: 1 # c\n", "- a: 1\n"),
            ("- a: 1 # c\n  b: 2\n", "- a: 1\n  b: 2\n"),
            ("- - x # c\n", "- - x\n"),
            ("- - - x # c\n", "- - - x\n"),
            (
                "- a: foo\n    bar # c\n  b: 2\n",
                "- a: foo\n    bar\n  b: 2\n",
            ),
        ] {
            trailing_cycle(with, without, seq_item);
            absent(with, true, COMPACT, seq_item);
        }

        trailing_cycle("- a: 1 # c\n  b: 2\n", "- a: 1\n  b: 2\n", |tree| {
            map_entry(tree, 0)
        });

        let src = "- a: # c\n    b: 1\n";
        key_cycle(src, "- a:\n    b: 1\n", |tree| map_entry(tree, 0));
        absent(src, true, COMPACT, seq_item);
        absent(src, false, "that entry has none", seq_item);

        key_cycle("- # c\n  a: 1\n", "-\n  a: 1\n", seq_item);
        key_cycle("- # c\n  - x\n", "-\n  - x\n", seq_item);
        absent("-\n  a: 1\n", false, "set the key comment", seq_item);

        trailing_cycle("- # c\n- 1\n", "-\n- 1\n", seq_item);
        absent("- # c\n", true, "the entry has no value", seq_item);
    }

    #[test]
    fn explicit_key_entries() {
        let first = |tree: &SyntaxTree| map_entry(tree, 0);
        trailing_cycle("? k\n: v # c\n", "? k\n: v\n", first);
        key_cycle("? k\n: # c\n  v\n", "? k\n:\n  v\n", first);
        key_cycle("? k\n: # c\n  a: 1\n", "? k\n:\n  a: 1\n", first);

        for src in ["? k # q\n: v\n", "? k # q\n:\n  a: 1\n", "? k # q\n:\n"] {
            let mut tree = crate::parse(src).unwrap();
            assert_eq!(first(&tree).key_comment(), None, "{src:?}");
            assert_eq!(first(&tree).trailing_comment(), None, "{src:?}");
            first(&tree).remove_key_comment(&mut tree).unwrap();
            first(&tree).remove_trailing_comment(&mut tree).unwrap();
            assert_eq!(tree.emit(), src);
        }
        absent(
            "? k # q\n: v\n",
            true,
            "set the trailing comment instead",
            first,
        );
        absent("? k # q\n:\n  a: 1\n", false, "set the key comment", first);
        let mut tree = crate::parse("? k # q\n: v\n").unwrap();
        first(&tree).set_trailing_comment(&mut tree, "t").unwrap();
        assert_eq!(tree.emit(), "? k # q\n: v # t\n");

        trailing_cycle("? k\n: # c\n", "? k\n:\n", first);
        trailing_cycle("? k # c\n", "? k\n", first);
        trailing_cycle("? k # c\nb: 1\n", "? k\nb: 1\n", first);
        absent("? k # c\n", true, "the entry has no value", first);

        trailing_cycle("? k\n: - a # c\n  - b\n", "? k\n: - a\n  - b\n", first);
        absent(
            "? k\n: - a\n",
            true,
            "starts on the entry's own line",
            first,
        );
    }

    #[test]
    fn flow_entries_have_key_comments() {
        let entry = |tree: &SyntaxTree| first_flow_mapping(tree).entries().next().unwrap();
        key_cycle("{\n a: # c\n  1\n}\n", "{\n a:\n  1\n}\n", entry);
        key_cycle(
            "{\n a: # c\n  1,\n b: 2\n}\n",
            "{\n a:\n  1,\n b: 2\n}\n",
            entry,
        );
        key_cycle("{ a: # c\n 1, b: 2 }\n", "{ a:\n 1, b: 2 }\n", entry);
        let src = "{\n a: # one\n  1, # two\n b: 2\n}\n";
        let mut tree = crate::parse(src).unwrap();
        assert_eq!(entry(&tree).key_comment().as_deref(), Some("one"));
        assert_eq!(entry(&tree).trailing_comment().as_deref(), Some("two"));
        entry(&tree).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), "{\n a:\n  1, # two\n b: 2\n}\n");
        absent(
            "{\n a: 1\n}\n",
            true,
            "set the trailing comment instead",
            entry,
        );
        absent("{\n a,\n b: 1\n}\n", true, "the entry has no value", entry);
        absent(
            "{a: 1, b: 2}\n",
            true,
            "set the trailing comment instead",
            entry,
        );

        let item = |tree: &SyntaxTree| {
            let mut found = tree.root().descendants();
            found.find_map(FlowSequenceEntry::cast).unwrap()
        };
        let pair = |tree: &SyntaxTree| {
            let mut found = tree.root().descendants();
            found.find_map(FlowMappingEntry::cast).unwrap()
        };
        let src = "[\n a: # c\n  1\n]\n";
        key_cycle(src, "[\n a:\n  1\n]\n", pair);
        absent(src, true, "a flow sequence item has no", item);
        absent("[\n 1,\n 2\n]\n", true, "a flow sequence item has no", item);
    }

    #[test]
    fn key_comment_text_and_handles() {
        let mut tree = crate::parse("k:\n  v\n").unwrap();
        let entry = map_entry(&tree, 0);
        let err = entry.set_key_comment(&mut tree, "a\nb").unwrap_err();
        assert!(err.message.contains("line break"), "got: {err}");
        entry.set_key_comment(&mut tree, "").unwrap();
        assert_eq!(tree.emit(), "k: #\n  v\n");
        assert_eq!(map_entry(&tree, 0).key_comment().as_deref(), Some(""));

        let err = entry.set_key_comment(&mut tree, "y").unwrap_err();
        assert!(err.message.contains("stale"), "got: {err}");
        let err = entry.remove_key_comment(&mut tree).unwrap_err();
        assert!(err.message.contains("stale"), "got: {err}");
        assert_eq!(tree.emit(), "k: #\n  v\n");
        map_entry(&tree, 0).remove_key_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), "k:\n  v\n");

        let mut tree = crate::parse("k:   \n  v\n").unwrap();
        map_entry(&tree, 0).set_key_comment(&mut tree, "c").unwrap();
        assert_eq!(tree.emit(), "k: # c\n  v\n");
    }

    #[test]
    fn trailing_scan_passes_an_implicit_value() {
        let entry = |tree: &SyntaxTree| first_flow_mapping(tree).entries().next().unwrap();
        trailing_cycle("{\n a: , # c\n b: 1\n}\n", "{\n a: ,\n b: 1\n}\n", entry);
        let mut tree = crate::parse("{a: , b: 1}\n").unwrap();
        let err = entry(&tree)
            .set_trailing_comment(&mut tree, "x")
            .unwrap_err();
        assert!(err.message.contains("more content follows"), "got: {err}");
    }

    #[test]
    fn stale_handle_is_refused() {
        let mut tree = crate::parse("a: 1\nb: 2\n").unwrap();
        let entry = map_entry(&tree, 0);
        entry.set_trailing_comment(&mut tree, "x").unwrap();
        let err = entry.set_trailing_comment(&mut tree, "y").unwrap_err();
        assert!(err.message.contains("stale"), "got: {err}");
        assert_eq!(tree.emit(), "a: 1 # x\nb: 2\n");
    }

    #[test]
    fn write_leaves_the_parsers_tree() {
        let mut tree = crate::parse("a:\n  b: 1\n").unwrap();
        map_entry(&tree, 1)
            .set_leading_comment(&mut tree, "x")
            .unwrap();
        let reparsed = crate::parse(&tree.emit()).unwrap();
        assert_eq!(
            crate::debug::cst_string(&tree),
            crate::debug::cst_string(&reparsed)
        );
    }

    #[test]
    fn document_and_stream_leading() {
        let mut tree = crate::parse("# s\n---\n# d\na: 1\n").unwrap();
        let stream = |tree: &SyntaxTree| Stream::cast(tree.root().clone()).unwrap();
        let doc = |tree: &SyntaxTree| stream(tree).documents().next().unwrap();
        assert_eq!(stream(&tree).leading_comment().as_deref(), Some("s"));
        assert_eq!(doc(&tree).leading_comment().as_deref(), Some("d"));
        doc(&tree).set_leading_comment(&mut tree, "doc").unwrap();
        stream(&tree).remove_leading_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), "---\n# doc\na: 1\n");

        let mut tree = crate::parse("--- a\n").unwrap();
        assert!(doc(&tree).set_leading_comment(&mut tree, "x").is_err());
        assert_eq!(tree.emit(), "--- a\n");
    }

    #[test]
    fn compact_first_entry_is_refused_and_the_item_takes_the_comment() {
        let mut tree = crate::parse("- a: b\n  c: d\n").unwrap();
        let err = map_entry(&tree, 0)
            .set_leading_comment(&mut tree, "x")
            .unwrap_err();
        assert!(
            err.message.contains("does not start its line"),
            "got: {err}"
        );
        assert_eq!(tree.emit(), "- a: b\n  c: d\n");
        let item = tree
            .root()
            .descendants()
            .find_map(crate::ast::BlockSequenceEntry::cast)
            .unwrap();
        item.set_leading_comment(&mut tree, "x").unwrap();
        assert_eq!(tree.emit(), "# x\n- a: b\n  c: d\n");
        assert_eq!(map_entry(&tree, 0).leading_comment(), None);
        map_entry(&tree, 1)
            .set_leading_comment(&mut tree, "y")
            .unwrap();
        assert_eq!(tree.emit(), "# x\n- a: b\n  # y\n  c: d\n");
    }
}
