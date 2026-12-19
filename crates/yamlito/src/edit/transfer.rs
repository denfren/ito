use std::ops::Range;

use rowan::NodeOrToken;

use crate::SyntaxTree;
use crate::edit::collection::{ends_with_break, first_content, last_content, line_start, range_of};
use crate::edit::convert::Writer;
use crate::edit::flow::{self, Flow, Layout, Refusal};
use crate::edit::node::move_entry;
use crate::edit::reparse::{Compare, Patch, Slot, line_ending, replace_text, slot_of, text_of};
use crate::edit::units::{
    self, BlockUnit, FlowUnit, POSITIONS, entry_kind, same_comments, shape_of, token_before,
};
use crate::edit::{EditError, handle};
use crate::layout::{LayoutOptions, Widths};
use crate::shared::{break_len, column, end_of, excerpt, start_of};
use crate::style::Style;
use crate::syntax::tree_utils::{next_token, prev_token};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

const OPERATION: &str = "move_entry_to";

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MovedEntry {
    pub source: SyntaxNode,

    pub target: SyntaxNode,

    pub index: usize,
}

pub fn move_entry_to(
    tree: &mut SyntaxTree,
    from_collection: &SyntaxNode,
    from_index: usize,
    to_collection: &SyntaxNode,
    to_index: usize,
    layout: &LayoutOptions,
) -> Result<MovedEntry, EditError> {
    transfer(
        tree,
        from_collection,
        from_index,
        to_collection,
        to_index,
        layout.checked()?,
    )
}

fn transfer(
    tree: &mut SyntaxTree,
    from_collection: &SyntaxNode,
    from_index: usize,
    to_collection: &SyntaxNode,
    to_index: usize,
    layout: Widths,
) -> Result<MovedEntry, EditError> {
    let source = Side::resolve(tree, from_collection)?;
    let target = Side::resolve(tree, to_collection)?;
    if source.node == target.node {
        let live = move_entry(tree, &source.node, from_index, to_index)?;
        return Ok(MovedEntry {
            source: live.clone(),
            target: live,
            index: to_index,
        });
    }
    if source.mapping != target.mapping {
        return Err(EditError::wrong_kind(
            &target.node,
            if source.mapping {
                &[itocore::NodeKind::Mapping]
            } else {
                &[itocore::NodeKind::Sequence]
            },
        ));
    }
    let Some(entry) = source.entries.get(from_index) else {
        return Err(EditError::out_of_range(
            &source.node,
            from_index,
            source.entries.len(),
        ));
    };
    if to_index > target.entries.len() {
        return Err(EditError::out_of_range(
            &target.node,
            to_index,
            target.entries.len(),
        ));
    }
    if target.node.ancestors().any(|a| &a == entry) {
        return Err(EditError::InvalidInput(itocore::InvalidInput::path(
            format!(
                "{OPERATION}: the target collection is inside the entry that moves ({:?}); an entry \
             cannot be moved into its own value",
                excerpt(entry)
            ),
        )));
    }
    if source.mapping {
        unique_key(&source, from_index, &target)?;
    }

    let src = text_of(tree);
    let nl = layout.nl(line_ending(&src));

    let style = Style::for_edit(&src, &target.node, layout);
    let mut job = Job {
        src,
        nl,
        style,
        layout,
        trim: true,
        trimmed: std::cell::Cell::new(false),
    };

    match job.apply(tree, &source, from_index, &target, to_index) {
        Err(EditError::Internal(_)) if job.trimmed.get() => {
            job.trim = false;
            job.apply(tree, &source, from_index, &target, to_index)
        }
        result => result,
    }
}

impl Job {
    fn apply(
        &self,
        tree: &mut SyntaxTree,
        source: &Side,
        from_index: usize,
        target: &Side,
        to_index: usize,
    ) -> Result<MovedEntry, EditError> {
        let job = self;
        let entry = &source.entries[from_index];
        job.trimmed.set(false);
        let moved = job.extract(entry, source.block)?;

        let mut patches = if source.block {
            job.block_remove(source, from_index, &moved)?
        } else {
            job.flow_remove(source, from_index, &moved)
        };
        patches.extend(if target.block {
            let column = job.block_column(target)?;
            let body = job.block_body(entry, &moved, source.block, column)?;
            job.block_insert(target, to_index, &moved.lead, &body)?
        } else {
            let (core, trail) = job.flow_core(entry, &moved, source.block, target)?;
            job.flow_insert(
                target,
                entry,
                to_index,
                &moved.lead,
                &core,
                trail.as_deref(),
            )?
        });

        let commented = {
            let has = |range: Range<usize>| job.src[range].contains('#');
            !moved.lead.is_empty() || has(range_of(&source.node)) || has(range_of(&target.node))
        };
        let same_style = source.block == target.block;
        let carried = moved.comments();
        replace_text(tree, patches, |old, new| {
            let (left, arrived) =
                Compare::transfer(old, new, &source.node, from_index, &target.node, to_index)?;
            let inserted = arrived.inserted.ok_or("the moved entry is missing")?;
            Compare::default()
                .nodes(entry, &inserted)
                .map_err(|e| format!("the entry would not be what it was: {e}"))?;
            if commented {
                let now = Job {
                    src: new.text().to_string(),
                    nl: job.nl,
                    style: job.style,
                    layout: job.layout,
                    trim: false,
                    trimmed: std::cell::Cell::new(false),
                };
                let there = now
                    .extract(&inserted, target.block)
                    .map_err(|e| e.to_string())?;
                if there.comments() != carried {
                    return Err(format!(
                        "the entry {:?} would not keep its comments",
                        excerpt(entry)
                    ));
                }

                let positions = if same_style {
                    &POSITIONS[..]
                } else {
                    &POSITIONS[..1]
                };
                same_comments(entry, &inserted, positions)?;

                let positions = |entry: &SyntaxNode, other: &SyntaxNode| match other
                    .ancestors()
                    .any(|a| &a == entry)
                {
                    true => &POSITIONS[..2],
                    false => &POSITIONS[..],
                };
                let stayed = source
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != from_index)
                    .map(|(_, e)| e);
                for (before, after) in stayed.zip(entries_of(&left.live, source.mapping)) {
                    same_comments(before, &after, positions(before, &target.node))?;
                }
                let there = entries_of(&arrived.live, target.mapping);
                let others = there
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != to_index)
                    .map(|(_, e)| e);
                for (before, after) in target.entries.iter().zip(others) {
                    same_comments(before, after, positions(before, &source.node))?;
                }
            }
            Ok(MovedEntry {
                source: left.live,
                target: arrived.live,
                index: to_index,
            })
        })
    }
}

