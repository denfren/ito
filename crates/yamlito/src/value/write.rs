use super::Value;
use crate::ast::tag_text;
use crate::layout::{LayoutError, LayoutOptions, Widths};
use crate::quoting::{BlockStyle, as_block_literal, as_block_scalar};
use crate::style::Style;
use crate::{ParseError, ParseOptions, SyntaxTree, parse};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BuildError {
    TooDeep { max_depth: usize },

    InvalidAnchorName { name: String },

    MisplacedAnchor { name: String },

    InvalidTag { tag: String },

    MisplacedTag { tag: String },

    Unparseable(ParseError),

    Layout(LayoutError),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::TooDeep { max_depth } => {
                write!(f, "the value is nested deeper than {max_depth} levels")
            }
            BuildError::InvalidAnchorName { name } => {
                write!(f, "{name:?} cannot be written as an anchor or alias name")
            }
            BuildError::MisplacedAnchor { name } => write!(
                f,
                "anchor &{name} is on another anchor or on an alias, which cannot have one"
            ),
            BuildError::InvalidTag { tag } => {
                write!(
                    f,
                    "{tag:?} cannot be written as a tag (a tag is a local tag `!name` or a URI)"
                )
            }
            BuildError::MisplacedTag { tag } => write!(
                f,
                "tag {tag} is on another tag, on an anchor or on an alias: \
                 a node has one tag, and its anchor goes outside it"
            ),
            BuildError::Unparseable(e) => write!(f, "the built YAML does not parse: {e}"),
            BuildError::Layout(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<LayoutError> for BuildError {
    fn from(e: LayoutError) -> Self {
        BuildError::Layout(e)
    }
}

impl Value {
    pub fn to_yaml_string(&self) -> Result<String, BuildError> {
        self.to_yaml_string_styled(&Style::for_build(Widths::SAMPLED))
    }

    pub fn to_yaml_string_with(&self, layout: &LayoutOptions) -> Result<String, BuildError> {
        let widths = layout.checked()?;
        let text = self.to_yaml_string_styled(&Style::for_build(widths))?;
        Ok(with_newline(text, widths.newline))
    }

    pub(crate) fn to_yaml_string_styled(&self, style: &Style) -> Result<String, BuildError> {
        let mut out = String::new();
        write_node(self, 0, 0, style, &mut out)?;

        out.push('\n');
        Ok(out)
    }

    pub fn build(&self) -> Result<SyntaxTree, BuildError> {
        parse(&self.to_yaml_string()?).map_err(BuildError::Unparseable)
    }

    pub fn build_with(&self, layout: &LayoutOptions) -> Result<SyntaxTree, BuildError> {
        parse(&self.to_yaml_string_with(layout)?).map_err(BuildError::Unparseable)
    }

    pub fn to_multi_string(docs: &[Value]) -> Result<String, BuildError> {
        Self::multi_string_styled(docs, &Style::for_build(Widths::SAMPLED))
    }

    pub fn to_multi_string_with(
        docs: &[Value],
        layout: &LayoutOptions,
    ) -> Result<String, BuildError> {
        let widths = layout.checked()?;
        let text = Self::multi_string_styled(docs, &Style::for_build(widths))?;
        Ok(with_newline(text, widths.newline))
    }

    fn multi_string_styled(docs: &[Value], style: &Style) -> Result<String, BuildError> {
        let mut out = String::new();
        for (i, doc) in docs.iter().enumerate() {
            if i > 0 {
                out.push_str("---\n");
            }
            out.push_str(&doc.to_yaml_string_styled(style)?);
        }
        Ok(out)
    }

    pub fn canonical_scalar_text(&self) -> Option<String> {
        match self {
            Value::Null => Some("null".to_string()),
            Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
            Value::Integer(n) => Some(n.to_string()),
            Value::Float(f) => Some(format_float(*f)),
            Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Tagged(..)
            | Value::Anchored(..)
            | Value::Alias(_) => None,
        }
    }

    pub fn is_collection(&self) -> bool {
        match self {
            Value::Array(_) | Value::Object(_) => true,
            Value::Anchored(_, value) => value.is_collection(),
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Tagged(..)
            | Value::Alias(_) => false,
        }
    }

    pub fn without_anchor(&self) -> &Value {
        match self {
            Value::Anchored(_, value) => value,
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Tagged(..)
            | Value::Alias(_) => self,
        }
    }

    pub fn tag(&self) -> Option<&str> {
        match self.without_anchor() {
            Value::Tagged(tag, _) => Some(tag),
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Anchored(..)
            | Value::Alias(_) => None,
        }
    }

    pub fn without_tag(&self) -> &Value {
        match self.without_anchor() {
            Value::Tagged(_, value) => value,
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Anchored(..)
            | Value::Alias(_)) => other,
        }
    }

    pub(crate) fn flow_text(&self) -> Result<String, BuildError> {
        self.flow_text_styled(&Style::DEFAULT)
    }

    pub(crate) fn flow_text_styled(&self, style: &Style) -> Result<String, BuildError> {
        let mut out = String::new();
        write_flow(self, 0, style, &mut out)?;
        Ok(out)
    }

    pub(crate) fn flow_entry_text(
        key: &Value,
        value: &Value,
        style: &Style,
    ) -> Result<String, BuildError> {
        let mut out = String::new();
        write_flow_entry(key, value, 1, style, &mut out)?;
        Ok(out)
    }
}

fn with_newline(text: String, newline: Option<&'static str>) -> String {
    match newline {
        Some(nl) if nl != "\n" => text.replace('\n', nl),
        _ => text,
    }
}

fn write_node(
    node: &Value,
    indent: usize,
    depth: usize,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    match node {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
            out.push_str(&node.canonical_scalar_text().expect("a non-string scalar"));
        }

        Value::String(s) => out.push_str(&string_text(s, indent, 2, style)),
        Value::Array(items) => write_seq(items, indent, depth + 1, style, out)?,
        Value::Object(pairs) => write_map(pairs, indent, depth + 1, style, out)?,
        Value::Alias(name) => push_alias(name, out)?,
        Value::Anchored(..) | Value::Tagged(..) => {
            let parts = Parts::of(node)?;
            parts.push_properties(out);
            if is_block_collection(parts.value) {
                out.push('\n');
                push_indent(indent, out);
            } else {
                out.push(' ');
            }
            write_node(parts.value, indent, depth, style, out)?;
        }
    }
    Ok(())
}

