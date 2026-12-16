use crate::error::BuildError;
use crate::layout::{LayoutOptions, Newline};
use crate::parser::{ParseOptions, parse};
use crate::scalar::{format_key, quote_basic};
use crate::syntax::SyntaxTree;
use crate::value::{Table, Value};

impl Value {
    pub fn to_inline_string(&self) -> String {
        let mut out = String::new();
        self.write_inline(&mut out);
        out
    }

    fn write_inline(&self, out: &mut String) {
        match self {
            Value::String(s) => out.push_str(&quote_basic(s)),
            Value::Integer(i) => out.push_str(i.spelling()),
            Value::Float(f) => out.push_str(f.spelling()),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Datetime(d) => out.push_str(&d.to_string()),
            Value::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.write_inline(out);
                }
                out.push(']');
            }
            Value::Table(t) if t.is_empty() => out.push_str("{}"),
            Value::Table(t) => {
                out.push_str("{ ");
                for (i, (k, v)) in t.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&format_key(k));
                    out.push_str(" = ");
                    v.write_inline(out);
                }
                out.push_str(" }");
            }
        }
    }

    pub fn to_toml_string(&self) -> Result<String, BuildError> {
        self.to_toml_string_with(&LayoutOptions::default())
    }

    pub fn to_toml_string_with(&self, layout: &LayoutOptions) -> Result<String, BuildError> {
        layout.check()?;
        let Value::Table(t) = self else {
            return Err(BuildError::RootNotTable {
                found: self.kind_name(),
            });
        };
        let mut w = Writer {
            out: String::new(),
            blank: layout.blank_lines.unwrap_or(true),
            indent: " ".repeat(layout.indent.unwrap_or(0)),
        };
        w.body(&mut Vec::new(), t);
        let out = w.out.strip_prefix('\n').unwrap_or(&w.out).to_string();
        Ok(match layout.newline {
            Some(Newline::CrLf) => out.replace('\n', "\r\n"),
            _ => out,
        })
    }

    pub fn build(&self) -> Result<SyntaxTree, BuildError> {
        self.build_with(&LayoutOptions::default())
    }

    pub fn build_with(&self, layout: &LayoutOptions) -> Result<SyntaxTree, BuildError> {
        let max_depth = ParseOptions::DEFAULT_MAX_DEPTH;
        if matches!(self, Value::Table(_)) && self.nests_deeper_than(max_depth + 1) {
            return Err(BuildError::TooDeep { max_depth });
        }
        let text = self.to_toml_string_with(layout)?;
        let tree = parse(&text).map_err(|e| BuildError::Internal {
            message: format!("the written text does not parse ({e}): {text:?}"),
        })?;
        match Value::from_tree(&tree) {
            Ok(v) if &v == self => Ok(tree),
            Ok(_) => Err(BuildError::Internal {
                message: format!("the written text means something else: {text:?}"),
            }),
            Err(e) => Err(BuildError::Internal {
                message: format!("the written text has no value ({e}): {text:?}"),
            }),
        }
    }
}

pub(crate) fn section_text(
    path: &[String],
    table: &Table,
    aot: bool,
    blank: bool,
    indent: &str,
) -> String {
    let mut w = Writer {
        out: String::new(),
        blank,
        indent: indent.to_string(),
    };
    w.section(&mut path.to_vec(), table, aot);
    w.out
}

struct Writer {
    out: String,
    blank: bool,

    indent: String,
}

fn is_section(v: &Value) -> bool {
    match v {
        Value::Table(_) => true,
        Value::Array(a) => !a.is_empty() && a.iter().all(|e| matches!(e, Value::Table(_))),
        _ => false,
    }
}

fn header(path: &[String], aot: bool) -> String {
    let key: Vec<_> = path.iter().map(|k| format_key(k)).collect();
    let key = key.join(".");
    if aot {
        format!("[[{key}]]")
    } else {
        format!("[{key}]")
    }
}

impl Writer {
    fn plain_entries(&mut self, t: &Table, indent: bool) {
        for (k, v) in t.iter().filter(|(_, v)| !is_section(v)) {
            if indent {
                self.out.push_str(&self.indent);
            }
            self.out.push_str(&format_key(k));
            self.out.push_str(" = ");
            v.write_inline(&mut self.out);
            self.out.push('\n');
        }
    }

    fn body(&mut self, path: &mut Vec<String>, t: &Table) {
        self.plain_entries(t, !path.is_empty());
        for (k, v) in t.iter().filter(|(_, v)| is_section(v)) {
            path.push(k.to_string());
            match v {
                Value::Table(sub) => self.section(path, sub, false),
                Value::Array(a) => {
                    for e in a {
                        if let Value::Table(sub) = e {
                            self.section(path, sub, true);
                        }
                    }
                }
                _ => unreachable!(),
            }
            path.pop();
        }
    }

    fn section(&mut self, path: &mut Vec<String>, t: &Table, aot: bool) {
        let has_plain = t.iter().any(|(_, v)| !is_section(v));

        if aot || has_plain || t.is_empty() {
            if self.blank {
                self.out.push('\n');
            }
            self.out.push_str(&header(path, aot));
            self.out.push('\n');
        }
        self.body(path, t);
    }
}
