use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::Range;

use rowan::{NodeOrToken, WalkEvent};

use crate::SyntaxTree;
use crate::Value;
use crate::ast::{AstNode, Node, Scalar};
use crate::layout::Widths;
use crate::quoting;
use crate::quoting::ScalarText;
use crate::quoting::{as_yaml_1_1_bool, is_yaml_1_1_octal, is_yaml_1_1_sexagesimal};
use crate::syntax::tree_utils::{
    contains_block_scalar, is_block_entry, is_key_position, next_token, prev_token,
};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use crate::value::decode::untagged_scalar;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FixReport {
    pub changed: usize,

    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skipped {
    pub range: Range<usize>,

    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    Unparseable,

    Unverified,

    MultiLine,

    ImplicitKey,

    ScalarContent,

    BlockScalar,

    ColumnZero,

    MergeKey,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SkipReason::Unparseable => "the document does not parse",
            SkipReason::Unverified => {
                "the rewrite would not parse or would change the document's meaning"
            }
            SkipReason::MultiLine => "the scalar spans several lines",
            SkipReason::ImplicitKey => {
                "the key's ':' is on a later line or has no space after it, \
                 which only a quoted key permits"
            }
            SkipReason::ScalarContent => "the trailing whitespace is scalar content",
            SkipReason::BlockScalar => "a collection holding a block scalar keeps its indentation",
            SkipReason::ColumnZero => {
                "at column 0 the line would be a document marker, \
                 so its collection keeps its column"
            }
            SkipReason::MergeKey => {
                "a plain '<<' key is a merge key to a YAML 1.1 reader; \
                 quote it by hand if it is meant as a string"
            }
        })
    }
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bytes {}..{}: {}",
            self.range.start, self.range.end, self.reason
        )
    }
}

#[derive(Clone, Copy)]
enum Keep {
    Meaning,

    Structure,
}

struct Rewrite {
    at: Range<usize>,
    with: String,

    unit: usize,
}

struct Fix {
    source: String,
    base: SyntaxTree,
    rewrites: Vec<Rewrite>,
    skipped: Vec<Skipped>,
    next_unit: usize,
}

impl Fix {
    fn begin(tree: &SyntaxTree) -> Result<Fix, FixReport> {
        let source = tree.emit();
        match crate::parse(&source) {
            Ok(base) => Ok(Fix {
                source,
                base,
                rewrites: Vec::new(),
                skipped: Vec::new(),
                next_unit: 0,
            }),
            Err(_) => Err(FixReport {
                changed: 0,
                skipped: vec![Skipped {
                    range: 0..source.len(),
                    reason: SkipReason::Unparseable,
                }],
            }),
        }
    }

    fn tokens(&self) -> Vec<SyntaxToken> {
        self.base
            .root()
            .preorder_with_tokens()
            .filter_map(|ev| match ev {
                WalkEvent::Enter(NodeOrToken::Token(t)) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn unit(&mut self) -> usize {
        self.next_unit += 1;
        self.next_unit - 1
    }

    fn rewrite(&mut self, at: Range<usize>, with: impl Into<String>) {
        let unit = self.unit();
        self.rewrite_in(unit, at, with);
    }

    fn rewrite_in(&mut self, unit: usize, at: Range<usize>, with: impl Into<String>) {
        self.rewrites.push(Rewrite {
            at,
            with: with.into(),
            unit,
        });
    }

    fn skip(&mut self, range: Range<usize>, reason: SkipReason) {
        self.skipped.push(Skipped { range, reason });
    }

    fn finish(mut self, tree: &mut SyntaxTree, keep: Keep) -> FixReport {
        self.rewrites.sort_by_key(|r| (r.at.start, r.at.end));
        let mut changed = 0;
        let mut unverified = Vec::new();
        if !self.rewrites.is_empty() {
            let skipped = &mut unverified;
            let want = signature(self.base.root(), keep);
            let check = |plan: &[&Rewrite]| -> Option<SyntaxTree> {
                let text = render(&self.source, plan)?;
                let parsed = crate::parse(&text).ok()?;
                (signature(parsed.root(), keep) == want).then_some(parsed)
            };

            let all: Vec<&Rewrite> = self.rewrites.iter().collect();
            if let Some(parsed) = check(&all) {
                changed = all.len();
                *tree = parsed;
            } else {
                let mut slot: HashMap<usize, usize> = HashMap::new();
                let mut units: Vec<Vec<&Rewrite>> = Vec::new();
                for r in &self.rewrites {
                    let i = *slot.entry(r.unit).or_insert(units.len());
                    if i == units.len() {
                        units.push(Vec::new());
                    }
                    units[i].push(r);
                }

                let mut accepted: Vec<&Rewrite> = Vec::new();
                let mut result = None;
                let mut pending = Vec::new();
                pending.push(0..units.len());
                while let Some(run) = pending.pop() {
                    let passed = if run.len() == units.len() {
                        None
                    } else {
                        let mut plan = accepted.clone();
                        plan.extend(units[run.clone()].iter().flatten());
                        plan.sort_by_key(|r| (r.at.start, r.at.end));
                        check(&plan).map(|parsed| (plan, parsed))
                    };
                    match passed {
                        Some((plan, parsed)) => {
                            accepted = plan;
                            result = Some(parsed);
                        }
                        None if run.len() == 1 => {
                            let unit = &units[run.start];
                            let range = unit.iter().fold(unit[0].at.clone(), |acc, r| {
                                acc.start.min(r.at.start)..acc.end.max(r.at.end)
                            });
                            skipped.push(Skipped {
                                range,
                                reason: SkipReason::Unverified,
                            });
                        }
                        None => {
                            let mid = run.start + run.len() / 2;
                            pending.push(mid..run.end);
                            pending.push(run.start..mid);
                        }
                    }
                }
                if let Some(parsed) = result {
                    changed = accepted.len();
                    *tree = parsed;
                }
            }
        }
        let mut skipped = self.skipped;
        skipped.append(&mut unverified);
        skipped.sort_by_key(|s| (s.range.start, s.range.end));
        FixReport { changed, skipped }
    }
}

fn render(source: &str, plan: &[&Rewrite]) -> Option<String> {
    let edits = plan.iter().map(|r| (r.at.clone(), r.with.as_str()));
    itocore::commit::apply_splices(source, edits)
        .ok()
        .map(|(text, _)| text)
}

fn signature(root: &SyntaxNode, keep: Keep) -> String {
    use fmt::Write;
    let mut out = String::new();
    for ev in root.preorder_with_tokens() {
        match ev {
            WalkEvent::Enter(NodeOrToken::Node(n)) => {
                let _ = write!(out, "{:?}(", n.kind());
            }
            WalkEvent::Leave(NodeOrToken::Node(_)) => out.push(')'),
            WalkEvent::Enter(NodeOrToken::Token(t)) => {
                let kind = t.kind();
                if kind.is_trivia() {
                    continue;
                }
                if !is_scalar_token(kind) {
                    let text = t.text().trim_end_matches([' ', '\t']);
                    let _ = write!(out, "{kind:?}{text:?} ");
                    continue;
                }
                match keep {
                    Keep::Structure => out.push_str("scalar "),
                    Keep::Meaning => {
                        match t
                            .parent()
                            .and_then(Scalar::cast)
                            .map(|s| untagged_scalar(&s))
                        {
                            Some(Ok(value)) => {
                                let _ = write!(out, "{value:?} ");
                            }
                            _ => {
                                let _ = write!(out, "raw{:?} ", t.text());
                            }
                        }
                    }
                }
            }
            WalkEvent::Leave(NodeOrToken::Token(_)) => {}
        }
    }
    out
}

fn is_scalar_token(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::PLAIN_SCALAR
            | SyntaxKind::SINGLE_QUOTED_SCALAR
            | SyntaxKind::DOUBLE_QUOTED_SCALAR
            | SyntaxKind::LITERAL_SCALAR
            | SyntaxKind::FOLDED_SCALAR
    )
}

fn range_of(t: &SyntaxToken) -> Range<usize> {
    let r = t.text_range();
    r.start().into()..r.end().into()
}

fn node_range(n: &SyntaxNode) -> Range<usize> {
    let r = n.text_range();
    r.start().into()..r.end().into()
}

fn scalar_of(t: &SyntaxToken) -> Option<Scalar> {
    let parent = t.parent()?;
    (parent.kind() == SyntaxKind::SCALAR)
        .then(|| Scalar::cast(parent))
        .flatten()
}

fn implicit_plain_scalar(t: &SyntaxToken) -> Option<Scalar> {
    if t.kind() != SyntaxKind::PLAIN_SCALAR {
        return None;
    }
    scalar_of(t).filter(|scalar| Node::Scalar(scalar.clone()).tag().is_none())
}

pub fn yaml11_bool_to_yaml12(tree: &mut SyntaxTree) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        if implicit_plain_scalar(&t).is_none() {
            continue;
        }
        let Some(b) = as_yaml_1_1_bool(t.text()) else {
            continue;
        };
        if t.parent().is_some_and(|scalar| is_key_position(&scalar)) {
            fix.rewrite(range_of(&t), format!("'{}'", t.text()));
        } else {
            fix.rewrite(range_of(&t), if b { "true" } else { "false" });
        }
    }
    fix.finish(tree, Keep::Structure)
}