fn is_block_collection(value: &Value) -> bool {
    match value {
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

fn check_anchor_name(name: &str) -> Result<(), BuildError> {
    let bad = |c: char| {
        c.is_whitespace() || c.is_control() || matches!(c, ',' | '[' | ']' | '{' | '}' | '\u{FEFF}')
    };
    if name.is_empty() || name.contains(bad) {
        return Err(BuildError::InvalidAnchorName {
            name: name.to_string(),
        });
    }
    Ok(())
}

struct Parts<'a> {
    anchor: Option<&'a str>,

    tag: Option<String>,

    value: &'a Value,
}

impl<'a> Parts<'a> {
    fn of(value: &'a Value) -> Result<Self, BuildError> {
        let (anchor, value) = match value {
            Value::Anchored(name, inner) => {
                check_anchor_name(name)?;
                match **inner {
                    Value::Anchored(..) | Value::Alias(_) => {
                        return Err(BuildError::MisplacedAnchor { name: name.clone() });
                    }
                    Value::Null
                    | Value::Bool(_)
                    | Value::Integer(_)
                    | Value::Float(_)
                    | Value::String(_)
                    | Value::Array(_)
                    | Value::Object(_)
                    | Value::Tagged(..) => {}
                }
                (Some(name.as_str()), &**inner)
            }
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Tagged(..)
            | Value::Alias(_) => (None, value),
        };
        let (tag, value) = match value {
            Value::Tagged(name, inner) => {
                let text =
                    tag_text(name).ok_or_else(|| BuildError::InvalidTag { tag: name.clone() })?;
                match **inner {
                    Value::Tagged(..) | Value::Anchored(..) | Value::Alias(_) => {
                        return Err(BuildError::MisplacedTag { tag: name.clone() });
                    }
                    Value::Null
                    | Value::Bool(_)
                    | Value::Integer(_)
                    | Value::Float(_)
                    | Value::String(_)
                    | Value::Array(_)
                    | Value::Object(_) => {}
                }
                (Some(text), &**inner)
            }
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Anchored(..)
            | Value::Alias(_) => (None, value),
        };
        Ok(Self { anchor, tag, value })
    }

    fn has_properties(&self) -> bool {
        self.anchor.is_some() || self.tag.is_some()
    }

    fn push_properties(&self, out: &mut String) {
        if let Some(name) = self.anchor {
            out.push('&');
            out.push_str(name);
        }
        if let Some(tag) = &self.tag {
            if self.anchor.is_some() {
                out.push(' ');
            }
            out.push_str(tag);
        }
    }
}

fn push_alias(name: &str, out: &mut String) -> Result<(), BuildError> {
    check_anchor_name(name)?;
    out.push('*');
    out.push_str(name);
    Ok(())
}

fn is_explicit_key(key: &Value) -> bool {
    match key {
        Value::Alias(_) | Value::Array(_) | Value::Object(_) => true,
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) | Value::String(_) => {
            false
        }
        Value::Anchored(_, inner) | Value::Tagged(_, inner) => match **inner {
            Value::Alias(_) => false,
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Tagged(..)
            | Value::Anchored(..) => is_explicit_key(inner),
        },
    }
}

fn check_depth(depth: usize) -> Result<(), BuildError> {
    let max_depth = ParseOptions::DEFAULT_MAX_DEPTH;
    if depth > max_depth {
        return Err(BuildError::TooDeep { max_depth });
    }
    Ok(())
}

fn string_text(s: &str, indent: usize, step: usize, style: &Style) -> String {
    if !s.contains('\n') {
        return style.string(s, style.value_quote, false);
    }

    let block = if indent == 0 {
        as_block_literal(s, 2, false)
    } else if step == 2 {
        as_block_literal(s, indent, true)
    } else {
        as_block_scalar(s, BlockStyle::Literal, indent, Some(step))
    };
    block.unwrap_or_else(|| style.string(s, None, false))
}

fn write_seq(
    items: &[Value],
    indent: usize,
    depth: usize,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    check_depth(depth)?;
    if items.is_empty() {
        out.push_str("[]");
        return Ok(());
    }
    write_block_entries(items, indent, out, |item, indent, out| {
        out.push('-');
        match item {
            Value::Object(pairs) if pairs.first().is_some_and(|(k, _)| !is_explicit_key(k)) => {
                out.push(' ');
                write_map(pairs, indent + 2, depth + 1, &style.inner(), out)
            }

            other => write_block_child(other, indent, depth, Parent::Dash, style, out),
        }
    })
}

fn write_map(
    pairs: &[(Value, Value)],
    indent: usize,
    depth: usize,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    check_depth(depth)?;
    if pairs.is_empty() {
        out.push_str("{}");
        return Ok(());
    }
    write_block_entries(pairs, indent, out, |(key, value), indent, out| {
        if is_explicit_key(key) {
            out.push_str("? ");
            write_flow(key, depth, &style.inner(), out)?;
            out.push('\n');
            push_indent(indent, out);
        } else {
            let key_start = out.len();
            let key = Parts::of(key)?;
            if key.has_properties() {
                key.push_properties(out);
                out.push(' ');
            }
            match key.value {
                Value::String(s) => out.push_str(&style.string(s, style.key_quote, false)),
                Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
                    out.push_str(
                        &key.value
                            .canonical_scalar_text()
                            .expect("a non-string scalar"),
                    );
                }
                Value::Array(_)
                | Value::Object(_)
                | Value::Tagged(..)
                | Value::Anchored(..)
                | Value::Alias(_) => {
                    unreachable!("an explicit key, or properties `Parts::of` refused")
                }
            }

            if out[key_start..].chars().count() > crate::parser::MAX_IMPLICIT_KEY_CHARS {
                out.insert_str(key_start, "? ");
                out.push('\n');
                push_indent(indent, out);
            }
        }
        out.push(':');
        write_block_child(value, indent, depth, Parent::Key, style, out)
    })
}

