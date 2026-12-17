use rowan::NodeOrToken;

use crate::SyntaxTree;
use crate::ast::{AstNode, Scalar};
use crate::edit::EditError;
use crate::edit::collection::{ends_with_break, first_content, last_content};
use crate::edit::handle::{live, node_path, relocate};
use crate::edit::reparse::{Compare, Patch, Slot, line_ending, replace_text, slot_of, text_of};
use crate::layout::{LayoutOptions, Widths};
use crate::quoting::ScalarText;
use crate::quoting::{as_double_quoted, as_single_quoted};
use crate::shared::{column, end_of, is_mapping, line_end, lines_with_breaks, start_of};
use crate::style::Style;
use crate::syntax::tree_utils::prev_token;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionStyle {
    Block,

    Flow,
}

const OPERATION: &str = "set_collection_style";

pub fn set_collection_style(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    style: CollectionStyle,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    convert(tree, collection, style, layout.checked()?)
}

fn convert(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    style: CollectionStyle,
    layout: Widths,
) -> Result<SyntaxNode, EditError> {
    if !collection.kind().is_collection() {
        return Err(EditError::wrong_kind(
            collection,
            &[itocore::NodeKind::Mapping, itocore::NodeKind::Sequence],
        ));
    }
    let node = live(tree, collection)?;
    let was_flow = node.kind().is_flow();
    if was_flow == (style == CollectionStyle::Flow) {
        return Ok(node);
    }
    let src = text_of(tree);
    let writer = Writer {
        nl: layout.nl(line_ending(&src)),
        style: Style::for_edit(&src, &node, layout),
        src,
    };
    let patch = match style {
        CollectionStyle::Flow => writer.to_flow(&node)?,
        CollectionStyle::Block => writer.to_block(&node)?,
    };
    let path = node_path(&node, true);
    replace_text(tree, vec![patch], |old, new| {
        Compare::same(old, new)?;
        let live = relocate(
            new,
            &path,
            true,
            |n| n.kind().is_collection(),
            "the collection",
        )?;
        if live.kind().is_flow() == was_flow {
            return Err(format!("the collection would still be {:?}", live.kind()));
        }
        Ok(live)
    })
}

fn has_brackets(node: &SyntaxNode) -> bool {
    node.children_with_tokens()
        .any(|el| matches!(el.kind(), SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET))
}

fn rejected(what: impl std::fmt::Display) -> EditError {
    EditError::unrepresentable(OPERATION, what.to_string())
}

#[derive(Default)]
struct Comments {
    head: Option<String>,
    entries: Vec<EntryComments>,

    dangling: Vec<String>,
}

#[derive(Default)]
struct EntryComments {
    lead: Vec<String>,

    trail: Option<String>,

    inside: Vec<SyntaxToken>,
}

struct Pre {
    token: SyntaxToken,

    own_line: bool,
}

struct Flow {
    text: String,

    trail: Option<String>,
}

pub(super) struct EntryText {
    pub(super) text: String,

    pub(super) trail: Option<String>,
}

pub(super) struct Writer {
    pub(super) src: String,
    pub(super) nl: &'static str,
    pub(super) style: Style,
}

impl Writer {
    fn column(&self, at: usize) -> usize {
        column(&self.src, at)
    }

    fn has_break(&self, from: usize, to: usize) -> bool {
        from <= to && self.src[from..to].contains(['\n', '\r'])
    }

    fn name(&self, comment: &SyntaxToken) -> String {
        let (line, _) =
            itocore::line_col(rowan::TextSize::from(start_of(comment) as u32), &self.src);
        format!("the comment {:?} on line {line}", comment.text())
    }

    fn two_comments(&self, comment: &SyntaxToken) -> EditError {
        rejected(format!(
            "{} would end a line that ends in another comment already; remove one of them first",
            self.name(comment)
        ))
    }

    fn between(&self, comment: &SyntaxToken, style: &str) -> EditError {
        rejected(format!(
            "{} is inside a key or between a key and its value, where {style} style has no \
             place for it; move or remove it first",
            self.name(comment)
        ))
    }

    fn entries_of(node: &SyntaxNode) -> Vec<SyntaxNode> {
        node.children().filter(|c| c.kind().is_entry()).collect()
    }

    fn spans(&self, entries: &[SyntaxNode]) -> Result<Vec<(usize, usize)>, EditError> {
        entries
            .iter()
            .map(|entry| {
                let first = first_content(entry);
                let last = last_content(entry);
                match (first, last) {
                    (Some(first), Some(last)) => Ok((start_of(&first), end_of(&last))),
                    _ => Err(EditError::layout(OPERATION, "an entry has no content")),
                }
            })
            .collect()
    }