pub fn yaml11_octal_to_quoted(tree: &mut SyntaxTree) -> FixReport {
    quote_matching_plain_scalars(tree, is_yaml_1_1_octal)
}

pub fn yaml11_sexagesimal_to_quoted(tree: &mut SyntaxTree) -> FixReport {
    quote_matching_plain_scalars(tree, is_yaml_1_1_sexagesimal)
}

pub fn yaml11_bool_to_quoted(tree: &mut SyntaxTree) -> FixReport {
    quote_matching_plain_scalars(tree, |s| as_yaml_1_1_bool(s).is_some())
}

fn quote_matching_plain_scalars(tree: &mut SyntaxTree, pred: fn(&str) -> bool) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        if implicit_plain_scalar(&t).is_none() || !pred(t.text()) {
            continue;
        }
        single_quote_in_place(&mut fix, &t, t.text());
    }
    fix.finish(tree, Keep::Structure)
}

fn single_quote_in_place(fix: &mut Fix, t: &SyntaxToken, text: &str) {
    match quoting::as_single_quoted(text) {
        Some(quoted) => fix.rewrite(range_of(t), quoted),
        None => fix.skip(range_of(t), SkipReason::Unverified),
    }
}

pub fn yaml11_hazards_to_quoted(tree: &mut SyntaxTree) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        let Some(scalar) = implicit_plain_scalar(&t) else {
            continue;
        };

        let Ok(Value::String(decoded)) = untagged_scalar(&scalar) else {
            continue;
        };
        if !quoting::is_yaml_1_1_hazard(&decoded) {
            continue;
        }
        if decoded == "<<" && is_key_position(scalar.syntax()) {
            fix.skip(range_of(&t), SkipReason::MergeKey);
            continue;
        }
        if t.text().contains(['\n', '\r']) {
            fix.skip(range_of(&t), SkipReason::MultiLine);
            continue;
        }
        single_quote_in_place(&mut fix, &t, &decoded);
    }
    fix.finish(tree, Keep::Meaning)
}

pub fn trim_trailing_whitespace(tree: &mut SyntaxTree) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        let kind = t.kind();

        if !(is_scalar_token(kind)
            || matches!(
                kind,
                SyntaxKind::WHITESPACE | SyntaxKind::COMMENT | SyntaxKind::DIRECTIVE
            ))
        {
            continue;
        }
        let start = range_of(&t).start;
        let text = t.text();
        let is_block = kind.is_block_scalar();

        let header_end = text.find(['\n', '\r']).unwrap_or(text.len());

        let ends_block = kind == SyntaxKind::WHITESPACE && follows_block_scalar(&t);
        for mut run in trailing_runs(&fix.source, start, text) {
            if ends_block || (is_block && run.start - start > header_end) {
                fix.skip(run, SkipReason::ScalarContent);
                continue;
            }
            if kind == SyntaxKind::DOUBLE_QUOTED_SCALAR {
                let before = &fix.source[start..run.start];
                let backslashes = before.len() - before.trim_end_matches('\\').len();
                if backslashes % 2 == 1 {
                    let escaped = run.start..run.start + 1;
                    run.start += 1;
                    if run.is_empty() {
                        fix.skip(escaped, SkipReason::ScalarContent);
                        continue;
                    }
                }
            }
            fix.rewrite(run, "");
        }
    }
    fix.finish(tree, Keep::Meaning)
}

fn follows_block_scalar(t: &SyntaxToken) -> bool {
    let starts_line = match prev_token(t) {
        Some(p) => p.text().ends_with(['\n', '\r']),
        None => false,
    };
    let mut cur = prev_token(t);
    while let Some(prev) = cur {
        match prev.kind() {
            SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE => {}
            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR => return starts_line,
            _ => return false,
        }
        cur = prev_token(&prev);
    }
    false
}

fn trailing_runs(source: &str, start: usize, text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !matches!(bytes[i], b' ' | b'\t') {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let after = source.as_bytes().get(start + i);
        if matches!(after, None | Some(b'\n' | b'\r')) {
            runs.push(start + run_start..start + i);
        }
    }
    runs
}

pub fn reindent(tree: &mut SyntaxTree) -> FixReport {
    reindent_laid_out(tree, Widths::SAMPLED)
}

pub fn reindent_with(
    tree: &mut SyntaxTree,
    layout: &crate::LayoutOptions,
) -> Result<FixReport, crate::LayoutError> {
    Ok(reindent_laid_out(tree, layout.checked()?))
}

fn reindent_laid_out(tree: &mut SyntaxTree, layout: Widths) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    let root = fix.base.root().clone();
    Reindent::plan(&root, &mut fix, layout);
    fix.finish(tree, Keep::Meaning)
}

struct Block {
    cur: usize,

    target: usize,

    unit: usize,
}

struct Line {
    start: usize,

    indent: usize,

    blank: bool,

    marker: bool,
}

struct Reindent {
    lines: Vec<Line>,
    blocks: Vec<Block>,

    entry_starts: HashMap<usize, usize>,

    owner: Vec<Option<usize>>,

    collapses: BTreeMap<usize, usize>,

    property_lines: HashMap<usize, usize>,

    comment: Vec<bool>,
}

