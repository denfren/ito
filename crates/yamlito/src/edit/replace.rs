use std::ops::Range;

use rowan::{NodeOrToken, TextSize};

use crate::SyntaxTree;
use crate::ast::{AstNode, BlockMappingEntry, BlockSequenceEntry, Node, Scalar};
use crate::edit::EditError;
use crate::edit::collection::{Fragment, ends_with_break, first_content, last_content, line_start};
use crate::edit::entry::flow_value_text;
use crate::edit::handle::live;
use crate::edit::reparse::{
    Compare, Patch, Replaced, Slot, line_ending, replace_text, slot_of, text_of,
};
use crate::edit::written::{append_indented, lines_of};
use crate::layout::{LayoutOptions, Widths};
use crate::quoting::{BlockStyle, as_block_scalar, as_double_quoted, as_single_quoted};
use crate::shared::{column, end_of, start_of};
use crate::style::Style;
use crate::syntax::tree_utils::next_token;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use crate::value::Value;
use crate::value::decode::{DecodeOptions, MergeKeys, shape_of_node};

pub fn replace_value<'v>(
    tree: &mut SyntaxTree,
    node: &SyntaxNode,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    let widths = layout.checked()?;
    match value.into() {
        crate::Fragment::Value(v) => replace_value_laid_out(tree, node, v.clone(), widths),
        crate::Fragment::Text(text) => {
            crate::edit::paths::replace_text_at(tree, node, text, layout)
        }
    }
}

pub(super) fn replace_value_laid_out(
    tree: &mut SyntaxTree,
    node: &SyntaxNode,
    value: Value,
    layout: Widths,
) -> Result<SyntaxNode, EditError> {
    crate::edit::reparse::ensure_readable(node)?;
    const VALUES: &[itocore::NodeKind] = &[
        itocore::NodeKind::Scalar,
        itocore::NodeKind::Alias,
        itocore::NodeKind::Mapping,
        itocore::NodeKind::Sequence,
    ];
    if Node::cast(node.clone()).is_none() {
        return Err(EditError::wrong_kind(node, VALUES));
    }
    let node = live(tree, node)?;
    let holder = node
        .parent()
        .ok_or_else(|| EditError::wrong_kind(&node, VALUES))?;
    match holder.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY
        | SyntaxKind::FLOW_MAPPING_ENTRY
        | SyntaxKind::BLOCK_SEQUENCE_ENTRY
        | SyntaxKind::FLOW_SEQUENCE_ENTRY
        | SyntaxKind::DOCUMENT => {}
        _ => return Err(EditError::wrong_kind(&node, VALUES)),
    }
    if slot_of(&holder, Slot::Value).map(|(_, value)| value) != Some(node.clone()) {
        return Err(EditError::InvalidInput(itocore::InvalidInput::path(
            "the node is a mapping key, not a value",
        )));
    }
    let site = Site::new(tree, holder, Slot::Value, node, &value, layout);
    let reference = Fragment::map_entry(&Value::String("k".into()), &value, &Style::DEFAULT)?;
    let scalar_over_scalar = is_scalar(&value)
        && matches!(
            site.node.kind(),
            SyntaxKind::SCALAR | SyntaxKind::NULL_SCALAR
        );

    let mut layouts = Vec::new();
    let mut refusal = None;
    for keep in site.keeps(scalar_over_scalar) {
        if keep != Keep::Nothing
            && let Some(token) = site.token()
        {
            layouts.extend(
                site.token_layouts(&token, &value, keep)
                    .into_iter()
                    .map(|l| (keep, l)),
            );
        }
        match site.value_layouts(&value, keep) {
            Ok(found) => layouts.extend(found.into_iter().map(|l| (keep, l))),
            Err(e) => refusal = Some(e),
        }
    }
    site.commit(tree, layouts, refusal, &reference, &value)
        .map(|replaced| replaced.node)
}

pub fn rename_key(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    old: &Value,
    new: impl Into<Value>,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "rename_key";
    let map = live_mapping(tree, map, OPERATION)?;
    let mut found: Option<usize> = None;
    for (i, key) in decoded_keys(&map).into_iter().enumerate() {
        let key = key.map_err(|e| undecodable(OPERATION, i, &e))?;
        if !key.key_eq(old) {
            continue;
        }
        if let Some(first) = found {
            return Err(EditError::from(crate::AmbiguousKey::with_key(
                crate::edit::path_of(&map),
                old.clone(),
                itocore::Occurrence::index(first),
                itocore::Occurrence::index(i),
            )));
        }
        found = Some(i);
    }
    let index = found.ok_or_else(|| {
        let mut path = crate::edit::path_of(&map);
        if let Some(k) = crate::keymatch::value_key(old) {
            path.push(crate::SegBuf::Key(k.to_buf()));
        }
        EditError::NotFound(itocore::NotFound::new(path))
    })?;
    rename(tree, &map, index, new.into(), OPERATION)
}

pub fn rename_key_at(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
    new: impl Into<Value>,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "rename_key_at";
    let map = live_mapping(tree, map, OPERATION)?;
    rename(tree, &map, index, new.into(), OPERATION)
}

fn rename(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
    new: Value,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let entries: Vec<SyntaxNode> = map
        .children()
        .filter(|c| {
            matches!(
                c.kind(),
                SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY
            )
        })
        .collect();
    let Some(entry) = entries.get(index) else {
        return Err(EditError::out_of_range(map, index, entries.len()));
    };
    let keys = decoded_keys(map);

    let after = match keys.get(index) {
        Some(Ok(old)) => key_after(old, &new),
        Some(Err(_)) | None => new.clone(),
    };
    for (i, key) in keys.into_iter().enumerate() {
        if i == index {
            continue;
        }
        let key = key.map_err(|e| undecodable(operation, i, &e))?;
        if key.key_eq(&after) {
            return Err(EditError::key_exists(map, &after));
        }
    }
    let Some((_, key)) = slot_of(entry, Slot::Key) else {
        return Err(EditError::unrepresentable(
            operation,
            format!("entry {index} has no key node to rename (its key is properties alone)"),
        ));
    };

    let site = Site::new(tree, entry.clone(), Slot::Key, key, &new, Widths::SAMPLED);
    let reference = Fragment::map_entry(&new, &Value::Null, &Style::DEFAULT)?;
    let scalar_over_scalar = is_scalar(&new)
        && matches!(
            site.node.kind(),
            SyntaxKind::SCALAR | SyntaxKind::NULL_SCALAR
        );

    let mut layouts = Vec::new();
    let mut refusal = None;
    for keep in site.keeps(scalar_over_scalar) {
        if keep != Keep::Nothing
            && let Some(token) = site.token()
            && matches!(
                token.kind(),
                SyntaxKind::PLAIN_SCALAR
                    | SyntaxKind::SINGLE_QUOTED_SCALAR
                    | SyntaxKind::DOUBLE_QUOTED_SCALAR
            )
        {
            layouts.extend(
                site.token_layouts(&token, &new, keep)
                    .into_iter()
                    .map(|l| (keep, l)),
            );
        }
        match site.key_layouts(&new, keep) {
            Ok(found) => layouts.extend(found.into_iter().map(|l| (keep, l))),
            Err(e) => refusal = Some(e),
        }
    }
    let replaced = site.commit(tree, layouts, refusal, &reference, &new)?;
    replaced
        .holder
        .parent()
        .ok_or_else(|| EditError::internal(format!("{operation}: the entry lost its mapping")))
}

fn live_mapping(
    tree: &SyntaxTree,
    map: &SyntaxNode,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    if !matches!(
        map.kind(),
        SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING
    ) {
        let _ = operation;
        return Err(EditError::wrong_kind(map, &[itocore::NodeKind::Mapping]));
    }
    live(tree, map)
}

