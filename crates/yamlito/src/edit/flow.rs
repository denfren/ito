use rowan::NodeOrToken;

use crate::edit::EditError;
use crate::edit::collection::{last_content, range_of};
use crate::edit::reparse::Patch;
use crate::edit::units::flow_unit;
use crate::shared::{break_len, end_of};
use crate::style::Style;
use crate::syntax::tree_utils::{last_token, next_token, prev_token};
use crate::syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

#[derive(Clone, Copy)]
pub(crate) struct FlowKind {
    entry: SyntaxKind,
    empty: &'static str,
}

pub(crate) const MAPPING: FlowKind = FlowKind {
    entry: SyntaxKind::FLOW_MAPPING_ENTRY,
    empty: "{}",
};

pub(crate) const SEQUENCE: FlowKind = FlowKind {
    entry: SyntaxKind::FLOW_SEQUENCE_ENTRY,
    empty: "[]",
};

fn is_token(el: Option<&SyntaxElement>, kind: SyntaxKind) -> bool {
    matches!(el, Some(NodeOrToken::Token(t)) if t.kind() == kind)
}

fn entry_positions(children: &[SyntaxElement], kind: FlowKind) -> Vec<usize> {
    children
        .iter()
        .enumerate()
        .filter(|(_, el)| matches!(el, NodeOrToken::Node(n) if n.kind() == kind.entry))
        .map(|(i, _)| i)
        .collect()
}

pub(crate) enum Layout {
    Inline(String),

    Lines(String),
}

fn sample_layout(children: &[SyntaxElement], kind: FlowKind, style: &Style) -> Layout {
    if let Some(indent) = regular_multiline_indent(children, kind) {
        return Layout::Lines(indent);
    }
    match children
        .iter()
        .position(|el| is_token(Some(el), SyntaxKind::COMMA))
    {
        Some(comma) => match children.get(comma + 1) {
            Some(NodeOrToken::Token(t)) if t.kind() == SyntaxKind::WHITESPACE => {
                Layout::Inline(t.text().to_string())
            }
            _ => Layout::Inline(String::new()),
        },
        None => Layout::Inline(if style.flow_comma_space { " " } else { "" }.to_string()),
    }
}

fn regular_multiline_indent(children: &[SyntaxElement], kind: FlowKind) -> Option<String> {
    let mut indent: Option<String> = None;
    let mut saw_entry = false;
    for (i, el) in children.iter().enumerate() {
        let NodeOrToken::Node(n) = el else { continue };
        if n.kind() != kind.entry {
            continue;
        }
        saw_entry = true;

        let this = match (
            children.get(i.wrapping_sub(1)),
            children.get(i.wrapping_sub(2)),
        ) {
            (Some(NodeOrToken::Token(ws)), Some(NodeOrToken::Token(nl)))
                if i >= 2
                    && ws.kind() == SyntaxKind::WHITESPACE
                    && nl.kind() == SyntaxKind::NEWLINE =>
            {
                ws.text().to_string()
            }

            (Some(NodeOrToken::Token(nl)), _) if nl.kind() == SyntaxKind::NEWLINE => String::new(),

            _ => return None,
        };
        match &indent {
            None => indent = Some(this),
            Some(prev) if *prev == this => {}

            Some(_) => return None,
        }
    }
    if saw_entry { indent } else { None }
}

fn entry_ends_with_newline(entry: &SyntaxNode) -> bool {
    match last_token(entry) {
        Some(t) if t.kind() == SyntaxKind::NEWLINE => {
            !prev_token(&t).is_some_and(|p| p.kind() == SyntaxKind::QUESTION)
        }
        _ => false,
    }
}

pub(crate) enum Refusal<'a> {
    NoLine,

    Layout(&'a str),
}

pub(crate) struct Flow<'a> {
    pub(crate) node: &'a SyntaxNode,
    pub(crate) kind: FlowKind,

    pub(crate) src: &'a str,
    pub(crate) nl: &'a str,
    pub(crate) style: &'a Style,
}