fn unique_key(source: &Side, from: usize, target: &Side) -> Result<(), EditError> {
    use crate::edit::replace::decoded_keys;
    let undecodable = |which: &str, e: &crate::ValueError| {
        EditError::unrepresentable(
            OPERATION,
            format!(
                "the key of {which} cannot be decoded ({}), so whether the target has \
             the entry's key already is unknown",
                e.without_setting()
            ),
        )
    };

    let pair = crate::ast::Node::cast(source.node.clone()).and_then(|node| {
        node.as_mapping()
            .and_then(|mapping| mapping.pairs().nth(from))
    });
    let key = match pair {
        Some((Some(key), _)) => match crate::value::decode::shape_of_node(&key) {
            Ok(key) => key,
            Err(e) => return Err(undecodable("the entry", &e)),
        },
        Some((None, _)) => crate::Value::Null,
        None => return Ok(()),
    };
    for (existing, other) in decoded_keys(&target.node).into_iter().enumerate() {
        let other =
            other.map_err(|e| undecodable(&format!("entry {existing} of the target"), &e))?;
        if other.key_eq(&key) {
            let _ = existing;
            return Err(EditError::key_exists(&target.node, &key));
        }
    }
    Ok(())
}

fn entries_of(node: &SyntaxNode, mapping: bool) -> Vec<SyntaxNode> {
    let (block, flow) = (entry_kind(mapping, true), entry_kind(mapping, false));
    node.children()
        .filter(|c| c.kind() == block || c.kind() == flow)
        .collect()
}

struct Side {
    node: SyntaxNode,
    mapping: bool,
    block: bool,
    entries: Vec<SyntaxNode>,
}

impl Side {
    fn resolve(tree: &SyntaxTree, node: &SyntaxNode) -> Result<Self, EditError> {
        let (mapping, block) = shape_of(node).ok_or_else(|| {
            EditError::wrong_kind(
                node,
                &[itocore::NodeKind::Mapping, itocore::NodeKind::Sequence],
            )
        })?;
        let node = handle::live(tree, node)?;
        let entries = units::entries_of(&node, mapping, block);
        Ok(Self {
            node,
            mapping,
            block,
            entries,
        })
    }
}

struct Moved {
    lead: Vec<String>,

    inside: Vec<SyntaxToken>,

    trail: Option<String>,
    block: Option<BlockUnit>,
    flow: Option<FlowUnit>,
}

impl Moved {
    fn comments(&self) -> Vec<String> {
        let mut all: Vec<String> = self.lead.clone();
        all.extend(self.inside.iter().map(|t| t.text().to_string()));
        all.extend(self.trail.clone());
        all.sort();
        all
    }
}

struct Job {
    src: String,

    nl: &'static str,
    style: Style,

    layout: Widths,

    trim: bool,

    trimmed: std::cell::Cell<bool>,
}
fn layout(what: &str) -> EditError {
    EditError::layout(OPERATION, what)
}

impl Job {
    fn blanks_before(&self, at: usize) -> usize {
        let before = &self.src[..at];
        before.len() - before.trim_end_matches([' ', '\t']).len()
    }

    fn blanks_after(&self, at: usize) -> usize {
        let after = &self.src[at..];
        after.len() - after.trim_start_matches([' ', '\t']).len()
    }

    fn block_unit(&self, entry: &SyntaxNode) -> Result<BlockUnit, EditError> {
        units::block_unit(&self.src, entry, layout)
    }

    fn flow_unit(&self, entry: &SyntaxNode) -> Result<FlowUnit, EditError> {
        units::flow_unit(entry, layout)
    }