pub(super) fn decoded_keys(map: &SyntaxNode) -> Vec<Result<Value, crate::ValueError>> {
    let Some(node) = Node::cast(map.clone()) else {
        return Vec::new();
    };
    let Some(mapping) = node.as_mapping() else {
        return Vec::new();
    };
    mapping
        .pairs()
        .map(|(key, _)| match key {
            Some(key) => shape_of_node(&key),
            None => Ok(Value::Null),
        })
        .collect()
}

fn undecodable(operation: &'static str, index: usize, e: &crate::ValueError) -> EditError {
    EditError::unrepresentable(
        operation,
        format!(
            "the key of entry {index} cannot be decoded ({}), so whether it is the \
         key asked for is unknown",
            e.without_setting()
        ),
    )
}

fn is_scalar(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) | Value::String(_) => {
            true
        }
        Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => false,
    }
}

fn is_core_tag(tag: &str) -> bool {
    tag.strip_prefix("tag:yaml.org,2002:").is_some_and(|name| {
        matches!(
            name,
            "str" | "int" | "float" | "bool" | "null" | "map" | "seq"
        )
    })
}

fn key_after(old: &Value, new: &Value) -> Value {
    match old.without_anchor() {
        Value::Tagged(tag, inner) if is_scalar(inner) && is_scalar(new) && !is_core_tag(tag) => {
            Value::Tagged(tag.clone(), Box::new(new.clone()))
        }
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => new.clone(),
    }
}

fn is_nested(value: &Value) -> bool {
    match value.without_tag() {
        Value::Array(items) => !items.is_empty(),
        Value::Object(pairs) => !pairs.is_empty(),
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => false,
    }
}

fn scalar_token_text(
    value: &Value,
    current: SyntaxKind,
    flow: bool,
    style: &Style,
) -> Option<String> {
    let ladder = |s: &str| style.string(s, None, flow);
    match value {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
            value.canonical_scalar_text()
        }
        Value::String(s) => Some(match current {
            SyntaxKind::SINGLE_QUOTED_SCALAR => as_single_quoted(s).unwrap_or_else(|| ladder(s)),
            SyntaxKind::DOUBLE_QUOTED_SCALAR => as_double_quoted(s),
            _ => ladder(s),
        }),
        Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    All,

    Anchor,

    Nothing,
}

struct Layout {
    range: Range<usize>,
    text: String,

    dropped: Vec<Range<usize>>,

    gained: Option<String>,
}

struct Kept {
    range: Range<usize>,

    header: bool,

    raw: String,

    text: String,
}

#[derive(Clone)]
struct Shape {
    first: String,
    rest: Vec<String>,
    block_scalar: bool,
}

struct Region {
    start: usize,

    end: usize,

    last: usize,
}

struct Site {
    holder: SyntaxNode,
    slot: Slot,

    node: SyntaxNode,

    props: Vec<SyntaxNode>,
    src: String,
    nl: &'static str,

    flow: bool,

    style: Style,

    layout: Widths,
}
fn child_token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| t.kind() == kind)
}

fn payload(raw: &str) -> &str {
    let text = raw.strip_prefix('#').unwrap_or(raw);
    text.strip_prefix(' ').unwrap_or(text)
}

fn entry_comments(holder: &SyntaxNode) -> Vec<String> {
    let out = match holder.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY => BlockMappingEntry::cast(holder.clone())
            .map(|e| vec![e.key_comment(), e.trailing_comment()])
            .unwrap_or_default(),
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => BlockSequenceEntry::cast(holder.clone())
            .map(|e| vec![e.key_comment(), e.trailing_comment()])
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut out: Vec<String> = out.into_iter().flatten().collect();
    out.sort();
    out
}

fn prop_tokens(props: &[SyntaxNode]) -> Vec<SyntaxToken> {
    props
        .iter()
        .flat_map(|p| p.children_with_tokens())
        .filter_map(NodeOrToken::into_token)
        .filter(|t| matches!(t.kind(), SyntaxKind::ANCHOR | SyntaxKind::TAG))
        .collect()
}

impl Site {
    fn new(
        tree: &SyntaxTree,
        holder: SyntaxNode,
        slot: Slot,
        node: SyntaxNode,
        new: &Value,
        layout: Widths,
    ) -> Self {
        let props = slot_of(&holder, slot)
            .map(|(props, _)| props)
            .unwrap_or_default();
        let src = text_of(tree);
        let nl = layout.nl(line_ending(&src));
        let flow = node.ancestors().skip(1).any(|a| {
            matches!(
                a.kind(),
                SyntaxKind::FLOW_MAPPING | SyntaxKind::FLOW_SEQUENCE
            )
        });

        let style = match holder
            .parent()
            .filter(|_| holder.kind() != SyntaxKind::DOCUMENT)
        {
            Some(collection) => {
                let style = Style::for_edit(&src, &collection, layout);
                match slot {
                    Slot::Key => style
                        .with_sibling_quotes(&collection, Some(new), &Value::Null)
                        .for_key(),
                    Slot::Value => style.with_sibling_quotes(&collection, None, new),
                }
            }
            None => Style::for_edit(&src, &holder, layout),
        };
        Self {
            holder,
            slot,
            node,
            props,
            src,
            nl,
            flow,
            style,
            layout,
        }
    }

    fn token(&self) -> Option<SyntaxToken> {
        Scalar::cast(self.node.clone())?;
        first_content(&self.node).filter(|t| {
            matches!(
                t.kind(),
                SyntaxKind::PLAIN_SCALAR
                    | SyntaxKind::SINGLE_QUOTED_SCALAR
                    | SyntaxKind::DOUBLE_QUOTED_SCALAR
                    | SyntaxKind::LITERAL_SCALAR
                    | SyntaxKind::FOLDED_SCALAR
            )
        })
    }

    fn has_tag(&self) -> bool {
        prop_tokens(&self.props)
            .iter()
            .any(|t| t.kind() == SyntaxKind::TAG)
    }

    fn keeps(&self, scalar_over_scalar: bool) -> Vec<Keep> {
        if !scalar_over_scalar {
            vec![Keep::Nothing]
        } else if self.has_tag() {
            vec![Keep::All, Keep::Anchor]
        } else {
            vec![Keep::All]
        }
    }

    fn kept_props(&self, keep: Keep) -> String {
        let texts: Vec<String> = prop_tokens(&self.props)
            .iter()
            .filter(|t| match keep {
                Keep::All => true,
                Keep::Anchor => t.kind() == SyntaxKind::ANCHOR,
                Keep::Nothing => false,
            })
            .map(|t| t.text().to_string())
            .collect();
        texts.join(" ")
    }

    fn props_start(&self) -> Option<usize> {
        prop_tokens(&self.props).first().map(start_of)
    }

    fn column(&self, at: usize) -> usize {
        column(&self.src, at)
    }