impl Flow<'_> {
    pub(crate) fn layout(&self) -> Layout {
        let children: Vec<_> = self.node.children_with_tokens().collect();
        sample_layout(&children, self.kind, self.style)
    }

    pub(crate) fn insert(
        &self,
        index: usize,
        core: &str,
        lead: &[String],
        trail: Option<&str>,
        refuse: &dyn Fn(Refusal) -> EditError,
    ) -> Result<Vec<Patch>, EditError> {
        let (node, style, nl) = (self.node, self.style, self.nl);
        let mapping = self.kind.entry == SyntaxKind::FLOW_MAPPING_ENTRY;
        let commented = !lead.is_empty() || trail.is_some();
        let no_line = || refuse(Refusal::NoLine);
        let open = node
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| matches!(t.kind(), SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET));
        let Some(open) = open else {
            if commented {
                return Err(no_line());
            }
            let (pad, sep) = (style.flow_padding(true), style.flow_separator());
            let range = range_of(node);
            let (open, close) = match index {
                0 => (format!("{{{pad}{core}{sep}"), format!("{pad}}}")),
                _ => (format!("{{{pad}"), format!("{sep}{core}{pad}}}")),
            };
            return Ok(vec![
                Patch::insert(range.start, open),
                Patch::insert(range.end, close),
            ]);
        };
        let entries: Vec<SyntaxNode> = node
            .children()
            .filter(|c| c.kind() == self.kind.entry)
            .collect();
        if entries.is_empty() {
            if commented {
                return Err(no_line());
            }

            let pad = if node.text() == self.kind.empty {
                style.flow_padding(mapping)
            } else {
                ""
            };
            return Ok(vec![Patch::insert(
                end_of(&open),
                format!("{pad}{core}{pad}"),
            )]);
        }
        let unit = |entry: &SyntaxNode| flow_unit(entry, |what| refuse(Refusal::Layout(what)));
        let last_entry = &entries[entries.len() - 1];
        let last = unit(last_entry)?;
        let before = match entries.get(index) {
            Some(entry) => Some(unit(entry)?),
            None => None,
        };
        let trailing_comma = {
            let mut after = last_content(last_entry).and_then(|t| next_token(&t));
            while let Some(t) = after.as_ref().filter(|t| t.kind().is_trivia()) {
                after = next_token(t);
            }
            after.filter(|t| t.kind() == SyntaxKind::COMMA)
        };

        let question_break = last_content(last_entry)
            .filter(|t| t.kind() == SyntaxKind::QUESTION)
            .and_then(|_| {
                let rest = &self.src[last.core.end..];
                let blanks = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                break_len(&rest[blanks..]).map(|len| last.core.end + blanks + len)
            });
        let inline = |ws: &str| {
            if commented {
                return Err(no_line());
            }
            Ok(vec![match &before {
                Some(unit) => Patch::insert(unit.core.start, format!("{core},{ws}")),
                None => Patch::insert(
                    question_break.unwrap_or(last.core.end),
                    format!(",{ws}{core}"),
                ),
            }])
        };
        let indent = match self.layout() {
            Layout::Inline(ws) => {
                let below = before.as_ref().is_none().then(|| {
                    last.trail.as_ref().and_then(|trail| {
                        let comment = self.src[trail.clone()].contains('#');
                        comment
                            .then(|| break_len(&self.src[trail.end..]).map(|len| trail.end + len))
                            .flatten()
                    })
                });
                let Some(Some(below)) = below else {
                    return inline(&ws);
                };
                let rest = &self.src[below..];
                let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                rest[..indent].to_string()
            }
            Layout::Lines(indent) => indent,
        };

        let mut lines = String::new();
        for comment in lead {
            lines.push_str(&indent);
            lines.push_str(comment);
            lines.push_str(nl);
        }
        lines.push_str(&indent);
        lines.push_str(core);
        let comment = trail.map(|c| format!(" {c}")).unwrap_or_default();
        if let Some(unit) = &before {
            let Some(own) = &unit.lead else {
                return inline("");
            };
            return Ok(vec![Patch::insert(
                own.start,
                format!("{lines},{comment}{nl}"),
            )]);
        }

        let below = last
            .trail
            .as_ref()
            .and_then(|trail| break_len(&self.src[trail.end..]).map(|len| trail.end + len));
        let Some(below) = below else {
            return inline("");
        };

        let comma_at = match (&last.trail, last_content(last_entry)) {
            (Some(trail), Some(t))
                if t.kind() == SyntaxKind::COLON && self.src[trail.clone()].trim().is_empty() =>
            {
                trail.end
            }
            _ => last.core.end,
        };
        Ok(match trailing_comma {
            Some(_) => vec![Patch::insert(below, format!("{lines},{comment}{nl}"))],
            None if question_break.is_some() => {
                vec![Patch::insert(
                    below,
                    format!("{indent},{nl}{lines}{comment}{nl}"),
                )]
            }
            None => vec![
                Patch::insert(comma_at, ","),
                Patch::insert(below, format!("{lines}{comment}{nl}")),
            ],
        })
    }
}