    fn comment_lines(&self, range: Range<usize>) -> Vec<String> {
        self.src[range]
            .split(['\n', '\r'])
            .map(|line| line.trim_start_matches([' ', '\t']))
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn extract(&self, entry: &SyntaxNode, block: bool) -> Result<Moved, EditError> {
        let no_content = || layout("an entry has no content");
        let first = first_content(entry).ok_or_else(no_content)?;
        let last = end_of(&last_content(entry).ok_or_else(no_content)?);
        let mut inside = Vec::new();
        let mut token = next_token(&first);
        while let Some(t) = token.filter(|t| start_of(t) < last) {
            if t.kind() == SyntaxKind::COMMENT {
                inside.push(t.clone());
            }
            token = next_token(&t);
        }
        let comment_in = |range: Range<usize>| {
            let text = &self.src[range];
            text.find('#').map(|at| text[at..].to_string())
        };
        if block {
            let unit = self.block_unit(entry)?;
            let trail = match ends_with_break(&self.src[..last]) {
                true => None,
                false => comment_in(last..unit.end),
            };
            Ok(Moved {
                lead: self.comment_lines(unit.lead.clone()),
                inside,
                trail,
                block: Some(unit),
                flow: None,
            })
        } else {
            let unit = self.flow_unit(entry)?;
            Ok(Moved {
                lead: unit
                    .lead
                    .clone()
                    .map_or_else(Vec::new, |lead| self.comment_lines(lead)),
                inside,
                trail: unit.trail.clone().and_then(comment_in),
                block: None,
                flow: Some(unit),
            })
        }
    }

    fn block_remove(
        &self,
        source: &Side,
        index: usize,
        moved: &Moved,
    ) -> Result<Vec<Patch>, EditError> {
        let src = &self.src;
        let unit = moved
            .block
            .as_ref()
            .ok_or_else(|| layout("not a block entry"))?;
        if source.entries.len() == 1 {
            return Ok(vec![self.block_collapse(source, unit)]);
        }
        if unit.compact {
            let next = match source.entries.get(index + 1) {
                Some(next) if index == 0 => self.block_unit(next)?,
                _ => return Err(layout("an entry does not start its line")),
            };
            let below = unit
                .next
                .filter(|below| !next.compact && *below <= next.lead.start)
                .ok_or_else(|| layout("two entries share a line"))?;
            if src[below..next.content].contains('#') {
                let start = unit.content - self.blanks_before(unit.content);
                return Ok(vec![Patch::replace_range(start..below, self.nl)]);
            }
            return Ok(vec![Patch::replace_range(unit.content..next.content, "")]);
        }
        let range = match unit.next {
            Some(next) => unit.lead.start..next,
            None => match token_before(&source.node, unit.lead.start) {
                Some(t) if t.kind() == SyntaxKind::NEWLINE => start_of(&t)..src.len(),

                Some(_) if self.trim && ends_with_break(&src[..unit.lead.start]) => {
                    self.trimmed.set(true);
                    let above = &src[..unit.lead.start];
                    let len = if above.ends_with("\r\n") { 2 } else { 1 };
                    unit.lead.start - len..src.len()
                }
                _ => unit.lead.start..src.len(),
            },
        };
        Ok(vec![Patch::replace_range(range, "")])
    }

    fn block_collapse(&self, source: &Side, unit: &BlockUnit) -> Patch {
        let empty = if source.mapping { "{}" } else { "[]" };

        let tail = if unit.next == Some(unit.end) {
            self.nl
        } else {
            ""
        };
        if unit.compact {
            return Patch::replace_range(unit.content..unit.end, format!("{empty}{tail}"));
        }

        let introducer = first_content(&source.entries[0])
            .and_then(|first| units::introducer(&first, unit.lead.start));
        match introducer {
            Some(previous) => {
                Patch::replace_range(end_of(&previous)..unit.end, format!(" {empty}{tail}"))
            }
            None => Patch::replace_range(
                unit.lead.start..unit.end,
                format!("{}{empty}{tail}", &self.src[unit.line..unit.content]),
            ),
        }
    }

    fn flow_remove(&self, source: &Side, index: usize, moved: &Moved) -> Vec<Patch> {
        let src = &self.src;
        let entry = &source.entries[index];
        let Some(unit) = moved.flow.as_ref().filter(|_| source.entries.len() > 1) else {
            let empty = if source.mapping { "{}" } else { "[]" };
            return vec![Patch::replace_range(range_of(&source.node), empty)];
        };
        let core = unit.core.clone();
        let lead = unit.lead.clone().filter(|lead| !lead.is_empty());
        let in_lead = |at: usize| lead.as_ref().is_some_and(|lead| lead.contains(&at));
        let mut ranges: Vec<Range<usize>> = Vec::new();

        if let Some(trail) = &unit.trail
            && let Some(at) = src[trail.clone()].find('#')
        {
            let at = trail.start + at;
            ranges.push(at - self.blanks_before(at)..trail.end);
        }

        let mut after = last_content(entry).and_then(|t| next_token(&t));
        let mut comment_after = false;
        while let Some(t) = after.as_ref().filter(|t| t.kind().is_trivia()) {
            comment_after |= t.kind() == SyntaxKind::COMMENT;
            after = next_token(t);
        }
        let comma_after = after.filter(|t| t.kind() == SyntaxKind::COMMA);

        let mut before = first_content(entry).and_then(|t| prev_token(&t));
        let mut comment_before = false;
        while let Some(t) = before.as_ref().filter(|t| t.kind().is_trivia()) {
            comment_before |= t.kind() == SyntaxKind::COMMENT && !in_lead(start_of(t));
            before = prev_token(t);
        }
        let comma_before = before.filter(|t| t.kind() == SyntaxKind::COMMA);

        match (comma_after, comma_before) {
            (Some(comma), _) if comment_after => {
                ranges.push(core.clone());
                ranges.push(start_of(&comma)..end_of(&comma));
                ranges.extend(lead);
            }
            (Some(comma), _) => {
                let comma_end = end_of(&comma);
                let same_line = !src[core.end..comma_end].contains(['\n', '\r']);
                match (&unit.lead, &unit.trail) {
                    (Some(own), Some(trail)) if same_line => {
                        let end = trail.end + break_len(&src[trail.end..]).unwrap_or(0);
                        ranges.push(own.start..end);
                    }

                    (None, Some(trail)) if same_line => {
                        ranges.push(core.start - self.blanks_before(core.start)..trail.end);
                    }

                    _ => {
                        ranges.push(core.start..comma_end + self.blanks_after(comma_end));
                        ranges.extend(lead);
                    }
                }
            }

            (None, Some(comma)) if !comment_before => {
                let start = start_of(&comma);
                ranges.push(start - self.blanks_before(start)..core.end);
            }
            (None, Some(comma)) => {
                ranges.push(start_of(&comma)..end_of(&comma));
                ranges.push(core.clone());
                ranges.extend(lead);
            }
            (None, None) => {
                ranges.push(core.clone());
                ranges.extend(lead);
            }
        }

        ranges.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        merged
            .into_iter()
            .map(|range| Patch::replace_range(range, ""))
            .collect()
    }

    fn writer(&self) -> Writer {
        Writer {
            src: self.src.clone(),
            nl: self.nl,
            style: self.style,
        }
    }

    fn block_body(
        &self,
        entry: &SyntaxNode,
        moved: &Moved,
        from_block: bool,
        column: usize,
    ) -> Result<String, EditError> {
        if let (true, Some(unit)) = (from_block, &moved.block) {
            let was = self.src[unit.line..unit.content].chars().count();
            let body = shifted(&self.src[unit.content..unit.end], was, column);
            return self.value_offset(entry, unit, body, was);
        }
        let mut text = self.writer().block_entry(entry, &moved.inside, column)?;
        if let Some(trail) = &moved.trail {
            text.push(' ');
            text.push_str(trail);
        }
        Ok(text)
    }

    fn value_offset(
        &self,
        entry: &SyntaxNode,
        unit: &BlockUnit,
        body: String,
        was: usize,
    ) -> Result<String, EditError> {
        if entry.kind() != SyntaxKind::BLOCK_MAPPING_ENTRY {
            return Ok(body);
        }
        let Some((_, value)) = slot_of(entry, Slot::Value) else {
            return Ok(body);
        };
        let Some(first) = first_content(&value) else {
            return Ok(body);
        };
        let wanted = match value.kind() {
            SyntaxKind::BLOCK_SEQUENCE => self.layout.seq_indent(),
            SyntaxKind::BLOCK_MAPPING
            | SyntaxKind::ALIAS_NODE
            | SyntaxKind::FLOW_MAPPING
            | SyntaxKind::FLOW_SEQUENCE => self.layout.indent,

            SyntaxKind::SCALAR
                if !matches!(
                    first.kind(),
                    SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
                ) =>
            {
                self.layout.indent
            }
            _ => None,
        };
        let Some(wanted) = wanted else {
            return Ok(body);
        };

        let colon = entry
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| t.kind() == SyntaxKind::COLON);
        let Some(colon) = colon else {
            return Ok(body);
        };
        if start_of(&colon) < unit.content
            || end_of(&colon) > start_of(&first)
            || self.src[unit.content..start_of(&colon)].contains(['\n', '\r'])
            || !self.src[end_of(&colon)..start_of(&first)].contains(['\n', '\r'])
        {
            return Ok(body);
        }

        let mut below = next_token(&colon);
        while let Some(t) = below.as_ref().filter(|t| {
            t.kind().is_trivia() || !self.src[end_of(&colon)..start_of(t)].contains(['\n', '\r'])
        }) {
            below = next_token(t);
        }
        let at = below.map_or(start_of(&first), |t| start_of(&t).min(start_of(&first)));
        let Some(offset) = column(&self.src, at).checked_sub(was) else {
            return Ok(body);
        };
        if offset == wanted {
            return Ok(body);
        }

        let short = body.split(['\n', '\r']).skip(1).any(|line| {
            let text = line.trim_start_matches(' ');
            !text.is_empty() && (line.len() - text.len()) + wanted < offset
        });
        if short {
            return Err(EditError::unrepresentable(
                OPERATION,
                format!(
                    "the value of the entry {:?} cannot be placed {wanted} columns \
                 below its key: one of its lines is indented by less than the {} columns it \
                 would move left (move it without that width, or reindent it first)",
                    excerpt(entry),
                    offset - wanted
                ),
            ));
        }
        Ok(shifted(&body, offset, wanted))
    }