    fn classify(
        &self,
        node: &SyntaxNode,
        entries: &[SyntaxNode],
        pre: Vec<Pre>,
    ) -> Result<Comments, EditError> {
        let spans = self.spans(entries)?;
        let mut out = Comments {
            entries: entries.iter().map(|_| EntryComments::default()).collect(),
            ..Comments::default()
        };
        for comment in pre {
            let text = comment.token.text().to_string();
            if comment.own_line {
                match out.entries.first_mut() {
                    Some(first) => first.lead.push(text),
                    None => out.dangling.push(text),
                }
            } else if out.head.is_some() {
                return Err(self.two_comments(&comment.token));
            } else {
                out.head = Some(text);
            }
        }
        let (Some(first), Some(last)) = (first_content(node), last_content(node)) else {
            return Ok(out);
        };
        let (from, to) = (start_of(&first), end_of(&last));

        let open = matches!(first.kind(), SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)
            .then(|| end_of(&first));
        let comments = node
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .filter(|t| t.kind() == SyntaxKind::COMMENT);
        for comment in comments {
            let at = start_of(&comment);
            if at < from || at > to {
                continue;
            }
            let next =
                Some(spans.partition_point(|(start, _)| *start <= at)).filter(|i| *i < spans.len());
            let before = match next {
                Some(0) => None,
                Some(i) => Some(i - 1),
                None => spans.len().checked_sub(1),
            };
            if let Some(i) = before
                && at < spans[i].1
            {
                out.entries[i].inside.push(comment);
                continue;
            }
            let text = comment.text().to_string();
            let previous = before.map(|i| spans[i].1).or(open);
            let same_line = previous.is_some_and(|end| !self.has_break(end, at));
            match (same_line, before) {
                (true, Some(i)) => {
                    if out.entries[i].trail.is_some() {
                        return Err(self.two_comments(&comment));
                    }
                    out.entries[i].trail = Some(text);
                }
                (true, None) => {
                    if out.head.is_some() {
                        return Err(self.two_comments(&comment));
                    }
                    out.head = Some(text);
                }
                (false, _) => match next {
                    Some(i) => out.entries[i].lead.push(text),
                    None => out.dangling.push(text),
                },
            }
        }
        Ok(out)
    }

    fn props_text(props: &[SyntaxNode]) -> String {
        let tokens: Vec<String> = props
            .iter()
            .flat_map(|p| p.children_with_tokens())
            .filter_map(NodeOrToken::into_token)
            .filter(|t| matches!(t.kind(), SyntaxKind::ANCHOR | SyntaxKind::TAG))
            .map(|t| t.text().to_string())
            .collect();
        tokens.join(" ")
    }

    fn scalar_on_one_line(&self, node: &SyntaxNode, flow: bool) -> Result<String, EditError> {
        let Some(token) = first_content(node) else {
            return Ok(String::new());
        };
        let text = token.text();
        let one_line = !text.contains(['\n', '\r']);
        let undecodable = |e: &dyn std::fmt::Display| {
            rejected(format!(
                "the scalar {text:?} cannot be decoded ({e}), so it cannot be written anew"
            ))
        };
        let scalar = Scalar::cast(node.clone())
            .ok_or_else(|| EditError::layout(OPERATION, "a scalar without a token"))?;
        match token.kind() {
            SyntaxKind::PLAIN_SCALAR => {
                if one_line && !(flow && text.contains([',', '[', ']', '{', '}'])) {
                    return Ok(text.to_string());
                }
                match crate::value::decode::untagged_scalar(&scalar).map_err(|e| undecodable(&e))? {
                    crate::Value::String(s) => Ok(self.style.string(&s, None, flow)),

                    _ => Ok(text.to_string()),
                }
            }
            SyntaxKind::SINGLE_QUOTED_SCALAR if one_line => Ok(text.to_string()),
            SyntaxKind::DOUBLE_QUOTED_SCALAR if one_line => Ok(text.to_string()),
            SyntaxKind::SINGLE_QUOTED_SCALAR => {
                let s = scalar.decoded_text().map_err(|e| undecodable(&e))?;
                Ok(as_single_quoted(&s).unwrap_or_else(|| as_double_quoted(&s)))
            }
            SyntaxKind::DOUBLE_QUOTED_SCALAR => {
                let s = scalar.decoded_text().map_err(|e| undecodable(&e))?;
                Ok(as_double_quoted(&s))
            }

            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR => {
                let s = scalar.decoded_text().map_err(|e| undecodable(&e))?;
                Ok(self.style.string(&s, None, flow))
            }
            _ => Ok(node.text().to_string()),
        }
    }

    fn to_flow(&self, node: &SyntaxNode) -> Result<Patch, EditError> {
        let (Some(first), Some(last)) = (first_content(node), last_content(node)) else {
            return Err(EditError::layout(
                OPERATION,
                "the collection has no content",
            ));
        };
        let holder = node.parent();
        let at_root = holder
            .as_ref()
            .is_none_or(|h| h.kind() == SyntaxKind::DOCUMENT);
        let mut previous = prev_token(&first);
        while let Some(t) = previous.as_ref().filter(|t| t.kind().is_trivia()) {
            previous = prev_token(t);
        }

        let (start, pre, line) = match previous {
            Some(previous) if !at_root && self.has_break(end_of(&previous), start_of(&first)) => {
                let from = end_of(&previous);
                let mut pre = Vec::new();
                let mut token = crate::syntax::tree_utils::next_token(&previous);
                while let Some(t) = token.filter(|t| start_of(t) < start_of(&first)) {
                    if t.kind() == SyntaxKind::COMMENT {
                        pre.push(Pre {
                            own_line: self.has_break(from, start_of(&t)),
                            token: t.clone(),
                        });
                    }
                    token = crate::syntax::tree_utils::next_token(&t);
                }
                (from, pre, self.entry_column(holder.as_ref(), &first))
            }
            Some(_) if !at_root => (
                start_of(&first),
                Vec::new(),
                self.entry_column(holder.as_ref(), &first),
            ),
            _ => (start_of(&first), Vec::new(), self.column(start_of(&first))),
        };

        let close = if at_root {
            line
        } else {
            line + self.style.indent
        };
        let flow = self.flow_collection(node, pre, line, close)?;
        let end = end_of(&last);
        let mut text = String::new();
        if start < start_of(&first) {
            text.push(' ');
        }
        text.push_str(&flow.text);
        if let Some(trail) = &flow.trail {
            let rest = &self.src[end..line_end(&self.src, end)];
            if rest.contains('#') {
                return Err(rejected(format!(
                    "the comment {trail:?} would end a line that ends in another comment \
                     already; remove one of them first"
                )));
            }
            text.push(' ');
            text.push_str(trail);
        }

        if ends_with_break(&self.src[..end]) {
            text.push_str(self.nl);
        }
        Ok(Patch::replace_range(start..end, text))
    }