pub(crate) fn remove(node: &SyntaxNode, index: usize, kind: FlowKind, nl: &str) -> Vec<Patch> {
    let children: Vec<_> = node.children_with_tokens().collect();
    let positions = entry_positions(&children, kind);
    let entry = positions[index];

    if positions.len() == 1 {
        return vec![Patch::replace_range(range_of(node), kind.empty)];
    }

    let is_comma = |i: usize| is_token(children.get(i), SyntaxKind::COMMA);
    let is_ws = |i: usize| is_token(children.get(i), SyntaxKind::WHITESPACE);
    let is_newline = |i: usize| is_token(children.get(i), SyntaxKind::NEWLINE);
    let is_trivia =
        |i: usize| matches!(children.get(i), Some(NodeOrToken::Token(t)) if t.kind().is_trivia());
    let has_comment = |range: std::ops::Range<usize>| {
        children[range]
            .iter()
            .any(|el| is_token(Some(el), SyntaxKind::COMMENT))
    };

    let patch = |range: std::ops::Range<usize>, text: &str| {
        let start = usize::from(children[range.start].text_range().start());
        let end = usize::from(children[range.end - 1].text_range().end());
        Patch::replace_range(start..end, text)
    };

    let mut after = entry + 1;
    while is_trivia(after) {
        after += 1;
    }
    if is_comma(after) {
        if has_comment(entry + 1..after) {
            return vec![patch(entry..entry + 1, ""), patch(after..after + 1, "")];
        }
        let mut line_start = entry;
        while line_start > 0 && is_ws(line_start - 1) {
            line_start -= 1;
        }
        let mut line_end = after + 1;
        while is_ws(line_end) {
            line_end += 1;
        }
        if line_start > 0 && is_newline(line_start - 1) && is_newline(line_end) {
            return vec![patch(line_start..line_end + 1, "")];
        }

        return vec![patch(entry..line_end, "")];
    }

    let mut before = entry;
    while before > 0 && is_trivia(before - 1) {
        before -= 1;
    }
    if before > 0 && is_comma(before - 1) {
        let comma = before - 1;
        if has_comment(comma + 1..entry) {
            return vec![patch(comma..comma + 1, ""), patch(entry..entry + 1, "")];
        }
        let mut start = comma;
        while start > 0 && is_ws(start - 1) {
            start -= 1;
        }

        let owns_break = matches!(
            children.get(entry),
            Some(NodeOrToken::Node(n)) if entry_ends_with_newline(n)
        );
        return vec![patch(start..entry + 1, if owns_break { nl } else { "" })];
    }

    vec![patch(entry..entry + 1, "")]
}
