use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use rowan::{TextRange, TextSize};

use crate::ast::{
    AliasNode, Anchor, AstNode, Document, Node, Scalar, ScalarStyle, Stream, Tag, TagError,
    TagHandles, anchor_of, anchor_of_properties_alone, bindings, document_of, tag_of,
    tag_of_properties_alone,
};
use crate::quoting::ScalarText;
use crate::schema::{Core, Plain, infer_plain, out_of_range_number, typed};
use crate::value::Value;
use crate::value::key::{KeyEq, describe, first_duplicate};
use crate::{SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodeOptions {
    pub duplicate_keys: DuplicateKeys,

    pub big_numbers: BigNumbers,

    pub expand_aliases: bool,

    pub max_alias_depth: usize,

    pub max_expanded_nodes: usize,

    pub merge_keys: MergeKeys,

    pub unknown_tags: UnknownTags,

    pub tag_mismatch: TagMismatch,
}

impl DecodeOptions {
    #[must_use]
    pub fn with_duplicate_keys(mut self, duplicate_keys: DuplicateKeys) -> Self {
        self.duplicate_keys = duplicate_keys;
        self
    }

    #[must_use]
    pub fn with_big_numbers(mut self, big_numbers: BigNumbers) -> Self {
        self.big_numbers = big_numbers;
        self
    }

    #[must_use]
    pub fn with_expand_aliases(mut self, expand_aliases: bool) -> Self {
        self.expand_aliases = expand_aliases;
        self
    }

    #[must_use]
    pub fn with_max_alias_depth(mut self, max_alias_depth: usize) -> Self {
        self.max_alias_depth = max_alias_depth;
        self
    }

    #[must_use]
    pub fn with_max_expanded_nodes(mut self, max_expanded_nodes: usize) -> Self {
        self.max_expanded_nodes = max_expanded_nodes;
        self
    }

    #[must_use]
    pub fn with_merge_keys(mut self, merge_keys: MergeKeys) -> Self {
        self.merge_keys = merge_keys;
        self
    }

    #[must_use]
    pub fn with_unknown_tags(mut self, unknown_tags: UnknownTags) -> Self {
        self.unknown_tags = unknown_tags;
        self
    }

    #[must_use]
    pub fn with_tag_mismatch(mut self, tag_mismatch: TagMismatch) -> Self {
        self.tag_mismatch = tag_mismatch;
        self
    }

    pub const DEFAULT_MAX_ALIAS_DEPTH: usize = 5;

    pub const DEFAULT_MAX_EXPANDED_NODES: usize = 1_000_000;
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            duplicate_keys: DuplicateKeys::default(),
            big_numbers: BigNumbers::default(),
            expand_aliases: true,
            max_alias_depth: Self::DEFAULT_MAX_ALIAS_DEPTH,
            max_expanded_nodes: Self::DEFAULT_MAX_EXPANDED_NODES,
            merge_keys: MergeKeys::default(),
            unknown_tags: UnknownTags::default(),
            tag_mismatch: TagMismatch::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum UnknownTags {
    #[default]
    Keep,

    Ignore,

    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TagMismatch {
    #[default]
    Error,

    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum MergeKeys {
    #[default]
    Refuse,

    On,

    Literal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DuplicateKeys {
    #[default]
    Keep,

    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BigNumbers {
    #[default]
    Error,

    Str,

    Marked,
}

pub const BIG_INTEGER_TAG: &str = "tag:yamlito,big-integer";

pub const BIG_FLOAT_TAG: &str = "tag:yamlito,big-float";

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValueError {
    pub kind: ValueErrorKind,

    pub offset: TextSize,

    pub message: String,

    span: Option<TextRange>,

    problem_len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueErrorKind {
    NotAStream,

    MultipleDocuments,

    InvalidScalar,

    DuplicateKey,

    UndefinedAlias,

    RecursiveAlias,

    AliasDepth,

    ExpandedNodes,

    MergeKeyRefused,

    MergeKeyUnexpanded,

    MergeSourceNotMapping,

    MergeSourceDuplicateKey,

    NumberOutOfRange,

    UnknownTag,

    TagMismatch,

    UndefinedTagHandle,

    InvalidTag,
}

impl ValueError {
    fn at(kind: ValueErrorKind, range: TextRange, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            kind,
            offset: range.start(),
            span: Some(range),
            problem_len: message.len(),
            message,
        }
    }

    fn general(kind: ValueErrorKind, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            kind,
            offset: TextSize::from(0),
            span: None,
            problem_len: message.len(),
            message,
        }
    }

    fn hint(mut self, hint: &str) -> Self {
        self.message.push_str(hint);
        self
    }

    pub fn problem(&self) -> &str {
        self.message
            .get(..self.problem_len)
            .unwrap_or(&self.message)
    }

    pub(crate) fn without_setting(&self) -> String {
        format!("{} at byte {}", self.problem(), u32::from(self.offset))
    }

    pub fn text_range(&self) -> Option<TextRange> {
        self.span
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        crate::error::line_col(self.offset, source)
    }

    pub fn position(&self, source: &str) -> crate::LineCol {
        crate::LineCol::of(self.offset, source)
    }
}

impl std::fmt::Display for ValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}", self.message, u32::from(self.offset))
    }
}

impl std::error::Error for ValueError {}

impl Value {
    pub fn from_tree(tree: &SyntaxTree) -> Result<Value, ValueError> {
        Self::from_tree_with(tree, &DecodeOptions::default())
    }

    pub fn from_tree_with(tree: &SyntaxTree, options: &DecodeOptions) -> Result<Value, ValueError> {
        let stream = Stream::cast(tree.root().clone())
            .ok_or_else(|| ValueError::general(ValueErrorKind::NotAStream, "not a YAML stream"))?;
        let mut docs = stream.documents();
        let Some(doc) = docs.next() else {
            return Ok(Value::Null);
        };
        if let Some(second) = docs.next() {
            return Err(ValueError::at(
                ValueErrorKind::MultipleDocuments,
                second.syntax().text_range(),
                "multi-document streams are not supported",
            ));
        }
        doc_value(&doc, &mut Context::new(options))
    }

    pub fn from_stream(tree: &SyntaxTree) -> Result<Vec<Value>, ValueError> {
        Self::from_stream_with(tree, &DecodeOptions::default())
    }

    pub fn from_stream_with(
        tree: &SyntaxTree,
        options: &DecodeOptions,
    ) -> Result<Vec<Value>, ValueError> {
        let stream = Stream::cast(tree.root().clone())
            .ok_or_else(|| ValueError::general(ValueErrorKind::NotAStream, "not a YAML stream"))?;
        let mut ctx = Context::new(options);
        stream
            .documents()
            .filter(|doc| !is_empty_marker_document(doc))
            .map(|doc| doc_value(&doc, &mut ctx))
            .collect()
    }

    pub fn from_node(node: &Node) -> Result<Value, ValueError> {
        Value::from_node_with(node, &DecodeOptions::default())
    }

    pub fn from_node_with(node: &Node, options: &DecodeOptions) -> Result<Value, ValueError> {
        from_node(node, &mut Context::new(options))
    }
}

pub(crate) struct Context {
    options: DecodeOptions,

    frame: Frame,

    expanding: usize,

    outermost: Option<(TextRange, String)>,

    fragment: bool,
    doc: Option<DocumentState>,
}

#[derive(Default)]
struct Frame {
    expanded: usize,

    alias_depth: usize,
}

struct DocumentState {
    scope: SyntaxNode,

    bindings: Option<HashMap<TextSize, Option<Anchor>>>,

    expansions: HashMap<TextSize, Rc<Expansion>>,

    handles: Option<TagHandles>,
}

struct NodeTag {
    range: TextRange,

    written: String,

    name: Option<String>,
}

enum Content {
    Empty,
    Text { text: String, plain: bool },
}

impl Content {
    fn of(scalar: &Scalar) -> Result<Self, ValueError> {
        if scalar.is_null() {
            return Ok(Content::Empty);
        }
        let text = scalar.decoded_text().map_err(|e| {
            ValueError::at(
                ValueErrorKind::InvalidScalar,
                scalar.syntax().text_range(),
                format!("{e}"),
            )
        })?;
        Ok(Content::Text {
            text,
            plain: scalar.style() == Some(ScalarStyle::Plain),
        })
    }

    fn into_text(self) -> String {
        match self {
            Content::Empty => String::new(),
            Content::Text { text, .. } => text,
        }
    }

    fn describe(&self) -> String {
        match self {
            Content::Empty => "an empty node".to_string(),
            Content::Text { text, .. } if text.chars().count() > 40 => {
                let start: String = text.chars().take(40).collect();
                format!("the scalar {start:?}…")
            }
            Content::Text { text, .. } => format!("the scalar {text:?}"),
        }
    }
}

struct Expansion {
    value: Value,

    nodes: usize,

    depth: usize,
}

impl Context {
    pub(crate) fn new(options: &DecodeOptions) -> Self {
        Self {
            options: options.clone(),
            frame: Frame::default(),
            expanding: 0,
            outermost: None,
            fragment: false,
            doc: None,
        }
    }

    fn enter_document(&mut self, scope: &SyntaxNode) {
        if self.doc.as_ref().is_none_or(|doc| &doc.scope != scope) {
            self.doc = Some(DocumentState {
                scope: scope.clone(),
                bindings: None,
                expansions: HashMap::new(),
                handles: None,
            });
        }
    }

    fn binding(&mut self, alias: &AliasNode) -> Option<Anchor> {
        self.enter_document(&document_of(alias.syntax()));
        let doc = self.doc.as_mut().expect("entered above");
        let at = alias.alias_token()?.text_range().start();
        doc.bindings
            .get_or_insert_with(|| {
                bindings(&doc.scope)
                    .into_iter()
                    .map(|(alias, anchor)| (alias.text_range().start(), anchor))
                    .collect()
            })
            .get(&at)
            .cloned()
            .flatten()
    }

    fn anchored(&self, anchor: impl FnOnce() -> Option<Anchor>, value: Value) -> Value {
        if self.options.expand_aliases {
            return value;
        }
        match anchor() {
            Some(anchor) => Value::Anchored(anchor.name().to_string(), Box::new(value)),
            None => value,
        }
    }

    fn properties_alone(&mut self, parent: &SyntaxNode) -> Result<Value, ValueError> {
        let tag = self.tag(tag_of_properties_alone(parent))?;
        let value = self.scalar(Content::Empty, parent.text_range(), tag)?;

        Ok(self.anchored(|| anchor_of_properties_alone(parent), value))
    }

    fn tag(&mut self, token: Option<SyntaxToken>) -> Result<Option<NodeTag>, ValueError> {
        let Some(token) = token else {
            return Ok(None);
        };
        if let Some(properties) = token.parent() {
            self.enter_document(&document_of(&properties));
        }
        let doc = self.doc.as_mut().expect("a tag token has a parent");
        let handles = doc
            .handles
            .get_or_insert_with(|| TagHandles::of(&doc.scope));
        let range = token.text_range();
        let written = token.text().to_string();
        match handles.resolve(&Tag::parse(&written)) {
            Ok(name) => Ok(Some(NodeTag {
                range,
                written,
                name,
            })),
            Err(reason) => Err(ValueError::at(
                match reason {
                    TagError::UndefinedHandle(_) => ValueErrorKind::UndefinedTagHandle,
                    TagError::Invalid(_) => ValueErrorKind::InvalidTag,
                },
                range,
                format!("tag {written} cannot be resolved: {reason}"),
            )),
        }
    }

    fn mismatch(&self, tag: &NodeTag, node: &str) -> Result<(), ValueError> {
        match self.options.tag_mismatch {
            TagMismatch::Keep => Ok(()),
            TagMismatch::Error => Err(ValueError::at(
                ValueErrorKind::TagMismatch,
                tag.range,
                format!("tag {} does not fit {node}", tag.written),
            )
            .hint(" (TagMismatch::Keep keeps the node as written under Value::Tagged)")),
        }
    }

    fn unknown(&self, tag: &NodeTag, name: &str) -> Result<bool, ValueError> {
        match self.options.unknown_tags {
            UnknownTags::Keep => Ok(true),
            UnknownTags::Ignore => Ok(false),
            UnknownTags::Error => {
                let resolved = if tag.written == name || tag.written == format!("!<{name}>") {
                    String::new()
                } else {
                    format!(" ({name})")
                };
                Err(ValueError::at(
                    ValueErrorKind::UnknownTag,
                    tag.range,
                    format!(
                        "tag {}{resolved} is not a YAML 1.2 Core schema tag",
                        tag.written
                    ),
                )
                .hint(
                    " (UnknownTags::Keep keeps it as Value::Tagged, UnknownTags::Ignore drops it)",
                ))
            }
        }
    }

    fn collection_tag(
        &self,
        tag: Option<NodeTag>,
        seq: bool,
    ) -> Result<Option<String>, ValueError> {
        let Some(mut tag) = tag else {
            return Ok(None);
        };

        let Some(name) = tag.name.take() else {
            return Ok(None);
        };
        match Core::of(&name) {
            Some(Core::Seq) if seq => Ok(None),
            Some(Core::Map) if !seq => Ok(None),
            Some(
                Core::Str
                | Core::Int
                | Core::Float
                | Core::Bool
                | Core::Null
                | Core::Map
                | Core::Seq,
            ) => {
                self.mismatch(&tag, if seq { "a sequence" } else { "a mapping" })?;
                Ok(Some(name))
            }
            None => Ok(self.unknown(&tag, &name)?.then_some(name)),
        }
    }

    fn scalar(
        &self,
        content: Content,
        range: TextRange,
        tag: Option<NodeTag>,
    ) -> Result<Value, ValueError> {
        let Some(mut tag) = tag else {
            return self.untagged(content, range);
        };

        let Some(name) = tag.name.take() else {
            return Ok(Value::String(content.into_text()));
        };
        let keep = match Core::of(&name) {
            Some(Core::Str) => return Ok(Value::String(content.into_text())),
            Some(core @ (Core::Int | Core::Float | Core::Bool | Core::Null)) => {
                if let Some(value) = self.typed(core, &content, range)? {
                    return Ok(value);
                }
                self.mismatch(&tag, &content.describe())?;
                true
            }
            Some(Core::Map | Core::Seq) => {
                self.mismatch(&tag, &content.describe())?;
                true
            }
            None => self.unknown(&tag, &name)?,
        };
        let value = self.untagged(content, range)?;
        Ok(if keep {
            Value::Tagged(name, Box::new(value))
        } else {
            value
        })
    }

    fn untagged(&self, content: Content, range: TextRange) -> Result<Value, ValueError> {
        let text = match content {
            Content::Empty => return Ok(Value::Null),
            Content::Text { text, plain: false } => return Ok(Value::String(text)),
            Content::Text { text, plain: true } => text,
        };
        if let Some(kind) = out_of_range_number(&text) {
            return self.big_number(text, kind, range);
        }
        Ok(match infer_plain(&text) {
            Plain::Null => Value::Null,
            Plain::Bool(b) => Value::Bool(b),
            Plain::Int(n) => Value::Integer(n),
            Plain::Float(f) => Value::Float(f),
            Plain::String(t) => Value::String(t),
        })
    }

    fn typed(
        &self,
        core: Core,
        content: &Content,
        range: TextRange,
    ) -> Result<Option<Value>, ValueError> {
        let text = match content {
            Content::Empty => return Ok((core == Core::Null).then_some(Value::Null)),
            Content::Text { text, .. } => text,
        };

        if core == Core::Int && out_of_range_number(text) == Some("integer") {
            return self.big_number(text.clone(), "integer", range).map(Some);
        }
        Ok(match typed(core, text) {
            Some(Plain::Float(f)) if f.is_infinite() && !text.contains(['i', 'I']) => {
                Some(self.big_number(text.clone(), "float", range)?)
            }
            Some(Plain::Null) => Some(Value::Null),
            Some(Plain::Bool(b)) => Some(Value::Bool(b)),
            Some(Plain::Int(n)) => Some(Value::Integer(n)),
            Some(Plain::Float(f)) => Some(Value::Float(f)),
            Some(Plain::String(_)) | None => None,
        })
    }

    fn big_number(&self, text: String, kind: &str, range: TextRange) -> Result<Value, ValueError> {
        match self.options.big_numbers {
            BigNumbers::Str => Ok(Value::String(text)),
            BigNumbers::Marked => Ok(Value::Tagged(
                if kind == "integer" {
                    BIG_INTEGER_TAG
                } else {
                    BIG_FLOAT_TAG
                }
                .to_string(),
                Box::new(Value::String(text)),
            )),
            BigNumbers::Error => Err(ValueError::at(
                ValueErrorKind::NumberOutOfRange,
                range,
                match kind {
                    "integer" => format!("integer {text} does not fit in 64 bits"),
                    _ => format!("float {text} is too large for a 64-bit float"),
                },
            )
            .hint(" (BigNumbers::Str keeps it as a string)")),
        }
    }

    fn alias(&mut self, alias: &AliasNode) -> Result<Value, ValueError> {
        let range = alias.syntax().text_range();
        let name = alias.name().unwrap_or_default();

        if self.fragment && !self.options.expand_aliases {
            return Ok(Value::Alias(name));
        }
        let Some(anchor) = self.binding(alias) else {
            return Err(ValueError::at(
                ValueErrorKind::UndefinedAlias,
                range,
                format!("alias *{name} has no anchor &{name} before it in its document"),
            ));
        };
        let target = anchor.node();
        if target
            .as_ref()
            .is_some_and(|t| t.syntax().text_range().contains_range(range))
        {
            return Err(ValueError::at(
                ValueErrorKind::RecursiveAlias,
                range,
                format!("alias *{name} refers to the node it is in (a recursive alias)"),
            ));
        }
        if !self.options.expand_aliases {
            return Ok(Value::Alias(name));
        }
        let max_depth = self.options.max_alias_depth;
        let too_deep = |depth: usize| {
            ValueError::at(
                ValueErrorKind::AliasDepth,
                range,
                format!(
                    "alias *{name} nests aliases {depth} levels deep, past the limit of \
                     {max_depth}"
                ),
            )
            .hint(" (DecodeOptions::max_alias_depth)")
        };
        if self.expanding == 0 {
            self.outermost = Some((range, name.clone()));
        }
        let expansion = self.expansion(&anchor, target)?;
        let depth = expansion.depth + 1;
        if depth > max_depth {
            return Err(too_deep(depth));
        }
        let max_nodes = self.options.max_expanded_nodes;
        let total = self.frame.expanded.saturating_add(expansion.nodes);
        if total > max_nodes {
            return Err(ValueError::at(
                ValueErrorKind::ExpandedNodes,
                range,
                format!(
                    "expanding alias *{name} takes the document to {total} expanded values, \
                     past the limit of {max_nodes}"
                ),
            )
            .hint(" (DecodeOptions::max_expanded_nodes)"));
        }
        self.frame.expanded = total;
        self.frame.alias_depth = self.frame.alias_depth.max(depth);
        Ok(expansion.value.clone())
    }

    fn expansion(
        &mut self,
        anchor: &Anchor,
        target: Option<Node>,
    ) -> Result<Rc<Expansion>, ValueError> {
        let key = anchor.text_range().start();
        let doc = self.doc.as_ref().expect("an alias was bound");
        if let Some(found) = doc.expansions.get(&key) {
            return Ok(found.clone());
        }

        let max_depth = self.options.max_alias_depth;
        if self.expanding > 0 && self.expanding >= max_depth {
            let (range, name) = self.outermost.clone().expect("set by the outermost alias");
            return Err(ValueError::at(
                ValueErrorKind::AliasDepth,
                range,
                format!("alias *{name} nests aliases more than {max_depth} levels deep"),
            )
            .hint(" (DecodeOptions::max_alias_depth)"));
        }
        let outer = std::mem::take(&mut self.frame);
        self.expanding += 1;
        let value = match &target {
            Some(node) => from_node(node, self),

            None => match anchor.token().parent().and_then(|p| p.parent()) {
                Some(parent) => self.properties_alone(&parent),
                None => Ok(Value::Null),
            },
        };
        self.expanding -= 1;
        let inner = std::mem::replace(&mut self.frame, outer);
        let value = value?;
        let expansion = Rc::new(Expansion {
            nodes: count_values(&value),
            depth: inner.alias_depth,
            value,
        });
        let doc = self.doc.as_mut().expect("an alias was bound");
        doc.expansions.insert(key, expansion.clone());
        Ok(expansion)
    }
}

fn count_values(value: &Value) -> usize {
    match value {
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Alias(_) => 1,

        Value::Anchored(_, inner) | Value::Tagged(_, inner) => count_values(inner),
        Value::Array(items) => 1 + items.iter().map(count_values).sum::<usize>(),
        Value::Object(pairs) => {
            1 + pairs
                .iter()
                .map(|(k, v)| count_values(k) + count_values(v))
                .sum::<usize>()
        }
    }
}

pub(crate) fn fragment_value(tree: &SyntaxTree) -> Result<Value, ValueError> {
    let mut ctx = shape_context();
    ctx.options.big_numbers = BigNumbers::Str;
    let stream = Stream::cast(tree.root().clone())
        .ok_or_else(|| ValueError::general(ValueErrorKind::NotAStream, "not a YAML stream"))?;
    match stream.documents().next() {
        Some(doc) => doc_value(&doc, &mut ctx),
        None => Ok(Value::Null),
    }
}

fn shape_context() -> Context {
    let options = DecodeOptions {
        expand_aliases: false,
        merge_keys: MergeKeys::Literal,
        tag_mismatch: TagMismatch::Keep,
        ..DecodeOptions::default()
    };
    let mut ctx = Context::new(&options);
    ctx.fragment = true;
    ctx
}

pub(crate) fn shape_of_stream(tree: &SyntaxTree) -> Result<Vec<Value>, ValueError> {
    let stream = Stream::cast(tree.root().clone())
        .ok_or_else(|| ValueError::general(ValueErrorKind::NotAStream, "not a YAML stream"))?;
    let mut ctx = shape_context();

    ctx.options.big_numbers = BigNumbers::Str;
    stream
        .documents()
        .filter(|doc| !is_empty_marker_document(doc))
        .map(|doc| doc_value(&doc, &mut ctx))
        .collect()
}

pub(crate) fn shape_of_node(node: &Node) -> Result<Value, ValueError> {
    from_node(node, &mut shape_context())
}

pub(crate) fn untagged_scalar(scalar: &Scalar) -> Result<Value, ValueError> {
    let options = DecodeOptions {
        big_numbers: BigNumbers::Str,
        ..DecodeOptions::default()
    };
    Context::new(&options).untagged(Content::of(scalar)?, scalar.syntax().text_range())
}

fn is_empty_marker_document(doc: &Document) -> bool {
    let has_properties = doc
        .syntax()
        .children()
        .any(|c| c.kind() == SyntaxKind::NODE_PROPERTIES);
    doc.root_node().is_none()
        && !has_properties
        && doc.directives().is_none()
        && doc.directives_end_token().is_none()
}

fn doc_value(doc: &Document, ctx: &mut Context) -> Result<Value, ValueError> {
    ctx.enter_document(doc.syntax());
    match doc.root_node() {
        Some(node) => from_node(&node, ctx),

        None => ctx.properties_alone(doc.syntax()),
    }
}

pub(crate) fn tree_key_options() -> DecodeOptions {
    DecodeOptions {
        tag_mismatch: TagMismatch::Keep,
        ..DecodeOptions::default()
    }
}

pub(crate) fn from_node(node: &Node, ctx: &mut Context) -> Result<Value, ValueError> {
    let value = match node {
        Node::Scalar(s) => {
            let tag = ctx.tag(tag_of(s.syntax()))?;
            ctx.scalar(Content::of(s)?, s.syntax().text_range(), tag)?
        }
        Node::BlockSequence(_) | Node::FlowSequence(_) => {
            let tag = ctx.tag(tag_of(node.syntax()))?;
            let keep = ctx.collection_tag(tag, true)?;
            let mut items = Vec::new();
            let entries = node
                .syntax()
                .children()
                .filter(|c| c.kind().is_sequence_entry());
            for entry in entries {
                match entry.children().find_map(Node::cast) {
                    Some(item) => items.push(from_node(&item, ctx)?),

                    None if has_properties(&entry) => items.push(ctx.properties_alone(&entry)?),
                    None => {}
                }
            }
            tagged(keep, Value::Array(items))
        }
        Node::BlockMapping(_) | Node::FlowMapping(_) => {
            let tag = ctx.tag(tag_of(node.syntax()))?;
            let keep = ctx.collection_tag(tag, false)?;
            tagged(keep, mapping_to_yaml(node, ctx)?)
        }

        Node::Alias(alias) => return ctx.alias(alias),
    };
    Ok(ctx.anchored(|| anchor_of(node.syntax()), value))
}

fn tagged(name: Option<String>, value: Value) -> Value {
    match name {
        Some(name) => Value::Tagged(name, Box::new(value)),
        None => value,
    }
}

fn has_properties(parent: &SyntaxNode) -> bool {
    parent
        .children()
        .any(|c| c.kind() == SyntaxKind::NODE_PROPERTIES)
}

enum Decoded {
    Pair(Value, Value),
    Merged(Vec<(Value, Value)>),
}

fn mapping_to_yaml(node: &Node, ctx: &mut Context) -> Result<Value, ValueError> {
    let map = node.as_mapping().expect("mapping node");
    let mut entries = Vec::new();
    let mut ranges = Vec::new();
    let mut merges = false;
    let entries_of = node
        .syntax()
        .children()
        .filter(|c| c.kind().is_mapping_entry());
    for ((key, value), entry) in map.pairs().zip(entries_of) {
        let Some(key) = key else {
            ranges.push(entry.text_range());
            let key = ctx.properties_alone(&entry)?;
            let value = match value {
                Some(v) => from_node(&v, ctx)?,
                None => Value::Null,
            };
            entries.push(Decoded::Pair(key, value));
            continue;
        };
        let key_range = key.syntax().text_range();
        ranges.push(key_range);
        if is_merge_key(&key) {
            match ctx.options.merge_keys {
                MergeKeys::Literal => {}
                MergeKeys::Refuse => {
                    if value.as_ref().is_some_and(asks_for_a_merge) {
                        return Err(ValueError::at(
                            ValueErrorKind::MergeKeyRefused,
                            key_range,
                            "merge key `<<` is not applied",
                        )
                        .hint(
                            ": MergeKeys::On merges it, \
                             MergeKeys::Literal keeps `<<` as an ordinary key",
                        ));
                    }
                }
                MergeKeys::On => {
                    entries.push(Decoded::Merged(merge_sources(key_range, value, ctx)?));
                    merges = true;
                    continue;
                }
            }
        }
        let key = from_node(&key, ctx)?;
        let value = match value {
            Some(v) => from_node(&v, ctx)?,
            None => Value::Null,
        };
        entries.push(Decoded::Pair(key, value));
    }
    let (pairs, ranges) = if merges {
        merged(entries, ranges)
    } else {
        let pairs = entries
            .into_iter()
            .map(|entry| match entry {
                Decoded::Pair(key, value) => (key, value),
                Decoded::Merged(_) => unreachable!("no merge key was applied"),
            })
            .collect();
        (pairs, ranges)
    };
    if ctx.options.duplicate_keys == DuplicateKeys::Error
        && let Some((first, second)) = first_duplicate(pairs.iter().map(|(k, _)| k))
    {
        return Err(ValueError::at(
            ValueErrorKind::DuplicateKey,
            ranges[second],
            format!(
                "duplicate key {} (first at byte {})",
                describe(&pairs[second].0),
                u32::from(ranges[first].start())
            ),
        ));
    }
    Ok(Value::Object(pairs))
}

fn is_merge_key(key: &Node) -> bool {
    let Node::Scalar(scalar) = key else {
        return false;
    };
    scalar.style() == Some(ScalarStyle::Plain)
        && scalar.text().as_deref() == Some("<<")
        && tag_of(scalar.syntax()).is_none()
}

fn asks_for_a_merge(value: &Node) -> bool {
    match value {
        Node::Alias(_) | Node::BlockMapping(_) | Node::FlowMapping(_) => true,
        Node::BlockSequence(_) | Node::FlowSequence(_) => {
            let seq = value.as_sequence().expect("sequence node");
            seq.iter().any(|item| asks_for_a_merge(&item))
        }
        Node::Scalar(_) => false,
    }
}

fn merge_sources(
    key_range: TextRange,
    value: Option<Node>,
    ctx: &mut Context,
) -> Result<Vec<(Value, Value)>, ValueError> {
    if !ctx.options.expand_aliases {
        return Err(ValueError::at(
            ValueErrorKind::MergeKeyUnexpanded,
            key_range,
            "merge key `<<` cannot be merged while aliases are not expanded",
        )
        .hint(": set DecodeOptions::expand_aliases, or MergeKeys::Literal to keep `<<` as a key"));
    }
    let not_a_mapping = |range: TextRange, what: &str| {
        ValueError::at(
            ValueErrorKind::MergeSourceNotMapping,
            range,
            format!("{what} of merge key `<<` is not a mapping"),
        )
        .hint(" (MergeKeys::On)")
    };
    let Some(value) = value else {
        return Err(not_a_mapping(key_range, "the value"));
    };
    let range = value.syntax().text_range();

    let sources: Vec<(TextRange, Value)> = match &value {
        Node::BlockSequence(_) | Node::FlowSequence(_) => {
            let seq = value.as_sequence().expect("sequence node");
            let mut sources = Vec::new();
            for item in seq.iter() {
                sources.push((item.syntax().text_range(), from_node(&item, ctx)?));
            }
            sources
        }
        Node::Scalar(_) | Node::BlockMapping(_) | Node::FlowMapping(_) | Node::Alias(_) => {
            match from_node(&value, ctx)? {
                Value::Array(items) => items.into_iter().map(|item| (range, item)).collect(),
                other => vec![(range, other)],
            }
        }
    };
    let mut out: Vec<(Value, Value)> = Vec::new();
    for (range, source) in sources {
        let Value::Object(pairs) = source else {
            return Err(not_a_mapping(range, "a source"));
        };
        if let Some((_, second)) = first_duplicate(pairs.iter().map(|(k, _)| k)) {
            return Err(ValueError::at(
                ValueErrorKind::MergeSourceDuplicateKey,
                range,
                format!(
                    "a source of merge key `<<` has the key {} twice",
                    describe(&pairs[second].0)
                ),
            ));
        }
        out.extend(pairs);
    }

    let keep: Vec<bool> = {
        let mut seen = HashSet::with_capacity(out.len());
        out.iter().map(|(k, _)| seen.insert(KeyEq(k))).collect()
    };
    let mut keep = keep.into_iter();
    out.retain(|_| keep.next().unwrap_or(false));
    Ok(out)
}

fn merged(entries: Vec<Decoded>, ranges: Vec<TextRange>) -> (Vec<(Value, Value)>, Vec<TextRange>) {
    let keep: Vec<Vec<bool>> = {
        let mut taken: HashSet<KeyEq<'_>> = entries
            .iter()
            .filter_map(|entry| match entry {
                Decoded::Pair(key, _) => Some(KeyEq(key)),
                Decoded::Merged(_) => None,
            })
            .collect();
        entries
            .iter()
            .map(|entry| match entry {
                Decoded::Pair(..) => Vec::new(),
                Decoded::Merged(pairs) => {
                    pairs.iter().map(|(k, _)| taken.insert(KeyEq(k))).collect()
                }
            })
            .collect()
    };
    let mut pairs = Vec::new();
    let mut pair_ranges = Vec::new();
    for ((entry, range), keep) in entries.into_iter().zip(ranges).zip(keep) {
        match entry {
            Decoded::Pair(key, value) => {
                pairs.push((key, value));
                pair_ranges.push(range);
            }
            Decoded::Merged(merged) => {
                for (pair, keep) in merged.into_iter().zip(keep) {
                    if keep {
                        pairs.push(pair);
                        pair_ranges.push(range);
                    }
                }
            }
        }
    }
    (pairs, pair_ranges)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tree_whose_root_is_not_a_stream_has_no_node_to_point_at() {
        let tree = crate::parse("a: 1\n").unwrap();
        let document = tree.root().first_child().unwrap();
        let green = document.green().to_owned();
        let not_a_stream = crate::SyntaxTree::new(crate::SyntaxNode::new_root(green));
        let err = super::Value::from_tree(&not_a_stream).unwrap_err();
        assert_eq!(err.kind, super::ValueErrorKind::NotAStream);
        assert_eq!(err.span, None);
        assert_eq!(u32::from(err.offset), 0);
        assert_eq!(err.line_col("a: 1\n"), (1, 0));
        assert_eq!(err.to_string(), "not a YAML stream at byte 0");
        assert!(super::Value::from_stream(&not_a_stream).is_err());
    }

    use super::*;

    fn decode(src: &str) -> Result<Value, ValueError> {
        Value::from_tree(&crate::parse(src).expect("parse"))
    }

    fn decode_with(src: &str, options: &DecodeOptions) -> Result<Value, ValueError> {
        Value::from_tree_with(&crate::parse(src).expect("parse"), options)
    }

    fn big_as_str() -> DecodeOptions {
        DecodeOptions {
            big_numbers: BigNumbers::Str,
            ..DecodeOptions::default()
        }
    }

    #[test]
    fn key_scalars_go_through_the_schema() {
        assert_eq!(
            decode("1: a\n0x1F: b\ntrue: c\n~: d\n1.5: e\n'1': f\nplain: g\n").unwrap(),
            Value::Object(vec![
                (Value::Integer(1), "a".into()),
                (Value::Integer(31), "b".into()),
                (Value::Bool(true), "c".into()),
                (Value::Null, "d".into()),
                (Value::Float(1.5), "e".into()),
                ("1".into(), "f".into()),
                ("plain".into(), "g".into()),
            ])
        );
    }

    #[test]
    fn empty_and_tagged_keys() {
        assert_eq!(
            decode(": v\n").unwrap(),
            Value::Object(vec![(Value::Null, "v".into())])
        );
        assert_eq!(
            decode("!!str : v\n").unwrap(),
            Value::Object(vec![("".into(), "v".into())])
        );
        assert_eq!(
            decode("!!str 1: v\n").unwrap(),
            Value::Object(vec![("1".into(), "v".into())])
        );
    }

    #[test]
    fn collection_keys_decode_recursively() {
        assert_eq!(
            decode("? [a, 1]\n: v\n? {k: [x]}\n: w\n").unwrap(),
            Value::Object(vec![
                (
                    Value::Array(vec!["a".into(), Value::Integer(1)]),
                    "v".into()
                ),
                (
                    Value::Object(vec![("k".into(), Value::Array(vec!["x".into()]))]),
                    "w".into()
                ),
            ])
        );
        assert_eq!(
            decode("{? [a]: 1, [b]: 2}\n").unwrap(),
            Value::Object(vec![
                (Value::Array(vec!["a".into()]), Value::Integer(1)),
                (Value::Array(vec!["b".into()]), Value::Integer(2)),
            ])
        );
    }

    fn unexpanded() -> DecodeOptions {
        DecodeOptions {
            expand_aliases: false,
            ..DecodeOptions::default()
        }
    }

    fn merging(merge_keys: MergeKeys) -> DecodeOptions {
        DecodeOptions {
            merge_keys,
            ..DecodeOptions::default()
        }
    }

    fn str_map(pairs: &[(&str, Value)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn an_alias_is_the_value_of_its_anchor() {
        assert_eq!(
            decode("a: &x [1, {k: v}]\nb: *x\nc: [*x, &y z, *y]\n").unwrap(),
            decode("a: [1, {k: v}]\nb: [1, {k: v}]\nc: [[1, {k: v}], z, z]\n").unwrap()
        );

        assert_eq!(
            decode("a: &x\nb: *x\n").unwrap(),
            str_map(&[("a", Value::Null), ("b", Value::Null)])
        );
        assert_eq!(
            decode("&k key: v\nother: *k\n").unwrap(),
            str_map(&[("key", "v".into()), ("other", "key".into())])
        );
        assert_eq!(
            decode("--- &all\n- 1\n---\n- &one 2\n- *one\n")
                .unwrap_err()
                .message,
            "multi-document streams are not supported"
        );
    }

    #[test]
    fn an_alias_may_be_a_key() {
        let expected = Value::Object(vec![
            ("a".into(), "k".into()),
            ("k".into(), "v".into()),
            (Value::Array(vec![Value::Integer(1)]), Value::Null),
            (Value::Array(vec![Value::Integer(1)]), "w".into()),
        ]);
        assert_eq!(
            decode("a: &x k\n? *x\n: v\n? &s [1]\n? *s\n: w\n").unwrap(),
            expected
        );

        assert_eq!(
            decode("a: &x k\n*x : v\n").unwrap(),
            str_map(&[("a", "k".into()), ("k", "v".into())])
        );
        assert_eq!(
            decode("*x : v\n").unwrap_err().to_string(),
            "alias *x has no anchor &x before it in its document at byte 0"
        );
    }

    #[test]
    fn an_alias_binds_to_the_most_recent_anchor_of_its_name() {
        assert_eq!(
            decode("- &a 1\n- *a\n- &a 2\n- *a\n- &a [*a]\n- *a\n")
                .unwrap_err()
                .message,
            "alias *a refers to the node it is in (a recursive alias)"
        );
        assert_eq!(
            decode("- &a 1\n- *a\n- &a 2\n- *a\n- &a\n- *a\n").unwrap(),
            Value::Array(vec![
                Value::Integer(1),
                Value::Integer(1),
                Value::Integer(2),
                Value::Integer(2),
                Value::Null,
                Value::Null,
            ])
        );

        assert_eq!(
            decode("- &a [&a x, *a]\n- *a\n").unwrap(),
            decode("- [x, x]\n- x\n").unwrap()
        );
    }

    #[test]
    fn an_undefined_alias_is_an_error_with_its_position() {
        for (src, at) in [
            ("a: *x\n", 3),
            ("a: *x\nb: &x 1\n", 3),
            ("a: &x 1\n---\nb: *x\n", 15),
            ("? *x\n: v\n", 2),
            ("[1, {k: *nope}]\n", 8),
        ] {
            let tree = crate::parse(src).unwrap();
            for options in [DecodeOptions::default(), unexpanded()] {
                let err = Value::from_stream_with(&tree, &options).unwrap_err();
                assert_eq!(err.offset, at.into(), "{src:?}");
                assert!(err.message.contains("has no anchor"), "{err}");
            }
        }
        assert_eq!(
            decode("a: *x\n").unwrap_err().to_string(),
            "alias *x has no anchor &x before it in its document at byte 3"
        );
    }

    #[test]
    fn a_recursive_alias_is_an_error_under_every_setting() {
        let generous = DecodeOptions {
            max_alias_depth: usize::MAX,
            max_expanded_nodes: usize::MAX,
            ..DecodeOptions::default()
        };
        for (src, at) in [
            ("&a [*a]\n", 4),
            ("a: &a\n  b: 1\n  c: [x, *a]\n", 22),
            ("&a {k: *a}\n", 7),
            ("- &a\n  ? *a\n  : v\n", 9),
        ] {
            for options in [DecodeOptions::default(), unexpanded(), generous.clone()] {
                let err = decode_with(src, &options).unwrap_err();
                assert_eq!(
                    err.message, "alias *a refers to the node it is in (a recursive alias)",
                    "{src:?}"
                );
                assert_eq!(err.offset, at.into(), "{src:?}");
            }
        }

        let err = decode("a: &a [*b]\nb: &b [*a]\n").unwrap_err();
        assert!(err.message.contains("alias *b has no anchor"), "{err}");
    }

    fn bomb(levels: usize, width: usize, first: &str) -> String {
        let mut src = format!("l0: &l0 {first}\n");
        for level in 1..levels {
            let aliases = vec![format!("*l{}", level - 1); width].join(", ");
            src.push_str(&format!("l{level}: &l{level} [{aliases}]\n"));
        }
        src.push_str(&format!("top: *l{}\n", levels - 1));
        src
    }

    #[test]
    fn the_classic_bomb_is_stopped_by_the_depth_limit() {
        let src = bomb(9, 10, "lol");
        assert!(src.len() < 1000);
        let start = std::time::Instant::now();
        let err = decode(&src).unwrap_err();
        assert_eq!(
            err.message,
            "alias *l5 nests aliases 6 levels deep, past the limit of 5 \
             (DecodeOptions::max_alias_depth)"
        );

        assert_eq!(err.offset, (src.find("*l5").unwrap() as u32).into());
        assert!(start.elapsed() < std::time::Duration::from_secs(5));

        let value = decode(&bomb(5, 10, "lol")).unwrap();
        assert_eq!(count_values(value.get("top").unwrap().unwrap()), 11_111);
    }

    #[test]
    fn depth_counts_alias_nesting_through_anchored_content() {
        let src = "a: &a 1\nb: &b [*a]\nc: &c {k: [*b]}\nd: *c\n";
        let limit = |max_alias_depth| DecodeOptions {
            max_alias_depth,
            ..DecodeOptions::default()
        };
        decode_with(src, &limit(3)).unwrap();
        let err = decode_with(src, &limit(2)).unwrap_err();
        assert_eq!(err.offset, (src.find("*c").unwrap() as u32).into());
        let err = decode_with(src, &limit(1)).unwrap_err();
        assert_eq!(err.offset, (src.find("*b").unwrap() as u32).into());
        let err = decode_with(src, &limit(0)).unwrap_err();
        assert_eq!(err.offset, (src.find("*a").unwrap() as u32).into());

        decode_with("a: &a 1\nb: [*a, *a, *a]\nc: [*a]\n", &limit(1)).unwrap();
    }

    #[test]
    fn the_wide_bomb_is_stopped_by_the_node_limit_before_it_is_built() {
        let src = bomb(5, 100, "[x, x, x, x, x, x, x, x, x]");
        assert!(src.len() < 3000);
        let start = std::time::Instant::now();
        let err = decode(&src).unwrap_err();
        assert!(
            err.message
                .contains("past the limit of 1000000 (DecodeOptions::max_expanded_nodes)"),
            "{err}"
        );

        let level3 = src.find("l3: ").unwrap();
        let ninth = level3 + src[level3..].match_indices("*l2").nth(8).unwrap().0;
        assert_eq!(err.offset, (ninth as u32).into());
        assert!(start.elapsed() < std::time::Duration::from_secs(10));

        let tree = crate::parse(&src).unwrap();
        let top = tree
            .root()
            .descendants()
            .filter_map(AliasNode::cast)
            .last()
            .unwrap();
        let err = Value::from_node(&Node::Alias(top)).unwrap_err();
        assert!(err.message.contains("max_expanded_nodes"), "{err}");
    }

    #[test]
    fn a_node_decoded_on_its_own_does_not_follow_a_chain_past_the_depth_limit() {
        let mut src = String::from("l0: &l0 x\n");
        for level in 1..20_000 {
            src.push_str(&format!("l{level}: &l{level} [*l{}]\n", level - 1));
        }
        src.push_str("top: *l19999\n");
        let tree = crate::parse(&src).unwrap();

        let err = Value::from_tree(&tree).unwrap_err();
        assert_eq!(err.offset, (src.find("*l5]").unwrap() as u32).into());

        let top = tree
            .root()
            .descendants()
            .filter_map(AliasNode::cast)
            .last()
            .unwrap();
        let at = top.syntax().text_range().start();
        let err = Value::from_node(&Node::Alias(top)).unwrap_err();
        assert_eq!(
            err.message,
            "alias *l19999 nests aliases more than 5 levels deep (DecodeOptions::max_alias_depth)"
        );
        assert_eq!(err.offset, at);
    }

    #[test]
    fn the_node_limit_counts_every_expanded_value() {
        let src = "a: &a [1, 2, 3]\nm: &m {k: v}\nb: [*a, *m]\nc: *a\n";
        let limit = |max_expanded_nodes| DecodeOptions {
            max_expanded_nodes,
            ..DecodeOptions::default()
        };
        decode_with(src, &limit(11)).unwrap();
        let err = decode_with(src, &limit(10)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "expanding alias *a takes the document to 11 expanded values, past the limit of 10 \
             (DecodeOptions::max_expanded_nodes) at byte 44"
        );
        let err = decode_with(src, &limit(6)).unwrap_err();
        assert_eq!(err.offset, (src.find("*m").unwrap() as u32).into());

        let nested = "a: &a [1, 2, 3]\nb: &b [*a, *a]\nc: *b\n";
        decode_with(nested, &limit(17)).unwrap();
        assert!(decode_with(nested, &limit(16)).is_err());

        let tree = crate::parse("a: &a [1]\nb: *a\n---\na: &a [1]\nb: *a\n").unwrap();
        Value::from_stream_with(&tree, &limit(4)).unwrap();
        assert!(Value::from_stream_with(&tree, &limit(3)).is_err());
    }

    #[test]
    fn unexpanded_aliases_keep_the_document_as_written() {
        assert_eq!(
            decode_with(
                "a: &x 1\n&k b: *x\nc: &s\n  - &e\n  - *e\n? *k\n: [*s]\n",
                &unexpanded()
            )
            .unwrap(),
            Value::Object(vec![
                (
                    "a".into(),
                    Value::Anchored("x".into(), Box::new(Value::Integer(1)))
                ),
                (
                    Value::Anchored("k".into(), Box::new("b".into())),
                    Value::Alias("x".into())
                ),
                (
                    "c".into(),
                    Value::Anchored(
                        "s".into(),
                        Box::new(Value::Array(vec![
                            Value::Anchored("e".into(), Box::new(Value::Null)),
                            Value::Alias("e".into()),
                        ]))
                    )
                ),
                (
                    Value::Alias("k".into()),
                    Value::Array(vec![Value::Alias("s".into())])
                ),
            ])
        );

        assert_eq!(
            Value::from_stream_with(
                &crate::parse("--- &a\n- 1\n--- &b\n...\n--- &c\n!!map\nk: v\n").unwrap(),
                &unexpanded()
            )
            .unwrap(),
            vec![
                Value::Anchored("a".into(), Box::new(Value::Array(vec![Value::Integer(1)]))),
                Value::Anchored("b".into(), Box::new(Value::Null)),
                Value::Anchored("c".into(), Box::new(str_map(&[("k", "v".into())]))),
            ]
        );

        let src = "? &a\n: v\nb: *a\n";
        assert_eq!(
            decode_with(src, &unexpanded()).unwrap(),
            Value::Object(vec![
                (
                    Value::Anchored("a".into(), Box::new(Value::Null)),
                    "v".into()
                ),
                ("b".into(), Value::Alias("a".into())),
            ])
        );
        assert_eq!(
            decode(src).unwrap(),
            Value::Object(vec![(Value::Null, "v".into()), ("b".into(), Value::Null)])
        );

        let options = DecodeOptions {
            max_alias_depth: 0,
            max_expanded_nodes: 0,
            ..unexpanded()
        };
        decode_with(&bomb(9, 10, "lol"), &options).unwrap();
    }

    #[test]
    fn a_merge_key_is_refused_by_default_naming_the_settings() {
        for src in [
            "base: &b {a: 1}\nm:\n  <<: *b\n  c: 3\n",
            "base: &b {a: 1}\nm:\n  <<: [*b, *b]\n",
            "base: &b {a: 1}\nm: {<<: *b}\n",
            "m: {<<: {a: 1}}\n",
            "m:\n  <<:\n    a: 1\n",
            "m: {<<: [{a: 1}, {b: 2}]}\n",
            "base: &b {a: 1}\nm: {<<: [1, *b]}\n",
            "base: &b {a: 1}\nm: {<<: [1, {a: 1}]}\n",
            "base: &b {a: 1}\nm: {<<: [[*b]]}\n",
        ] {
            let err = decode(src).unwrap_err();
            assert_eq!(err.kind, ValueErrorKind::MergeKeyRefused, "{src:?}");
            assert_eq!(
                err.message,
                "merge key `<<` is not applied: MergeKeys::On merges it, \
                 MergeKeys::Literal keeps `<<` as an ordinary key",
                "{src:?}"
            );
            assert_eq!(
                err.offset,
                (src.find("<<").unwrap() as u32).into(),
                "{src:?}"
            );

            assert!(decode_with(src, &unexpanded()).is_err());
        }

        assert_eq!(
            decode("<<: 1\n'<<': 2\n? <<\n: [x]\n").unwrap(),
            Value::Object(vec![
                ("<<".into(), Value::Integer(1)),
                ("<<".into(), Value::Integer(2)),
                ("<<".into(), Value::Array(vec!["x".into()])),
            ])
        );
        assert_eq!(
            decode("b: &b {a: 1}\nm: {'<<': *b, !!str <<: *b}\n")
                .unwrap()
                .get("m")
                .unwrap()
                .unwrap()
                .pairs()
                .len(),
            2
        );
    }

    #[test]
    fn merge_keys_on_merges_mapping_sources() {
        let on = merging(MergeKeys::On);
        assert_eq!(
            decode_with("m: {<<: {a: 1}, b: 2}\n", &on).unwrap(),
            str_map(&[(
                "m",
                str_map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))])
            )])
        );
        assert_eq!(
            decode_with("m:\n  <<:\n    a: 1\n  b: 2\n", &on).unwrap(),
            str_map(&[(
                "m",
                str_map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))])
            )])
        );
        assert_eq!(
            decode_with("m: {<<: [{a: 1}, {b: 2}, {a: 3}]}\n", &on).unwrap(),
            str_map(&[(
                "m",
                str_map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))])
            )])
        );
        assert_eq!(
            decode_with("a: &a {x: 1}\nm: {<<: [{y: 2}, *a]}\n", &on)
                .unwrap()
                .get("m"),
            Ok(Some(&str_map(&[
                ("y", Value::Integer(2)),
                ("x", Value::Integer(1))
            ])))
        );
    }

    #[test]
    fn a_literal_merge_key_is_an_ordinary_key() {
        assert_eq!(
            decode_with(
                "base: &b {a: 1}\nm:\n  <<: *b\n  c: 3\n",
                &merging(MergeKeys::Literal)
            )
            .unwrap(),
            str_map(&[
                ("base", str_map(&[("a", Value::Integer(1))])),
                (
                    "m",
                    str_map(&[
                        ("<<", str_map(&[("a", Value::Integer(1))])),
                        ("c", Value::Integer(3))
                    ])
                ),
            ])
        );
        let options = DecodeOptions {
            merge_keys: MergeKeys::Literal,
            ..unexpanded()
        };
        assert_eq!(
            decode_with("base: &b {a: 1}\nm: {<<: *b}\n", &options)
                .unwrap()
                .get("m"),
            Ok(Some(&str_map(&[("<<", Value::Alias("b".into()))])))
        );
    }

    #[test]
    fn merge_precedence_and_pair_order() {
        let on = merging(MergeKeys::On);
        let merged = |body: &str| {
            let src =
                format!("a: &a {{x: a, y: a, only_a: a}}\nb: &b {{y: b, z: b, x: b}}\nm:\n{body}");
            let value = decode_with(&src, &on).unwrap();
            value.get("m").unwrap().unwrap().clone()
        };

        assert_eq!(
            merged("  first: 1\n  <<: *a\n  last: 2\n"),
            str_map(&[
                ("first", Value::Integer(1)),
                ("x", "a".into()),
                ("y", "a".into()),
                ("only_a", "a".into()),
                ("last", Value::Integer(2)),
            ])
        );

        assert_eq!(
            merged("  <<: [*a, *b]\n"),
            str_map(&[
                ("x", "a".into()),
                ("y", "a".into()),
                ("only_a", "a".into()),
                ("z", "b".into()),
            ])
        );
        assert_eq!(
            merged("  <<: [*b, *a]\n"),
            str_map(&[
                ("y", "b".into()),
                ("z", "b".into()),
                ("x", "b".into()),
                ("only_a", "a".into()),
            ])
        );

        let strict = DecodeOptions {
            duplicate_keys: DuplicateKeys::Error,
            ..on.clone()
        };
        for body in ["  x: own\n  <<: *a\n", "  <<: *a\n  x: own\n"] {
            let src = format!("a: &a {{x: a, y: a}}\nm:\n{body}");
            let value = decode_with(&src, &strict).unwrap();
            let m = value.get("m").unwrap().unwrap();
            assert_eq!(m.get("x"), Ok(Some(&"own".into())), "{body:?}");
            assert_eq!(m.pairs().len(), 2);
        }
        assert_eq!(
            merged("  <<: *a\n  x: own\n"),
            str_map(&[
                ("y", "a".into()),
                ("only_a", "a".into()),
                ("x", "own".into())
            ])
        );

        assert_eq!(
            merged("  <<: *b\n  mid: 1\n  <<: *a\n"),
            str_map(&[
                ("y", "b".into()),
                ("z", "b".into()),
                ("x", "b".into()),
                ("mid", Value::Integer(1)),
                ("only_a", "a".into()),
            ])
        );

        assert_eq!(
            merged("  <<: {p: 1}\n  <<: [{q: 2}, {p: 3}]\n"),
            str_map(&[("p", Value::Integer(1)), ("q", Value::Integer(2))])
        );
        assert_eq!(
            decode_with(
                "a: &a {x: 1}\nb: &b {<<: *a, y: 2}\nl: &l [*b, {0x1: one}]\nm: {<<: *l, 1: own}\n",
                &on
            )
            .unwrap()
            .get("m"),
            Ok(Some(&Value::Object(vec![
                ("x".into(), Value::Integer(1)),
                ("y".into(), Value::Integer(2)),
                (Value::Integer(1), "own".into()),
            ])))
        );

        let err = decode_with("a: &a {x: 1}\nm: {k: 1, <<: *a, k: 2}\n", &strict).unwrap_err();
        assert!(err.message.starts_with("duplicate key \"k\""), "{err}");

        let directive = "%YAML 1.1\n---\na: &a {x: 1}\nm: {<<: *a}\n";
        assert!(decode(directive).is_err());
        assert_eq!(
            decode_with(directive, &on).unwrap().get("m"),
            Ok(Some(&str_map(&[("x", Value::Integer(1))])))
        );
    }

    #[test]
    fn a_merge_source_must_be_a_mapping() {
        let on = merging(MergeKeys::On);
        for (src, at, what) in [
            ("a: &a [1]\nm: {<<: *a}\n", 18, "a source"),
            ("a: &a x\nm:\n  <<: *a\n", 17, "a source"),
            ("m:\n  <<: 1\n", 9, "a source"),
            ("a: &a {x: 1}\nm:\n  <<: [*a, [nested]]\n", 27, "a source"),
            ("m:\n  <<:\n", 8, "a source"),
            ("m: {<<}\n", 4, "the value"),
        ] {
            let err = decode_with(src, &on).unwrap_err();
            assert_eq!(
                err.message,
                format!("{what} of merge key `<<` is not a mapping (MergeKeys::On)"),
                "{src:?}"
            );
            assert_eq!(err.offset, at.into(), "{src:?}");
        }
        let err = decode_with("a: &a {x: 1, x: 2}\nm: {<<: *a}\n", &on).unwrap_err();
        assert_eq!(
            err.to_string(),
            "a source of merge key `<<` has the key \"x\" twice at byte 27"
        );
    }

    #[test]
    fn merging_needs_expanded_aliases() {
        let options = DecodeOptions {
            merge_keys: MergeKeys::On,
            ..unexpanded()
        };
        for src in ["a: &a {x: 1}\nm: {<<: *a}\n", "m: {<<: {x: 1}}\n"] {
            let err = decode_with(src, &options).unwrap_err();
            assert_eq!(
                err.message,
                "merge key `<<` cannot be merged while aliases are not expanded: \
                 set DecodeOptions::expand_aliases, or MergeKeys::Literal to keep `<<` as a key"
            );
            assert_eq!(err.offset, (src.find("<<").unwrap() as u32).into());
        }

        decode_with("a: &a {x: 1}\nb: *a\n", &options).unwrap();
    }

    #[test]
    fn merged_values_count_toward_both_limits() {
        let on = merging(MergeKeys::On);

        let src = "a: &a {x: 1, y: 2}\nm:\n  <<: *a\n  x: own\n";
        let nodes = |max_expanded_nodes| DecodeOptions {
            max_expanded_nodes,
            ..on.clone()
        };
        decode_with(src, &nodes(5)).unwrap();
        let err = decode_with(src, &nodes(4)).unwrap_err();
        assert!(err.message.contains("max_expanded_nodes"), "{err}");
        assert_eq!(err.offset, (src.find("*a").unwrap() as u32).into());

        let src = "a: &a {x: 1}\nb: &b {<<: *a}\nc: &c {<<: *b}\nd: {<<: *c}\n";
        let depth = |max_alias_depth| DecodeOptions {
            max_alias_depth,
            ..on.clone()
        };
        decode_with(src, &depth(3)).unwrap();
        let err = decode_with(src, &depth(2)).unwrap_err();
        assert!(err.message.contains("max_alias_depth"), "{err}");
        assert_eq!(err.offset, (src.find("*c").unwrap() as u32).into());

        let mut bomb = String::from("l0: &l0 {k: [x, x, x, x, x, x, x, x, x]}\n");
        for level in 1..5 {
            let aliases = vec![format!("*l{}", level - 1); 100].join(", ");
            bomb.push_str(&format!(
                "l{level}: &l{level} {{<<: *l{}, s: [{aliases}]}}\n",
                level - 1
            ));
        }
        let err = decode_with(&bomb, &on).unwrap_err();
        assert!(err.message.contains("max_expanded_nodes"), "{err}");
    }

    #[test]
    fn duplicate_keys_are_kept_by_default() {
        assert_eq!(
            decode("a: 1\nb: 2\na: 3\n").unwrap(),
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                ("b".into(), Value::Integer(2)),
                ("a".into(), Value::Integer(3)),
            ])
        );
    }

    #[test]
    fn duplicate_keys_can_fail_at_decode_with_both_positions() {
        let options = DecodeOptions {
            duplicate_keys: DuplicateKeys::Error,
            ..DecodeOptions::default()
        };
        let err = decode_with("a: 1\nb: 2\na: 3\n", &options).unwrap_err();
        assert_eq!(
            err.to_string(),
            "duplicate key \"a\" (first at byte 0) at byte 10"
        );
        assert_eq!(err.line_col("a: 1\nb: 2\na: 3\n"), (3, 0));

        let err = decode_with("m:\n  1: a\n  0x1: b\n", &options).unwrap_err();
        assert_eq!(
            err.to_string(),
            "duplicate key 1 (first at byte 5) at byte 12"
        );
        let err = decode_with("? {a: 1, b: 2}\n: x\n? {b: 2, a: 1}\n: y\n", &options).unwrap_err();
        assert!(
            err.message.starts_with("duplicate key {b: 2, a: 1}"),
            "{err}"
        );

        decode_with("1: a\n'1': b\n1.0: c\n", &options).unwrap();
    }

    #[test]
    fn marked_big_numbers_keep_their_digits_under_a_tag() {
        let tree = crate::parse("a: 123456789012345678901234567890\nb: [1e999]\nc: 5\n").unwrap();
        let options = DecodeOptions {
            big_numbers: BigNumbers::Marked,
            ..DecodeOptions::default()
        };
        let v = Value::from_tree_with(&tree, &options).unwrap();
        let big = |tag: &str, t: &str| {
            Value::Tagged(tag.to_string(), Box::new(Value::String(t.to_string())))
        };
        assert_eq!(
            v.get("a").unwrap(),
            Some(&big(BIG_INTEGER_TAG, "123456789012345678901234567890"))
        );
        assert_eq!(
            v.get("b").unwrap(),
            Some(&Value::Array(vec![big(BIG_FLOAT_TAG, "1e999")]))
        );
        assert_eq!(v.get("c").unwrap(), Some(&Value::Integer(5)));
    }

    #[test]
    fn integers_outside_i64_are_an_error_with_a_position() {
        for (src, at) in [
            ("n: 9223372036854775808\n", 3),
            ("n: -9223372036854775809\n", 3),
            ("- 0xFFFFFFFFFFFFFFFF\n", 2),
            ("- 0o7777777777777777777777\n", 2),
            ("99999999999999999999: v\n", 0),
        ] {
            let err = decode(src).unwrap_err();
            assert_eq!(err.offset, at.into(), "{src:?}");
            assert!(err.message.contains("does not fit in 64 bits"), "{err}");
            assert!(err.message.contains("BigNumbers::Str"), "{err}");
        }
        assert_eq!(
            decode("- 9223372036854775807\n- -9223372036854775808\n").unwrap(),
            Value::Array(vec![Value::Integer(i64::MAX), Value::Integer(i64::MIN)])
        );
    }

    #[test]
    fn floats_that_overflow_are_an_error_with_a_position() {
        for src in ["x: 1e400\n", "x: -1e400\n", "x: 1.5E+999\n"] {
            let err = decode(src).unwrap_err();
            assert_eq!(err.offset, 3.into(), "{src:?}");
            assert!(
                err.message.contains("too large for a 64-bit float"),
                "{err}"
            );
        }

        assert_eq!(
            decode("[.inf, -.INF, 1e-400]\n").unwrap(),
            Value::Array(vec![
                Value::Float(f64::INFINITY),
                Value::Float(f64::NEG_INFINITY),
                Value::Float(0.0),
            ])
        );
    }

    #[test]
    fn big_numbers_can_stay_strings() {
        assert_eq!(
            decode_with("[9223372036854775808, 1e400, 1]\n", &big_as_str()).unwrap(),
            Value::Array(vec![
                "9223372036854775808".into(),
                "1e400".into(),
                Value::Integer(1),
            ])
        );

        assert_eq!(
            decode("'9223372036854775808'\n").unwrap(),
            Value::String("9223372036854775808".into())
        );
    }

    #[test]
    fn a_big_number_string_is_written_quoted() {
        for text in ["9223372036854775808", "0xFFFFFFFFFFFFFFFF", "1e400"] {
            let value = Value::Object(vec![(text.into(), text.into())]);
            let written = value.to_yaml_string().unwrap();
            assert_eq!(written, format!("'{text}': '{text}'\n"));
            assert_eq!(decode(&written).unwrap(), value);
        }
    }

    #[test]
    fn from_stream_takes_options() {
        let tree = crate::parse("1e400\n---\n2\n").unwrap();
        assert!(Value::from_stream(&tree).is_err());
        assert_eq!(
            Value::from_stream_with(&tree, &big_as_str()).unwrap(),
            vec!["1e400".into(), Value::Integer(2)]
        );
    }

    #[test]
    fn multi_document_error_points_at_the_second_document() {
        let err = decode("a: 1\n---\nb: 2\n").unwrap_err();
        assert!(err.message.contains("multi-document"), "{err}");
        assert!(err.text_range().is_some());
    }

    const CORE: &str = "tag:yaml.org,2002:";

    fn tagged(tag: &str, value: Value) -> Value {
        Value::Tagged(tag.into(), Box::new(value))
    }

    fn core(name: &str, value: Value) -> Value {
        tagged(&format!("{CORE}{name}"), value)
    }

    fn keeping_mismatches() -> DecodeOptions {
        DecodeOptions {
            tag_mismatch: TagMismatch::Keep,
            ..DecodeOptions::default()
        }
    }

    fn unknown_tags(unknown_tags: UnknownTags) -> DecodeOptions {
        DecodeOptions {
            unknown_tags,
            ..DecodeOptions::default()
        }
    }

    #[test]
    fn a_core_tag_forces_the_type_of_a_scalar() {
        for (src, expected) in [
            ("!!str 1\n", Value::from("1")),
            ("!!str true\n", "true".into()),
            ("!!str ~\n", "~".into()),
            ("!!str\n", "".into()),
            ("!!str 'q'\n", "q".into()),
            ("!!str |\n  a\n", "a\n".into()),
            ("!!int 1\n", Value::Integer(1)),
            ("!!int -5\n", Value::Integer(-5)),
            ("!!int 0o17\n", Value::Integer(15)),
            ("!!int '12'\n", Value::Integer(12)),
            ("!!int \"0x1F\"\n", Value::Integer(31)),
            ("!!float 1.5\n", Value::Float(1.5)),
            ("!!float 1\n", Value::Float(1.0)),
            ("!!float +7\n", Value::Float(7.0)),
            ("!!float '1e3'\n", Value::Float(1000.0)),
            ("!!float .inf\n", Value::Float(f64::INFINITY)),
            (
                "!!float 18446744073709551616\n",
                Value::Float(18446744073709551616.0),
            ),
            ("!!bool true\n", Value::Bool(true)),
            ("!!bool 'False'\n", Value::Bool(false)),
            ("!!null ~\n", Value::Null),
            ("!!null null\n", Value::Null),
            ("!!null\n", Value::Null),
            ("!!null ''\n", Value::Null),
        ] {
            assert_eq!(decode(src).unwrap(), expected, "{src:?}");

            assert_eq!(
                decode_with(src, &keeping_mismatches()).unwrap(),
                expected,
                "{src:?}"
            );
        }
    }

    #[test]
    fn map_and_seq_tags_add_nothing_to_a_node_of_that_kind() {
        for (tagged, plain) in [
            ("!!map {a: 1}\n", "{a: 1}\n"),
            ("!!seq [a, b]\n", "[a, b]\n"),
            ("k: !!map\n  a: 1\n", "k:\n  a: 1\n"),
            ("!!seq\n- a\n- !!map\n  b: 1\n", "- a\n- b: 1\n"),
            ("- !!map {}\n- !!seq []\n", "- {}\n- []\n"),
        ] {
            assert_eq!(
                decode(tagged).unwrap(),
                decode(plain).unwrap(),
                "{tagged:?}"
            );
        }
    }

    #[test]
    fn the_non_specific_tag_makes_a_scalar_a_string_and_leaves_a_collection() {
        assert_eq!(
            decode("- ! 1\n- ! true\n- !\n- ! [1]\n- ! {a: 1}\n").unwrap(),
            Value::Array(vec![
                "1".into(),
                "true".into(),
                "".into(),
                Value::Array(vec![Value::Integer(1)]),
                str_map(&[("a", Value::Integer(1))]),
            ])
        );
    }

    #[test]
    fn a_verbatim_tag_is_its_name() {
        assert_eq!(
            decode(
                "- !<tag:yaml.org,2002:str> 1\n- !<tag:yaml.org,2002:int> '1'\n\
                 - !<tag:yaml.org,2002:seq> [a]\n- !<!local> x\n- !<tag:example.com,2000:x> y\n"
            )
            .unwrap(),
            Value::Array(vec![
                "1".into(),
                Value::Integer(1),
                Value::Array(vec!["a".into()]),
                tagged("!local", "x".into()),
                tagged("tag:example.com,2000:x", "y".into()),
            ])
        );
    }

    const MISFITS: &[(&str, &str)] = &[
        ("k: !!int abc\n", "the scalar \"abc\""),
        ("k: !!int 1.5\n", "the scalar \"1.5\""),
        ("k: !!int true\n", "the scalar \"true\""),
        ("k: !!int\n", "an empty node"),
        ("k: !!float 0x1F\n", "the scalar \"0x1F\""),
        ("k: !!float x\n", "the scalar \"x\""),
        ("k: !!float\n", "an empty node"),
        ("k: !!bool yes\n", "the scalar \"yes\""),
        ("k: !!bool 1\n", "the scalar \"1\""),
        ("k: !!bool\n", "an empty node"),
        ("k: !!null 0\n", "the scalar \"0\""),
        ("k: !!null 'nil'\n", "the scalar \"nil\""),
        ("k: !!map x\n", "the scalar \"x\""),
        ("k: !!seq\n", "an empty node"),
        ("k: !!map [a]\n", "a sequence"),
        ("k: !!map\n  - a\n", "a sequence"),
        ("k: !!seq {a: 1}\n", "a mapping"),
        ("k: !!seq\n  a: 1\n", "a mapping"),
        ("k: !!str [a]\n", "a sequence"),
        ("k: !!int {a: 1}\n", "a mapping"),
        ("k: !!null []\n", "a sequence"),
    ];

    #[test]
    fn a_core_tag_that_does_not_fit_is_an_error_at_the_tag() {
        for (src, node) in MISFITS {
            let tag = src[3..].split([' ', '\n']).next().unwrap();
            let err = decode(src).unwrap_err();
            assert_eq!(err.offset, 3.into(), "{src:?}");
            assert_eq!(
                err.message,
                format!(
                    "tag {tag} does not fit {node} \
                     (TagMismatch::Keep keeps the node as written under Value::Tagged)"
                ),
                "{src:?}"
            );

            assert!(decode_with(src, &unknown_tags(UnknownTags::Ignore)).is_err());
        }

        let err = decode(&format!("!!int {}\n", "x".repeat(60))).unwrap_err();
        assert_eq!(
            err.message,
            format!(
                "tag !!int does not fit the scalar {:?}… \
                 (TagMismatch::Keep keeps the node as written under Value::Tagged)",
                "x".repeat(40)
            )
        );
    }

    #[test]
    fn a_core_tag_that_does_not_fit_can_be_kept_on_the_untagged_value() {
        for (src, _) in MISFITS {
            let tag = src[3..].split([' ', '\n']).next().unwrap();
            let plain = format!("k: {}", src[3 + tag.len()..].trim_start_matches(' '));
            let untagged = decode(&plain).unwrap().pairs()[0].1.clone();
            assert_eq!(
                decode_with(src, &keeping_mismatches()).unwrap(),
                str_map(&[("k", core(&tag[2..], untagged))]),
                "{src:?}"
            );
        }
        assert_eq!(
            decode_with("!!int abc\n", &keeping_mismatches()).unwrap(),
            core("int", "abc".into())
        );
        assert_eq!(
            decode_with("!!bool 1\n", &keeping_mismatches()).unwrap(),
            core("bool", Value::Integer(1))
        );
    }

    #[test]
    fn a_number_out_of_range_under_a_tag_follows_big_numbers() {
        let err = decode("!!int 9223372036854775808\n").unwrap_err();
        assert_eq!(err.offset, 6.into());
        assert!(
            err.message
                .starts_with("integer 9223372036854775808 does not fit")
        );
        assert_eq!(
            decode_with("!!int '9223372036854775808'\n", &big_as_str()).unwrap(),
            Value::String("9223372036854775808".into())
        );
        let err = decode("!!float 1e400\n").unwrap_err();
        assert!(err.message.starts_with("float 1e400 is too large"), "{err}");
        let huge = format!("!!float {}\n", "9".repeat(400));
        assert!(decode(&huge).unwrap_err().message.contains("is too large"));
        assert_eq!(
            decode_with(&huge, &big_as_str()).unwrap(),
            Value::String("9".repeat(400))
        );

        assert!(decode_with("!!int 1e400\n", &big_as_str()).is_err());
    }

    const UNKNOWN: &str = "a: !Ref x\nb: !!binary aGk=\nc: !!set {p, q}\nd: !!timestamp 2001-01-01\n\
                           e: !!omap [k: 1]\nf: !local\n  - 1\ng: !<tag:example.com,2000:x>\n";

    #[test]
    fn a_tag_outside_the_core_schema_is_kept_by_default() {
        let omap = Value::Array(vec![str_map(&[("k", Value::Integer(1))])]);
        let set = str_map(&[("p", Value::Null), ("q", Value::Null)]);
        assert_eq!(
            decode(UNKNOWN).unwrap(),
            str_map(&[
                ("a", tagged("!Ref", "x".into())),
                ("b", core("binary", "aGk=".into())),
                ("c", core("set", set.clone())),
                ("d", core("timestamp", "2001-01-01".into())),
                ("e", core("omap", omap.clone())),
                ("f", tagged("!local", Value::Array(vec![Value::Integer(1)]))),
                ("g", tagged("tag:example.com,2000:x", Value::Null)),
            ])
        );
        assert_eq!(
            decode_with(UNKNOWN, &unknown_tags(UnknownTags::Keep)).unwrap(),
            decode(UNKNOWN).unwrap()
        );

        assert_eq!(
            decode("- !t 1\n- !t '1'\n- !t ~\n").unwrap(),
            Value::Array(vec![
                tagged("!t", Value::Integer(1)),
                tagged("!t", "1".into()),
                tagged("!t", Value::Null),
            ])
        );
    }

    #[test]
    fn a_tag_outside_the_core_schema_can_be_ignored() {
        assert_eq!(
            decode_with(UNKNOWN, &unknown_tags(UnknownTags::Ignore)).unwrap(),
            decode("a: x\nb: aGk=\nc: {p, q}\nd: 2001-01-01\ne: [k: 1]\nf:\n  - 1\ng:\n").unwrap()
        );
    }

    #[test]
    fn a_tag_outside_the_core_schema_can_be_an_error() {
        let options = unknown_tags(UnknownTags::Error);
        let hatches = "(UnknownTags::Keep keeps it as Value::Tagged, UnknownTags::Ignore drops it)";
        let err = decode_with(UNKNOWN, &options).unwrap_err();
        assert_eq!(err.offset, 3.into());
        assert_eq!(
            err.message,
            format!("tag !Ref is not a YAML 1.2 Core schema tag {hatches}")
        );
        let err = decode_with("- !!binary aGk=\n", &options).unwrap_err();
        assert_eq!(err.offset, 2.into());
        assert_eq!(
            err.message,
            format!(
                "tag !!binary (tag:yaml.org,2002:binary) is not a YAML 1.2 Core schema tag \
                 {hatches}"
            )
        );
        let err = decode_with("!<tag:example.com,2000:x> [1]\n", &options).unwrap_err();
        assert_eq!(
            err.message,
            format!("tag !<tag:example.com,2000:x> is not a YAML 1.2 Core schema tag {hatches}")
        );

        assert_eq!(
            decode_with("- !!str 1\n- !!map {}\n- ! x\n", &options).unwrap(),
            Value::Array(vec!["1".into(), Value::Object(vec![]), "x".into()])
        );
    }

    #[test]
    fn tag_directives_resolve_the_three_kinds_of_handle() {
        assert_eq!(
            decode(
                "%TAG ! tag:example.com,2000:app/\n%TAG !! tag:example.com,2000:core/\n\
                 %TAG !e! tag:e.example,2000:\n---\n- !a 1\n- !!int x\n- !e!c 3\n\
                 - !e!tag%21 4\n- !<!a> 5\n"
            )
            .unwrap(),
            Value::Array(vec![
                tagged("tag:example.com,2000:app/a", Value::Integer(1)),
                tagged("tag:example.com,2000:core/int", "x".into()),
                tagged("tag:e.example,2000:c", Value::Integer(3)),
                tagged("tag:e.example,2000:tag!", Value::Integer(4)),
                tagged("!a", Value::Integer(5)),
            ])
        );

        assert_eq!(
            decode("%TAG !y! tag:yaml.org,2002:\n---\n- !y!str 1\n- !y!int '2'\n").unwrap(),
            Value::Array(vec!["1".into(), Value::Integer(2)])
        );

        let tree = crate::parse(
            "%TAG !e! tag:one,2000:\n---\n!e!a 1\n...\n%TAG !e! tag:two,2000:\n---\n!e!a 1\n",
        )
        .unwrap();
        assert_eq!(
            Value::from_stream(&tree).unwrap(),
            [
                tagged("tag:one,2000:a", Value::Integer(1)),
                tagged("tag:two,2000:a", Value::Integer(1)),
            ]
        );
    }

    #[test]
    fn a_tag_that_cannot_be_resolved_is_an_error_under_every_setting() {
        for options in [
            DecodeOptions::default(),
            keeping_mismatches(),
            unknown_tags(UnknownTags::Ignore),
            unknown_tags(UnknownTags::Error),
        ] {
            let err = decode_with("- !e!x 1\n", &options).unwrap_err();
            assert_eq!(err.offset, 2.into());
            assert_eq!(
                err.message,
                "tag !e!x cannot be resolved: tag handle !e! is not defined by a %TAG directive"
            );
        }

        let tree = crate::parse("%TAG !e! tag:e,2000:\n--- !e!a\na: b\n--- !e!b\nc: d\n").unwrap();
        let err = Value::from_stream(&tree).unwrap_err();
        assert_eq!(err.offset, 39.into());
        assert!(
            err.message.contains("tag handle !e! is not defined"),
            "{err}"
        );
        for (src, reason) in [
            ("!<> x\n", "the tag has no name"),
            ("!! x\n", "the tag has no name"),
            (
                "!a%zz x\n",
                "a `%` in the tag is not followed by two hex digits",
            ),
            ("!a%FF x\n", "the `%` escapes of the tag are not UTF-8"),
        ] {
            let tag = src.split(' ').next().unwrap();
            assert_eq!(
                decode(src).unwrap_err().message,
                format!("tag {tag} cannot be resolved: {reason}"),
            );
        }
    }

    #[test]
    fn a_tag_is_part_of_a_key() {
        let src = "!t a: 1\na: 2\n!u a: 3\n!!str b: 4\n";
        let map = decode(src).unwrap();
        assert_eq!(
            map,
            Value::Object(vec![
                (tagged("!t", "a".into()), Value::Integer(1)),
                ("a".into(), Value::Integer(2)),
                (tagged("!u", "a".into()), Value::Integer(3)),
                ("b".into(), Value::Integer(4)),
            ])
        );
        assert_eq!(map.duplicate_key(), None);
        assert_eq!(
            map.get_key(&tagged("!t", "a".into())),
            Ok(Some(&Value::Integer(1)))
        );
        assert_eq!(map.get("a"), Ok(Some(&Value::Integer(2))));
        let strict = DecodeOptions {
            duplicate_keys: DuplicateKeys::Error,
            ..DecodeOptions::default()
        };
        assert!(decode_with(src, &strict).is_ok());

        let err = decode_with("!t 1: x\n!t 0x1: y\n", &strict).unwrap_err();
        assert_eq!(
            err.to_string(),
            "duplicate key !t 1 (first at byte 3) at byte 11"
        );
        let err = decode_with("!!str b: x\nb: y\n", &strict).unwrap_err();
        assert_eq!(
            err.to_string(),
            "duplicate key \"b\" (first at byte 6) at byte 11"
        );

        assert_eq!(
            decode("? !t [a]\n: 1\n").unwrap(),
            Value::Object(vec![(
                tagged("!t", Value::Array(vec!["a".into()])),
                Value::Integer(1)
            )])
        );
        assert_eq!(
            decode("{!t a: !u b, !t : c}\n").unwrap(),
            Value::Object(vec![
                (tagged("!t", "a".into()), tagged("!u", "b".into())),
                (tagged("!t", Value::Null), "c".into()),
            ])
        );
    }

    #[test]
    fn an_alias_has_the_tag_of_the_node_its_anchor_is_on() {
        let src = "a: &x !t v\nb: *x\nc: !t &y [1]\nd: *y\ne: &z !!str 1\nf: *z\n";
        let v = tagged("!t", "v".into());
        let seq = tagged("!t", Value::Array(vec![Value::Integer(1)]));
        assert_eq!(
            decode(src).unwrap(),
            str_map(&[
                ("a", v.clone()),
                ("b", v.clone()),
                ("c", seq.clone()),
                ("d", seq.clone()),
                ("e", "1".into()),
                ("f", "1".into()),
            ])
        );

        let anchored = |name: &str, value: Value| Value::Anchored(name.into(), Box::new(value));
        assert_eq!(
            decode_with(src, &unexpanded()).unwrap(),
            str_map(&[
                ("a", anchored("x", v)),
                ("b", Value::Alias("x".into())),
                ("c", anchored("y", seq)),
                ("d", Value::Alias("y".into())),
                ("e", anchored("z", "1".into())),
                ("f", Value::Alias("z".into())),
            ])
        );

        let map = tagged("!t", str_map(&[("x", Value::Integer(1))]));
        for src in ["k: &a\n !t\n  x: 1\n", "k: !t\n &a\n  x: 1\n"] {
            assert_eq!(
                decode_with(src, &unexpanded()).unwrap(),
                str_map(&[("k", anchored("a", map.clone()))]),
                "{src:?}"
            );
            assert_eq!(
                decode(src).unwrap(),
                str_map(&[("k", map.clone())]),
                "{src:?}"
            );
        }

        let limited = DecodeOptions {
            max_expanded_nodes: 2,
            ..DecodeOptions::default()
        };
        assert!(decode_with("- &a !t [1]\n- *a\n", &limited).is_ok());
        assert!(decode_with("- &a !t [1, 2]\n- *a\n", &limited).is_err());
    }

    #[test]
    fn properties_without_a_node_are_an_empty_node_with_them() {
        assert_eq!(decode("--- !!str\n").unwrap(), Value::String(String::new()));
        assert_eq!(decode("--- !t\n").unwrap(), tagged("!t", Value::Null));
        assert_eq!(decode("--- !!null\n").unwrap(), Value::Null);
        assert!(decode("--- !!map\n").is_err());
        assert_eq!(
            decode_with("--- &a !t\n", &unexpanded()).unwrap(),
            Value::Anchored("a".into(), Box::new(tagged("!t", Value::Null)))
        );

        assert_eq!(
            decode("[!t, &a !!str, *a, !!null, &b, *b]\n").unwrap(),
            Value::Array(vec![
                tagged("!t", Value::Null),
                "".into(),
                "".into(),
                Value::Null,
                Value::Null,
                Value::Null,
            ])
        );

        assert_eq!(
            decode("? &a !t\n: *a\n? !!str\n: 1\n").unwrap(),
            Value::Object(vec![
                (tagged("!t", Value::Null), tagged("!t", Value::Null)),
                ("".into(), Value::Integer(1)),
            ])
        );
        assert_eq!(
            decode_with("? &a !t\n", &unexpanded()).unwrap(),
            Value::Object(vec![(
                Value::Anchored("a".into(), Box::new(tagged("!t", Value::Null))),
                Value::Null
            )])
        );
    }

    #[test]
    fn a_tagged_value_is_not_a_merge_source() {
        let err = decode_with("<<: !t {a: 1}\n", &merging(MergeKeys::On)).unwrap_err();
        assert!(err.message.contains("is not a mapping"), "{err}");
        assert_eq!(
            decode_with("b: &b !!map {a: 1}\nm: {<<: *b}\n", &merging(MergeKeys::On)).unwrap(),
            decode("b: {a: 1}\nm: {a: 1}\n").unwrap()
        );
    }
}