    fn entry_column(&self, holder: Option<&SyntaxNode>, first: &SyntaxToken) -> usize {
        let token = holder
            .filter(|h| h.kind().is_entry())
            .and_then(first_content)
            .unwrap_or_else(|| first.clone());
        self.column(start_of(&token))
    }

    fn flow_collection(
        &self,
        node: &SyntaxNode,
        pre: Vec<Pre>,
        line: usize,
        close: usize,
    ) -> Result<Flow, EditError> {
        let text = node.text();
        if node.kind().is_flow()
            && has_brackets(node)
            && pre.is_empty()
            && !text.contains_char('\n')
            && !text.contains_char('\r')
        {
            return Ok(Flow {
                text: text.to_string(),
                trail: None,
            });
        }
        let mapping = is_mapping(node.kind());
        let (open, shut) = if mapping { ('{', '}') } else { ('[', ']') };
        let entries = Self::entries_of(node);
        let comments = self.classify(node, &entries, pre)?;
        let inner = line + self.style.indent;
        let mut texts = Vec::with_capacity(entries.len());
        let mut trails = Vec::with_capacity(entries.len());
        let mut spans_lines = comments.head.is_some() || !comments.dangling.is_empty();
        for (entry, entry_comments) in entries.iter().zip(&comments.entries) {
            let written = self.flow_entry(entry, &entry_comments.inside, inner)?;
            let trail = match (&entry_comments.trail, written.trail) {
                (Some(_), Some(_)) => {
                    let second = entry_comments.inside.first();
                    return Err(match second {
                        Some(comment) => self.two_comments(comment),
                        None => rejected("two comments would end the same line"),
                    });
                }
                (Some(trail), None) => Some(trail.clone()),
                (None, trail) => trail,
            };
            spans_lines |= !entry_comments.lead.is_empty() || written.text.contains(['\n', '\r']);
            texts.push(written.text);
            trails.push(trail);
        }

        let trail = trails.pop().flatten();
        spans_lines |= trails.iter().any(Option::is_some);
        trails.push(None);

        let mut out = String::new();
        out.push(open);
        if !spans_lines {
            if texts.is_empty() {
                out.push(shut);
            } else {
                let pad = self.style.flow_padding(mapping);
                out.push_str(pad);
                out.push_str(&texts.join(self.style.flow_separator()));
                out.push_str(pad);
                out.push(shut);
            }
            return Ok(Flow { text: out, trail });
        }
        let indent = " ".repeat(inner);
        if let Some(head) = &comments.head {
            out.push(' ');
            out.push_str(head);
        }
        let count = texts.len();
        for (i, (text, entry_comments)) in texts.iter().zip(&comments.entries).enumerate() {
            for lead in &entry_comments.lead {
                out.push_str(self.nl);
                out.push_str(&indent);
                out.push_str(lead);
            }
            out.push_str(self.nl);
            out.push_str(&indent);
            out.push_str(text);
            if i + 1 < count {
                out.push(',');
            }
            if let Some(trail) = &trails[i] {
                out.push(' ');
                out.push_str(trail);
            }
        }
        for comment in &comments.dangling {
            out.push_str(self.nl);
            out.push_str(&indent);
            out.push_str(comment);
        }
        out.push_str(self.nl);
        out.push_str(&" ".repeat(close));
        out.push(shut);
        Ok(Flow { text: out, trail })
    }

    pub(super) fn flow_entry(
        &self,
        entry: &SyntaxNode,
        inside: &[SyntaxToken],
        line: usize,
    ) -> Result<EntryText, EditError> {
        let keyed = entry.kind().is_mapping_entry();
        let indicator = entry
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| {
                t.kind()
                    == if keyed {
                        SyntaxKind::COLON
                    } else {
                        SyntaxKind::DASH
                    }
            });
        let value = slot_of(entry, Slot::Value);

        let value_side = match (&indicator, first_content(entry)) {
            (Some(indicator), _) => end_of(indicator),
            (None, Some(first)) if !keyed => start_of(&first),
            _ => usize::MAX,
        };
        let value_span = value.as_ref().and_then(|(_, node)| {
            Some((
                start_of(&first_content(node)?),
                end_of(&last_content(node)?),
            ))
        });
        let nested = value
            .as_ref()
            .is_some_and(|(_, node)| node.kind().is_collection());
        let mut pre = Vec::new();
        let mut trail: Option<String> = None;
        for comment in inside {
            let at = start_of(comment);
            let on_value_side = at >= value_side;
            match value_span {
                Some((start, end)) if at >= start && at <= end => {
                    if nested {
                        continue;
                    }
                    if trail.is_some() {
                        return Err(self.two_comments(comment));
                    }
                    trail = Some(comment.text().to_string());
                }
                Some((start, _)) if on_value_side && at < start => {
                    let own_line = self.has_break(value_side, at);
                    if nested {
                        pre.push(Pre {
                            token: comment.clone(),
                            own_line,
                        });
                    } else if own_line {
                        return Err(self.between(comment, "flow"));
                    } else if trail.is_some() {
                        return Err(self.two_comments(comment));
                    } else {
                        trail = Some(comment.text().to_string());
                    }
                }
                _ => return Err(self.between(comment, "flow")),
            }
        }