fn write_block_entries<T>(
    items: &[T],
    indent: usize,
    out: &mut String,
    write_item: impl Fn(&T, usize, &mut String) -> Result<(), BuildError>,
) -> Result<(), BuildError> {
    for (i, item) in items.iter().enumerate() {
        if i > 0 || out.ends_with('\n') {
            push_indent(indent, out);
        }
        write_item(item, indent, out)?;
        out.push('\n');
    }
    out.pop();
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Parent {
    Key,

    Dash,
}

fn write_block_child(
    value: &Value,
    indent: usize,
    depth: usize,
    parent: Parent,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    let parts = Parts::of(value)?;
    if parts.has_properties() {
        out.push(' ');
        parts.push_properties(out);
    }
    let (step, seq_step) = match parent {
        Parent::Key => (style.indent, style.seq_indent),
        Parent::Dash => (2, 2),
    };
    match parts.value {
        Value::Array(items) if !items.is_empty() => {
            out.push('\n');
            push_indent(indent + seq_step, out);
            write_seq(items, indent + seq_step, depth + 1, &style.inner(), out)
        }
        Value::Object(pairs) if !pairs.is_empty() => {
            out.push('\n');
            push_indent(indent + step, out);
            write_map(pairs, indent + step, depth + 1, &style.inner(), out)
        }
        Value::String(s) => {
            out.push(' ');
            out.push_str(&string_text(s, indent + step, step, style));
            Ok(())
        }
        scalar_or_empty => {
            out.push(' ');
            write_node(scalar_or_empty, indent + step, depth, style, out)
        }
    }
}

fn write_flow(
    node: &Value,
    depth: usize,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    match node {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
            out.push_str(&node.canonical_scalar_text().expect("a non-string scalar"));
        }
        Value::String(s) => out.push_str(&style.string(s, style.value_quote, true)),
        Value::Array(items) => {
            check_depth(depth + 1)?;
            out.push('[');
            if !items.is_empty() {
                out.push_str(style.flow_padding(false));
            }
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(style.flow_separator());
                }
                write_flow(item, depth + 1, &style.inner(), out)?;
            }
            if !items.is_empty() {
                out.push_str(style.flow_padding(false));
            }
            out.push(']');
        }
        Value::Object(pairs) => {
            check_depth(depth + 1)?;
            out.push('{');
            if !pairs.is_empty() {
                out.push_str(style.flow_padding(true));
            }
            for (i, (key, value)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push_str(style.flow_separator());
                }
                write_flow_entry(key, value, depth + 1, &style.inner(), out)?;
            }
            if !pairs.is_empty() {
                out.push_str(style.flow_padding(true));
            }
            out.push('}');
        }
        Value::Alias(name) => push_alias(name, out)?,
        Value::Anchored(..) | Value::Tagged(..) => {
            let parts = Parts::of(node)?;
            parts.push_properties(out);
            out.push(' ');
            write_flow(parts.value, depth, style, out)?;
        }
    }
    Ok(())
}

fn write_flow_entry(
    key: &Value,
    value: &Value,
    depth: usize,
    style: &Style,
    out: &mut String,
) -> Result<(), BuildError> {
    if is_explicit_key(key) {
        out.push_str("? ");
    }
    write_flow(key, depth, &style.for_key(), out)?;

    if matches!(key, Value::Alias(_)) {
        out.push(' ');
    }
    out.push_str(": ");
    write_flow(value, depth, style, out)
}

fn push_indent(n: usize, out: &mut String) {
    for _ in 0..n {
        out.push(' ');
    }
}