impl Reindent {
    fn plan(root: &SyntaxNode, fix: &mut Fix, layout: Widths) {
        let indent = layout.indent.unwrap_or(2);
        let seq_indent = layout.seq_indent();
        let mut this = Reindent {
            lines: lines_of(&fix.source),
            blocks: Vec::new(),
            entry_starts: HashMap::new(),
            owner: Vec::new(),
            collapses: BTreeMap::new(),
            property_lines: HashMap::new(),
            comment: Vec::new(),
        };
        this.owner = vec![None; this.lines.len()];
        this.comment = vec![false; this.lines.len()];

        for t in fix.tokens() {
            if t.kind() == SyntaxKind::COMMENT {
                let at = range_of(&t).start;
                let line = this.line_of(at);
                this.comment[line] = this.content(line) == at;
            }
        }

        let nodes: Vec<SyntaxNode> = root
            .descendants()
            .filter(|n| n.kind().is_block_collection())
            .collect();

        let mut stack: Vec<(Range<usize>, Option<usize>)> = Vec::new();

        for node in &nodes {
            let range = node_range(node);
            while stack.last().is_some_and(|(r, _)| r.end <= range.start) {
                stack.pop();
            }
            let parent = stack.iter().rev().find_map(|(_, i)| *i);

            let entries: Vec<SyntaxNode> = node.children().filter(is_block_entry).collect();
            let Some(start) = entries.first().and_then(entry_start) else {
                stack.push((range, None));
                continue;
            };
            let line = this.line_of(start);
            let cur = start - this.lines[line].start;
            let own_line = this.content(line) == start;
            let natural = if own_line {
                match parent {
                    None => 0,
                    Some(p) => {
                        let in_entry = node
                            .parent()
                            .is_some_and(|e| e.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY);
                        let below_key = in_entry && is_entry_value(node);
                        let sequence = node.kind() == SyntaxKind::BLOCK_SEQUENCE;
                        let indentless = sequence && in_entry && cur == this.blocks[p].cur;
                        let step = match (below_key, sequence) {
                            (true, true) => match seq_indent {
                                Some(seq_indent) => seq_indent,
                                None if indentless => 0,
                                None => indent,
                            },
                            (true, false) => indent,
                            (false, _) if indentless => 0,
                            (false, _) => 2,
                        };
                        this.blocks[p].target + step
                    }
                }
            } else {
                let moved = this.new_indent(line) as isize - this.lines[line].indent as isize;
                let saved: usize = this
                    .collapses
                    .range(this.lines[line].start..start)
                    .map(|(_, saved)| *saved)
                    .sum();
                (cur as isize + moved - saved as isize).max(0) as usize
            };
            let pinned = contains_block_scalar(node);
            if pinned && natural != cur {
                fix.skip(range.clone(), SkipReason::BlockScalar);
            }
            let unit = match parent {
                Some(p) => this.blocks[p].unit,
                None => fix.unit(),
            };

            let marker = if own_line && !pinned && natural == 0 && cur != 0 {
                entries
                    .iter()
                    .filter_map(entry_start)
                    .find_map(|at| document_marker(&fix.source[at..]).map(|len| at..at + len))
            } else {
                None
            };
            let pinned = pinned || marker.is_some();
            if let Some(at) = marker {
                fix.skip(at, SkipReason::ColumnZero);
            }
            let target = if pinned { cur } else { natural };

            let deeper = parent.is_some_and(|p| target > this.blocks[p].target);
            if own_line && !pinned && deeper {
                let mut prev = node.prev_sibling_or_token();
                while let Some(el) = prev {
                    match &el {
                        NodeOrToken::Token(t) if t.kind().is_trivia() => {}
                        NodeOrToken::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => {
                            let at = node_range(n).start;
                            let l = this.line_of(at);
                            if this.content(l) == at {
                                this.property_lines.insert(l, target);
                            }
                        }
                        _ => break,
                    }
                    prev = el.prev_sibling_or_token();
                }
            }
            let id = this.blocks.len();
            this.blocks.push(Block { cur, target, unit });
            stack.push((range.clone(), Some(id)));

            let from = this
                .lines
                .partition_point(|l| l.start + l.indent < range.start);
            for l in from..this.lines.len() {
                if this.lines[l].start + this.lines[l].indent >= range.end {
                    break;
                }
                this.owner[l] = Some(id);
            }

            for entry in &entries {
                if let Some(at) = entry_start(entry) {
                    this.entry_starts.insert(at, id);
                }
                for ws in marker_spacing(entry) {
                    let at = range_of(&ws);
                    if contains_block_scalar(entry) {
                        fix.skip(at, SkipReason::BlockScalar);
                        continue;
                    }
                    this.collapses.insert(at.start, at.len() - 1);
                    fix.rewrite_in(unit, at, " ");
                }
            }
        }

        for l in 0..this.lines.len() {
            let line = &this.lines[l];
            if line.blank {
                continue;
            }
            let new = this.new_indent(l);
            if new == line.indent {
                continue;
            }

            let decides = this.aligned_with(l).unwrap_or(l);
            let unit = match this.line_block(decides) {
                Some(b) => this.blocks[b].unit,
                None => continue,
            };
            fix.rewrite_in(unit, line.start..line.start + line.indent, " ".repeat(new));
        }
    }

    fn line_of(&self, offset: usize) -> usize {
        self.lines.partition_point(|l| l.start <= offset) - 1
    }

    fn content(&self, line: usize) -> usize {
        self.lines[line].start + self.lines[line].indent
    }

    fn line_block(&self, line: usize) -> Option<usize> {
        self.entry_starts
            .get(&self.content(line))
            .copied()
            .or(self.owner[line])
    }

    fn aligned_with(&self, line: usize) -> Option<usize> {
        if !self.comment[line] {
            return None;
        }
        let content = |l: &usize| !self.lines[*l].blank && !self.comment[*l];
        let indent = self.lines[line].indent;
        let next = (line + 1..self.lines.len()).find(content);
        let prev = (0..line).rev().find(content);
        [next, prev]
            .into_iter()
            .flatten()
            .find(|&l| self.lines[l].indent == indent)
    }

    fn new_indent(&self, line: usize) -> usize {
        if let Some(neighbour) = self.aligned_with(line) {
            return self.new_indent(neighbour);
        }
        let old = self.lines[line].indent;
        if let Some(&b) = self.entry_starts.get(&self.content(line)) {
            return self.blocks[b].target;
        }
        if let Some(&indent) = self.property_lines.get(&line) {
            return indent;
        }
        match self.owner[line] {
            Some(b) => {
                let block = &self.blocks[b];
                let new =
                    (old as isize + block.target as isize - block.cur as isize).max(0) as usize;

                if new == 0 && old > 0 && self.lines[line].marker {
                    1
                } else {
                    new
                }
            }
            None => old,
        }
    }
}

fn is_entry_value(node: &SyntaxNode) -> bool {
    let mut prev = node.prev_sibling_or_token();
    while let Some(el) = prev {
        if el.kind() == SyntaxKind::COLON {
            return true;
        }
        prev = el.prev_sibling_or_token();
    }
    false
}

fn lines_of(source: &str) -> Vec<Line> {
    let bytes = source.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        let end = bytes[start..]
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .map_or(bytes.len(), |i| start + i);
        let indent = bytes[start..end].iter().take_while(|&&b| b == b' ').count();
        let blank = bytes[start + indent..end]
            .iter()
            .all(|b| matches!(b, b' ' | b'\t'));
        let content = &source[start + indent..end];

        let marker = content.starts_with('%') || document_marker(content).is_some();
        lines.push(Line {
            start,
            indent,
            blank,
            marker,
        });
        if end == bytes.len() {
            break;
        }
        start = end + crate::shared::break_len(&source[end..]).unwrap_or(1);
    }
    lines
}

