use crate::ParseOptions;
use crate::error::BuildError;
use crate::layout::LayoutOptions;
use crate::quoting::{
    format_key, format_key_template, is_identifier, quote_string, quote_template_string,
};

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
    Ok(out)
}

pub fn write_expr_template(value: &Value, layout: &LayoutOptions) -> Result<String, BuildError> {
    let w = Writer::new(layout)?.template();
    w.expr(value, 0)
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