    fn entry_column(&self) -> Option<usize> {
        match self.holder.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::BLOCK_SEQUENCE_ENTRY => {
                first_content(&self.holder).map(|t| self.column(start_of(&t)))
            }
            _ => None,
        }
    }

    fn layout_error(&self, what: &str) -> EditError {
        EditError::layout("replace_value", what)
    }

    fn token_layouts(&self, token: &SyntaxToken, value: &Value, keep: Keep) -> Vec<Layout> {
        let mut texts = Vec::new();
        match token.kind() {
            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR => {
                if let Value::String(s) = value {
                    texts = self.block_scalar_texts(token, s);
                }
            }
            kind => texts.extend(scalar_token_text(value, kind, self.flow, &self.style)),
        }
        let (start, lead) = match keep {
            Keep::Anchor => {
                let anchor = self.kept_props(keep);
                let lead = if anchor.is_empty() {
                    anchor
                } else {
                    format!("{anchor} ")
                };
                (self.props_start().unwrap_or(start_of(token)), lead)
            }
            Keep::All | Keep::Nothing => (start_of(token), String::new()),
        };
        texts
            .into_iter()
            .map(|text| Layout {
                range: start..self.scalar_end(token),
                text: format!("{lead}{text}"),
                dropped: Vec::new(),
                gained: None,
            })
            .collect()
    }

    fn scalar_end(&self, token: &SyntaxToken) -> usize {
        last_content(&self.node).map_or(end_of(token), |t| end_of(&t))
    }

    fn block_scalar_texts(&self, token: &SyntaxToken, s: &str) -> Vec<String> {
        let text = &self.src[start_of(token)..self.scalar_end(token)];
        let mut lines = text.split(['\n', '\r']);
        let header = lines.next().unwrap_or_default();

        let comment = header.find('#').map(|at| {
            let before = header[..at].trim_end_matches([' ', '\t']);
            &header[before.len()..]
        });
        let header = &header[..header.len() - comment.map_or(0, str::len)];
        let explicit = header.chars().any(|c| c.is_ascii_digit());
        let parent = self.entry_column();
        let below_key = self.holder.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY;

        let sampled = lines
            .find(|l| !l.trim_matches(' ').is_empty())
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .filter(|_| !explicit && !(below_key && self.layout.indent.is_some()));
        let step = if below_key { self.style.indent } else { 2 };
        let indent = sampled.unwrap_or(parent.unwrap_or(0) + step);
        let indicator = parent.and_then(|p| indent.checked_sub(p));
        let styles: &[BlockStyle] = if token.kind() == SyntaxKind::FOLDED_SCALAR {
            &[BlockStyle::Folded, BlockStyle::Literal]
        } else {
            &[BlockStyle::Literal]
        };

        let closed = ends_with_break(text) || self.scalar_end(token) == self.src.len();
        styles
            .iter()
            .filter_map(|style| as_block_scalar(s, *style, indent, indicator))
            .map(|block| {
                let mut out = match (comment, block.split_once('\n')) {
                    (Some(comment), Some((head, body))) => format!("{head}{comment}\n{body}"),
                    _ => block,
                }
                .replace('\n', self.nl);
                if closed {
                    out.push_str(self.nl);
                }
                out
            })
            .collect()
    }

    fn value_layouts(&self, value: &Value, keep: Keep) -> Result<Vec<Layout>, EditError> {
        if self.flow {
            return self.flow_layouts(value, keep, false);
        }
        match self.holder.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::BLOCK_SEQUENCE_ENTRY => {
                self.entry_layouts(value, keep)
            }
            SyntaxKind::DOCUMENT => self.root_layouts(value, keep),
            _ => self.flow_layouts(value, keep, false),
        }
    }

    fn region(&self, from: Option<usize>) -> Result<Region, EditError> {
        let first = self
            .props_start()
            .or_else(|| first_content(&self.node).map(|t| start_of(&t)));
        let last = last_content(&self.node)
            .or_else(|| prop_tokens(&self.props).pop())
            .map(|t| end_of(&t));
        let (Some(start), Some(last)) = (first.or(from), last.or(from)) else {
            return Err(self.layout_error("the value has no text"));
        };

        if ends_with_break(&self.src[..last]) {
            return Ok(Region {
                start,
                end: last,
                last,
            });
        }
        let rest = &self.src[last..];
        let line = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
        let tail = line.trim_start_matches([' ', '\t']);
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(self.layout_error("the value shares its last line with other content"));
        }
        Ok(Region {
            start,
            end: last + line.len(),
            last,
        })
    }

    fn is_block_collection(&self) -> bool {
        matches!(
            self.node.kind(),
            SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
        )
    }

    fn header_comment(&self) -> Option<Kept> {
        self.token().filter(|t| {
            matches!(
                t.kind(),
                SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
            )
        })?;
        let comment = child_token(&self.node, SyntaxKind::COMMENT)?;
        Some(Kept {
            header: true,
            ..self.kept(&comment)
        })
    }

    fn comments_in(&self, range: Range<usize>) -> Vec<SyntaxToken> {
        let mut out = Vec::new();
        let Some(root) = self.holder.ancestors().last() else {
            return out;
        };
        let Ok(at) = TextSize::try_from(range.start) else {
            return out;
        };
        let mut token = root.token_at_offset(at).right_biased();
        while let Some(t) = token {
            if start_of(&t) >= range.end {
                break;
            }
            if t.kind() == SyntaxKind::COMMENT && start_of(&t) >= range.start {
                out.push(t.clone());
            }
            token = next_token(&t);
        }
        out
    }

    fn kept(&self, token: &SyntaxToken) -> Kept {
        let start = start_of(token);
        let before = &self.src[..start];
        let gap = &before[before.trim_end_matches([' ', '\t']).len()..];
        let gap = if gap.is_empty() { " " } else { gap };
        Kept {
            range: start..end_of(token),
            header: false,
            raw: token.text().to_string(),
            text: format!("{gap}{}", token.text()),
        }
    }

    fn dropped(&self, range: Range<usize>, kept: &[Kept]) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut at = range.start;
        for comment in kept.iter().map(|c| &c.range) {
            if comment.start >= at && comment.end <= range.end {
                out.push(at..comment.start);
                at = comment.end;
            }
        }
        out.push(at..range.end);
        out
    }

    fn after_indicator(
        &self,
        shape: &Shape,
        keep: Keep,
        comment: Option<&Kept>,
        col: usize,
        region: &Region,
    ) -> String {
        let mut out = String::new();
        let props = self.kept_props(keep);
        if !props.is_empty() {
            out.push(' ');
            out.push_str(&props);
        }
        out.push_str(&shape.first);
        if let Some(comment) = comment {
            out.push_str(&comment.text);
        }
        append_indented(
            &mut out,
            shape.rest.iter().map(String::as_str),
            &" ".repeat(col),
            self.nl,
        );

        if ends_with_break(&self.src[..region.end])
            || (shape.block_scalar && region.end == self.src.len())
        {
            out.push_str(self.nl);
        }
        out
    }

    fn shapes(
        &self,
        shape: Shape,
        value: &Value,
        comment: Option<&Kept>,
        compact: bool,
    ) -> Result<Vec<Shape>, EditError> {
        if comment.is_none() {
            return Ok(vec![shape]);
        }
        if shape.block_scalar {
            let Value::String(s) = value else {
                return Err(EditError::unrepresentable(
                    "replace_value",
                    "the entry has a comment, and a block scalar has no place for one",
                ));
            };
            return Ok(vec![Shape {
                first: format!(" {}", self.style.string(s, self.style.value_quote, false)),
                rest: Vec::new(),
                block_scalar: false,
            }]);
        }
        let mut out = vec![shape.clone()];
        if compact && is_nested(value) && !shape.first.trim().is_empty() {
            let mut rest = vec![format!("  {}", shape.first.trim_start())];
            rest.extend(shape.rest);
            out.push(Shape {
                first: String::new(),
                rest,
                block_scalar: false,
            });
        }
        Ok(out)
    }

    fn entry_layouts(&self, value: &Value, keep: Keep) -> Result<Vec<Layout>, EditError> {
        let mapping = self.holder.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY;
        let indicator = child_token(
            &self.holder,
            if mapping {
                SyntaxKind::COLON
            } else {
                SyntaxKind::DASH
            },
        )
        .ok_or_else(|| self.layout_error("the entry has no indicator"))?;
        let from = end_of(&indicator);
        let col = self
            .entry_column()
            .ok_or_else(|| self.layout_error("the entry has no content"))?;
        let fragment = if mapping {
            Fragment::map_entry(&Value::String("k".into()), value, &self.style)?
        } else {
            Fragment::seq_item(value, &self.style)?
        };
        let skip = if mapping { "k:".len() } else { "-".len() };
        let shape = Shape {
            first: fragment.lines[0][skip..].to_string(),
            rest: fragment.lines[1..].to_vec(),
            block_scalar: fragment.lines.len() > 1 && !is_nested(value),
        };
        let region = self.region(Some(from))?;

        let mut layouts = Vec::new();
        let below = region.start > from && self.src[from..region.start].contains(['\n', '\r']);
        if below && !self.is_block_collection() {
            layouts = self.standalone_layouts(value, keep, None, &region)?;
        }

        let mut wanted = entry_comments(&self.holder);
        let mut kept = Vec::new();
        for token in self.comments_in(from..region.end) {
            if let Some(i) = wanted.iter().position(|w| w == payload(token.text())) {
                wanted.remove(i);
                kept.push(self.kept(&token));
            }
        }
        if let Some(header) = self.header_comment()
            && !kept.iter().any(|k| k.range == header.range)
        {
            kept.push(header);
        }
        if kept.len() > 1 {
            return if layouts.is_empty() {
                Err(EditError::unrepresentable(
                    "replace_value",
                    "the entry has a key comment and a trailing comment, and the new value \
                     leaves room for one; remove one of them first",
                ))
            } else {
                Ok(layouts)
            };
        }

        let gone = if self.is_block_collection() {
            from..region.end
        } else {
            region.start.max(from)..region.end
        };
        let dropped = self.dropped(gone, &kept);
        let comment = kept.first();
        let gained = comment.filter(|c| c.header).map(|c| c.raw.clone());
        match self.shapes(shape, value, comment, !mapping) {
            Ok(shapes) => layouts.extend(shapes.iter().map(|shape| Layout {
                range: from..region.end,
                text: self.after_indicator(shape, keep, comment, col, &region),
                dropped: dropped.clone(),
                gained: gained.clone(),
            })),
            Err(e) if layouts.is_empty() => return Err(e),
            Err(_) => {}
        }
        Ok(layouts)
    }

    fn root_layouts(&self, value: &Value, keep: Keep) -> Result<Vec<Layout>, EditError> {
        let region = self.region(None)?;

        let marker = child_token(&self.holder, SyntaxKind::DIRECTIVES_END)
            .map(|t| end_of(&t))
            .filter(|end| {
                *end <= region.start && !self.src[*end..region.start].contains(['\n', '\r'])
            });
        self.standalone_layouts(value, keep, marker, &region)
    }

    fn standalone_layouts(
        &self,
        value: &Value,
        keep: Keep,
        marker: Option<usize>,
        region: &Region,
    ) -> Result<Vec<Layout>, EditError> {
        let style = if is_nested(value) {
            self.style.inner()
        } else {
            self.style
        };
        let text = value
            .to_yaml_string_styled(&style)
            .map_err(EditError::from)?;
        let lines: Vec<String> = lines_of(&text).into_iter().map(str::to_string).collect();
        let block_scalar = lines.len() > 1 && !is_nested(value);
        let shape = if marker.is_some() && is_nested(value) {
            Shape {
                first: String::new(),
                rest: lines,
                block_scalar,
            }
        } else {
            Shape {
                first: format!(" {}", lines[0]),
                rest: lines[1..].to_vec(),
                block_scalar,
            }
        };
        let (from, col) = match marker {
            Some(end) => (end, 0),
            None => {
                let line = line_start(&self.src, region.start);
                if self.src[line..region.start].contains('\t') {
                    (line, 0)
                } else {
                    (region.start, self.column(region.start))
                }
            }
        };

        let mut kept: Vec<Kept> = if self.is_block_collection() {
            Vec::new()
        } else {
            self.comments_in(region.last..region.end)
                .iter()
                .map(|t| self.kept(t))
                .collect()
        };
        kept.extend(self.header_comment());
        kept.sort_by_key(|c| c.range.start);
        let dropped = self.dropped(from..region.end, &kept);
        let comment = kept.first();
        let gained = comment.filter(|c| c.header).map(|c| c.raw.clone());
        Ok(self
            .shapes(shape, value, comment, false)?
            .iter()
            .map(|shape| {
                let text = self.after_indicator(shape, keep, comment, col, region);
                Layout {
                    range: from..region.end,

                    text: match marker {
                        Some(_) => text,
                        None => text.strip_prefix(' ').unwrap_or(&text).to_string(),
                    },
                    dropped: dropped.clone(),
                    gained: gained.clone(),
                }
            })
            .collect())
    }

    fn flow_layouts(
        &self,
        value: &Value,
        keep: Keep,
        explicit: bool,
    ) -> Result<Vec<Layout>, EditError> {
        let empty_at = || {
            let indicator = match self.slot {
                Slot::Key => child_token(&self.holder, SyntaxKind::QUESTION),
                Slot::Value => child_token(&self.holder, SyntaxKind::COLON),
            };
            let at = usize::from(self.node.text_range().start());
            prop_tokens(&self.props)
                .pop()
                .or(indicator)
                .map(|t| end_of(&t))
                .filter(|before| *before <= at && self.src[*before..at].contains('#'))
                .unwrap_or(at)
        };
        let node_start = first_content(&self.node)
            .map(|t| start_of(&t))
            .unwrap_or_else(empty_at);
        let node_end = last_content(&self.node)
            .map(|t| end_of(&t))
            .unwrap_or(node_start);
        let start = match keep {
            Keep::All => node_start,
            Keep::Anchor | Keep::Nothing => self.props_start().unwrap_or(node_start),
        };
        let mut text = flow_value_text(value, &self.style)?;
        if keep == Keep::Anchor {
            let anchor = self.kept_props(keep);
            if !anchor.is_empty() {
                text = format!("{anchor} {text}");
            }
        }
        let before = &self.src[..start];

        if start == node_end
            && before
                .chars()
                .last()
                .is_some_and(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '[' | '{' | ','))
        {
            text.insert(0, ' ');
        }
        let after = &self.src[node_end..];

        if matches!(value, Value::Alias(_)) && after.starts_with(':') {
            text.push(' ');
        }

        let closing = if ends_with_break(&self.src[..node_end]) && start < node_end {
            self.nl
        } else {
            ""
        };
        let range = start..node_end;
        let mut out = vec![Layout {
            range: range.clone(),
            text: format!("{text}{closing}"),
            dropped: vec![range.clone()],
            gained: None,
        }];

        let to_colon = after.len() - after.trim_start_matches([' ', '\t', '\n', '\r']).len();
        let adjacent = after[to_colon..].strip_prefix(':').is_some_and(|rest| {
            !rest.starts_with([' ', '\t', '\n', '\r', ',', '}', ']']) && !rest.is_empty()
        });
        if adjacent && self.slot == Slot::Key && closing.is_empty() {
            out.push(Layout {
                range: start..node_end + to_colon + 1,
                text: format!("{}: ", text.trim_end()),
                dropped: vec![range.clone()],
                gained: None,
            });
        }

        if self.slot == Slot::Key
            && let Some(question) = child_token(&self.holder, SyntaxKind::QUESTION)
            && end_of(&question) <= start
            && self.src[end_of(&question)..start].contains(['\n', '\r'])
        {
            out.push(Layout {
                range: end_of(&question)..node_end,
                text: format!(" {text}{closing}"),
                dropped: vec![range.clone()],
                gained: None,
            });
        }
        if explicit {
            let (lead, tail) = if self.flow {
                ("? ".to_string(), String::new())
            } else {
                let col = self.entry_column().unwrap_or(0);
                ("? ".to_string(), format!("{}{}", self.nl, " ".repeat(col)))
            };

            let gap = after.len() - after.trim_start_matches([' ', '\t']).len();
            let end = if !self.flow && after[gap..].starts_with(':') {
                node_end + gap
            } else {
                node_end
            };
            if closing.is_empty() {
                out.push(Layout {
                    range: start..end,
                    text: format!("{lead}{}{tail}", text.trim_end()),
                    dropped: vec![range],
                    gained: None,
                });
            }
        }
        Ok(out)
    }

    fn key_layouts(&self, key: &Value, keep: Keep) -> Result<Vec<Layout>, EditError> {
        let explicit = child_token(&self.holder, SyntaxKind::QUESTION).is_none()
            && first_content(&self.holder).is_some_and(|first| {
                let start = start_of(&first);
                Some(start) == self.props_start()
                    || Some(start) == first_content(&self.node).map(|t| start_of(&t))
                    || first.kind() == SyntaxKind::COLON
            });
        self.flow_layouts(key, keep, explicit)
    }

    fn commit(
        &self,
        tree: &mut SyntaxTree,
        layouts: Vec<(Keep, Layout)>,
        mut refusal: Option<EditError>,
        reference: &Fragment,
        value: &Value,
    ) -> Result<Replaced, EditError> {
        for (keep, layout) in layouts {
            match self.attempt(tree, keep, layout, reference, value) {
                Ok(replaced) => return Ok(replaced),
                Err(e) => refusal = Some(e),
            }
        }
        Err(refusal.unwrap_or_else(|| {
            EditError::unrepresentable("replace_value", "the value has no way to be written")
        }))
    }

    fn attempt(
        &self,
        tree: &mut SyntaxTree,
        keep: Keep,
        layout: Layout,
        reference: &Fragment,
        value: &Value,
    ) -> Result<Replaced, EditError> {
        let (reference_props, reference_node) =
            slot_of(&reference.entry, self.slot).ok_or_else(|| {
                EditError::unrepresentable(
                    "replace_value",
                    "the value cannot be written faithfully",
                )
            })?;
        let expected_props: Vec<(SyntaxKind, String)> = match keep {
            Keep::All | Keep::Anchor => prop_tokens(&self.props)
                .into_iter()
                .filter(|t| keep == Keep::All || t.kind() == SyntaxKind::ANCHOR)
                .map(|t| (t.kind(), t.text().to_string()))
                .collect(),
            Keep::Nothing => prop_tokens(&reference_props)
                .into_iter()
                .map(|t| (t.kind(), t.text().to_string()))
                .collect(),
        };
        let mut comments = entry_comments(&self.holder);

        if let Some(gained) = layout.gained.as_deref().map(payload)
            && !comments.iter().any(|c| c == gained)
        {
            comments.push(gained.to_string());
        }
        comments.sort();
        let patch = Patch::replace_range(layout.range.clone(), layout.text.clone());
        replace_text(tree, vec![patch], |old, new| {
            let replaced = Compare::replace(old, new, &self.holder, self.slot, &layout.dropped)?;
            let props: Vec<(SyntaxKind, String)> = prop_tokens(&replaced.props)
                .into_iter()
                .map(|t| (t.kind(), t.text().to_string()))
                .collect();
            if props != expected_props {
                return Err("the anchor or tag of the node would change".to_string());
            }
            Compare::default()
                .nodes(&reference_node, &replaced.node)
                .map_err(|e| format!("the new value does not read back as written: {e}"))?;

            if keep != Keep::Nothing && props.iter().any(|(kind, _)| *kind == SyntaxKind::TAG) {
                reads_as(&replaced.node, value)?;
            }
            if entry_comments(&replaced.holder) != comments {
                return Err(
                    "a comment of the entry would no longer be its key or trailing comment"
                        .to_string(),
                );
            }
            Ok(replaced)
        })
    }
}