fn document_marker(text: &str) -> Option<usize> {
    let rest = text
        .strip_prefix("---")
        .or_else(|| text.strip_prefix("..."))?;
    rest.chars()
        .next()
        .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
        .then_some(3)
}

fn entry_start(entry: &SyntaxNode) -> Option<usize> {
    entry
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| t.kind() != SyntaxKind::WHITESPACE)
        .map(|t| range_of(&t).start)
}

fn marker_spacing(entry: &SyntaxNode) -> Vec<SyntaxToken> {
    entry
        .children_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| {
            matches!(
                t.kind(),
                SyntaxKind::DASH | SyntaxKind::QUESTION | SyntaxKind::COLON
            )
        })
        .filter_map(|marker| {
            let ws = marker.next_sibling_or_token()?.into_token()?;
            if ws.kind() != SyntaxKind::WHITESPACE || ws.text().len() < 2 {
                return None;
            }
            match ws.next_sibling_or_token() {
                None => None,
                Some(NodeOrToken::Token(t)) if t.kind() == SyntaxKind::NEWLINE => None,
                Some(_) => Some(ws),
            }
        })
        .collect()
}

pub fn unquote_scalars(tree: &mut SyntaxTree) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        if !matches!(
            t.kind(),
            SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR
        ) {
            continue;
        }
        let Some(scalar) = scalar_of(&t) else {
            continue;
        };
        if t.kind() == SyntaxKind::DOUBLE_QUOTED_SCALAR && t.text().contains('\\') {
            continue;
        }
        let Ok(decoded) = scalar.decoded_text() else {
            continue;
        };
        if !plain_in_place(&decoded, &t) {
            continue;
        }
        if t.text().contains(['\n', '\r']) {
            fix.skip(range_of(&t), SkipReason::MultiLine);
            continue;
        }
        if !colon_allows_plain_key(&t, &fix.source) {
            fix.skip(range_of(&t), SkipReason::ImplicitKey);
            continue;
        }
        fix.rewrite(range_of(&t), decoded);
    }
    fix.finish(tree, Keep::Meaning)
}

fn plain_in_place(s: &str, t: &SyntaxToken) -> bool {
    if !quoting::is_plain_safe(s) {
        return false;
    }

    if s.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{FEFF}' | '\u{2028}' | '\u{2029}' | '\u{FFFE}' | '\u{FFFF}'
            )
    }) {
        return false;
    }

    for marker in ["---", "..."] {
        if let Some(rest) = s.strip_prefix(marker)
            && rest.chars().next().is_none_or(char::is_whitespace)
        {
            return false;
        }
    }
    let in_flow = t.parent_ancestors().any(|n| n.kind().is_flow());
    !(in_flow && s.contains(['[', ']', '{', '}', ',']))
}

fn colon_allows_plain_key(t: &SyntaxToken, source: &str) -> bool {
    if !t.parent().is_some_and(|scalar| is_key_position(&scalar)) {
        return true;
    }
    let mut same_line = true;
    let mut cur = next_token(t);
    while let Some(next) = cur {
        match next.kind() {
            SyntaxKind::WHITESPACE => {}
            SyntaxKind::NEWLINE | SyntaxKind::COMMENT => same_line = false,
            SyntaxKind::COLON => {
                let explicit = next.parent().is_some_and(|entry| {
                    entry
                        .children_with_tokens()
                        .any(|el| el.kind() == SyntaxKind::QUESTION)
                });
                let after = source.as_bytes().get(range_of(&next).end);
                let spaced = matches!(after, None | Some(b' ' | b'\t' | b'\n' | b'\r'));
                return spaced && (same_line || explicit);
            }
            _ => return true,
        }
        cur = next_token(&next);
    }
    true
}

