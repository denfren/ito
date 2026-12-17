use crate::ParseOptions;
use crate::ast::{Body, Expr, Item, Root, Template};
use crate::error::BuildError;
use crate::layout::LayoutOptions;
use crate::quoting::{
    format_key, format_key_template, is_identifier, quote_string, quote_template_string,
};
use crate::value::{TemplatePiece, template_parts, template_text};

use super::Value;

pub fn write(value: &Value, layout: &LayoutOptions) -> Result<String, BuildError> {
    let w = Writer::new(layout)?;
    let Value::Object(entries) = value else {
        return Err(BuildError::NotAnObject);
    };
    let mut lines = Vec::new();
    for (k, v) in entries {
        if !is_identifier(k) {
            return Err(BuildError::InvalidKey { key: k.clone() });
        }
        lines.push((k.clone(), w.expr(v, 0)?));
    }
    let mut out = String::new();
    w.entries(&mut out, &lines, "");
    Ok(out)
}

pub(crate) fn write_expr(value: &Value, layout: &LayoutOptions) -> Result<String, BuildError> {
    let w = Writer::new(layout)?;
    w.expr(value, 0)
}

pub fn write_template(value: &Value, layout: &LayoutOptions) -> Result<String, BuildError> {
    let w = Writer::new(layout)?.template();
    let Value::Object(entries) = value else {
        return Err(BuildError::NotAnObject);
    };
    let mut lines = Vec::new();
    for (k, v) in entries {
        if !is_identifier(k) {
            return Err(BuildError::InvalidKey { key: k.clone() });
        }
        lines.push((k.clone(), w.expr(v, 0)?));
    }
    let mut out = String::new();
    w.entries(&mut out, &lines, "");
    check_template_body(value, &out)?;
    Ok(out)
}

pub fn write_expr_template(value: &Value, layout: &LayoutOptions) -> Result<String, BuildError> {
    let w = Writer::new(layout)?.template();
    let out = w.expr(value, 0)?;
    check_template_expr(value, &out)?;
    Ok(out)
}

pub(crate) fn write_expr_unit(
    value: &Value,
    layout: &LayoutOptions,
    unit: &str,
) -> Result<String, BuildError> {
    let mut w = Writer::new(layout)?;
    w.unit = unit.to_string();
    w.expr(value, 0)
}

struct Writer {
    unit: String,
    nl: &'static str,
    align: bool,
    template: bool,
}

impl Writer {
    fn new(layout: &LayoutOptions) -> Result<Self, BuildError> {
        layout.check()?;
        Ok(Writer {
            unit: " ".repeat(layout.indent.unwrap_or(2)),
            nl: layout.newline_str().unwrap_or("\n"),
            align: layout.align_equals.unwrap_or(false),
            template: false,
        })
    }

    fn template(mut self) -> Self {
        self.template = true;
        self
    }

    fn indent(&self, level: usize) -> String {
        self.unit.repeat(level)
    }

    fn entries(&self, out: &mut String, entries: &[(String, String)], indent: &str) {
        let mut i = 0;
        while i < entries.len() {
            let single = |e: &(String, String)| !e.1.contains('\n');
            let mut j = i + 1;
            if self.align && single(&entries[i]) {
                while j < entries.len() && single(&entries[j]) {
                    j += 1;
                }
            }
            let width = if self.align && j - i > 1 {
                entries[i..j]
                    .iter()
                    .map(|e| e.0.chars().count())
                    .max()
                    .unwrap_or(0)
            } else {
                0
            };
            for (k, v) in &entries[i..j] {
                out.push_str(indent);
                out.push_str(k);
                for _ in k.chars().count()..width {
                    out.push(' ');
                }
                out.push_str(" = ");
                out.push_str(v);
                out.push_str(self.nl);
            }
            i = j;
        }
    }

    fn expr(&self, v: &Value, level: usize) -> Result<String, BuildError> {
        if level > ParseOptions::DEFAULT_MAX_DEPTH {
            return Err(BuildError::TooDeep {
                max_depth: ParseOptions::DEFAULT_MAX_DEPTH,
            });
        }
        Ok(match v {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.spelling().to_string(),
            Value::String(s) if self.template => quote_template_string(s),
            Value::String(s) => quote_string(s),
            Value::Array(items) if items.is_empty() => "[]".into(),
            Value::Array(items) => {
                let simple = items
                    .iter()
                    .all(|v| !matches!(v, Value::Array(_) | Value::Object(_)));
                let mut out = String::new();
                if simple {
                    out.push('[');
                    for (i, v) in items.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(&self.expr(v, level)?);
                    }
                    out.push(']');
                } else {
                    out.push('[');
                    out.push_str(self.nl);
                    for v in items {
                        out.push_str(&self.indent(level + 1));
                        out.push_str(&self.expr(v, level + 1)?);
                        out.push(',');
                        out.push_str(self.nl);
                    }
                    out.push_str(&self.indent(level));
                    out.push(']');
                }
                out
            }
            Value::Object(entries) if entries.is_empty() => "{}".into(),
            Value::Object(entries) => {
                let mut lines = Vec::new();
                for (k, v) in entries {
                    let key = if self.template {
                        format_key_template(k)
                    } else {
                        format_key(k)
                    };
                    lines.push((key, self.expr(v, level + 1)?));
                }
                let mut out = String::from("{");
                out.push_str(self.nl);
                self.entries(&mut out, &lines, &self.indent(level + 1));
                out.push_str(&self.indent(level));
                out.push('}');
                out
            }
        })
    }
}