        let mut out = String::new();
        if keyed {
            let key = slot_of(entry, Slot::Key);
            let explicit = key.as_ref().is_some_and(|(_, node)| {
                node.kind().is_collection() || node.kind() == SyntaxKind::ALIAS_NODE
            });
            if explicit {
                out.push_str("? ");
            }
            if let Some((props, node)) = &key {
                self.push_node(&mut out, props, node, Vec::new(), line)?;

                if node.kind() == SyntaxKind::ALIAS_NODE
                    || out
                        .rsplit(' ')
                        .next()
                        .is_some_and(|w| w.starts_with(['&', '!']))
                {
                    out.push(' ');
                }
            }
            if indicator.is_some() || value.is_some() || key.is_none() {
                out.push(':');
            }
        }
        if let Some((props, node)) = &value {
            let mut text = String::new();
            let nested_trail = self.push_node(&mut text, props, node, pre, line)?;

            if !keyed && text.is_empty() {
                text.push_str("null");
            }
            if let Some(nested_trail) = nested_trail {
                if trail.is_some() {
                    return Err(rejected("two comments would end the same line"));
                }
                trail = Some(nested_trail);
            }
            if !text.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&text);
            }
        }
        Ok(EntryText { text: out, trail })
    }

    fn push_node(
        &self,
        out: &mut String,
        props: &[SyntaxNode],
        node: &SyntaxNode,
        pre: Vec<Pre>,
        line: usize,
    ) -> Result<Option<String>, EditError> {
        let props = Self::props_text(props);
        out.push_str(&props);
        let mut trail = None;
        let text = if node.kind().is_collection() {
            let flow = self.flow_collection(node, pre, line, line)?;
            trail = flow.trail;
            flow.text
        } else if node.kind() == SyntaxKind::ALIAS_NODE {
            node.text().to_string().trim().to_string()
        } else {
            self.scalar_on_one_line(node, true)?
        };
        if !props.is_empty() && !text.is_empty() {
            out.push(' ');
        }
        out.push_str(&text);
        Ok(trail)
    }

    fn to_block(&self, node: &SyntaxNode) -> Result<Patch, EditError> {
        if let Some(outer) = node
            .ancestors()
            .skip(1)
            .filter(|a| a.kind().is_flow())
            .last()
        {
            let text = outer.text().to_string();
            let head: String = text.chars().take(30).collect();
            return Err(rejected(format!(
                "the collection is inside a flow collection ({head:?}), which cannot hold a \
                 block collection; convert the outermost one"
            )));
        }
        let entries = Self::entries_of(node);
        if entries.is_empty() {
            return Err(rejected(format!(
                "an empty collection has no block form; {} is its only spelling",
                if is_mapping(node.kind()) { "{}" } else { "[]" }
            )));
        }
        let (Some(first), Some(last)) = (first_content(node), last_content(node)) else {
            return Err(EditError::layout(
                OPERATION,
                "the collection has no content",
            ));
        };
        let holder = node.parent();
        let keyed_holder = holder
            .as_ref()
            .is_some_and(|h| h.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY);
        let is_key = keyed_holder
            && holder
                .as_ref()
                .and_then(|h| slot_of(h, Slot::Key))
                .is_some_and(|(_, key)| &key == node);
        let question = holder.as_ref().is_some_and(|h| {
            h.children_with_tokens()
                .any(|el| el.kind() == SyntaxKind::QUESTION)
        });
        if is_key && !question {
            return Err(rejected(
                "the collection is the key of a `key: value` entry, which is on one line; only \
                 an explicit key (`? key`) can be a block collection",
            ));
        }
        let end = end_of(&last);
        let rest = &self.src[end..line_end(&self.src, end)];
        let tail = rest.trim_start_matches([' ', '\t']);
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(EditError::layout(
                OPERATION,
                "the collection shares its last line with other content",
            ));
        }

        let mut previous = prev_token(&first);
        while let Some(t) = previous.as_ref().filter(|t| t.kind().is_trivia()) {
            previous = prev_token(t);
        }
        let introducer = previous.filter(|p| {
            !self.has_break(end_of(p), start_of(&first))
                && matches!(
                    p.kind(),
                    SyntaxKind::COLON
                        | SyntaxKind::DASH
                        | SyntaxKind::QUESTION
                        | SyntaxKind::DIRECTIVES_END
                        | SyntaxKind::ANCHOR
                        | SyntaxKind::TAG
                )
        });
        let comments = self.classify(node, &entries, Vec::new())?;
        let leads_first = comments.entries.first().is_some_and(|e| !e.lead.is_empty());

        let (start, col, below) = match &introducer {
            None => (start_of(&first), self.column(start_of(&first)), false),
            Some(p)
                if matches!(p.kind(), SyntaxKind::DASH | SyntaxKind::QUESTION)
                    && !self.src[end_of(p)..start_of(&first)].contains('\t')
                    && comments.head.is_none()
                    && !leads_first =>
            {
                (start_of(&first), self.column(start_of(&first)), false)
            }
            Some(p) => {
                let entry = holder
                    .as_ref()
                    .filter(|h| h.kind().is_entry())
                    .and_then(first_content)
                    .map(|t| self.column(start_of(&t)));
                let col = match (entry, holder.as_ref().map(|h| h.kind())) {
                    (Some(entry), Some(SyntaxKind::BLOCK_MAPPING_ENTRY)) if !is_key => {
                        entry
                            + if is_mapping(node.kind()) {
                                self.style.indent
                            } else {
                                self.style.seq_indent
                            }
                    }
                    (Some(entry), _) => entry + 2,
                    (None, _) => 0,
                };
                (end_of(p), col, true)
            }
        };

        let indent = " ".repeat(col);
        let mut lines: Vec<String> = Vec::new();
        for (entry, entry_comments) in entries.iter().zip(&comments.entries) {
            lines.extend(entry_comments.lead.iter().cloned());
            let mut text = self.block_entry(entry, &entry_comments.inside, col)?;
            if let Some(trail) = &entry_comments.trail {
                text.push(' ');
                text.push_str(trail);
            }
            lines.push(text);
        }
        lines.extend(comments.dangling.iter().cloned());

        if tail.starts_with('#')
            && (!comments.dangling.is_empty()
                || comments.entries.last().is_some_and(|e| e.trail.is_some()))
        {
            return Err(rejected(format!(
                "the comment {tail:?} after the collection would end a line that ends in \
                 another comment already; remove one of them first"
            )));
        }

        let mut text = String::new();
        match (&comments.head, below) {
            (Some(head), true) => {
                text.push(' ');
                text.push_str(head);
            }

            (Some(head), false) => lines.insert(0, head.clone()),
            (None, _) => {}
        }
        for (i, line) in lines.iter().enumerate() {
            if i > 0 || below {
                text.push_str(self.nl);
                text.push_str(&indent);
            }
            text.push_str(line);
        }
        Ok(Patch::replace_range(start..end, text))
    }

    pub(super) fn block_entry(
        &self,
        entry: &SyntaxNode,
        inside: &[SyntaxToken],
        col: usize,
    ) -> Result<String, EditError> {
        let keyed = entry.kind() == SyntaxKind::FLOW_MAPPING_ENTRY;
        let value = slot_of(entry, Slot::Value);
        let value_span = value.as_ref().and_then(|(_, node)| {
            Some((
                start_of(&first_content(node)?),
                end_of(&last_content(node)?),
            ))
        });

        for comment in inside {
            let at = start_of(comment);
            if !value_span.is_some_and(|(start, end)| at >= start && at <= end) {
                return Err(self.between(comment, "block"));
            }
        }
        let mut out = String::new();
        if keyed {
            let key = slot_of(entry, Slot::Key);

            let key_only = value.is_none()
                && key.is_some()
                && !entry
                    .children_with_tokens()
                    .any(|el| el.kind() == SyntaxKind::COLON);
            let explicit = key_only
                || key
                    .as_ref()
                    .is_some_and(|(_, node)| node.kind().is_collection());
            if explicit {
                out.push_str("? ");
            }
            if let Some((props, node)) = &key {
                let props = Self::props_text(props);
                let text = if node.kind().is_collection() {
                    self.flow_collection(node, Vec::new(), col, col)?.text
                } else if node.kind() == SyntaxKind::ALIAS_NODE {
                    format!("{} ", node.text().to_string().trim())
                } else {
                    self.scalar_on_one_line(node, false)?
                };
                out.push_str(&props);
                if !props.is_empty() && !text.is_empty() {
                    out.push(' ');
                }
                out.push_str(&text);

                if !props.is_empty() && text.is_empty() && !explicit {
                    out.push(' ');
                }
            }
            if key_only {
                return Ok(out.trim_end().to_string());
            }
            if explicit {
                out.push_str(self.nl);
                out.push_str(&" ".repeat(col));
            }
            out.push(':');
        } else {
            out.push('-');
        }
        if let Some((props, node)) = &value {
            let props = Self::props_text(props);
            if !props.is_empty() {
                out.push(' ');
                out.push_str(&props);
            }
            if node.kind().is_flow() && !has_brackets(node) {
                out.push(' ');
                out.push_str(&self.flow_collection(node, Vec::new(), col, col + 1)?.text);
            } else if let Some((start, end)) = value_span {
                out.push(' ');

                let prefix = out.rsplit(['\n', '\r']).next().unwrap_or_default();
                let now = col + prefix.chars().count();
                let text = &self.src[start..end];

                if text.contains(['\n', '\r']) {
                    let was = self.column(start);
                    out.push_str(&self.shifted(text, was, now, col + 1));
                } else {
                    out.push_str(text);
                }
            }
        }
        Ok(out)
    }

    fn shifted(&self, text: &str, was: usize, now: usize, least: usize) -> String {
        if !text.contains(['\n', '\r']) {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut first = true;
        for (line, brk) in lines_with_breaks(text) {
            if first {
                out.push_str(line);
            } else {
                let body = line.trim_start_matches(' ');
                if !body.is_empty() {
                    let indent = line.len() - body.len();
                    let moved = (indent + now).saturating_sub(was).max(least);
                    out.push_str(&" ".repeat(moved));
                    out.push_str(body);
                }
            }
            out.push_str(brk);
            first = false;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::LayoutOptions;

    fn collection(tree: &SyntaxTree, nth: usize) -> SyntaxNode {
        tree.root()
            .descendants()
            .filter(|n| n.kind().is_collection())
            .nth(nth)
            .expect("collection exists")
    }

    fn convert(source: &str, nth: usize, style: CollectionStyle) -> Result<String, String> {
        let mut tree = crate::parse(source).expect("source parses");
        let before = crate::value::document_shapes(&tree);
        let node = collection(&tree, nth);
        match set_collection_style(&mut tree, &node, style, &LayoutOptions::default()) {
            Ok(live) => {
                assert!(
                    live.ancestors().any(|n| &n == tree.root()),
                    "returned node is live"
                );
                assert_eq!(
                    live.kind().is_flow(),
                    style == CollectionStyle::Flow,
                    "the returned node has the style asked for"
                );
                let reparsed = crate::parse(&tree.emit()).expect("result parses");
                assert_eq!(
                    crate::debug::cst_string(&tree),
                    crate::debug::cst_string(&reparsed),
                    "edited tree has the parser's shape"
                );
                assert_eq!(
                    format!("{:?}", crate::value::document_shapes(&tree)),
                    format!("{before:?}"),
                    "the value is unchanged"
                );
                Ok(tree.emit())
            }
            Err(e) => {
                assert_eq!(tree.emit(), source, "a refused edit leaves the tree alone");
                Err(e.to_string())
            }
        }
    }

    #[track_caller]
    fn flow(source: &str, nth: usize, expected: &str) {
        assert_eq!(
            convert(source, nth, CollectionStyle::Flow).as_deref(),
            Ok(expected),
            "to flow: {source:?}"
        );
    }

    #[track_caller]
    fn block(source: &str, nth: usize, expected: &str) {
        assert_eq!(
            convert(source, nth, CollectionStyle::Block).as_deref(),
            Ok(expected),
            "to block: {source:?}"
        );
    }

    #[track_caller]
    fn refused(source: &str, nth: usize, style: CollectionStyle, reason: &str) {
        let err = convert(source, nth, style).expect_err("refused");
        assert!(err.contains(reason), "{source:?}: {err}");
    }

    #[test]
    fn to_flow_moves_up_to_the_key_or_dash() {
        flow("k:\n  a: 1\n  b: 2\nz: 1\n", 1, "k: {a: 1, b: 2}\nz: 1\n");
        flow("k:\n  - a\n  - b\n", 1, "k: [a, b]\n");
        flow("k:\n- a\n- b\nz: 1\n", 1, "k: [a, b]\nz: 1\n");
        flow("- a: 1\n  b: 2\n- c\n", 1, "- {a: 1, b: 2}\n- c\n");
        flow("- - a\n  - b\n", 1, "- [a, b]\n");
        flow("-\n  a: 1\n", 1, "- {a: 1}\n");
        flow("k:\n  a: 1", 1, "k: {a: 1}");
        flow("k:\r\n  a: 1\r\n  b: 2\r\n", 1, "k: {a: 1, b: 2}\r\n");
    }

    #[test]
    fn to_flow_at_the_root_stays_in_place() {
        flow("a: 1\nb: 2\n", 0, "{a: 1, b: 2}\n");
        flow("- a\n- b\n", 0, "[a, b]\n");
        flow("---\na: 1\n---\n- x\n", 0, "---\n{a: 1}\n---\n- x\n");
        flow("---\na: 1\n---\n- x\n", 1, "---\na: 1\n---\n[x]\n");
        flow("# top\na: 1\n# end\n", 0, "# top\n{a: 1}\n# end\n");
        flow("  a: 1\n  b: 2\n", 0, "  {a: 1, b: 2}\n");
        flow("&r\na: 1\n", 0, "&r\n{a: 1}\n");
        flow("a: 1", 0, "{a: 1}");
    }

    #[test]
    fn to_flow_takes_nested_collections_along() {
        flow(
            "k:\n  a:\n    - 1\n    - x: y\n  b: {c: [d, e]}\n  f: []\n",
            1,
            "k: {a: [1, {x: y}], b: {c: [d, e]}, f: []}\n",
        );

        flow(
            "k:\n  a:\n    - 1\n    - 2\n  b:\n    c: 1\n",
            2,
            "k:\n  a: [1, 2]\n  b:\n    c: 1\n",
        );

        flow("k:\n  a: [\n    1,\n    2\n  ]\n", 1, "k: {a: [1, 2]}\n");
    }

    #[test]
    fn to_flow_keeps_properties_and_aliases_on_their_nodes() {
        flow(
            "k: &m !!map\n  a: &x 1\n  b: *x\n  c: !t\n    - *x\n  &kk d: !!str 5\n",
            1,
            "k: &m !!map {a: &x 1, b: *x, c: !t [*x], &kk d: !!str 5}\n",
        );
        flow(
            "key: &anchor\n !!map\n  a: b\n",
            1,
            "key: &anchor\n !!map {a: b}\n",
        );

        flow(
            "k:\n  a: *nope\n  *other : 1\n",
            1,
            "k: {a: *nope, ? *other : 1}\n",
        );
    }

    #[test]
    fn to_flow_keeps_scalars_and_requotes_what_flow_cannot_hold() {
        flow(
            "k:\n  a: 0x1F\n  b: 'q'\n  c: \"d\\n\"\n  d: ~\n  e:\n",
            1,
            "k: {a: 0x1F, b: 'q', c: \"d\\n\", d: ~, e:}\n",
        );

        flow(
            "- a, b\n- x]y\n- k: y}z\n",
            0,
            "['a, b', 'x]y', {k: 'y}z'}]\n",
        );

        flow(
            "k:\n  a: one\n    two\n  b: 'x\n    y'\n  c: \"x\n    y\"\n",
            1,
            "k: {a: one two, b: 'x y', c: \"x y\"}\n",
        );

        flow(
            "k:\n  a: |\n    x\n    y\n  b: >-\n    folded\n    text\nz: 1\n",
            1,
            "k: {a: \"x\\ny\\n\", b: folded text}\nz: 1\n",
        );
        flow("- |\n  x\n", 0, "[\"x\\n\"]\n");
        flow("- |+\n  x\n\n- b\n", 0, "[\"x\\n\\n\", b]\n");
        flow("a: |-\n  x", 0, "{a: x}");
    }

    #[test]
    fn to_flow_samples_the_spacing() {
        flow(
            "o: { x: 1 }\np: [1,2]\nk:\n  a: 1\n  b:\n    - c\n    - d\n",
            3,
            "o: { x: 1 }\np: [1,2]\nk: { a: 1,b: [c,d] }\n",
        );
    }

    #[test]
    fn to_flow_writes_explicit_and_odd_keys() {
        flow(
            "? [a, b]\n: 1\n? {c: d}\n: 2\n",
            0,
            "{? [a, b]: 1, ? {c: d}: 2}\n",
        );
        flow("? - a\n  - b\n: 1\n", 0, "{? [a, b]: 1}\n");

        flow("? - a\n  - b\n: 1\n", 1, "? [a, b]\n: 1\n");
        flow("? a\n: 1\n", 0, "{a: 1}\n");
        flow("? a\n", 0, "{a}\n");
        flow(": v\n", 0, "{: v}\n");
        flow("&a : v\n", 0, "{&a : v}\n");

        flow("? k\n: a: 1\n  b: 2\n", 1, "? k\n: {a: 1, b: 2}\n");
        flow("? k\n:\n  - a\n", 1, "? k\n: [a]\n");
    }

    #[test]
    fn to_flow_carries_the_comment_that_ends_the_last_line() {
        flow(
            "k:\n  a: 1\n  b: 2 # c\nz: 1\n",
            1,
            "k: {a: 1, b: 2} # c\nz: 1\n",
        );
        flow("- a\n- b # c\n", 0, "[a, b] # c\n");
        flow("k:\n  a:\n    - x # c\n", 1, "k: {a: [x]} # c\n");

        flow(
            "k:\n  a: 1\n  # after\nz: 1\n",
            1,
            "k: {a: 1}\n  # after\nz: 1\n",
        );
    }

    #[test]
    fn to_flow_with_comments_writes_an_entry_per_line() {
        flow(
            "k: # head\n  # lead\n  a: 1 # one\n  b: 2\nz: 1\n",
            1,
            "k: { # head\n  # lead\n  a: 1, # one\n  b: 2\n  }\nz: 1\n",
        );
        flow(
            "# top\na: 1 # one\nb: 2 # two\n",
            0,
            "# top\n{\n  a: 1, # one\n  b: 2\n} # two\n",
        );
        flow("- a # one\n- b\n", 0, "[\n  a, # one\n  b\n]\n");

        flow(
            "k:\n  a:\n    - x # one\n    - y\n  b: [p, q]\n",
            1,
            "k: {\n  a: [\n    x, # one\n    y\n  ],\n  b: [p, q]\n  }\n",
        );

        flow(
            "k:\n    a: 1 # one\n    b: 2\n",
            1,
            "k: {\n    a: 1, # one\n    b: 2\n    }\n",
        );

        flow(
            "k:\n  a: | # c\n    x\n  b: 2\n",
            1,
            "k: {\n  a: \"x\\n\", # c\n  b: 2\n  }\n",
        );
        flow("k:\n  a: | # c\n    x\n", 1, "k: {a: \"x\\n\"} # c\n");

        flow(
            "k:\n  a: # c\n    x\n  b: 2\n",
            1,
            "k: {\n  a: x, # c\n  b: 2\n  }\n",
        );

        flow(
            "k:\n  a: [x, # one\n    y]\n",
            1,
            "k: {\n  a: [\n    x, # one\n    y\n  ]\n  }\n",
        );
        flow("- a\n# between\n- b\n", 0, "[\n  a,\n  # between\n  b\n]\n");
    }

    #[test]
    fn to_flow_refuses_a_comment_without_a_place() {
        let reason = "between a key and its value";
        refused("? a # c\n: b\n", 0, CollectionStyle::Flow, reason);
        refused(
            "k:\n  a:\n    # c\n    x\n",
            1,
            CollectionStyle::Flow,
            reason,
        );
        refused("? - a # c\n  - b\n: 1\n", 0, CollectionStyle::Flow, reason);
        let err = convert("? a # c\n: b\n", 0, CollectionStyle::Flow).unwrap_err();
        assert!(err.contains("\"# c\" on line 1"), "{err}");
        refused(
            "k:\n  a: # one\n    x # two\n  b: 1\n",
            1,
            CollectionStyle::Flow,
            "another comment",
        );
    }

    #[test]
    fn to_block_goes_below_a_key_and_beside_a_dash() {
        block("k: {a: 1, b: 2}\nz: 1\n", 1, "k:\n  a: 1\n  b: 2\nz: 1\n");
        block("k: [a, b]\n", 1, "k:\n  - a\n  - b\n");
        block("- {a: 1, b: 2}\n- c\n", 1, "- a: 1\n  b: 2\n- c\n");
        block("- [a, b]\n", 1, "- - a\n  - b\n");
        block("-   {a: 1, b: 2}\n", 1, "-   a: 1\n    b: 2\n");
        block("k: {a: 1}", 1, "k:\n  a: 1");
        block("k: {a: 1, b: 2}\r\n", 1, "k:\r\n  a: 1\r\n  b: 2\r\n");
        block("k:\n  {a: 1, b: 2}\n", 1, "k:\n  a: 1\n  b: 2\n");
        block("k: { a: 1 , b: 2 , }\n", 1, "k:\n  a: 1\n  b: 2\n");
    }

    #[test]
    fn to_block_samples_the_indentation() {
        block(
            "x:\n    y: 1\nk: {a: 1, b: [c]}\n",
            2,
            "x:\n    y: 1\nk:\n    a: 1\n    b: [c]\n",
        );
        block("x:\n- y\nk: [a, b]\n", 2, "x:\n- y\nk:\n- a\n- b\n");
        block(
            "x:\n    y: 1\nl:\n  - z\nk: [a, b]\n",
            3,
            "x:\n    y: 1\nl:\n  - z\nk:\n  - a\n  - b\n",
        );
    }

    #[test]
    fn to_block_at_the_root() {
        block("{a: 1, b: 2}\n", 0, "a: 1\nb: 2\n");
        block("[a, b]\n", 0, "- a\n- b\n");
        block("--- {a: 1}\n", 0, "---\na: 1\n");
        block("--- &r [a]\n", 0, "--- &r\n- a\n");
        block("&r {a: 1}\n", 0, "&r\na: 1\n");
        block("---\n[a]\n...\n", 0, "---\n- a\n...\n");
        block("[a]", 0, "- a");
    }

    #[test]
    fn to_block_leaves_nested_flow_collections_alone() {
        block(
            "k: {a: [1, {x: y}], b: {c: d}, e: []}\n",
            1,
            "k:\n  a: [1, {x: y}]\n  b: {c: d}\n  e: []\n",
        );
        block(
            "k: [\n  [a,\n   b],\n  c\n]\n",
            1,
            "k:\n  - [a,\n     b]\n  - c\n",
        );
        block(
            "[\n      {a: 1,\n       b: 2}\n]\n",
            0,
            "- {a: 1,\n   b: 2}\n",
        );
    }

    #[test]
    fn to_block_keeps_properties_and_keys() {
        block(
            "k: &m !!map {a: &x 1, b: *x, &kk c: !!str 5, d: &e , f}\n",
            1,
            "k: &m !!map\n  a: &x 1\n  b: *x\n  &kk c: !!str 5\n  d: &e\n  ? f\n",
        );
        block("- &s [a]\n", 1, "- &s\n  - a\n");
        block(
            "{? [a, b] : 1, *x : 2, : 3}\n",
            0,
            "? [a, b]\n: 1\n*x : 2\n: 3\n",
        );
        block("? [a, b]\n: 1\n", 1, "? - a\n  - b\n: 1\n");
        block("? k\n: [a, b]\n", 1, "? k\n:\n  - a\n  - b\n");
        block("{\"a\n  b\": 1}\n", 0, "\"a b\": 1\n");
        block(
            "k: [a\n  b, 'c\n  d']\n",
            1,
            "k:\n  - a\n   b\n  - 'c\n   d'\n",
        );
    }

    #[test]
    fn to_block_carries_comments_to_their_places() {
        block(
            "k: [ # head\n  # lead\n  a, # one\n  b\n]\nz: 1\n",
            1,
            "k: # head\n  # lead\n  - a # one\n  - b\nz: 1\n",
        );
        block("k: {a: 1, b: 2} # c\n", 1, "k:\n  a: 1\n  b: 2 # c\n");
        block("- [ # head\n  a ]\n", 1, "- # head\n  - a\n");
        block("[ # head\n  a ]\n", 0, "# head\n- a\n");
        block("- [\n  # lead\n  a ]\n", 1, "-\n  # lead\n  - a\n");
        block(
            "{\n  a: 1, # one\n  # two\n  b: [x, # in\n    y],\n  # end\n}\n",
            0,
            "a: 1 # one\n# two\nb: [x, # in\n  y]\n# end\n",
        );
        refused(
            "{a: # c\n  1}\n",
            0,
            CollectionStyle::Block,
            "between a key and its value",
        );
    }

    #[test]
    fn odd_shapes() {
        flow("- 1\n-\n- 3\n", 0, "[1, null, 3]\n");
        flow("-", 0, "[null]");
        flow("- &a\n- !t\n", 0, "[&a, !t]\n");

        block("[a: 1, b]\n", 0, "- {a: 1}\n- b\n");
        block("[\n? foo\n bar : baz\n]\n", 0, "- {foo bar: baz}\n");
        flow("k:\n  - [a: 1,\n     b]\n", 1, "k: [[{a: 1}, b]]\n");

        flow(
            "top:\n  key: &anchor\n   !!map\n    a: b\n",
            1,
            "top: {key: &anchor !!map {a: b}}\n",
        );
    }

    #[test]
    fn to_block_refusals() {
        refused("k: {}\n", 1, CollectionStyle::Block, "empty collection");
        refused("[]\n", 0, CollectionStyle::Block, "[] is its only spelling");
        refused(
            "k: [a, {b: 1}]\n",
            2,
            CollectionStyle::Block,
            "inside a flow collection",
        );
        refused("[a, b]: v\n", 1, CollectionStyle::Block, "explicit key");

        refused(
            "k: [\n  a\n  # last\n] # after\n",
            1,
            CollectionStyle::Block,
            "the comment \"# after\" after the collection would end a line that ends in another",
        );
        refused(
            "k: [\n  a # one\n] # after\n",
            1,
            CollectionStyle::Block,
            "another comment already",
        );
    }

    #[test]
    fn the_style_it_has_is_left_alone() {
        flow("k: [a,\n  b]\n", 1, "k: [a,\n  b]\n");
        flow("{}\n", 0, "{}\n");
        block("k:\n  a: 1\n", 1, "k:\n  a: 1\n");
    }

    #[test]
    fn wrong_targets_are_errors() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let scalar = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::SCALAR)
            .unwrap();
        let err = set_collection_style(
            &mut tree,
            &scalar,
            CollectionStyle::Flow,
            &LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );

        let map = collection(&tree, 0);
        let live = set_collection_style(
            &mut tree,
            &map,
            CollectionStyle::Flow,
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1}\n");
        let again = set_collection_style(
            &mut tree,
            &live,
            CollectionStyle::Block,
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\n");
        assert!(again.ancestors().any(|n| &n == tree.root()));
    }

    #[test]
    fn round_trips() {
        for source in [
            "k:\n  a: 1\n  b:\n    - x\n    - y\nz: 1\n",
            "- a: 1\n  b: 2\n- c\n",
            "a: 1\nb: 2\n",
        ] {
            let mut tree = crate::parse(source).unwrap();
            let node = collection(&tree, 0);
            let live = set_collection_style(
                &mut tree,
                &node,
                CollectionStyle::Flow,
                &LayoutOptions::default(),
            )
            .unwrap();
            set_collection_style(
                &mut tree,
                &live,
                CollectionStyle::Block,
                &LayoutOptions::default(),
            )
            .unwrap();

            let reparsed = crate::parse(&tree.emit()).unwrap();
            assert_eq!(
                format!("{:?}", crate::value::document_shapes(&reparsed)),
                format!(
                    "{:?}",
                    crate::value::document_shapes(&crate::parse(source).unwrap())
                ),
            );
        }
    }
}