fn format_float(f: f64) -> String {
    if f.is_nan() {
        return ".nan".to_string();
    }
    if f.is_infinite() {
        return if f < 0.0 { "-.inf" } else { ".inf" }.to_string();
    }

    let sci = format!("{f:e}");
    let (mantissa, exp) = sci
        .split_once('e')
        .expect("LowerExp output has an exponent");
    let exp: i32 = exp.parse().expect("LowerExp exponent is an integer");
    if (-5..16).contains(&exp) {
        let s = f.to_string();
        return if s.contains('.') { s } else { format!("{s}.0") };
    }
    let dot = if mantissa.contains('.') { "" } else { ".0" };
    let sign = if exp < 0 { '-' } else { '+' };
    format!("{mantissa}{dot}e{sign}{}", exp.unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{AstNode, Mapping, Node, Sequence, Stream};

    fn build_str(y: &Value) -> String {
        y.to_yaml_string().unwrap()
    }

    fn assert_round_trips(y: &Value) -> SyntaxTree {
        let tree = y.build().unwrap();
        let text = y.to_yaml_string().unwrap();
        assert_eq!(tree.emit(), text, "built tree must round-trip");
        tree
    }

    #[test]
    fn scalar_kinds() {
        assert_eq!(build_str(&Value::Null), "null\n");
        assert_eq!(build_str(&Value::Bool(true)), "true\n");
        assert_eq!(build_str(&Value::Integer(42)), "42\n");
        assert_eq!(build_str(&Value::Float(1.5)), "1.5\n");
        assert_eq!(build_str(&Value::String("hello".into())), "hello\n");
    }

    #[test]
    fn float_gets_decimal_point() {
        assert_eq!(build_str(&Value::Float(3.0)), "3.0\n");
        assert_eq!(build_str(&Value::Float(f64::INFINITY)), ".inf\n");
    }

    #[test]
    fn ambiguous_strings_quoted() {
        assert_eq!(build_str(&Value::String("true".into())), "'true'\n");
        assert_eq!(build_str(&Value::String("123".into())), "'123'\n");
        assert_eq!(build_str(&Value::String("null".into())), "'null'\n");
        assert_eq!(build_str(&Value::String("".into())), "''\n");
        assert_eq!(build_str(&Value::String("a: b".into())), "'a: b'\n");
        assert_eq!(build_str(&Value::String("- x".into())), "'- x'\n");
    }

    #[test]
    fn single_quote_escaping() {
        assert_eq!(build_str(&Value::String("'tis".into())), "'''tis'\n");

        assert_eq!(build_str(&Value::String("it's".into())), "it's\n");
    }

    #[test]
    fn simple_map() {
        let y = Value::Object(vec![
            ("a".into(), Value::Integer(1)),
            ("b".into(), Value::String("x".into())),
        ]);
        assert_eq!(build_str(&y), "a: 1\nb: x\n");
        assert_round_trips(&y);
    }

    #[test]
    fn nested_map() {
        let y = Value::Object(vec![(
            "outer".into(),
            Value::Object(vec![("inner".into(), Value::Integer(1))]),
        )]);
        assert_eq!(build_str(&y), "outer:\n  inner: 1\n");
        assert_round_trips(&y);
    }

    #[test]
    fn simple_seq() {
        let y = Value::Array(vec![Value::Integer(1), Value::Integer(2)]);
        assert_eq!(build_str(&y), "- 1\n- 2\n");
        assert_round_trips(&y);
    }

    #[test]
    fn seq_of_maps() {
        let y = Value::Array(vec![
            Value::Object(vec![("host".into(), Value::String("alpha".into()))]),
            Value::Object(vec![("host".into(), Value::String("beta".into()))]),
        ]);
        assert_eq!(build_str(&y), "- host: alpha\n- host: beta\n");
        assert_round_trips(&y);
    }

    #[test]
    fn map_with_seq_value() {
        let y = Value::Object(vec![(
            "tags".into(),
            Value::Array(vec![
                Value::String("web".into()),
                Value::String("api".into()),
            ]),
        )]);
        assert_eq!(build_str(&y), "tags:\n  - web\n  - api\n");
        assert_round_trips(&y);
    }

    #[test]
    fn empty_collections_inline() {
        assert_eq!(build_str(&Value::Array(vec![])), "[]\n");
        assert_eq!(build_str(&Value::Object(vec![])), "{}\n");
        let y = Value::Object(vec![("k".into(), Value::Array(vec![]))]);
        assert_eq!(build_str(&y), "k: []\n");
    }

    #[test]
    fn deeply_nested_round_trips() {
        let y = Value::Object(vec![(
            "config".into(),
            Value::Object(vec![
                (
                    "servers".into(),
                    Value::Array(vec![Value::Object(vec![
                        ("host".into(), Value::String("alpha".into())),
                        ("port".into(), Value::Integer(80)),
                    ])]),
                ),
                (
                    "tags".into(),
                    Value::Array(vec![Value::String("web".into())]),
                ),
            ]),
        )]);
        let tree = assert_round_trips(&y);

        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let Node::BlockMapping(_) = doc.root_node().unwrap() else {
            panic!("expected block mapping root");
        };
        let config = crate::ast::get(&tree, &[crate::Seg::key("config")])
            .unwrap()
            .unwrap();
        let Node::BlockMapping(config) = config else {
            panic!("expected nested mapping");
        };
        assert_eq!((&config as &dyn Mapping).len(), 2);
        let servers = crate::ast::get(
            &tree,
            &[crate::Seg::key("config"), crate::Seg::key("servers")],
        )
        .unwrap()
        .unwrap();
        let Node::BlockSequence(servers) = servers else {
            panic!("expected sequence");
        };
        assert_eq!((&servers as &dyn Sequence).len(), 1);
    }

    fn from_yaml(src: &str) -> Value {
        Value::from_tree(&crate::parse(src).expect("parse")).expect("from_tree")
    }

    fn from_stream(src: &str) -> Vec<Value> {
        Value::from_stream(&crate::parse(src).expect("parse")).expect("from_stream")
    }

    #[test]
    fn from_stream_single_document() {
        assert_eq!(
            from_stream("a: 1\n"),
            vec![Value::Object(vec![("a".into(), Value::Integer(1))])]
        );
    }

    #[test]
    fn from_stream_multiple_documents() {
        assert_eq!(
            from_stream("a: 1\n---\nb: 2\n"),
            vec![
                Value::Object(vec![("a".into(), Value::Integer(1))]),
                Value::Object(vec![("b".into(), Value::Integer(2))]),
            ]
        );
    }

    #[test]
    fn from_stream_empty_is_empty_vec() {
        assert_eq!(from_stream("# comment only\n"), Vec::<Value>::new());
    }

    #[test]
    fn from_stream_keeps_anchors_to_their_document() {
        let tree = crate::parse("a: &x 1\n---\nb: *x\n").unwrap();
        let err = Value::from_stream(&tree).unwrap_err();
        assert!(
            err.message.contains("alias *x has no anchor"),
            "got {err:?}"
        );
    }

    #[test]
    fn to_multi_string_separates_documents() {
        let docs = vec![
            Value::Object(vec![("a".into(), Value::Integer(1))]),
            Value::Object(vec![("b".into(), Value::Integer(2))]),
        ];
        assert_eq!(Value::to_multi_string(&docs).unwrap(), "a: 1\n---\nb: 2\n");
    }

    #[test]
    fn to_multi_string_empty_is_empty() {
        assert_eq!(Value::to_multi_string(&[]).unwrap(), "");
    }

    #[test]
    fn multi_value_survives_emit_and_reparse() {
        let docs = from_stream("a: 1\n---\nb:\n  - x\n  - y\n");
        let reparsed = from_stream(&Value::to_multi_string(&docs).unwrap());
        assert_eq!(docs, reparsed);
    }

    #[test]
    fn from_tree_infers_scalar_types() {
        assert_eq!(from_yaml("42\n"), Value::Integer(42));
        assert_eq!(from_yaml("true\n"), Value::Bool(true));
        assert_eq!(from_yaml("1.5\n"), Value::Float(1.5));
        assert_eq!(from_yaml("hello\n"), Value::String("hello".into()));
        assert_eq!(from_yaml("null\n"), Value::Null);

        assert_eq!(from_yaml("'42'\n"), Value::String("42".into()));
    }

    #[test]
    fn from_tree_walks_collections() {
        let y = from_yaml("name: web\nports:\n  - 80\n  - 443\nmeta:\n  a: 1\n");
        assert_eq!(
            y,
            Value::Object(vec![
                ("name".into(), Value::String("web".into())),
                (
                    "ports".into(),
                    Value::Array(vec![Value::Integer(80), Value::Integer(443)])
                ),
                (
                    "meta".into(),
                    Value::Object(vec![("a".into(), Value::Integer(1))])
                ),
            ])
        );
    }

    #[test]
    fn from_tree_flow_collections() {
        assert_eq!(
            from_yaml("{a: 1, b: [x, y]}\n"),
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                (
                    "b".into(),
                    Value::Array(vec![Value::String("x".into()), Value::String("y".into())])
                ),
            ])
        );
    }

    #[test]
    fn from_tree_empty_value_is_null() {
        assert_eq!(
            from_yaml("key:\n"),
            Value::Object(vec![("key".into(), Value::Null)])
        );
    }

    #[test]
    fn from_tree_empty_stream_is_null() {
        assert_eq!(from_yaml("# just a comment\n"), Value::Null);
    }

    #[test]
    fn from_tree_rejects_multi_document() {
        let tree = crate::parse("a: 1\n---\nb: 2\n").unwrap();
        let err = Value::from_tree(&tree).unwrap_err();
        assert!(err.message.contains("multi-document"), "got {err:?}");
    }

    #[test]
    fn from_tree_expands_an_alias() {
        assert_eq!(
            from_yaml("a: &x 1\nb: *x\n"),
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                ("b".into(), Value::Integer(1))
            ])
        );
    }

    #[test]
    fn from_tree_reads_through_anchor() {
        assert_eq!(
            from_yaml("a: &x 1\n"),
            Value::Object(vec![("a".into(), Value::Integer(1))])
        );
    }

    #[test]
    fn value_survives_emit_and_reparse() {
        let src = "name: web\nports:\n  - 80\n  - 443\nmeta:\n  a: 1\n";
        let y = from_yaml(src);
        let reparsed = from_yaml(&y.to_yaml_string().unwrap());
        assert_eq!(y, reparsed);
    }

    #[test]
    fn str_with_newline_is_a_block_scalar_and_round_trips() {
        let y = Value::String("line1\nline2".into());
        assert_eq!(build_str(&y), "|-\n  line1\n  line2\n");
        assert_eq!(from_yaml(&y.to_yaml_string().unwrap()), y);
        let y = Value::String("line1 \nline2".into());
        assert_eq!(build_str(&y), "\"line1 \\nline2\"\n");
        assert_eq!(from_yaml(&y.to_yaml_string().unwrap()), y);
    }

    #[test]
    fn map_key_with_newline_round_trips() {
        let y = Value::Object(vec![("a\nb".into(), Value::Integer(1))]);
        let back = from_yaml(&y.to_yaml_string().unwrap());
        assert_eq!(back, y);
    }

    #[test]
    fn str_round_trips_hostile_alphabet() {
        let cases = [
            "a\nb",
            "line1\nline2",
            "a\tb",
            "a\rb",
            "\n",
            "\t",
            "a,b",
            "a]b",
            "a}b",
            "a: b",
            "a:b",
            "a #c",
            "a#b",
            "a b",
            " a",
            "a ",
            ":",
            "-",
            "- ",
            "?",
            "[",
            "]",
            "{",
            "}",
            ",",
            "#",
            "&a",
            "*a",
            "!a",
            "|",
            ">",
            "%",
            "@",
            "`",
            "'",
            "\"",
            "",
            "a'b",
            "a\"b",
            "a\\b",
            "null",
            "true",
            "false",
            "~",
            "yes",
            "Yes",
            "YES",
            "no",
            "off",
            "on",
            "On",
            "010",
            "1:30",
            "12:34:56",
            "42",
            "-7",
            "1.5",
            ".inf",
            "hello",
            "it's",
            "http://x",
            "key_name",
        ];
        for s in cases {
            let y = Value::String(s.to_string());
            let back = from_yaml(&y.to_yaml_string().unwrap());
            assert_eq!(
                back,
                y,
                "round-trip failed for {s:?} via {:?}",
                y.to_yaml_string().unwrap()
            );
        }
    }

    #[test]
    fn scalar_keys_go_through_the_quoting_policy() {
        let y = Value::Object(vec![
            (Value::Integer(1), "int".into()),
            ("1".into(), "string".into()),
            (Value::Bool(true), "bool".into()),
            ("true".into(), "string".into()),
            (Value::Null, "nothing".into()),
            ("null".into(), "string".into()),
            ("~".into(), "string".into()),
            ("".into(), "empty".into()),
            (Value::Float(1.0), "float".into()),
            ("1.0".into(), "string".into()),
            (Value::Float(f64::NEG_INFINITY), "float".into()),
            (Value::Integer(-7), "int".into()),
            ("a: b".into(), "string".into()),
            ("plain".into(), "string".into()),
        ]);
        assert_eq!(
            build_str(&y),
            "1: int\n'1': string\ntrue: bool\n'true': string\nnull: nothing\n\
             'null': string\n'~': string\n'': empty\n1.0: float\n'1.0': string\n\
             -.inf: float\n-7: int\n'a: b': string\nplain: string\n"
        );
        assert_eq!(from_yaml(&build_str(&y)), y);
        assert_round_trips(&y);
    }

    #[test]
    fn collection_keys_use_the_explicit_flow_form() {
        let y = Value::Object(vec![
            (Value::Array(vec!["a".into(), "b".into()]), "seq".into()),
            ("plain".into(), Value::Integer(1)),
            (
                Value::Object(vec![("k".into(), Value::Array(vec![Value::Integer(1)]))]),
                Value::Array(vec!["x".into()]),
            ),
            (
                Value::Array(vec![]),
                Value::Object(vec![("m".into(), Value::Null)]),
            ),
            (Value::Object(vec![]), "multi\nline".into()),
        ]);
        assert_eq!(
            build_str(&y),
            "? [a, b]\n: seq\nplain: 1\n? {k: [1]}\n:\n  - x\n? []\n:\n  m: null\n\
             ? {}\n: |-\n  multi\n  line\n"
        );
        assert_eq!(from_yaml(&build_str(&y)), y);
        assert_round_trips(&y);
    }

    #[test]
    fn collection_keys_nest() {
        let inner = Value::Object(vec![(
            Value::Array(vec!["a, b".into(), Value::Null]),
            Value::Object(vec![(Value::Object(vec![]), "x: y".into())]),
        )]);
        let y = Value::Array(vec![
            Value::Object(vec![
                (inner.clone(), "v".into()),
                ("b".into(), Value::Integer(1)),
            ]),
            Value::Object(vec![("b".into(), Value::Integer(1)), (inner, "v".into())]),
        ]);
        assert_eq!(
            build_str(&y),
            "-\n  ? {? ['a, b', null]: {? {}: 'x: y'}}\n  : v\n  b: 1\n\
             - b: 1\n  ? {? ['a, b', null]: {? {}: 'x: y'}}\n  : v\n"
        );
        assert_eq!(from_yaml(&build_str(&y)), y);
        assert_round_trips(&y);
    }

    fn anchored(name: &str, value: Value) -> Value {
        Value::Anchored(name.into(), Box::new(value))
    }

    fn alias(name: &str) -> Value {
        Value::Alias(name.into())
    }

    fn from_yaml_unexpanded(src: &str) -> Value {
        let options = crate::DecodeOptions {
            expand_aliases: false,
            ..crate::DecodeOptions::default()
        };
        Value::from_tree_with(&crate::parse(src).expect("parse"), &options).expect("decode")
    }

    #[test]
    fn anchors_and_aliases_are_written_back() {
        let y = Value::Object(vec![
            ("scalar".into(), anchored("s", Value::Integer(1))),
            ("null".into(), anchored("n", Value::Null)),
            ("text".into(), anchored("t", "two\nlines".into())),
            (
                "seq".into(),
                anchored(
                    "q",
                    Value::Array(vec![alias("s"), anchored("i", "x".into())]),
                ),
            ),
            (
                "map".into(),
                anchored("m", Value::Object(vec![("k".into(), alias("i"))])),
            ),
            ("empty".into(), anchored("e", Value::Array(vec![]))),
            (anchored("key", "anchored key".into()), alias("m")),
            (anchored("num", Value::Integer(7)), Value::Null),
            (alias("key"), alias("q")),
            (anchored("ck", Value::Array(vec![alias("s")])), "v".into()),
            (
                "items".into(),
                Value::Array(vec![
                    anchored("im", Value::Object(vec![("a".into(), Value::Integer(1))])),
                    Value::Object(vec![(anchored("fk", "first".into()), Value::Integer(2))]),
                    Value::Object(vec![(alias("fk"), Value::Integer(3))]),
                    alias("im"),
                ]),
            ),
        ]);
        assert_eq!(
            build_str(&y),
            "scalar: &s 1\n\
             'null': &n null\n\
             text: &t |-\n  two\n  lines\n\
             seq: &q\n  - *s\n  - &i x\n\
             map: &m\n  k: *i\n\
             empty: &e []\n\
             &key anchored key: *m\n\
             &num 7: null\n\
             ? *key\n: *q\n\
             ? &ck [*s]\n: v\n\
             items:\n  - &im\n    a: 1\n  - &fk first: 2\n  -\n    ? *fk\n    : 3\n  - *im\n"
        );
        assert_eq!(from_yaml_unexpanded(&build_str(&y)), y);
        assert_round_trips(&y);
    }

    #[test]
    fn an_anchor_on_the_document_is_on_a_line_of_its_own() {
        for (y, text) in [
            (
                anchored("a", Value::Array(vec![Value::Integer(1), alias("a2")])),
                "&a\n- 1\n- *a2\n",
            ),
            (
                anchored("a", Value::Object(vec![("k".into(), "v".into())])),
                "&a\nk: v\n",
            ),
            (
                anchored(
                    "a",
                    Value::Object(vec![(anchored("k", "k".into()), "v".into())]),
                ),
                "&a\n&k k: v\n",
            ),
            (anchored("a", Value::Object(vec![])), "&a {}\n"),
            (anchored("a", "x".into()), "&a x\n"),
            (anchored("a", Value::Null), "&a null\n"),
        ] {
            assert_eq!(build_str(&y), text);

            if !text.contains('*') {
                assert_eq!(from_yaml_unexpanded(text), y, "{text:?}");
            }
            assert_round_trips(&y);
        }
    }

    #[test]
    fn anchors_and_aliases_in_flow_text() {
        let key = Value::Object(vec![
            (
                anchored("a", "k".into()),
                anchored("b", Value::Array(vec![])),
            ),
            (alias("a"), alias("b")),
            (anchored("c", Value::Array(vec![alias("a")])), Value::Null),
        ]);
        assert_eq!(
            key.flow_text().unwrap(),
            "{&a k: &b [], ? *a : *b, ? &c [*a]: null}"
        );
        let y = Value::Object(vec![(key, "v".into())]);
        assert_eq!(from_yaml_unexpanded(&build_str(&y)), y);
    }

    #[test]
    fn an_anchor_that_cannot_be_written_is_an_error() {
        for name in ["", "a b", "a,b", "[", "a}", "a\n", "\u{FEFF}x", "a\tb"] {
            let err = BuildError::InvalidAnchorName { name: name.into() };
            assert_eq!(
                anchored(name, Value::Integer(1)).to_yaml_string(),
                Err(err.clone())
            );
            assert_eq!(alias(name).to_yaml_string(), Err(err.clone()));
            let key = Value::Object(vec![(alias(name), Value::Null)]);
            assert_eq!(key.to_yaml_string(), Err(err.clone()));
            assert_eq!(key.flow_text(), Err(err));
        }
        assert_eq!(
            BuildError::InvalidAnchorName { name: "a b".into() }.to_string(),
            "\"a b\" cannot be written as an anchor or alias name"
        );

        let odd = Value::Array(vec![
            anchored("a:b*c&d!e", Value::Integer(1)),
            alias("a:b*c&d!e"),
        ]);
        assert_eq!(from_yaml_unexpanded(&build_str(&odd)), odd);

        let misplaced = BuildError::MisplacedAnchor { name: "a".into() };
        for inner in [anchored("b", Value::Integer(1)), alias("b")] {
            let y = anchored("a", inner);
            assert_eq!(y.to_yaml_string(), Err(misplaced.clone()));
            assert_eq!(y.flow_text(), Err(misplaced.clone()));
            let value = Value::Object(vec![("k".into(), y.clone())]);
            assert_eq!(value.to_yaml_string(), Err(misplaced.clone()));
            let key = Value::Array(vec![Value::Object(vec![(y, Value::Null)])]);
            assert_eq!(key.build().unwrap_err(), misplaced.clone());
        }
    }

    #[test]
    fn serializing_an_anchor_or_an_alias_is_an_error() {
        let err = serde_json::to_string(&Value::Array(vec![anchored("a", Value::Integer(1))]))
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "anchor &a cannot be serialized (Value::to_plain strips anchors)"
        );
        let err = serde_json::to_string(&Value::Object(vec![("k".into(), alias("a"))]))
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "alias *a cannot be serialized (decode with expand_aliases to get its value)"
        );

        let err = serde_json::to_string(&Value::Object(vec![(
            anchored("a", "k".into()),
            Value::Null,
        )]))
        .unwrap_err()
        .to_string();
        assert_eq!(
            err,
            "mapping key &a k is not a string (Value::to_plain converts keys)"
        );
    }

    #[test]
    fn accessors_read_through_an_anchor() {
        let map = anchored("m", Value::Object(vec![("k".into(), Value::Integer(1))]));
        assert!(map.is_collection());
        assert_eq!(map.pairs().len(), 1);
        assert_eq!(map.get("k"), Ok(Some(&Value::Integer(1))));
        assert_eq!(map.nth(0), Some((&"k".into(), &Value::Integer(1))));
        let seq = anchored("s", Value::Array(vec![Value::Integer(1)]));
        assert!(seq.is_collection());
        assert_eq!(seq.items(), [Value::Integer(1)]);
        assert_eq!(seq.without_anchor(), &Value::Array(vec![Value::Integer(1)]));

        assert!(!alias("m").is_collection());
        assert!(alias("m").pairs().is_empty());
        assert!(alias("m").items().is_empty());
        assert_eq!(alias("m").canonical_scalar_text(), None);
        assert_eq!(
            anchored("a", Value::Integer(1)).canonical_scalar_text(),
            None
        );
        assert!(!anchored("a", Value::Integer(1)).is_collection());
    }

    #[test]
    fn nesting_limit_counts_keys_like_values() {
        let limit = ParseOptions::DEFAULT_MAX_DEPTH;
        let nest = |levels: usize| {
            let mut v = Value::Integer(1);
            for _ in 0..levels {
                v = Value::Array(vec![v]);
            }
            v
        };

        let fits = Value::Object(vec![(nest(limit - 1), Value::Null)]);
        assert_eq!(from_yaml(&build_str(&fits)), fits);
        assert_round_trips(&fits);
        let too_deep = BuildError::TooDeep { max_depth: limit };
        let key = Value::Object(vec![(nest(limit), Value::Null)]);
        assert_eq!(key.to_yaml_string(), Err(too_deep.clone()));
        assert_eq!(key.build().unwrap_err(), too_deep);
        let value = Value::Object(vec![("k".into(), nest(limit))]);
        assert_eq!(value.to_yaml_string(), Err(too_deep.clone()));

        let mut empty = Value::Array(vec![]);
        for _ in 0..limit - 1 {
            empty = Value::Array(vec![empty]);
        }
        assert_round_trips(&empty);
        assert_eq!(
            Value::Array(vec![empty]).to_yaml_string(),
            Err(too_deep.clone())
        );
        assert_eq!(
            Value::to_multi_string(&[Value::Null, nest(limit + 1)]),
            Err(too_deep)
        );
    }

    #[test]
    fn serializing_a_non_string_key_is_an_error() {
        for key in [
            Value::Integer(1),
            Value::Null,
            Value::Bool(true),
            Value::Float(1.5),
            Value::Array(vec!["a".into()]),
        ] {
            let y = Value::Array(vec![Value::Object(vec![(key.clone(), Value::Null)])]);
            let err = serde_json::to_string(&y).unwrap_err().to_string();
            assert!(err.contains("is not a string"), "{key:?}: {err}");
        }
        let err = serde_json::to_string(&Value::Object(vec![(Value::Integer(1), Value::Null)]))
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "mapping key 1 is not a string (Value::to_plain converts keys)"
        );
    }

    #[test]
    fn serializing_a_duplicate_key_is_an_error() {
        let y = Value::Object(vec![
            ("a".into(), Value::Integer(1)),
            ("b".into(), Value::Integer(2)),
            ("a".into(), Value::Integer(3)),
        ]);
        let err = serde_json::to_string(&y).unwrap_err().to_string();
        assert_eq!(
            err,
            "mapping key \"a\" occurs twice (Value::to_plain picks one)"
        );
    }

    #[test]
    fn deserializing_produces_string_keys() {
        let y: Value = serde_json::from_str(r#"{"1": {"true": null}, "a": [1]}"#).unwrap();
        assert_eq!(
            y,
            Value::Object(vec![
                (
                    "1".into(),
                    Value::Object(vec![("true".into(), Value::Null)])
                ),
                ("a".into(), Value::Array(vec![Value::Integer(1)])),
            ])
        );
    }

    #[test]
    fn serde_round_trips_through_json() {
        let y = Value::Object(vec![
            ("s".into(), Value::String("x".into())),
            ("n".into(), Value::Integer(7)),
            ("b".into(), Value::Bool(true)),
            ("nil".into(), Value::Null),
            (
                "list".into(),
                Value::Array(vec![Value::Integer(1), Value::String("two".into())]),
            ),
        ]);
        let json = serde_json::to_string(&y).expect("serialize");
        let back: Value = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(y, back);
    }

    fn tagged(tag: &str, value: Value) -> Value {
        Value::Tagged(tag.into(), Box::new(value))
    }

    #[test]
    fn tags_are_written_back() {
        let y = Value::Object(vec![
            ("scalar".into(), tagged("!Ref", "x".into())),
            ("null".into(), tagged("!t", Value::Null)),
            (
                "core".into(),
                tagged("tag:yaml.org,2002:binary", "aGk=".into()),
            ),
            ("quoted".into(), tagged("!t", "1".into())),
            ("text".into(), tagged("!t", "two\nlines".into())),
            (
                "seq".into(),
                tagged(
                    "!t",
                    Value::Array(vec![tagged("tag:example.com,2000:x", Value::Integer(1))]),
                ),
            ),
            (
                "map".into(),
                tagged(
                    "tag:yaml.org,2002:set",
                    Value::Object(vec![("k".into(), Value::Null)]),
                ),
            ),
            ("empty".into(), tagged("!t", Value::Array(vec![]))),
            (
                "both".into(),
                anchored(
                    "a",
                    tagged("!t", Value::Object(vec![("k".into(), "v".into())])),
                ),
            ),
            ("alias".into(), alias("a")),
            (tagged("!t", "tagged key".into()), Value::Integer(1)),
            (tagged("!t", Value::Null), Value::Integer(2)),
            (
                anchored("k", tagged("!t", Value::Integer(7))),
                Value::Integer(3),
            ),
            (
                tagged("!t", Value::Array(vec!["a".into()])),
                Value::Integer(4),
            ),
            (
                "items".into(),
                Value::Array(vec![
                    tagged("!t", Value::Object(vec![("a".into(), Value::Integer(1))])),
                    Value::Object(vec![(tagged("!t", "first".into()), Value::Integer(2))]),
                    tagged("urn:a b", Value::Integer(1)),
                    anchored("s", tagged("!t", Value::Array(vec![Value::Integer(1)]))),
                ]),
            ),
        ]);
        assert_eq!(
            build_str(&y),
            "scalar: !Ref x\n\
             'null': !t null\n\
             core: !!binary aGk=\n\
             quoted: !t '1'\n\
             text: !t |-\n  two\n  lines\n\
             seq: !t\n  - !<tag:example.com,2000:x> 1\n\
             map: !!set\n  k: null\n\
             empty: !t []\n\
             both: &a !t\n  k: v\n\
             alias: *a\n\
             !t tagged key: 1\n\
             !t null: 2\n\
             &k !t 7: 3\n\
             ? !t [a]\n: 4\n\
             items:\n  - !t\n    a: 1\n  - !t first: 2\n  - !<urn:a%20b> 1\n  - &s !t\n    - 1\n"
        );
        assert_eq!(from_yaml_unexpanded(&build_str(&y)), y);
        assert_round_trips(&y);
    }

    #[test]
    fn a_tag_on_the_document_is_on_a_line_of_its_own() {
        for (y, text) in [
            (
                tagged("!t", Value::Array(vec![Value::Integer(1)])),
                "!t\n- 1\n",
            ),
            (
                tagged("!t", Value::Object(vec![("k".into(), "v".into())])),
                "!t\nk: v\n",
            ),
            (
                tagged(
                    "!t",
                    Value::Object(vec![(tagged("!u", "k".into()), "v".into())]),
                ),
                "!t\n!u k: v\n",
            ),
            (
                anchored(
                    "a",
                    tagged("!t", Value::Object(vec![("k".into(), "v".into())])),
                ),
                "&a !t\nk: v\n",
            ),
            (tagged("!t", Value::Object(vec![])), "!t {}\n"),
            (tagged("!t", "x".into()), "!t x\n"),
            (tagged("!t", Value::Null), "!t null\n"),
            (tagged("!t", "a\nb".into()), "!t |-\n  a\n  b\n"),
            (anchored("a", tagged("!t", "x".into())), "&a !t x\n"),
        ] {
            assert_eq!(build_str(&y), text);
            assert_eq!(from_yaml_unexpanded(text), y, "{text:?}");
            assert_round_trips(&y);
        }
    }

    #[test]
    fn tags_in_flow_text() {
        let key = Value::Object(vec![
            (tagged("!t", "k".into()), tagged("!u", Value::Array(vec![]))),
            (
                tagged("!t", Value::Array(vec![Value::Integer(1)])),
                Value::Null,
            ),
            (
                anchored("a", tagged("tag:example.com,2000:x", "z".into())),
                alias("a"),
            ),
            (tagged("!t", Value::Null), tagged("!t", "".into())),
        ]);
        assert_eq!(
            key.flow_text().unwrap(),
            "{!t k: !u [], ? !t [1]: null, &a !<tag:example.com,2000:x> z: *a, !t null: !t ''}"
        );
        let y = Value::Object(vec![(key, "v".into())]);
        assert_eq!(from_yaml_unexpanded(&build_str(&y)), y);
    }

    #[test]
    fn every_local_or_uri_tag_name_is_written() {
        for name in [
            "!a!b",
            "!a:b",
            "urn:x",
            "urn:a b",
            "!{[,]}",
            "urn:50%>é",
            "tag:yaml.org,2002:",
            "!#x",
            "!\n",
            "tag:yaml.org,2002:python/object:x.Y",
        ] {
            let y = Value::Array(vec![
                tagged(name, "v".into()),
                Value::Object(vec![(
                    tagged(name, "k".into()),
                    tagged(name, Value::Array(vec![])),
                )]),
            ]);
            assert_eq!(from_yaml(&build_str(&y)), y, "{:?}", build_str(&y));
            let flow = Value::Object(vec![(y.clone(), Value::Null)]);
            assert_eq!(from_yaml(&build_str(&flow)), flow, "{:?}", build_str(&flow));
        }
        let err = BuildError::InvalidTag { tag: String::new() };
        assert_eq!(
            tagged("", Value::Integer(1)).to_yaml_string(),
            Err(err.clone())
        );
        assert_eq!(tagged("", Value::Integer(1)).flow_text(), Err(err.clone()));
        let key = Value::Object(vec![(tagged("", "k".into()), Value::Null)]);
        assert_eq!(key.to_yaml_string(), Err(err.clone()));
        assert_eq!(
            err.to_string(),
            "\"\" cannot be written as a tag (a tag is a local tag `!name` or a URI)"
        );

        for name in ["!", "x", "a b", "$:?"] {
            assert_eq!(
                tagged(name, Value::Integer(1)).to_yaml_string(),
                Err(BuildError::InvalidTag { tag: name.into() })
            );
        }
    }

    #[test]
    fn a_tag_where_a_node_cannot_have_one_is_an_error() {
        let misplaced = BuildError::MisplacedTag { tag: "!t".into() };
        for inner in [
            tagged("!u", Value::Integer(1)),
            anchored("a", Value::Integer(1)),
            alias("a"),
        ] {
            let y = tagged("!t", inner);
            assert_eq!(y.to_yaml_string(), Err(misplaced.clone()));
            assert_eq!(y.flow_text(), Err(misplaced.clone()));
            let value = Value::Object(vec![("k".into(), y.clone())]);
            assert_eq!(value.to_yaml_string(), Err(misplaced.clone()));
            let key = Value::Array(vec![Value::Object(vec![(y, Value::Null)])]);
            assert_eq!(key.build().unwrap_err(), misplaced.clone());
        }
        assert_eq!(
            misplaced.to_string(),
            "tag !t is on another tag, on an anchor or on an alias: \
             a node has one tag, and its anchor goes outside it"
        );
    }

    #[test]
    fn a_core_tag_around_a_value_it_fits_reads_back_without_it() {
        let y = tagged("tag:yaml.org,2002:int", Value::Integer(1));
        assert_eq!(build_str(&y), "!!int 1\n");
        assert_eq!(from_yaml(&build_str(&y)), Value::Integer(1));

        let y = tagged("tag:yaml.org,2002:int", "abc".into());
        assert_eq!(build_str(&y), "!!int abc\n");
        let options = crate::DecodeOptions {
            tag_mismatch: crate::TagMismatch::Keep,
            ..crate::DecodeOptions::default()
        };
        let tree = crate::parse(&build_str(&y)).unwrap();
        assert_eq!(Value::from_tree_with(&tree, &options).unwrap(), y);
    }

    #[test]
    fn serializing_a_tag_is_an_error() {
        let err = serde_json::to_string(&Value::Array(vec![tagged("!t", Value::Integer(1))]))
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "tag !t cannot be serialized (Value::to_plain strips tags)"
        );
        let err = serde_json::to_string(&Value::Object(vec![(
            tagged("!t", "k".into()),
            Value::Null,
        )]))
        .unwrap_err()
        .to_string();
        assert_eq!(
            err,
            "mapping key !t k is not a string (Value::to_plain converts keys)"
        );
    }

    #[test]
    fn nothing_reads_through_a_tag_but_without_tag() {
        let inner = Value::Object(vec![("k".into(), Value::Integer(1))]);
        let map = tagged("!t", inner.clone());
        assert!(!map.is_collection());
        assert!(map.pairs().is_empty());
        assert_eq!(map.get("k"), Ok(None));
        assert!(
            tagged("!t", Value::Array(vec![Value::Integer(1)]))
                .items()
                .is_empty()
        );
        assert_eq!(
            tagged("!t", Value::Integer(1)).canonical_scalar_text(),
            None
        );
        assert_eq!(map.tag(), Some("!t"));
        assert_eq!(map.without_tag(), &inner);
        assert_eq!(map.without_tag().get("k"), Ok(Some(&Value::Integer(1))));

        let both = anchored("a", map.clone());
        assert_eq!(both.tag(), Some("!t"));
        assert_eq!(both.without_tag(), &inner);
        assert_eq!(both.without_anchor(), &map);

        assert_eq!(inner.tag(), None);
        assert_eq!(inner.without_tag(), &inner);
        assert_eq!(anchored("a", inner.clone()).without_tag(), &inner);
    }
}