    fn flow_core(
        &self,
        entry: &SyntaxNode,
        moved: &Moved,
        from_block: bool,
        target: &Side,
    ) -> Result<(String, Option<String>), EditError> {
        if let (false, Some(unit)) = (from_block, &moved.flow) {
            return Ok((self.src[unit.core.clone()].to_string(), moved.trail.clone()));
        }

        let line = match self.flow(target).layout() {
            Layout::Lines(indent) => indent.chars().count(),
            Layout::Inline(_) => {
                let start = range_of(&target.node).start;
                self.blanks_after(line_start(&self.src, start))
            }
        };
        let written = self.writer().flow_entry(entry, &moved.inside, line)?;
        let trail = match (written.trail, &moved.trail) {
            (Some(_), Some(_)) => {
                return Err(EditError::unrepresentable(
                    OPERATION,
                    format!(
                        "the entry {:?} has two comments that would end the same line \
                     in flow style; remove one of them first",
                        excerpt(entry)
                    ),
                ));
            }
            (Some(trail), None) => Some(trail),
            (None, trail) => trail.clone(),
        };
        Ok((written.text, trail))
    }

    fn block_column(&self, target: &Side) -> Result<usize, EditError> {
        let witness = target
            .entries
            .get(1)
            .or(target.entries.first())
            .ok_or_else(|| layout("the collection has no entries"))?;
        let content =
            start_of(&first_content(witness).ok_or_else(|| layout("an entry has no content"))?);
        Ok(column(&self.src, content))
    }

    fn block_insert(
        &self,
        target: &Side,
        index: usize,
        lead: &[String],
        body: &str,
    ) -> Result<Vec<Patch>, EditError> {
        let nl = self.nl;
        let indent = " ".repeat(self.block_column(target)?);

        let mut lines = String::new();
        for comment in lead {
            lines.push_str(&indent);
            lines.push_str(comment);
            lines.push_str(nl);
        }
        lines.push_str(&indent);
        lines.push_str(body);

        let end = if ends_with_break(body) { "" } else { nl };

        let first = self.block_unit(&target.entries[0])?;
        if index == 0 && first.compact {
            if lead.is_empty() {
                return Ok(vec![Patch::insert(
                    first.content,
                    format!("{body}{end}{indent}"),
                )]);
            }

            let start = first.content - self.blanks_before(first.content);
            return Ok(vec![Patch::replace_range(
                start..first.content,
                format!("{nl}{lines}{end}{indent}"),
            )]);
        }
        if index < target.entries.len() {
            let unit = self.block_unit(&target.entries[index])?;
            if unit.compact {
                return Err(layout("an entry does not start its line"));
            }
            return Ok(vec![Patch::insert(
                unit.lead.start,
                format!("{lines}{end}"),
            )]);
        }
        let last = self.block_unit(&target.entries[target.entries.len() - 1])?;
        Ok(vec![match last.next {
            Some(next) => Patch::insert(next, format!("{lines}{end}")),

            None => {
                let mut text = format!("{nl}{lines}");
                if self.trim && ends_with_break(body) {
                    self.trimmed.set(true);
                    let len = if text.ends_with("\r\n") { 2 } else { 1 };
                    text.truncate(text.len() - len);
                }
                Patch::insert(self.src.len(), text)
            }
        }])
    }

    fn flow<'a>(&'a self, target: &'a Side) -> Flow<'a> {
        Flow {
            node: &target.node,
            kind: if target.mapping {
                flow::MAPPING
            } else {
                flow::SEQUENCE
            },
            src: &self.src,
            nl: self.nl,
            style: &self.style,
        }
    }

    fn flow_insert(
        &self,
        target: &Side,
        entry: &SyntaxNode,
        index: usize,
        lead: &[String],
        core: &str,
        trail: Option<&str>,
    ) -> Result<Vec<Patch>, EditError> {
        self.flow(target)
            .insert(index, core, lead, trail, &|why| match why {
                Refusal::NoLine => {
                    let what = if lead.is_empty() {
                        "trailing"
                    } else {
                        "leading"
                    };
                    EditError::unrepresentable(
                        OPERATION,
                        format!(
                            "the entry {:?} has a {what} comment, and the flow collection it \
                 moves to has no line of its own for it (its entries share lines)",
                            excerpt(entry)
                        ),
                    )
                }
                Refusal::Layout(what) => layout(what),
            })
    }
}