fn reads_as(node: &SyntaxNode, value: &Value) -> Result<(), String> {
    let options = DecodeOptions {
        expand_aliases: false,
        merge_keys: MergeKeys::Literal,
        ..DecodeOptions::default()
    };
    let read = Node::cast(node.clone()).and_then(|n| Value::from_node_with(&n, &options).ok());
    match read {
        Some(read) if crate::value::same_shape(read.without_tag(), value) => Ok(()),
        _ => Err("under its tag the scalar would not read back as written".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Stream;
    use crate::quoting::ScalarText;

    fn node_at(tree: &SyntaxTree, path: &str) -> SyntaxNode {
        let stream = Stream::cast(tree.root().clone()).expect("stream");
        let mut node = stream
            .documents()
            .next()
            .and_then(|d| d.root_node())
            .expect("root node");
        for step in path.split('/').filter(|s| !s.is_empty()) {
            let next = if let Some(mapping) = node.as_mapping() {
                let pairs: Vec<_> = mapping.pairs().collect();
                match step.parse::<usize>() {
                    Ok(i) => pairs[i].1.clone(),
                    Err(_) => pairs
                        .iter()
                        .find(|(k, _)| match k {
                            Some(Node::Scalar(s)) => s.decoded_text().ok().as_deref() == Some(step),
                            _ => false,
                        })
                        .and_then(|(_, v)| v.clone()),
                }
            } else {
                let sequence = node.as_sequence().expect("a collection on the path");
                sequence.iter().nth(step.parse().expect("an index"))
            };
            node = next.unwrap_or_else(|| panic!("no node at {step:?} of {path:?}"));
        }
        node.syntax().clone()
    }

    fn run(
        source: &str,
        edit: impl FnOnce(&mut SyntaxTree) -> Result<SyntaxNode, EditError>,
    ) -> Result<String, EditError> {
        let mut tree = crate::parse(source).expect("source parses");
        match edit(&mut tree) {
            Ok(live) => {
                assert!(
                    live.ancestors().any(|n| &n == tree.root()),
                    "returned node is live"
                );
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

    fn replace(source: &str, path: &str, value: Value) -> Result<String, EditError> {
        run(source, |tree| {
            let node = node_at(tree, path);
            replace_value(tree, &node, &value, &LayoutOptions::default())
        })
    }

    #[track_caller]
    fn check(source: &str, path: &str, value: impl Into<Value>, expected: &str) {
        let value = value.into();
        assert_eq!(
            replace(source, path, value.clone()).as_deref(),
            Ok(expected),
            "{path:?} := {value:?} in {source:?}"
        );
    }

    #[track_caller]
    fn refused(source: &str, path: &str, value: impl Into<Value>, reason: &str) {
        let err = replace(source, path, value.into()).unwrap_err();
        assert!(err.to_string().contains(reason), "{source:?}: {err}");
    }

    fn map(pairs: &[(&str, Value)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (Value::from(*k), v.clone()))
                .collect(),
        )
    }

    fn seq(items: &[Value]) -> Value {
        Value::Array(items.to_vec())
    }

    fn ab() -> Value {
        map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))])
    }

    #[test]
    fn scalar_over_scalar_keeps_the_quote_style() {
        check("k: v\n", "k", "w", "k: w\n");
        check("k: v\n", "k", "a: b", "k: 'a: b'\n");
        check("k: v\n", "k", "5", "k: '5'\n");
        check("k: v\n", "k", " pad ", "k: \" pad \"\n");

        check("k: 'v'\n", "k", "w", "k: 'w'\n");
        check("k: 'v'\n", "k", "it's", "k: 'it''s'\n");
        check("k: 'v'\n", "k", "a\tb", "k: \"a\\tb\"\n");

        check("k: \"v\"\n", "k", "w", "k: \"w\"\n");
        check("k: \"v\"\n", "k", "say \"hi\"", "k: \"say \\\"hi\\\"\"\n");

        check("k: v\n", "k", "a\nb", "k: \"a\\nb\"\n");
        check("k: 'v'\n", "k", "a\nb", "k: \"a\\nb\"\n");

        check("k: 'v'\n", "k", Value::Integer(7), "k: 7\n");
        check("k: \"v\"\n", "k", true, "k: true\n");
        check("k: v\n", "k", Value::Null, "k: null\n");
        check("k: v\n", "k", 1.5, "k: 1.5\n");
        check("k: v\n", "k", f64::INFINITY, "k: .inf\n");
        check("k: v\n", "k", f64::NAN, "k: .nan\n");
        check("k: v\n", "k", 1e300, "k: 1.0e+300\n");
    }

    #[test]
    fn scalar_over_scalar_keeps_everything_around_it() {
        check("k:   v   # c\n", "k", "w", "k:   w   # c\n");
        check("k: # one\n  v # two\n", "k", "w", "k: # one\n  w # two\n");
        check("k:\n  # note\n  v\n", "k", "w", "k:\n  # note\n  w\n");
        check("k: &a !!str v # c\n", "k", "w", "k: &a !!str w # c\n");
        check("- v # c\n- x\n", "0", "w", "- w # c\n- x\n");
        check("k: foo\n  bar # c\nz: 1\n", "k", "w", "k: w # c\nz: 1\n");
        check("k: v", "k", "w", "k: w");
        check("k: v\r\nz: 1\r\n", "k", "w", "k: w\r\nz: 1\r\n");
        check("{a: x, b: 'y'}\n", "b", "it's", "{a: x, b: 'it''s'}\n");
        check("[a, b]\n", "1", "x, y", "[a, 'x, y']\n");
        check("--- v # c\n", "", "w", "--- w # c\n");
        check("v\n", "", Value::Integer(1), "1\n");
    }

    #[test]
    fn a_tag_stays_while_the_value_reads_the_same_under_it() {
        check("k: !!str 5\n", "k", "x", "k: !!str x\n");

        check("k: !!str 5\n", "k", Value::Integer(7), "k: 7\n");
        check(
            "k: &a !!str 5 # c\n",
            "k",
            Value::Integer(7),
            "k: &a 7 # c\n",
        );
        check("k: !custom v\n", "k", "w", "k: !custom w\n");
        check("{k: !!str 5}\n", "k", true, "{k: true}\n");
    }

    #[test]
    fn an_empty_value_is_a_scalar() {
        check("a:\nb: 1\n", "a", Value::Integer(5), "a: 5\nb: 1\n");
        check("a: # c\nb: 1\n", "a", Value::Integer(5), "a: 5 # c\nb: 1\n");
        check("a: &x\nb: 1\n", "a", Value::Integer(5), "a: &x 5\nb: 1\n");
        check("a: !!str\n", "a", "x", "a: !!str x\n");
        check("-\n- b\n", "0", "x", "- x\n- b\n");
        check("- # c\n", "0", "x", "- x # c\n");
        check("? a\n:\n", "a", "x", "? a\n: x\n");
        check("{a: , b: 1}\n", "a", "x", "{a: x, b: 1}\n");
        check("{a:}\n", "a", "x", "{a: x}\n");
        check("a:", "a", ab(), "a:\n  a: 1\n  b: 2");
        check("a:\n", "a", "x\ny\n", "a: |\n  x\n  y\n");
    }

    #[test]
    fn block_scalar_keeps_its_style() {
        check("k: |\n  old\nz: 1\n", "k", "new\n", "k: |\n  new\nz: 1\n");

        check("k: |\n  old\nz: 1\n", "k", "new", "k: |-\n  new\nz: 1\n");
        check(
            "k: |-\n  old\nz: 1\n",
            "k",
            "a\nb\n\n",
            "k: |+\n  a\n  b\n\nz: 1\n",
        );
        check(
            "k: |+\n  old\n\nz: 1\n",
            "k",
            "new\n",
            "k: |\n  new\nz: 1\n",
        );

        check(
            "k: |\n      old\nz: 1\n",
            "k",
            "a\nb\n",
            "k: |\n      a\n      b\nz: 1\n",
        );
        check(
            "- k: |\n    old\n",
            "0/k",
            "a\nb\n",
            "- k: |\n    a\n    b\n",
        );

        check("k: |\n  old\n", "k", " a\nb\n", "k: |2\n   a\n  b\n");
        check("k: |\n    old\n", "k", " a\n", "k: |4\n     a\n");

        check(
            "k: >\n  old text\nz: 1\n",
            "k",
            "new text\n",
            "k: >\n  new text\nz: 1\n",
        );
        check("k: >-\n  old\n", "k", "a\nb", "k: >-\n  a\n\n  b\n");
        check("k: >\n  old\n", "k", "a\n\nb\n", "k: >\n  a\n\n\n  b\n");

        check("k: >\n  old\n", "k", "a\n b\n", "k: |\n  a\n   b\n");

        check("k: |\n  old", "k", "new\n", "k: |\n  new\n");
        check("k: |\n  old\n", "k", "new", "k: |-\n  new\n");
        check(
            "k: |\r\n  old\r\nz: 1\r\n",
            "k",
            "a\nb\n",
            "k: |\r\n  a\r\n  b\r\nz: 1\r\n",
        );
        check("--- |\n  old\n", "", "new\n", "--- |\n  new\n");
        check("k: &a |\n  old\n", "k", "new\n", "k: &a |\n  new\n");
    }

    #[test]
    fn block_scalar_falls_back_when_the_style_cannot_hold_the_value() {
        check(
            "k: |\n  old\nz: 1\n",
            "k",
            "a \nb\n",
            "k: \"a \\nb\\n\"\nz: 1\n",
        );
        check("k: |\n  old\nz: 1\n", "k", "", "k: ''\nz: 1\n");

        check(
            "k: |\n  old\nz: 1\n",
            "k",
            Value::Integer(5),
            "k: 5\nz: 1\n",
        );
        check("k: &a >-\n  old\nz: 1\n", "k", true, "k: &a true\nz: 1\n");
        check("- |\n  old\n- x\n", "0", ab(), "- a: 1\n  b: 2\n- x\n");
        check("k: |\n  old", "k", Value::Integer(5), "k: 5");

        check(
            "k: | # c\n  old\n",
            "k",
            "new\n",
            "k: | # c\n  old\n".replace("old", "new").as_str(),
        );

        check("k: | # c\n  old\n", "k", Value::Integer(5), "k: 5 # c\n");
        check(
            "k: > # c\n  old\nz: 1\n",
            "k",
            ab(),
            "k: # c\n  a: 1\n  b: 2\nz: 1\n",
        );
    }

    #[test]
    fn scalar_to_collection_and_back() {
        check("k: v\nz: 1\n", "k", ab(), "k:\n  a: 1\n  b: 2\nz: 1\n");
        check("k:\n  a: 1\n  b: 2\nz: 1\n", "k", "v", "k: v\nz: 1\n");
        check(
            "k: v\n",
            "k",
            seq(&[Value::Integer(1), ab()]),
            "k:\n  - 1\n  - a: 1\n    b: 2\n",
        );
        check(
            "k:\n- a\n- b\nz: 1\n",
            "k",
            ab(),
            "k:\n  a: 1\n  b: 2\nz: 1\n",
        );
        check("k: v\n", "k", map(&[]), "k: {}\n");
        check("k:\n  a: 1\n", "k", seq(&[]), "k: []\n");
        check("k: [1, 2]\nz: 1\n", "k", ab(), "k:\n  a: 1\n  b: 2\nz: 1\n");
        check("k: {a: 1}\n", "k", Value::Integer(5), "k: 5\n");
        check("k: v", "k", ab(), "k:\n  a: 1\n  b: 2");
        check("k: v\r\n", "k", ab(), "k:\r\n  a: 1\r\n  b: 2\r\n");

        check(
            "top:\n    k: v\n    z: 1\n",
            "top/k",
            ab(),
            "top:\n    k:\n        a: 1\n        b: 2\n    z: 1\n",
        );

        check(
            "k:\n  a: 1\nz: 1\n",
            "k",
            "x\ny\n",
            "k: |\n  x\n  y\nz: 1\n",
        );
        check("k: *x\n", "k", "x\ny", "k: |-\n  x\n  y\n");

        check("k:\n  a: |\n    t\nz: 1\n", "k", "v", "k: v\nz: 1\n");
    }

    #[test]
    fn sequence_items() {
        check("- v\n- x\n", "0", ab(), "- a: 1\n  b: 2\n- x\n");
        check("- a: 1\n  b: 2\n- x\n", "0", "v", "- v\n- x\n");
        check(
            "- a: 1\n  b: 2\n- x\n",
            "0",
            seq(&[Value::Integer(1)]),
            "-\n  - 1\n- x\n",
        );
        check("- - 1\n  - 2\n", "0", ab(), "- a: 1\n  b: 2\n");
        check("-\n  a: 1\n", "0", "v", "- v\n");
        check("k:\n  - v\n", "k/0", ab(), "k:\n  - a: 1\n    b: 2\n");

        check(
            "- a: 1\n  b: 2\n",
            "0/a",
            ab(),
            "- a:\n    a: 1\n    b: 2\n  b: 2\n",
        );
        check("- a:\n    x: 1\n  b: 2\n", "0/a", "v", "- a: v\n  b: 2\n");
        check("- - a\n  - b\n", "0/0", ab(), "- - a: 1\n    b: 2\n  - b\n");
    }

    #[test]
    fn document_root() {
        check("v\n", "", ab(), "a: 1\nb: 2\n");
        check("a: 1\nb: 2\n", "", "v", "v\n");
        check("a: 1\nb: 2\n", "", seq(&[Value::Integer(1)]), "- 1\n");
        check("--- v\n", "", ab(), "---\na: 1\nb: 2\n");
        check("---\na: 1\n", "", "v", "---\nv\n");
        check("--- {a: 1}\n...\n", "", Value::Integer(5), "--- 5\n...\n");
        check(
            "%YAML 1.2\n---\na: 1\n---\nb: 2\n",
            "",
            "v",
            "%YAML 1.2\n---\nv\n---\nb: 2\n",
        );
        check("# top\na: 1\n# end\n", "", "v", "# top\nv\n# end\n");
        check("  a: 1\n  b: 2\n", "", ab(), "  a: 1\n  b: 2\n");
        check(
            "  a: 1\n",
            "",
            seq(&[Value::Integer(1), Value::Integer(2)]),
            "  - 1\n  - 2\n",
        );
        check("a: 1", "", "v", "v");
        check("a: 1\n", "", "x\ny\n", "|\n  x\n  y\n");
        check("--- &a v\n", "", ab(), "---\na: 1\nb: 2\n");
        check("v # c\n", "", ab(), "a: 1 # c\nb: 2\n");
        check("--- v # c\n", "", ab(), "--- # c\na: 1\nb: 2\n");
    }

    #[test]
    fn inside_flow_collections() {
        check("[a, b]\n", "0", ab(), "[{a: 1, b: 2}, b]\n");
        check(
            "{k: v}\n",
            "k",
            seq(&[Value::Integer(1), "x".into()]),
            "{k: [1, x]}\n",
        );
        check("{k: [1, 2], z: 1}\n", "k", "v", "{k: v, z: 1}\n");
        check("k: [a, {b: 1}]\n", "k/1", "x\ny", "k: [a, \"x\\ny\"]\n");
        check(
            "[\n  a, # one\n  b\n]\n",
            "0",
            ab(),
            "[\n  {a: 1, b: 2}, # one\n  b\n]\n",
        );
        check("[a: 1]\n", "0", "v", "[v]\n");
        check("[a: 1]\n", "0/a", ab(), "[a: {a: 1, b: 2}]\n");
        check("{k: &x v}\n", "k", ab(), "{k: {a: 1, b: 2}}\n");
        check("{k: *x}\n", "k", "v", "{k: v}\n");
    }

    #[test]
    fn the_entrys_comments_stay() {
        check(
            "k: v # c\nz: 1\n",
            "k",
            ab(),
            "k: # c\n  a: 1\n  b: 2\nz: 1\n",
        );
        check("k: # c\n  a: 1\nz: 1\n", "k", "v", "k: v # c\nz: 1\n");
        check(
            "k: # c\n  a: 1\nz: 1\n",
            "k",
            seq(&[Value::Integer(1)]),
            "k: # c\n  - 1\nz: 1\n",
        );
        check("k:   v   # c\n", "k", ab(), "k:   # c\n  a: 1\n  b: 2\n");
        check("k:\n  v # c\n", "k", ab(), "k: # c\n  a: 1\n  b: 2\n");
        check("k: [1,\n  2] # c\n", "k", ab(), "k: # c\n  a: 1\n  b: 2\n");
        check("k: *x # c\n", "k", "v", "k: v # c\n");

        check("- v # c\n", "0", ab(), "- a: 1 # c\n  b: 2\n");
        check("- a: 1 # c\n  b: 2\n", "0", "v", "- v # c\n");

        check(
            "- v # c\n",
            "0",
            map(&[("a", ab())]),
            "- # c\n  a:\n    a: 1\n    b: 2\n",
        );

        check("k: # c\n  a: 1\n", "k", "x\ny\n", "k: \"x\\ny\\n\" # c\n");

        check(
            "# top\nk: # c\n  # lead\n  a: 1 # x\n  b: 2 # y\n# after\nz: 1\n",
            "k",
            "v",
            "# top\nk: v # c\n# after\nz: 1\n",
        );
        check("k: [1, # in\n  2]\n", "k", "v", "k: v\n");
    }

    #[test]
    fn a_comment_without_a_place_is_refused() {
        refused(
            "k: # one\n  *x # two\n",
            "k",
            ab(),
            "a comment of the entry would no longer be",
        );

        check("k:\n  # note\n  *x\n", "k", "v", "k:\n  # note\n  v\n");
        check(
            "k: # c\n  # note\n  v\nz: 1\n",
            "k",
            ab(),
            "k: # c\n  # note\n  a: 1\n  b: 2\nz: 1\n",
        );
        check("k: # one\n  *x # two\n", "k", "v", "k: # one\n  v # two\n");
    }

    #[test]
    fn properties_go_with_a_replaced_node() {
        check("k: &a\n  x: 1\nz: 1\n", "k", "v", "k: v\nz: 1\n");
        check("k: !!map\n  x: 1\n", "k", ab(), "k:\n  a: 1\n  b: 2\n");
        check("k: &a v\n", "k", ab(), "k:\n  a: 1\n  b: 2\n");
        check("k: &a [1]\n", "k", "v", "k: v\n");

        let anchored = Value::Anchored("n".into(), Box::new(ab()));
        check("k: &a v\n", "k", anchored, "k: &n\n  a: 1\n  b: 2\n");
        check(
            "k: v\n",
            "k",
            Value::Anchored("n".into(), Box::new("w".into())),
            "k: &n w\n",
        );
        let tagged = |value: Value| Value::Tagged("!t".into(), Box::new(value));
        check("k: !old v\n", "k", tagged("w".into()), "k: !t w\n");
        check(
            "k: v # c\n",
            "k",
            tagged(ab()),
            "k: !t # c\n  a: 1\n  b: 2\n",
        );
        check(
            "[a, b]\n",
            "0",
            tagged(seq(&[Value::Integer(1)])),
            "[!t [1], b]\n",
        );
    }

    #[test]
    fn references_are_not_checked() {
        check("a: &x\n  k: 1\nb: *x\n", "a", "v", "a: v\nb: *x\n");
        check("a: &x 1\nb: *x\n", "a", ab(), "a:\n  a: 1\n  b: 2\nb: *x\n");
        check("a: 1\n", "a", Value::Alias("nope".into()), "a: *nope\n");
        check(
            "a: &x 1\nb: 2\n",
            "b",
            Value::Anchored("x".into(), Box::new(Value::Integer(3))),
            "a: &x 1\nb: &x 3\n",
        );
        check(
            "a: &x\n  k: 1\n",
            "a/k",
            Value::Alias("x".into()),
            "a: &x\n  k: *x\n",
        );

        check(
            "a: *nope\nb: 1\n",
            "b",
            ab(),
            "a: *nope\nb:\n  a: 1\n  b: 2\n",
        );
        check("a: &x [*x]\nb: 1\n", "b", "v", "a: &x [*x]\nb: v\n");
    }

    #[test]
    fn wrong_targets_are_errors() {
        let mut tree = crate::parse("k: v\n").unwrap();
        let key = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::SCALAR)
            .unwrap();
        let err = replace_value(
            &mut tree,
            &key,
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("a mapping key, not a value"),
            "{err}"
        );
        let entry = key.parent().unwrap();
        let err = replace_value(
            &mut tree,
            &entry,
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );
        assert_eq!(tree.emit(), "k: v\n");

        let value = node_at(&tree, "k");
        replace_value(
            &mut tree,
            &value,
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        replace_value(
            &mut tree,
            &value,
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "k: 2\n");
    }

    #[test]
    fn a_value_past_the_nesting_limit_is_an_error() {
        let mut deep = Value::Integer(1);
        for _ in 0..crate::ParseOptions::DEFAULT_MAX_DEPTH {
            deep = Value::Array(vec![deep]);
        }
        let err = replace("k: v\n", "k", deep).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
    }

    fn first_map(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| {
                matches!(
                    n.kind(),
                    SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING
                )
            })
            .expect("a mapping")
    }

    fn rename_at(source: &str, index: usize, new: Value) -> Result<String, EditError> {
        run(source, |tree| {
            let map = first_map(tree);
            rename_key_at(tree, &map, index, new)
        })
    }

    #[track_caller]
    fn renamed(source: &str, index: usize, new: impl Into<Value>, expected: &str) {
        let new = new.into();
        assert_eq!(
            rename_at(source, index, new.clone()).as_deref(),
            Ok(expected),
            "entry {index} := {new:?} in {source:?}"
        );
    }

    #[test]
    fn rename_keeps_style_properties_value_and_comments() {
        renamed("a: 1\nb: 2\n", 0, "z", "z: 1\nb: 2\n");
        renamed("'a': 1\n", 0, "z", "'z': 1\n");
        renamed("\"a\": 1\n", 0, "z", "\"z\": 1\n");
        renamed("a: 1\n", 0, "x: y", "'x: y': 1\n");
        renamed("a: 1\n", 0, "5", "'5': 1\n");
        renamed("a: 1\n", 0, Value::Integer(5), "5: 1\n");
        renamed("'a': 1\n", 0, Value::Null, "null: 1\n");
        renamed("a: 1\n", 0, "x\ny", "\"x\\ny\": 1\n");
        renamed(
            "# lead\n&k !!str a: # kc\n  x: 1 # t\nb: 2\n",
            0,
            "z",
            "# lead\n&k !!str z: # kc\n  x: 1 # t\nb: 2\n",
        );
        renamed("a  :   1 # c\n", 0, "z", "z  :   1 # c\n");
        renamed("- a: 1\n  b: 2\n", 1, "z", "- a: 1\n  z: 2\n");
        renamed("{a: 1, 'b': 2}\n", 1, "z", "{a: 1, 'z': 2}\n");
        renamed("[a: 1]\n", 0, "z", "[z: 1]\n");
        renamed("? a\n: 1\n", 0, "z", "? z\n: 1\n");
        renamed("a:\n", 0, "z", "z:\n");
        renamed("{a}\n", 0, "z", "{z}\n");

        renamed("!!str 1: x\n", 0, "2", "!!str '2': x\n");
        renamed("!!str 1: x\n", 0, Value::Integer(2), "2: x\n");
    }

    #[test]
    fn rename_to_and_from_other_kinds_of_key() {
        let list = seq(&["x".into(), Value::Integer(1)]);
        renamed("? [a, b]\n: 1\n", 0, "z", "? z\n: 1\n");
        renamed("? [a, b]\n: 1\n", 0, list.clone(), "? [x, 1]\n: 1\n");
        renamed("? - a\n  - b\n: 1\n", 0, "z", "? z\n: 1\n");
        renamed("? |\n  text\n: 1\n", 0, "z", "? z\n: 1\n");
        renamed(": 1\n", 0, "z", "z: 1\n");

        renamed("?\n- a\n- b\n: 1\n", 0, "z", "? z\n: 1\n");

        renamed("{ \"k\":v }\n", 0, "z", "{ \"z\":v }\n");
        renamed("{ \"k\":v }\n", 0, Value::Integer(7), "{ 7: v }\n");

        renamed("a: 1 # c\nb: 2\n", 0, list.clone(), "[x, 1]: 1 # c\nb: 2\n");
        renamed("- a: 1\n  b: 2\n", 1, list.clone(), "- a: 1\n  [x, 1]: 2\n");
        renamed("{a: 1}\n", 0, list, "{[x, 1]: 1}\n");
        renamed("a: 1\n", 0, Value::Alias("n".into()), "*n : 1\n");
        renamed("*n : 1\n", 0, "z", "z : 1\n");
        renamed(
            "&k a: 1\n",
            0,
            Value::Anchored("m".into(), Box::new("z".into())),
            "&m z: 1\n",
        );
    }

    #[test]
    fn rename_to_an_existing_key_is_an_error() {
        let err = rename_at("a: 1\nb: 2\nc: 3\n", 0, "c".into()).unwrap_err();
        assert!(matches!(err, EditError::KeyExists(_)));
        assert_eq!(err.to_string(), "key \"c\" already exists at $");

        let err = rename_at("a: 1\n0x1: 2\n", 0, Value::Integer(1)).unwrap_err();
        assert!(matches!(err, EditError::KeyExists(_)), "{err}");
        renamed("a: 1\n'1': 2\n", 0, Value::Integer(1), "1: 1\n'1': 2\n");

        renamed("a: 1\nb: 2\n", 0, "a", "a: 1\nb: 2\n");

        let err = rename_at("&x a: 1\nc: 3\n", 1, "a".into()).unwrap_err();
        assert!(matches!(err, EditError::KeyExists(_)), "{err}");

        renamed(
            "a: &x 1\n*x : 2\nc: 3\n",
            2,
            Value::Integer(1),
            "a: &x 1\n*x : 2\n1: 3\n",
        );
        let err = rename_at("*x : 2\nc: 3\n", 1, Value::Alias("x".into())).unwrap_err();
        assert!(matches!(err, EditError::ComplexKeyExists { .. }), "{err}");
    }

    #[test]
    fn rename_by_key() {
        let by_key = |source: &str, old: Value, new: &str| {
            run(source, |tree| {
                let map = first_map(tree);
                rename_key(tree, &map, &old, new)
            })
        };
        assert_eq!(
            by_key("a: 1\nb: 2\n", "b".into(), "z").as_deref(),
            Ok("a: 1\nz: 2\n")
        );
        assert_eq!(
            by_key("1: x\n'1': y\n", Value::Integer(1), "z").as_deref(),
            Ok("z: x\n'1': y\n")
        );
        assert!(matches!(
            by_key("a: 1\n", "nope".into(), "z"),
            Err(EditError::NotFound(_))
        ));
        assert!(matches!(
            by_key("a: 1\nb: 2\na: 3\n", "a".into(), "z"),
            Err(EditError::AmbiguousKey(_))
        ));

        renamed("a: 1\nb: 2\na: 3\n", 2, "z", "a: 1\nb: 2\nz: 3\n");
    }

    #[test]
    fn rename_reports_wrong_input() {
        let err = rename_at("a: 1\n", 1, "z".into()).unwrap_err();
        assert_eq!(
            err,
            EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(vec![], 1, 1))
        );
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::BLOCK_SEQUENCE)
            .unwrap();
        let err = rename_key_at(&mut tree, &seq, 0, "z").unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );

        renamed("? &a\n: 1\n", 0, "z", "? &a z\n: 1\n");
    }
}