pub fn prefer_single_quotes(tree: &mut SyntaxTree) -> FixReport {
    let mut fix = match Fix::begin(tree) {
        Ok(fix) => fix,
        Err(report) => return report,
    };
    for t in fix.tokens() {
        if t.kind() != SyntaxKind::DOUBLE_QUOTED_SCALAR || t.text().contains('\\') {
            continue;
        }
        let Some(scalar) = scalar_of(&t) else {
            continue;
        };
        if t.text().contains(['\n', '\r']) {
            fix.skip(range_of(&t), SkipReason::MultiLine);
            continue;
        }
        let Ok(decoded) = scalar.decoded_text() else {
            continue;
        };
        if let Some(quoted) = quoting::as_single_quoted(&decoded) {
            fix.rewrite(range_of(&t), quoted);
        }
    }
    fix.finish(tree, Keep::Meaning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Value, parse, parse_recover};

    #[test]
    fn lines_split_at_lone_cr_and_crlf() {
        let starts = |s: &str| lines_of(s).iter().map(|l| l.start).collect::<Vec<_>>();
        assert_eq!(starts("a\rb\r\nc\nd"), [0, 2, 5, 7]);
        let lines = lines_of("a\r%b\r---\r  \r");
        let marks: Vec<_> = lines.iter().map(|l| (l.marker, l.blank)).collect();
        assert_eq!(
            marks,
            [
                (false, false),
                (true, false),
                (true, false),
                (false, true),
                (false, true)
            ]
        );
    }

    type Fixer = fn(&mut SyntaxTree) -> FixReport;

    fn run_with(fixer: Fixer, src: &str, changes_meaning: bool) -> (String, FixReport) {
        let mut tree = parse(src).unwrap_or_else(|e| panic!("{src:?}: {}", e.message));
        let before = Value::from_stream(&tree);
        let report = fixer(&mut tree);
        let out = tree.emit();
        if report.changed == 0 {
            assert_eq!(out, src, "0 changes reported");
        }
        let mut reparsed =
            parse(&out).unwrap_or_else(|e| panic!("{src:?} -> {out:?}: {}", e.message));
        if !changes_meaning && let Ok(before) = before {
            let after = Value::from_stream(&reparsed).expect("output decodes");
            assert_eq!(
                format!("{after:?}"),
                format!("{before:?}"),
                "{src:?} -> {out:?}"
            );
        }
        assert_eq!(
            crate::debug::cst_string(&tree),
            crate::debug::cst_string(&reparsed),
            "fixed tree != reparse of {out:?}"
        );
        let again = fixer(&mut reparsed);
        assert_eq!(again.changed, 0, "not idempotent on {out:?}");
        assert_eq!(reparsed.emit(), out);
        (out, report)
    }

    fn run(fixer: Fixer, src: &str) -> (String, FixReport) {
        run_with(fixer, src, false)
    }

    fn untouched(fixer: Fixer, src: &str) {
        let (out, report) = run(fixer, src);
        assert_eq!(out, src);
        assert_eq!(report, FixReport::default(), "{src:?}");
    }

    fn skips(report: &FixReport) -> Vec<(Range<usize>, SkipReason)> {
        report
            .skipped
            .iter()
            .map(|s| (s.range.clone(), s.reason))
            .collect()
    }

    #[test]
    fn unquote_removes_unneeded_quotes() {
        let (out, report) = run(unquote_scalars, "a: 'b'\nc: \"d e\"\n'k': [ 'x', \"z\" ]\n");
        assert_eq!(out, "a: b\nc: d e\nk: [ x, z ]\n");
        assert_eq!(report.changed, 5);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn unquote_keeps_quotes_the_content_needs() {
        for src in [
            "a: 'true'\n",
            "a: '1'\n",
            "a: ''\n",
            "a: \"\"\n",
            "a: 'b: c'\n",
            "a: '- x'\n",
            "a: '#c'\n",
            "a: 'b #c'\n",
            "a: ' pad '\n",
            "a: 'yes'\n",
            "a: '010'\n",
            "- '---'\n",
            "- '... x'\n",
            "'---'\n",
            "a: \"\u{FEFF}b\"\n",
            "a: \"b\u{85}\"\n",
        ] {
            untouched(unquote_scalars, src);
        }
    }

    #[test]
    fn unquote_leaves_escapes_as_written() {
        untouched(
            unquote_scalars,
            "a: \"b\\tc\"\nd: \"\\x41\"\ne: \"f\\\\g\"\n",
        );
    }

    #[test]
    fn unquote_resolves_doubled_single_quote() {
        let (out, _) = run(unquote_scalars, "a: 'it''s'\n");
        assert_eq!(out, "a: it's\n");
    }

    #[test]
    fn unquote_skips_multi_line_scalar() {
        let src = "quoted: \"a\n b\n c\"\n";
        let (out, report) = run(unquote_scalars, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(8..17, SkipReason::MultiLine)]);
    }

    #[test]
    fn unquote_keeps_empty_line_content() {
        untouched(unquote_scalars, "---\n'\n ...\n'\n");
    }

    #[test]
    fn unquote_skips_multi_line_key() {
        let src = "'a\\nb': 1\n? 'c\n d'\n: 1\n";
        let (out, report) = run(unquote_scalars, src);
        assert_eq!(out, "a\\nb: 1\n? 'c\n d'\n: 1\n");
        assert_eq!(report.changed, 1);
        assert_eq!(skips(&report), [(12..18, SkipReason::MultiLine)]);
    }

    #[test]
    fn unquote_skips_key_with_colon_on_later_line() {
        let src = "---\n{ \"foo\" # comment\n  :bar }\n";
        let (out, report) = run(unquote_scalars, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(6..11, SkipReason::ImplicitKey)]);
    }

    #[test]
    fn unquote_skips_key_with_adjacent_value() {
        let src = "{\"a\":b, \"c\": d}\n";
        let (out, report) = run(unquote_scalars, src);
        assert_eq!(out, "{\"a\":b, c: d}\n");
        assert_eq!(skips(&report), [(1..4, SkipReason::ImplicitKey)]);
    }

    #[test]
    fn unquote_explicit_key_and_value() {
        let (out, report) = run(unquote_scalars, "? 'a'\n: 'b'\n");
        assert_eq!(out, "? a\n: b\n");
        assert_eq!(report.changed, 2);
    }

    #[test]
    fn unquote_keeps_flow_indicators_quoted_in_flow_only() {
        let (out, _) = run(unquote_scalars, "k: 'a[b'\nf: ['a[b', 'c{d', 'e']\n");
        assert_eq!(out, "k: a[b\nf: ['a[b', 'c{d', e]\n");
    }

    #[test]
    fn reindent_normalizes_to_two_spaces() {
        let (out, report) = run(
            reindent,
            "a:\n    b:\n        c: 1\n    d: 2\ne:\n - 1\n - 2\n",
        );
        assert_eq!(out, "a:\n  b:\n    c: 1\n  d: 2\ne:\n  - 1\n  - 2\n");
        assert_eq!(report.changed, 5);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn reindent_leaves_canonical_layout_alone() {
        for src in [
            "a:\n  b: 1\n  c:\n    - x\n    - y: 1\n      z: 2\n",
            "a:\n- x\n- y\n",
            "- - a\n  - b\n- c\n",
            "? a\n: - one\n  - two\n",
            "a: [1,\n  2]\n",
            "--- !!map\na: 1\n",
            "[a, b]\n",
            "plain\n",
        ] {
            untouched(reindent, src);
        }
    }

    #[test]
    fn reindent_keeps_properties_line_with_its_collection() {
        let (out, _) = run(reindent, "key: &anchor\n !!map\n  a: b\n");
        assert_eq!(out, "key: &anchor\n  !!map\n  a: b\n");
        let (out, _) = run(reindent, "key: &anchor\n      !!map\n        a: b\n");
        assert_eq!(out, "key: &anchor\n  !!map\n  a: b\n");

        untouched(reindent, "seq:\n &anchor\n- a\n- b\n");
    }

    #[test]
    fn reindent_moves_every_entry_of_indented_top_level_sequence() {
        let (out, report) = run(reindent, " - !!str a\n - b\n - !!int 42\n - d\n");
        assert_eq!(out, "- !!str a\n- b\n- !!int 42\n- d\n");
        assert_eq!(report.changed, 4);
    }

    #[test]
    fn reindent_explicit_key_value() {
        untouched(
            reindent,
            "? explicit key # Empty value\n? |\n  block key\n: - one # Explicit compact\n  - two # block value\n",
        );
        let (out, _) = run(reindent, "?   a\n:   - one\n    - two\n");
        assert_eq!(out, "? a\n: - one\n  - two\n");
        let (out, _) = run(reindent, "k:\n    ? a\n    :\n        - one\n");
        assert_eq!(out, "k:\n  ? a\n  :\n    - one\n");
    }

    #[test]
    fn reindent_collapses_marker_spacing_and_follows_it() {
        let (out, _) = run(reindent, "-   b:  1\n    c: 2\n-    - - x\n       - y\n");
        assert_eq!(out, "- b: 1\n  c: 2\n- - - x\n    - y\n");
    }

    #[test]
    fn reindent_moves_continuation_lines_with_their_collection() {
        let (out, _) = run(
            reindent,
            "a:\n    b: foo\n      bar\n    c: [1,\n      2]\n    d: \"x\n      y\"\n",
        );
        assert_eq!(
            out,
            "a:\n  b: foo\n    bar\n  c: [1,\n    2]\n  d: \"x\n    y\"\n"
        );
    }

    #[test]
    fn reindent_keeps_sequence_at_key_column() {
        let (out, _) = run(reindent, "a:\n    b:\n    - x\n    - y\n");
        assert_eq!(out, "a:\n  b:\n  - x\n  - y\n");
    }

    #[test]
    fn reindent_every_document() {
        let (out, report) = run(reindent, "a:\n    b: 1\n---\nc:\n   d: 2\n");
        assert_eq!(out, "a:\n  b: 1\n---\nc:\n  d: 2\n");
        assert_eq!(report.changed, 2);
    }

    #[test]
    fn reindent_pins_collections_holding_block_scalars() {
        let src = "a:\n    b: |\n      text\n    c: 1\nd:\n    e: 2\n";
        let (out, report) = run(reindent, src);

        assert_eq!(out, "a:\n    b: |\n      text\n    c: 1\nd:\n  e: 2\n");
        assert_eq!(report.changed, 1);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].reason, SkipReason::BlockScalar);

        let src = "k:    |\n  x\n";
        let (out, report) = run(reindent, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(2..6, SkipReason::BlockScalar)]);
    }

    #[test]
    fn reindent_moves_comment_lines_with_the_line_they_are_aligned_with() {
        let (out, report) = run(
            reindent,
            "a:\n    # x\n    b: 1\n\n    # y\n    c: 2\n    # z\nd: 3\n",
        );
        assert_eq!(out, "a:\n  # x\n  b: 1\n\n  # y\n  c: 2\n  # z\nd: 3\n");
        assert_eq!(report.changed, 5);
        let (out, _) = run(reindent, " # c\n a: 1\n # d\n");
        assert_eq!(out, "# c\na: 1\n# d\n");

        let (out, _) = run(reindent, "a:\n    b: 1\n      # c\n    d: 2\n   # e\n");
        assert_eq!(out, "a:\n  b: 1\n    # c\n  d: 2\n   # e\n");

        untouched(reindent, "a:\n- |\n    # x\n- b\n");

        let (out, _) = run(reindent, "  # c\n  a: 1\n---\n  # d\n  - b\n");
        assert_eq!(out, "# c\na: 1\n---\n# d\n- b\n");
    }

    #[test]
    fn reindent_collapses_the_spacing_after_a_question_mark() {
        let (out, report) = run(reindent, "?   a\n:   b\n?    - c\n     - d\n");
        assert_eq!(out, "? a\n: b\n? - c\n  - d\n");
        assert!(report.skipped.is_empty());
        let src = "?   |\n  a\n:   b\n";
        let (out, report) = run(reindent, src);
        assert_eq!(out, src);
        assert_eq!(
            skips(&report),
            [
                (1..4, SkipReason::BlockScalar),
                (11..14, SkipReason::BlockScalar)
            ]
        );
    }

    #[test]
    fn reindent_keeps_a_collection_off_column_0_where_a_key_needs_it() {
        for (src, at) in [
            (" --- : 1\n", 1..4),
            (" a: 1\n ... : 2\n", 7..10),
            (" ---\t: 1\n", 1..4),
            ("a: 1\n---\n   ... : 2\n", 12..15),
        ] {
            let (out, report) = run(reindent, src);
            assert_eq!(out, src);
            assert_eq!(skips(&report), [(at, SkipReason::ColumnZero)], "{src:?}");
        }

        let (out, report) = run(reindent, " --- :\n      b: 1\n c:   2\n");
        assert_eq!(out, " --- :\n   b: 1\n c: 2\n");
        assert_eq!(skips(&report), [(1..4, SkipReason::ColumnZero)]);

        let (out, report) = run(reindent, "  a: 1\n...\n  --- : 2\n---\n  c: 3\n");
        assert_eq!(out, "a: 1\n...\n  --- : 2\n---\nc: 3\n");
        assert_eq!(skips(&report), [(13..16, SkipReason::ColumnZero)]);

        let (out, report) = run(
            reindent,
            " ---a: 1\n ...: 2\n k:\n     '%b': 3\n     --- : 4\n",
        );
        assert_eq!(out, "---a: 1\n...: 2\nk:\n  '%b': 3\n  --- : 4\n");
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn reindent_meets_no_key_that_would_be_a_directive() {
        for src in [
            " %matches %: 20\n",
            " a: 1\n %b: 2\n",
            "a: 1\n---\n   %b: 2\n",
            " a:\n   %b\n",
            "  - %a\n",
            " %a\n",
        ] {
            let err = crate::parse(src).expect_err(src);
            assert!(
                err.message.contains("cannot start with '%'"),
                "{src:?}: {err}"
            );
        }

        let (out, report) = run(reindent, " '%matches %': 20\n \"%b\":\n     '%c'\n");
        assert_eq!(out, "'%matches %': 20\n\"%b\":\n    '%c'\n");
        assert!(report.skipped.is_empty());
        let (out, report) = run(reindent, "  - '%a'\n  -   \"%b\"\n");
        assert_eq!(out, "- '%a'\n- \"%b\"\n");
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn reindent_keeps_a_continuation_line_off_column_0_where_it_needs_it() {
        let (out, report) = run(reindent, "  a: \"x\n   ... y\"\n  b: 'x\n   --- z'\n");
        assert_eq!(out, "a: \"x\n ... y\"\nb: 'x\n --- z'\n");
        assert!(report.skipped.is_empty());
        let (out, report) = run(reindent, "  a: [x\n   %y]\n  b: [x,\n   ---\n  ]\n");
        assert_eq!(out, "a: [x\n %y]\nb: [x,\n ---\n]\n");
        assert!(report.skipped.is_empty());
        let (out, report) = run(reindent, "  a: \"x\n   %y\"\n  b: 'x\n   %z'\n");
        assert_eq!(out, "a: \"x\n %y\"\nb: 'x\n %z'\n");
        assert!(report.skipped.is_empty());

        let (out, _) = run(reindent, "  a: \"x\n   ...y\n   # z\"\n");
        assert_eq!(out, "a: \"x\n ...y\n # z\"\n");
    }

    #[test]
    fn trim_removes_line_end_whitespace() {
        let (out, report) = run(
            trim_trailing_whitespace,
            "a: 1  \nb: 2\t\n# c  \nd:   \n  - x \n \n",
        );
        assert_eq!(out, "a: 1\nb: 2\n# c\nd:\n  - x\n\n");
        assert_eq!(report.changed, 6);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn trim_removes_whitespace_after_a_directive() {
        let (out, report) = run(
            trim_trailing_whitespace,
            "%YAML 1.2  \n%TAG !e! tag:example.com,2000: \t\n---  \n!e!x a\n",
        );
        assert_eq!(
            out,
            "%YAML 1.2\n%TAG !e! tag:example.com,2000:\n---\n!e!x a\n"
        );
        assert_eq!(report.changed, 3);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn trim_keeps_space_before_colon_of_empty_key() {
        untouched(
            trim_trailing_whitespace,
            "{\n  foo : !!str,\n  !!str : bar,\n}\n",
        );
        untouched(
            trim_trailing_whitespace,
            "-\n  &a : a\n  b: &b\n-\n  &c : &a\n",
        );
    }

    #[test]
    fn trim_is_done_in_one_pass() {
        let (out, report) = run(trim_trailing_whitespace, "  [1, 2, 3]  \n  ");
        assert_eq!(out, "  [1, 2, 3]\n");
        assert_eq!(report.changed, 2);
    }

    #[test]
    fn trim_inside_multi_line_plain_and_quoted_scalars() {
        let (out, report) = run(
            trim_trailing_whitespace,
            "a: foo  \n  bar  \nb: \"x  \n  y\"\nc: 'x\t\n  y'\n",
        );
        assert_eq!(out, "a: foo\n  bar\nb: \"x\n  y\"\nc: 'x\n  y'\n");
        assert_eq!(report.changed, 4);
    }

    #[test]
    fn trim_skips_block_scalar_content() {
        let src = "c: |  \n  lit  \n   \nd: 1\n";
        let (out, report) = run(trim_trailing_whitespace, src);

        assert_eq!(out, "c: |\n  lit  \n   \nd: 1\n");
        assert_eq!(report.changed, 1);
        assert_eq!(
            skips(&report),
            [
                (12..14, SkipReason::ScalarContent),
                (15..18, SkipReason::ScalarContent)
            ]
        );
    }

    #[test]
    fn trim_skips_whitespace_line_that_ends_a_block_scalar() {
        let src = "- |+\n\n\t\n\n\n";
        let (out, report) = run(trim_trailing_whitespace, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(6..7, SkipReason::ScalarContent)]);
    }

    #[test]
    fn trim_skips_escaped_whitespace() {
        let src = "\"a\\ \n  b\"\n";
        let (out, report) = run(trim_trailing_whitespace, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(3..4, SkipReason::ScalarContent)]);

        let (out, report) = run(trim_trailing_whitespace, "\"a\\ \t \n  b\"\n");
        assert_eq!(out, "\"a\\ \n  b\"\n");
        assert_eq!(report.changed, 1);

        let (out, _) = run(trim_trailing_whitespace, "\"a\\\\ \n  b\"\n");
        assert_eq!(out, "\"a\\\\\n  b\"\n");
    }

    #[test]
    fn single_quotes_where_the_string_is_the_same() {
        let (out, report) = run(
            prefer_single_quotes,
            "a: \"b\"\nc: \"it's\"\nd: \"e\\n\"\nf: \" pad \"\ng: \"a\tb\"\n",
        );
        assert_eq!(
            out,
            "a: 'b'\nc: 'it''s'\nd: \"e\\n\"\nf: ' pad '\ng: \"a\tb\"\n"
        );
        assert_eq!(report.changed, 3);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn single_quotes_skip_multi_line() {
        let src = "a: \"b\n  c\"\n";
        let (out, report) = run(prefer_single_quotes, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(3..10, SkipReason::MultiLine)]);
    }

    #[test]
    fn yaml11_bool_values_become_booleans_and_keys_strings() {
        let (out, report) = run_with(
            yaml11_bool_to_yaml12,
            "a: yes\nno: Off\nb: [on, NO]\nc: yesterday\n",
            true,
        );
        assert_eq!(
            out,
            "a: true\n'no': false\nb: [true, false]\nc: yesterday\n"
        );
        assert_eq!(report.changed, 5);
    }

    #[test]
    fn yaml11_bool_key_is_decided_by_the_tree_not_the_next_colon() {
        let (out, _) = run_with(yaml11_bool_to_yaml12, "? - yes\n: no\n? {on: off}\n", true);
        assert_eq!(out, "? - true\n: false\n? {'on': false}\n");

        let (out, _) = run_with(yaml11_bool_to_yaml12, "k: yes\n: no\n", true);
        assert_eq!(out, "k: true\n: false\n");

        let (out, _) = run_with(
            yaml11_bool_to_yaml12,
            "&a yes: 1\n? &b no\n: 2\n? on\nk: [off: 1, {y, Yes}]\n",
            true,
        );
        assert_eq!(
            out,
            "&a 'yes': 1\n? &b 'no'\n: 2\n? 'on'\nk: ['off': 1, {y, 'Yes'}]\n"
        );
    }

    #[test]
    fn hazards_merge_key_is_decided_by_the_tree() {
        let (out, report) = run(yaml11_hazards_to_quoted, "? - <<\n: b\n");
        assert_eq!(out, "? - '<<'\n: b\n");
        assert!(report.skipped.is_empty());
        let (out, report) = run(yaml11_hazards_to_quoted, "k: <<\n: b\n");
        assert_eq!(out, "k: '<<'\n: b\n");
        assert!(report.skipped.is_empty());
        let src = "&a <<: 1\n";
        let (out, report) = run(yaml11_hazards_to_quoted, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(3..5, SkipReason::MergeKey)]);
    }

    #[test]
    fn unquote_value_before_an_empty_key() {
        let (out, report) = run(unquote_scalars, "k: 'a'\n: 'b'\n");
        assert_eq!(out, "k: a\n: b\n");
        assert!(report.skipped.is_empty());
        let (out, report) = run(unquote_scalars, "? - 'a'\n: b\n");
        assert_eq!(out, "? - a\n: b\n");
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn trim_whitespace_line_after_block_scalar_key_without_value() {
        let src = "? |\n  x\n \n";
        let (out, report) = run(trim_trailing_whitespace, src);
        assert_eq!(out, src);
        assert_eq!(skips(&report), [(8..9, SkipReason::ScalarContent)]);

        let (out, report) = run(trim_trailing_whitespace, "- |\n  x\n- \n \n");
        assert_eq!(out, "- |\n  x\n-\n\n");
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn yaml11_hazards_get_quoted() {
        let (out, _) = run_with(yaml11_octal_to_quoted, "a: 0755\nb: 0\nc: 089\n", true);
        assert_eq!(out, "a: '0755'\nb: 0\nc: 089\n");
        let (out, _) = run_with(yaml11_sexagesimal_to_quoted, "a: 1:30\nb: 1:99\n", true);
        assert_eq!(out, "a: '1:30'\nb: 1:99\n");
        let (out, _) = run_with(yaml11_bool_to_quoted, "yes: no\nb: true\n", true);
        assert_eq!(out, "'yes': 'no'\nb: true\n");
    }

    #[test]
    fn yaml11_fixers_leave_tagged_scalars() {
        let src = "a: !!int 0755\nb: !!str 0755\nc: ! 0755\nd: !t 0755\n!!str 0644: 1\n";
        untouched(yaml11_octal_to_quoted, src);
        let src = "a: !!int 1:30\nb: !t 1:30\n!!str 1:30: 1\n";
        untouched(yaml11_sexagesimal_to_quoted, src);
        let src = "a: !!bool yes\nb: !!str no\nc: ! on\nd: !t off\n!!str y: 1\n";
        untouched(yaml11_bool_to_quoted, src);
        untouched(yaml11_bool_to_yaml12, src);

        let (out, _) = run_with(
            yaml11_octal_to_quoted,
            "a: &x 0755\nb: &y !!int 0755\n",
            true,
        );
        assert_eq!(out, "a: &x '0755'\nb: &y !!int 0755\n");
        let (out, _) = run_with(yaml11_bool_to_yaml12, "&x yes: &y no\n", true);
        assert_eq!(out, "&x 'yes': &y false\n");
    }

    #[test]
    fn yaml11_fixers_see_a_tag_on_either_side_of_the_anchor() {
        let shapes = |word: &str, tag: &str| {
            [
                format!("k: {tag} &a {word}\n"),
                format!("k: &a {tag} {word}\n"),
                format!("k: {tag}\n  &a {word}\n"),
                format!("k: &a\n  {tag} {word}\n"),
                format!("-\n  {tag}\n  &a {word}\n- &b\n  {tag} {word}\n"),
                format!("--- {tag}\n&a {word}\n"),
                format!("? {tag}\n  &a {word}\n: 1\n"),
                format!("k: {tag}\n  # c\n  &a {word}\n"),
            ]
        };
        for (fixer, word, tag) in [
            (yaml11_octal_to_quoted as Fixer, "0755", "!!int"),
            (yaml11_octal_to_quoted, "0755", "!t"),
            (yaml11_sexagesimal_to_quoted, "1:30", "!!str"),
            (yaml11_bool_to_quoted, "yes", "!!bool"),
            (yaml11_bool_to_yaml12, "yes", "!!str"),
            (yaml11_bool_to_yaml12, "No", "!"),
            (yaml11_hazards_to_quoted, "1_000", "!!int"),
            (yaml11_hazards_to_quoted, "2001-01-01", "!t"),
        ] {
            for src in shapes(word, tag) {
                untouched(fixer, &src);
            }
        }

        for (fixer, word, fixed) in [
            (yaml11_octal_to_quoted as Fixer, "0755", "'0755'"),
            (yaml11_bool_to_yaml12, "yes", "true"),
            (yaml11_hazards_to_quoted, "1_000", "'1_000'"),
        ] {
            let (out, report) = run_with(fixer, &format!("k:\n  &a {word}\n"), true);
            assert_eq!(out, format!("k:\n  &a {fixed}\n"));
            assert_eq!(report.changed, 1);
        }
    }

    #[test]
    fn hazards_the_builder_quotes_get_quoted() {
        let (out, report) = run(
            yaml11_hazards_to_quoted,
            "a: y\nb: N\nc: 1_000\nd: 0b11\ne: 2001-01-01\nf: <<\ng: =\nh: 0x_1\n",
        );
        assert_eq!(
            out,
            "a: 'y'\nb: 'N'\nc: '1_000'\nd: '0b11'\ne: '2001-01-01'\nf: '<<'\ng: '='\nh: '0x_1'\n"
        );
        assert_eq!(report.changed, 8);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn hazards_of_the_older_fixers_get_quoted_too() {
        let (out, _) = run(
            yaml11_hazards_to_quoted,
            "- yes\n- Off\n- 1:30\n- 1:30.5\n- 010\n- -010\n- 0_7\n- 1_000.5\n- tRUE\n",
        );
        assert_eq!(
            out,
            "- 'yes'\n- 'Off'\n- '1:30'\n- '1:30.5'\n- '010'\n- '-010'\n- '0_7'\n- '1_000.5'\n- 'tRUE'\n"
        );
    }

    #[test]
    fn hazards_in_keys_flow_and_document_root() {
        let (out, report) = run(
            yaml11_hazards_to_quoted,
            "y: 1\n=: 2\n? on\n: [n, 1_0, {2001-1-1: 0b1}]\n--- 2001-12-14t21:59:43.10-05:00\n",
        );
        assert_eq!(
            out,
            "'y': 1\n'=': 2\n? 'on'\n: ['n', '1_0', {'2001-1-1': '0b1'}]\n--- '2001-12-14t21:59:43.10-05:00'\n"
        );
        assert_eq!(report.changed, 8);
    }

    #[test]
    fn hazards_keep_anchor_and_comment() {
        let (out, _) = run(
            yaml11_hazards_to_quoted,
            "a: &x 1_000 # one thousand\nb: *x\n",
        );
        assert_eq!(out, "a: &x '1_000' # one thousand\nb: *x\n");
    }

    #[test]
    fn hazards_leave_what_yaml_1_2_types_itself() {
        for src in [
            "true\n", "NULL\n", "~\n", "42\n", "-7\n", "0x1F\n", "0o17\n", "1.5\n", "1e3\n",
            ".inf\n", ".NaN\n",
        ] {
            let before = Value::from_stream(&parse(src).unwrap()).unwrap();
            assert!(
                !matches!(before[0], Value::String(_)),
                "{src:?} is a string"
            );
            untouched(yaml11_hazards_to_quoted, src);
        }
        untouched(yaml11_hazards_to_quoted, "a:\nb: [1, true, ~]\n");
    }

    #[test]
    fn hazards_leave_plain_strings_and_other_styles() {
        for src in [
            "a: yesterday\n",
            "a: 1.2.3\n",
            "a: 1:99\n",
            "a: 0b12\n",
            "a: 2001-01-01x\n",
            "a: <<<\n",
            "a: 'y'\n",
            "a: \"1_000\"\n",
            "a: |\n  1_000\n",
            "a: >\n  y\n",
            "# y\na: b # 1_000\n",
        ] {
            untouched(yaml11_hazards_to_quoted, src);
        }
    }

    #[test]
    fn hazards_leave_tagged_scalars() {
        untouched(
            yaml11_hazards_to_quoted,
            "a: !!str y\nb: !!int 1_000\nc: ! 0b11\nd: !t 2001-01-01\n",
        );
    }

    #[test]
    fn hazards_skip_merge_key() {
        let src = "a: &a {x: 1}\nb:\n  <<: *a\n  c: <<\nd: {<<: *a}\n";
        let mut tree = parse(src).unwrap();
        let report = yaml11_hazards_to_quoted(&mut tree);
        assert_eq!(
            tree.emit(),
            "a: &a {x: 1}\nb:\n  <<: *a\n  c: '<<'\nd: {<<: *a}\n"
        );
        assert_eq!(report.changed, 1);
        assert_eq!(
            skips(&report),
            [
                (18..20, SkipReason::MergeKey),
                (37..39, SkipReason::MergeKey)
            ]
        );
    }

    #[test]
    fn hazards_skip_multi_line_scalar() {
        let src = "a: 2001-12-14\n  21:59:43\nb: y\n";
        let (out, report) = run(yaml11_hazards_to_quoted, src);
        assert_eq!(out, "a: 2001-12-14\n  21:59:43\nb: 'y'\n");
        assert_eq!(report.changed, 1);
        assert_eq!(skips(&report), [(3..24, SkipReason::MultiLine)]);
    }

    #[test]
    fn hazards_fixed_file_has_none_left() {
        let src = "y: [n, 1_000, 0b11, 2001-01-01, =, 0x_1, <<, yes, 1:30, plain]\n";
        let (out, _) = run(yaml11_hazards_to_quoted, src);
        let left: Vec<String> = parse(&out)
            .unwrap()
            .root()
            .descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::PLAIN_SCALAR)
            .map(|t| t.text().to_string())
            .collect();
        assert_eq!(left, ["plain"]);
    }

    #[test]
    fn unparseable_tree_is_reported_and_left() {
        let src = "a: [1, 2\nb: 'c'  \n";
        let (mut tree, errors) = parse_recover(src);
        assert!(!errors.is_empty());
        let text = tree.emit();
        for fixer in [
            unquote_scalars as Fixer,
            reindent,
            trim_trailing_whitespace,
            prefer_single_quotes,
            yaml11_bool_to_yaml12,
            yaml11_hazards_to_quoted,
        ] {
            let report = fixer(&mut tree);
            assert_eq!(report.changed, 0);
            assert_eq!(skips(&report), [(0..text.len(), SkipReason::Unparseable)]);
            assert_eq!(tree.emit(), text);
        }
    }

    #[test]
    fn rewrite_that_fails_verification_is_dropped_and_reported() {
        let mut tree = parse("a: 1\nb: 2\nc: 3\n").unwrap();
        let mut fix = Fix::begin(&tree).unwrap_or_else(|_| panic!("parses"));

        fix.rewrite(3..4, "[");
        fix.rewrite(8..9, "x");
        fix.rewrite(10..11, "- c");
        let report = fix.finish(&mut tree, Keep::Structure);
        assert_eq!(tree.emit(), "a: 1\nb: x\nc: 3\n");
        assert_eq!(report.changed, 1);
        assert_eq!(
            skips(&report),
            [
                (3..4, SkipReason::Unverified),
                (10..11, SkipReason::Unverified)
            ]
        );
    }

    #[test]
    fn rewrite_that_changes_a_value_is_dropped_under_keep_meaning() {
        let mut tree = parse("a: 'true'\n").unwrap();
        let mut fix = Fix::begin(&tree).unwrap_or_else(|_| panic!("parses"));
        fix.rewrite(3..9, "true");
        let report = fix.finish(&mut tree, Keep::Meaning);
        assert_eq!(tree.emit(), "a: 'true'\n");
        assert_eq!(skips(&report), [(3..9, SkipReason::Unverified)]);
    }

    #[test]
    fn skipped_displays_range_and_reason() {
        let skipped = Skipped {
            range: 3..9,
            reason: SkipReason::MultiLine,
        };
        assert_eq!(
            skipped.to_string(),
            "bytes 3..9: the scalar spans several lines"
        );
    }
}