fn shifted(text: &str, was: usize, now: usize) -> String {
    if was == now || !text.contains(['\n', '\r']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text;
    let mut first = true;
    while !rest.is_empty() {
        let line_end = rest.find(['\n', '\r']).unwrap_or(rest.len());
        let (line, after) = rest.split_at(line_end);
        let line_break = break_len(after).unwrap_or(0);
        if first || line.is_empty() {
            out.push_str(line);
        } else {
            let body = line.trim_start_matches(' ');
            let indent = line.len() - body.len();
            out.push_str(&" ".repeat((indent + now).saturating_sub(was)));
            out.push_str(body);
        }
        out.push_str(&after[..line_break]);
        rest = &after[line_break..];
        first = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::SyntaxKind::*;

    fn nth(tree: &SyntaxTree, which: &str) -> SyntaxNode {
        let mapping = which.starts_with('m');
        let index: usize = which[1..].parse().expect("an index");
        tree.root()
            .descendants()
            .filter(|n| match n.kind() {
                BLOCK_MAPPING | FLOW_MAPPING => mapping,
                BLOCK_SEQUENCE | FLOW_SEQUENCE => !mapping,
                _ => false,
            })
            .nth(index)
            .expect("collection exists")
    }

    fn mv(source: &str, from: (&str, usize), to: (&str, usize)) -> Result<String, EditError> {
        let mut tree = crate::parse(source).expect("source parses");
        let (a, b) = (nth(&tree, from.0), nth(&tree, to.0));
        let mapping = from.0.starts_with('m');
        let len = entries_of(&b, mapping).len();
        match move_entry_to(&mut tree, &a, from.1, &b, to.1, &LayoutOptions::default()) {
            Ok(moved) => {
                for node in [&moved.source, &moved.target] {
                    assert!(
                        node.ancestors().any(|n| &n == tree.root()),
                        "returned node is live"
                    );
                }
                assert_eq!(moved.index, to.1);
                if a != b {
                    assert_eq!(
                        entries_of(&moved.target, mapping).len(),
                        len + 1,
                        "the target has one more entry"
                    );
                }
                let reparsed = crate::parse(&tree.emit()).expect("result parses");
                assert_eq!(
                    crate::debug::cst_string(&tree),
                    crate::debug::cst_string(&reparsed),
                    "edited tree has the parser's shape"
                );
                Ok(tree.emit())
            }
            Err(e) => {
                assert_eq!(tree.emit(), source, "a refused edit leaves the tree alone");
                Err(e)
            }
        }
    }

    #[track_caller]
    fn moved(source: &str, from: (&str, usize), to: (&str, usize), expected: &str) {
        assert_eq!(
            mv(source, from, to).as_deref(),
            Ok(expected),
            "{from:?} -> {to:?} on {source:?}"
        );
    }

    #[track_caller]
    fn refused(source: &str, from: (&str, usize), to: (&str, usize), reason: &str) {
        match mv(source, from, to) {
            Err(e) => assert!(e.to_string().contains(reason), "{e}"),
            Ok(text) => panic!("{source:?}: expected a refusal, got {text:?}"),
        }
    }

    const TWO: &str = "a:\n  x: 1\n  y: 2\nb:\n  z: 3\n";

    #[test]
    fn an_entry_moves_between_block_collections() {
        moved(
            TWO,
            ("m1", 0),
            ("m2", 0),
            "a:\n  y: 2\nb:\n  x: 1\n  z: 3\n",
        );
        moved(
            TWO,
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  x: 1\n",
        );
        moved(
            TWO,
            ("m1", 1),
            ("m2", 1),
            "a:\n  x: 1\nb:\n  z: 3\n  y: 2\n",
        );

        moved(TWO, ("m1", 1), ("m0", 0), "y: 2\na:\n  x: 1\nb:\n  z: 3\n");
        moved(
            TWO,
            ("m0", 1),
            ("m1", 0),
            "a:\n  b:\n    z: 3\n  x: 1\n  y: 2\n",
        );
        moved(
            TWO,
            ("m0", 0),
            ("m2", 1),
            "b:\n  z: 3\n  a:\n    x: 1\n    y: 2\n",
        );

        moved(
            "a:\n- 1\n- 2\nb:\n    - x\n",
            ("s0", 0),
            ("s1", 1),
            "a:\n- 2\nb:\n    - x\n    - 1\n",
        );

        let nested = "a:\n    x:\n        - 1\n        - k: |\n            text\n          l: 2\n    y: 2\nb: {}\nc: 1\n";
        moved(
            nested,
            ("m1", 0),
            ("m0", 3),
            "a:\n    y: 2\nb: {}\nc: 1\nx:\n    - 1\n    - k: |\n        text\n      l: 2\n",
        );
        moved(
            "x:\n- 1\n- k: v\n  l: 2\ny: 0\nb:\n      deep:\n            z: 0\n",
            ("m0", 0),
            ("m3", 1),
            "y: 0\nb:\n      deep:\n            z: 0\n            x:\n            - 1\n            - k: v\n              l: 2\n",
        );

        moved(
            "a:\n  x: one\n    two\n  y: [1,\n    2]\n  w: 0\nb:\n      z: 3\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  y: [1,\n    2]\n  w: 0\nb:\n      x: one\n        two\n      z: 3\n",
        );
        moved(
            "a:\n  x: one\n    two\n  y: [1,\n    2]\n  w: 0\nb:\n      z: 3\n",
            ("m1", 1),
            ("m2", 1),
            "a:\n  x: one\n    two\n  w: 0\nb:\n      z: 3\n      y: [1,\n        2]\n",
        );

        moved(
            "a:\n  ? x\n  : 1\n  &k y: !!str 2\nb:\n    z: 3\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  &k y: !!str 2\nb:\n    z: 3\n    ? x\n    : 1\n",
        );
    }

    #[test]
    fn the_entry_goes_above_the_comment_of_the_entry_it_comes_before() {
        moved(
            "a:\n  x: 1\n  y: 2\nb:\n\n  # detached\n\n  # about z\n  z: 3\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  y: 2\nb:\n\n  # detached\n\n  x: 1\n  # about z\n  z: 3\n",
        );

        moved(
            "a:\n  x: 1\n  y: 2\nb:\n  z: 3\n  # tail\nc: 0\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  x: 1\n  # tail\nc: 0\n",
        );
    }

    #[test]
    fn comments_travel_and_blank_lines_stay() {
        moved(
            "a:\n  # about x\n  # more\n  x: # key\n    # inner\n    k: 1 # k\n  y: 2 # two\nb:\n      z: 3\n",
            ("m1", 0),
            ("m3", 1),
            "a:\n  y: 2 # two\nb:\n      z: 3\n      # about x\n      # more\n      x: # key\n        # inner\n        k: 1 # k\n",
        );
        moved(
            "a:\n  # about x\n  x: 1 # one\n  y: 2\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  # about x\n  x: 1 # one\n",
        );

        moved(
            "a:\n  x: 1\n\n  # detached\n\n  y: 2\n\n  z: 3\nb:\n  w: 0\n",
            ("m1", 1),
            ("m2", 0),
            "a:\n  x: 1\n\n  # detached\n\n\n  z: 3\nb:\n  y: 2\n  w: 0\n",
        );

        moved(
            "a:\n  x:\n    k: 1\n    # indented\n  y: 2\nb:\n  w: 0\n",
            ("m1", 0),
            ("m3", 0),
            "a:\n    # indented\n  y: 2\nb:\n  x:\n    k: 1\n  w: 0\n",
        );
    }

    #[test]
    fn the_source_collapses_when_it_becomes_empty() {
        let one = "a:\n  x: 1\nb:\n  z: 3\n";
        moved(one, ("m1", 0), ("m2", 1), "a: {}\nb:\n  z: 3\n  x: 1\n");
        moved(one, ("m1", 0), ("m0", 1), "a: {}\nx: 1\nb:\n  z: 3\n");
        moved(
            "a:\n  - x\nb:\n  - y\n",
            ("s0", 0),
            ("s1", 0),
            "a: []\nb:\n  - x\n  - y\n",
        );

        moved(
            "a:\n  # about x\n  x: 1 # one\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 1),
            "a: {}\nb:\n  z: 3\n  # about x\n  x: 1 # one\n",
        );

        moved(
            "a: # c\n  x: 1\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 1),
            "a: # c\n  {}\nb:\n  z: 3\n  x: 1\n",
        );
        moved(
            "a:\n  # detached\n\n  # about x\n  x: 1\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  # detached\n\n  {}\nb:\n  # about x\n  x: 1\n  z: 3\n",
        );

        moved(
            "- a: 1\n- c: 3\n",
            ("m0", 0),
            ("m1", 1),
            "- {}\n- c: 3\n  a: 1\n",
        );
        moved(
            "a: 1\n---\nc: 3\n",
            ("m0", 0),
            ("m1", 0),
            "{}\n---\na: 1\nc: 3\n",
        );
        moved(
            "a: {x: 1}\nb: {}\n",
            ("m1", 0),
            ("m2", 0),
            "a: {}\nb: {x: 1}\n",
        );
        moved(
            "a: [\n  x,\n]\nb: [y]\n",
            ("s0", 0),
            ("s1", 1),
            "a: []\nb: [y, x]\n",
        );
    }

    #[test]
    fn compact_collections() {
        moved(
            "- a: 1\n  b: 2\n- c: 3\n",
            ("m0", 0),
            ("m1", 0),
            "- b: 2\n- a: 1\n  c: 3\n",
        );
        moved(
            "- a: 1\n\n  b: 2\n- c: 3\n",
            ("m0", 0),
            ("m1", 1),
            "- b: 2\n- c: 3\n  a: 1\n",
        );
        moved(
            "- - a\n  - b\n- - c\n",
            ("s1", 0),
            ("s2", 0),
            "- - b\n- - a\n  - c\n",
        );

        moved(
            "- a: 1\n  # about b\n  b: 2\n- c: 3\n",
            ("m0", 0),
            ("m1", 1),
            "-\n  # about b\n  b: 2\n- c: 3\n  a: 1\n",
        );
        moved(
            "- a: 1\n\n  # detached\n\n  b: 2\n- c: 3\n",
            ("m0", 0),
            ("m1", 1),
            "-\n\n  # detached\n\n  b: 2\n- c: 3\n  a: 1\n",
        );

        moved(
            "a:\n  # about x\n  x: 1\n  y: 2\nb:\n  - c: 3\n    d: 4\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  y: 2\nb:\n  -\n    # about x\n    x: 1\n    c: 3\n    d: 4\n",
        );

        moved(
            "- a: 1\n  b: 2\n- # about c\n  c: 3\n",
            ("m1", 0),
            ("m0", 0),
            "- c: 3\n  a: 1\n  b: 2\n- # about c\n  {}\n",
        );
    }

    #[test]
    fn block_scalars_keep_their_shape() {
        moved(
            "k: |2\n   indented\n  text\nz:\n      deep: 1\n",
            ("m0", 0),
            ("m1", 0),
            "z:\n      k: |2\n         indented\n        text\n      deep: 1\n",
        );
        moved(
            "z:\n      deep: 1\n      k: |2\n         indented\n        text\ny: 0\n",
            ("m1", 1),
            ("m0", 0),
            "k: |2\n   indented\n  text\nz:\n      deep: 1\ny: 0\n",
        );
        moved(
            "- a\n- >1-\n   x\n\n  y\n-\n    - b\n",
            ("s0", 1),
            ("s1", 1),
            "- a\n-\n    - b\n    - >1-\n       x\n\n      y\n",
        );

        moved(
            "a:\n  k: |+\n    t\n\n  l: 1\nb:\n    z: 0\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  l: 1\nb:\n    z: 0\n    k: |+\n      t\n\n",
        );
        moved(
            "a:\n  k: |\n    t\n     \n    u\n  l: 1\nb:\n      z: 0\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  l: 1\nb:\n      k: |\n        t\n         \n        u\n      z: 0\n",
        );

        moved(
            "a:\n  k: |\n    t\n  l: 1\nb:\n  y: 0\n\nc: 0\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  l: 1\nb:\n  y: 0\n  k: |\n    t\n\nc: 0\n",
        );
        refused(
            "a:\n  k: |+\n    t\n  l: 1\nb:\n  y: 0\n\nc: 0\n",
            ("m1", 0),
            ("m2", 1),
            "the scalar",
        );
    }

    #[test]
    fn flow_into_flow() {
        moved(
            "a: [1, 2, 3]\nb: [x, y]\n",
            ("s0", 1),
            ("s1", 1),
            "a: [1, 3]\nb: [x, 2, y]\n",
        );
        moved(
            "a: [1,2]\nb: [x,y]\n",
            ("s0", 1),
            ("s1", 2),
            "a: [1]\nb: [x,y,2]\n",
        );
        moved(
            "a: [ 1, 2 ]\nb: [ x ]\n",
            ("s0", 0),
            ("s1", 0),
            "a: [ 2 ]\nb: [ 1, x ]\n",
        );

        moved(
            "a: {}\nb: [x, y]\nc: []\n",
            ("s0", 0),
            ("s1", 0),
            "a: {}\nb: [y]\nc: [x]\n",
        );
        moved(
            "a: { x: 1, y: 2 }\nb: {}\n",
            ("m1", 0),
            ("m2", 0),
            "a: { y: 2 }\nb: { x: 1 }\n",
        );

        let lines = "a: {\n  x: 1, # one\n  # about y\n  y: 2, # two\n}\n";
        moved(
            &format!("{lines}b: {{\n  z: 3,\n}}\n"),
            ("m1", 1),
            ("m2", 0),
            "a: {\n  x: 1, # one\n}\nb: {\n  # about y\n  y: 2, # two\n  z: 3,\n}\n",
        );
        moved(
            &format!("{lines}b: {{\n  z: 3\n}}\n"),
            ("m1", 1),
            ("m2", 1),
            "a: {\n  x: 1, # one\n}\nb: {\n  z: 3,\n  # about y\n  y: 2 # two\n}\n",
        );
        moved(
            &format!("{lines}b: {{\n  z: 3, # three\n}}\n"),
            ("m1", 0),
            ("m2", 1),
            "a: {\n  # about y\n  y: 2, # two\n}\nb: {\n  z: 3, # three\n  x: 1, # one\n}\n",
        );

        moved(
            "a: [\n  x,\n  # about y\n  y # why\n]\nb: [\n  z\n]\n",
            ("s0", 1),
            ("s1", 0),
            "a: [\n  x\n]\nb: [\n  # about y\n  y, # why\n  z\n]\n",
        );

        moved(
            "a: [k: 1]\nb: {x: 2}\n",
            ("m2", 0),
            ("m1", 1),
            "a: [{k: 1, x: 2}]\nb: {}\n",
        );

        moved(
            "{a: {x: 1, y: 2}, b: 3}\n",
            ("m1", 0),
            ("m0", 0),
            "{x: 1, a: {y: 2}, b: 3}\n",
        );
        moved(
            "{a: {x: 1, y: 2}, b: 3}\n",
            ("m0", 1),
            ("m1", 2),
            "{a: {x: 1, y: 2, b: 3}}\n",
        );

        refused(
            &format!("{lines}b: {{z: 3}}\n"),
            ("m1", 1),
            ("m2", 0),
            "has a leading comment, and the flow collection it moves to has no line of its own",
        );
        refused(
            &format!("{lines}b: {{}}\n"),
            ("m1", 0),
            ("m2", 0),
            "has a trailing comment",
        );
    }

    #[test]
    fn block_into_flow_and_flow_into_block() {
        moved(
            "a:\n    x:\n        - 1\n        - k: |\n            text\n          l: 2\n    y: 2\nb: {}\nc: 1\n",
            ("m1", 0),
            ("m3", 0),
            "a:\n    y: 2\nb: {x: [1, {k: \"text\\n\", l: 2}]}\nc: 1\n",
        );
        moved(
            "a: [1, 2, 3]\nb:\n  - x\n  - y\n",
            ("s1", 1),
            ("s0", 3),
            "a: [1, 2, 3, y]\nb:\n  - x\n",
        );
        moved(
            "a: [1,2]\nb:\n  - x: 1\n",
            ("s1", 0),
            ("s0", 0),
            "a: [{x: 1},1,2]\nb: []\n",
        );

        moved(
            "a: [1]\nb:\n  -\n  - y\n",
            ("s1", 0),
            ("s0", 1),
            "a: [1, null]\nb:\n  - y\n",
        );

        moved(
            "a: [1, 2, 3]\nb:\n  - x\n  - y\n",
            ("s0", 1),
            ("s1", 1),
            "a: [1, 3]\nb:\n  - x\n  - 2\n  - y\n",
        );
        moved(
            "a: {x: [1, {k: v}], y: 2}\nb:\n    z: 3\n",
            ("m1", 0),
            ("m3", 0),
            "a: {y: 2}\nb:\n    x: [1, {k: v}]\n    z: 3\n",
        );

        moved(
            "a: {x, y: 2}\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 1),
            "a: {y: 2}\nb:\n  z: 3\n  ? x\n",
        );
        moved(
            "a: [k: 1, 2]\nb:\n  - z\n",
            ("s0", 0),
            ("s1", 0),
            "a: [2]\nb:\n  - {k: 1}\n  - z\n",
        );

        moved(
            "a: {x: 1, y: 2}\nb:\n  - c: 3\n",
            ("m1", 0),
            ("m2", 0),
            "a: {y: 2}\nb:\n  - x: 1\n    c: 3\n",
        );
    }

    #[test]
    fn comments_across_styles() {
        moved(
            "a:\n  # about x\n  x: 1 # one\n  y: 2\nb: {\n  z: 3,\n}\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb: {\n  z: 3,\n  # about x\n  x: 1, # one\n}\n",
        );

        moved(
            "a:\n  x: # key\n    v\n  y: 2\nb: {\n  z: 3\n}\n",
            ("m1", 0),
            ("m2", 0),
            "a:\n  y: 2\nb: {\n  x: v, # key\n  z: 3\n}\n",
        );
        moved(
            "a:\n  x: | # header\n    t\n  y: 2\nb: {\n  z: 3\n}\n",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb: {\n  z: 3,\n  x: \"t\\n\" # header\n}\n",
        );

        moved(
            "a: {\n  # about x\n  x: 1, # one\n  y: 2\n}\nb:\n    z: 3\n",
            ("m1", 0),
            ("m2", 0),
            "a: {\n  y: 2\n}\nb:\n    # about x\n    x: 1 # one\n    z: 3\n",
        );

        refused(
            "a:\n  # about x\n  x: 1\n  y: 2\nb: {z: 3}\n",
            ("m1", 0),
            ("m2", 0),
            "has a leading comment, and the flow collection it moves to has no line of its own",
        );
        refused(
            "a:\n  x: 1 # one\n  y: 2\nb: [k: 1]\n",
            ("m1", 0),
            ("m2", 0),
            "has a trailing comment",
        );
        refused(
            "a:\n  ? x # c\n  : 1\n  y: 2\nb: {\n  z: 3\n}\n",
            ("m1", 0),
            ("m2", 0),
            "where flow style has no place for it",
        );
        refused(
            "a:\n  x: # key\n    v # value\n  y: 2\nb: {\n  z: 3\n}\n",
            ("m1", 0),
            ("m2", 0),
            "two comments that would end the same line",
        );
        refused(
            "a: {\n  x: # c\n    1,\n  y: 2\n}\nb:\n  z: 3\n",
            ("m1", 0),
            ("m2", 0),
            "where block style has no place for it",
        );
    }

    #[test]
    fn across_documents_and_line_ends() {
        moved(
            "a: 1\n---\nb: 2\nc: 3\n",
            ("m1", 0),
            ("m0", 0),
            "b: 2\na: 1\n---\nc: 3\n",
        );
        moved(
            "- a\n- b\n--- # two\n- c\n",
            ("s0", 1),
            ("s1", 1),
            "- a\n--- # two\n- c\n- b\n",
        );

        moved(
            "a:\n  x: 'q: 1'\n  y:\n    - 1\n--- \nb: { k: \"v: 1\", l: [ 1 ] }\n",
            ("m1", 1),
            ("m3", 0),
            "a:\n  x: 'q: 1'\n--- \nb: { y: [ 1 ], k: \"v: 1\", l: [ 1 ] }\n",
        );

        moved(
            "a:\n  x: 1\n  y: 2\nb:\n  z: 3",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  x: 1",
        );
        moved(
            "a:\n  x: 1\n  y: 2\nb:\n  z: 3",
            ("m2", 0),
            ("m1", 0),
            "a:\n  z: 3\n  x: 1\n  y: 2\nb: {}",
        );
        moved(
            "a:\n  x: 1\n  y: 2\nb:\n  w: 0\n  z: 3",
            ("m2", 1),
            ("m1", 2),
            "a:\n  x: 1\n  y: 2\n  z: 3\nb:\n  w: 0",
        );

        moved(
            "a:\n  k: |\n    t\n  y: 2\nb:\n  z: 3",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  k: |\n    t",
        );
        moved(
            "a:\n  y: 2\nb:\n  k: |\n    t\n  z: 3",
            ("m2", 1),
            ("m1", 0),
            "a:\n  z: 3\n  y: 2\nb:\n  k: |\n    t",
        );
        moved(
            "a:\r\n  k: |\r\n    t\r\n  y: 2\r\nb:\r\n  z: 3",
            ("m1", 0),
            ("m2", 1),
            "a:\r\n  y: 2\r\nb:\r\n  z: 3\r\n  k: |\r\n    t",
        );

        moved(
            "a:\n  k: |+\n    t\n\n  y: 2\nb:\n  z: 3",
            ("m1", 0),
            ("m2", 1),
            "a:\n  y: 2\nb:\n  z: 3\n  k: |+\n    t\n\n",
        );

        moved(
            "a:\r\n  x: 1\r\n  y: 2\r\nb:\r\n  z: 3\r\n",
            ("m1", 0),
            ("m2", 0),
            "a:\r\n  y: 2\r\nb:\r\n  x: 1\r\n  z: 3\r\n",
        );
        moved(
            "a:\r\n  # c\r\n  x: 1\r\n  y: 2\r\nb: {\r\n  z: 3\r\n}\r\n",
            ("m1", 0),
            ("m2", 1),
            "a:\r\n  y: 2\r\nb: {\r\n  z: 3,\r\n  # c\r\n  x: 1\r\n}\r\n",
        );
    }

    #[test]
    fn references_are_not_checked() {
        moved(
            "a:\n  x: &r 1\nb:\n  y: *r\n  z: 0\n",
            ("m2", 0),
            ("m1", 0),
            "a:\n  y: *r\n  x: &r 1\nb:\n  z: 0\n",
        );
        moved(
            "a: &r 1\nb: *r\n---\nc: 0\n",
            ("m0", 0),
            ("m1", 1),
            "b: *r\n---\nc: 0\na: &r 1\n",
        );
        moved(
            "- *nope\n- x\n- [*nope, {k: *other}]\n",
            ("s0", 0),
            ("s1", 2),
            "- x\n- [*nope, {k: *other}, *nope]\n",
        );
        moved(
            "a: &x\n  b: *x\n  c: 1\nd: {}\n",
            ("m1", 0),
            ("m2", 0),
            "a: &x\n  c: 1\nd: {b: *x}\n",
        );
    }

    #[test]
    fn a_key_the_target_has_is_refused() {
        let twice = "a:\n  x: 1\n  y: 2\nb:\n  z: 0\n  x: 3\n";
        assert!(matches!(
            mv(twice, ("m1", 0), ("m2", 0)),
            Err(EditError::KeyExists(_))
        ));
        assert_eq!(
            mv(twice, ("m1", 0), ("m2", 0)).unwrap_err().to_string(),
            "key \"x\" already exists at $[1]"
        );

        assert!(matches!(
            mv("a: {1: a}\nb: {0x1: b}\n", ("m1", 0), ("m2", 0)),
            Err(EditError::KeyExists(_))
        ));
        assert!(matches!(
            mv("a: {&k x: a}\nb: {x: b}\n", ("m1", 0), ("m2", 1)),
            Err(EditError::KeyExists(_))
        ));
        moved(
            "a: {1: a}\nb: {'1': b}\n",
            ("m1", 0),
            ("m2", 0),
            "a: {}\nb: {1: a, '1': b}\n",
        );

        moved(
            "a:\n  x: 1\nb:\n  z: 0\n  z: 1\n",
            ("m1", 0),
            ("m2", 1),
            "a: {}\nb:\n  z: 0\n  x: 1\n  z: 1\n",
        );

        refused(
            "a:\n  x: 1\nb:\n  99999999999999999999: 0\n",
            ("m1", 0),
            ("m2", 0),
            "cannot be decoded",
        );
    }

    #[test]
    fn into_itself_and_wrong_input() {
        refused(TWO, ("m0", 0), ("m1", 0), "inside the entry that moves");
        refused(
            "a:\n  x:\n    - k: 1\nb: 2\n",
            ("m0", 0),
            ("m2", 0),
            "an entry cannot be moved into its own value",
        );
        refused(
            "- [a, [b]]\n- c\n",
            ("s0", 0),
            ("s2", 0),
            "inside the entry that moves",
        );

        moved(
            "- [a, [b]]\n- c\n",
            ("s2", 0),
            ("s0", 2),
            "- [a, []]\n- c\n- b\n",
        );

        moved(
            "a: 1\nb: 2\nc: 3\n",
            ("m0", 0),
            ("m0", 2),
            "b: 2\nc: 3\na: 1\n",
        );
        assert_eq!(
            mv("a: 1\nb: 2\n", ("m0", 0), ("m0", 2)),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                2,
                2
            )))
        );

        let out_of_range = |path: Vec<crate::SegBuf>, index, len| {
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                path, index, len,
            )))
        };
        assert_eq!(
            mv(TWO, ("m1", 2), ("m2", 0)),
            out_of_range(vec![crate::SegBuf::Index(0)], 2, 2)
        );
        assert_eq!(
            mv(TWO, ("m1", 0), ("m2", 2)),
            out_of_range(vec![crate::SegBuf::Index(1)], 2, 1)
        );
        assert_eq!(
            mv("a: {}\nb: {x: 1}\n", ("m1", 0), ("m2", 0)),
            out_of_range(vec![crate::SegBuf::Index(0)], 0, 0)
        );

        let mut tree = crate::parse("a:\n  x: 1\nb:\n  - y\n").unwrap();
        let (map, seq) = (nth(&tree, "m1"), nth(&tree, "s0"));
        let err =
            move_entry_to(&mut tree, &map, 0, &seq, 0, &LayoutOptions::default()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "$[1]: expected a mapping, found a sequence"
        );
        assert!(matches!(
            move_entry_to(&mut tree, &seq, 0, &map, 0, &LayoutOptions::default()),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Mapping,
                ..
            }))
        ));
        let scalar = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SCALAR)
            .unwrap();
        assert!(matches!(
            move_entry_to(&mut tree, &scalar, 0, &map, 0, &LayoutOptions::default()),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Scalar,
                ..
            }))
        ));
        assert!(matches!(
            move_entry_to(&mut tree, &map, 0, &scalar, 0, &LayoutOptions::default()),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Scalar,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "a:\n  x: 1\nb:\n  - y\n");

        let mut tree = crate::parse(TWO).unwrap();
        let (a, b) = (nth(&tree, "m1"), nth(&tree, "m2"));
        let first = move_entry_to(&mut tree, &a, 0, &b, 0, &LayoutOptions::default()).unwrap();
        assert_ne!(first.target, b);
        move_entry_to(&mut tree, &b, 0, &a, 0, &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), TWO);

        let mut recovered = crate::parse_recover("a:\n  x: 1\nb:\n  z: [\n").0;
        let (a, b) = (nth(&recovered, "m1"), nth(&recovered, "m2"));
        let before = crate::parse_recover(&recovered.emit()).1.len();
        let moved = move_entry_to(&mut recovered, &a, 0, &b, 0, &LayoutOptions::default());
        let after = crate::parse_recover(&recovered.emit()).1.len();
        assert!(after <= before, "{moved:?}");
    }

    #[test]
    fn there_and_back() {
        for (source, from, to) in [
            (TWO, ("m1", 0), ("m2", 0)),
            (TWO, ("m1", 1), ("m2", 1)),
            (
                "a:\n  # about x\n  x: # key\n    - |\n      t\n  y: 2 # two\n\nb:\n      z: 3\n",
                ("m1", 0),
                ("m2", 0),
            ),
            ("a: [1, 2, 3]\nb: [x]\n", ("s0", 1), ("s1", 1)),
            (
                "a: {\n  x: 1, # one\n  y: 2,\n}\nb: {\n  z: 3,\n}\n",
                ("m1", 0),
                ("m2", 0),
            ),
        ] {
            let there = mv(source, from, to).unwrap_or_else(|e| panic!("{source:?}: {e}"));
            assert_ne!(there, source);
            assert_eq!(
                mv(&there, (to.0, to.1), (from.0, from.1)).as_deref(),
                Ok(source),
                "{source:?} -> {there:?}"
            );
        }
    }
}