fn check_template_body(value: &Value, out: &str) -> Result<(), BuildError> {
    let tree = match crate::parse(out) {
        Ok(tree) => tree,
        Err(e) => {
            return Err(BuildError::InvalidTemplate {
                message: format!("the text written for the value does not parse: {e}"),
            });
        }
    };
    if Value::from_tree(&tree).is_ok_and(|v| &v == value) {
        return Ok(());
    }
    let root = Root::new(&tree);
    let decoded = decode_template_body(&root.body(), out).map_err(invalid_template)?;
    if &decoded == value {
        Ok(())
    } else {
        Err(BuildError::InvalidTemplate {
            message: "the text written for the value does not read back to the same value".into(),
        })
    }
}

fn check_template_expr(value: &Value, out: &str) -> Result<(), BuildError> {
    let src = format!("x = {out}\n");
    let tree = match crate::parse(&src) {
        Ok(tree) => tree,
        Err(e) => {
            return Err(BuildError::InvalidTemplate {
                message: format!("the text written for the value does not parse: {e}"),
            });
        }
    };
    if let Ok(v) = Value::from_tree(&tree)
        && v.get("x").ok().flatten() == Some(value)
    {
        return Ok(());
    }
    let root = Root::new(&tree);
    let decoded = decode_template_expr_tree(&root.body(), &src).map_err(invalid_template)?;
    if &decoded == value {
        Ok(())
    } else {
        Err(BuildError::InvalidTemplate {
            message: "the text written for the value does not read back to the same value".into(),
        })
    }
}

fn invalid_template(message: String) -> BuildError {
    BuildError::InvalidTemplate { message }
}

fn decode_template_body(body: &Body, src: &str) -> Result<Value, String> {
    let mut entries = Vec::new();
    for item in body.items() {
        match item {
            Item::Attribute(a) => {
                let raw = a
                    .value()
                    .ok_or_else(|| "an attribute in the written body has no value".to_string())?;
                let tree = raw.parse();
                if let Some(e) = tree.errors().first() {
                    return Err(e.message.clone());
                }
                let expr = tree.expr().ok_or_else(|| {
                    "an attribute in the written body has no expression".to_string()
                })?;
                entries.push((a.name(), decode_template_expr(&expr, src)?));
            }
            _ => return Err("the written body holds an item that is not an attribute".into()),
        }
    }
    Ok(Value::Object(entries))
}

fn decode_template_expr_tree(body: &Body, src: &str) -> Result<Value, String> {
    let attr = body
        .attributes_named("x")
        .next()
        .ok_or_else(|| "the written expression is not an attribute value".to_string())?;
    let raw = attr
        .value()
        .ok_or_else(|| "the written expression has no value".to_string())?;
    let tree = raw.parse();
    if let Some(e) = tree.errors().first() {
        return Err(e.message.clone());
    }
    let expr = tree
        .expr()
        .ok_or_else(|| "the written expression is empty".to_string())?;
    decode_template_expr(&expr, src)
}

fn decode_template_expr(expr: &Expr, src: &str) -> Result<Value, String> {
    match expr {
        Expr::String(s) => Ok(Value::String(template_spec_string(&s.template(), src)?)),
        Expr::Tuple(t) => t
            .elements()
            .map(|e| decode_template_expr(&e, src))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Expr::Object(o) => {
            let mut entries = Vec::new();
            for item in o.items() {
                let key = match item.key() {
                    Some(Expr::Variable(v)) => v.name(),
                    Some(Expr::String(s)) => template_spec_string(&s.template(), src)?,
                    _ => return Err("an object key in the written value is not literal".into()),
                };
                let value = item.value().ok_or_else(|| {
                    "an object entry in the written value has no value".to_string()
                })?;
                entries.push((key, decode_template_expr(&value, src)?));
            }
            Ok(Value::Object(entries))
        }
        Expr::Heredoc(h) => Ok(Value::String(template_spec_string(&h.template(), src)?)),
        _ => Value::from_expr(expr).map_err(|e| e.message),
    }
}

fn template_spec_string(t: &Template, src: &str) -> Result<String, String> {
    if let Some(e) = t.errors().first() {
        return Err(e.message.clone());
    }
    if let Some(lit) = template_text(t).map_err(|e| e.message)? {
        return Ok(escape_template_markers(&lit));
    }
    let mut out = String::new();
    for piece in template_parts(t).map_err(|e| e.message)? {
        match piece {
            TemplatePiece::Text(s) => out.push_str(&escape_template_markers(&s)),
            TemplatePiece::Interpolation(seq) | TemplatePiece::Directive(seq) => {
                let r = seq.range();
                out.push_str(
                    src.get(r.clone())
                        .ok_or_else(|| "a template sequence falls outside the value".to_string())?,
                );
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
    Ok(out)
}

// The template-source representation escapes `$`/`%` runs before `{` the same
// way `ito` does when it turns a decoded literal back into template text.
fn escape_template_markers(s: &str) -> String {
    if !s.contains("${") && !s.contains("%{") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 4);
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        let ch = s[i..].chars().next().expect("valid char boundary");
        if ch == '$' || ch == '%' {
            let marker = ch as u8;
            let mut run = 0;
            while bytes.get(i + run) == Some(&marker) {
                run += 1;
            }
            if bytes.get(i + run) == Some(&b'{') {
                let n = match run {
                    1 => 2,
                    2 => 1,
                    n => n,
                };
                for _ in 0..n {
                    out.push(ch);
                }
                out.push('{');
                i += run + 1;
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
