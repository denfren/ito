use tomlito::{Integer, KeyBuf, SegBuf, Table, Value as T};

use super::value::to_toml;
use crate::scripting::bignum;
use crate::scripting::value::{Layout, Typed, Value};

const WHAT: &str = "toml serialize error";

#[derive(Debug)]
pub enum First {
    Value(T),

    Text(String),
}

#[derive(Debug)]
pub struct Fixup {
    pub at: Vec<SegBuf>,
    pub text: String,
}

#[derive(Debug)]
pub enum Want {
    Inline,

    Header,

    Value(T),
}

#[derive(Debug)]
pub struct Check {
    pub at: Vec<SegBuf>,
    pub want: Want,

    pub asked: &'static str,
}

#[derive(Debug)]
pub struct Plan {
    pub first: First,
    pub fixups: Vec<Fixup>,
    pub checks: Vec<Check>,
}

impl Plan {
    #[cfg(test)]
    pub fn is_plain(&self) -> bool {
        self.fixups.is_empty() && self.checks.is_empty() && matches!(self.first, First::Value(_))
    }
}

pub fn has_hints(v: &Value) -> bool {
    match v {
        Value::Typed(Typed::TomlLayout(..)) => true,
        Value::Array(items) => items.iter().any(has_hints),
        Value::Object(entries) => entries.iter().any(|(_, v)| has_hints(v)),
        _ => false,
    }
}

fn peel(v: &Value) -> (Option<Layout>, &Value) {
    let mut layout = None;
    let mut v = v;
    while let Value::Typed(Typed::TomlLayout(l, inner)) = v {
        layout = layout.or(Some(*l));
        v = inner;
    }
    (layout, v)
}

fn at(path: &str) -> String {
    bignum::at(path)
}

fn key_step(k: &str) -> SegBuf {
    SegBuf::Key(KeyBuf::String(k.to_string()))
}

#[derive(Debug, Clone, Copy)]
pub struct TextStyle<'a> {
    pub newline: &'a str,

    pub indent: usize,
}

struct Planner<'a> {
    style: TextStyle<'a>,
    fixups: Vec<Fixup>,
    checks: Vec<Check>,
}

pub fn plan(v: &Value, style: TextStyle<'_>) -> Result<Plan, String> {
    let mut p = Planner {
        style,
        fixups: Vec::new(),
        checks: Vec::new(),
    };
    let placeholder = p.lower(v, &mut Vec::new(), &mut String::new())?;
    let mut fixups = p.fixups;

    let first = match fixups.iter().position(|f| f.at.is_empty()) {
        Some(i) => First::Text(fixups.remove(i).text),
        None => First::Value(placeholder),
    };
    Ok(Plan {
        first,
        fixups,
        checks: p.checks,
    })
}

impl Planner<'_> {
    fn lower(&mut self, v: &Value, rel: &mut Vec<SegBuf>, path: &mut String) -> Result<T, String> {
        let (layout, inner) = peel(v);
        match inner {
            Value::Object(entries) => {
                if layout == Some(Layout::Inline) {
                    return self.text(v, inner, rel, path);
                }
                let base = path.len();
                let mut table = Table::new();
                for (k, item) in entries {
                    if base > 0 {
                        path.push('.');
                    }
                    path.push_str(k);
                    rel.push(key_step(k));
                    table.insert(k.clone(), self.lower(item, rel, path)?);
                    rel.pop();
                    path.truncate(base);
                }
                if layout == Some(Layout::Header) {
                    self.checks.push(Check {
                        at: rel.clone(),
                        want: Want::Header,
                        asked: "header",
                    });
                }
                Ok(T::Table(table))
            }
            Value::Array(items) => {
                if matches!(layout, Some(Layout::Inline | Layout::Multiline)) {
                    return self.text(v, inner, rel, path);
                }
                let is_table = |i: &Value| {
                    let (l, x) = peel(i);
                    matches!(x, Value::Object(_)) && l != Some(Layout::Inline)
                };
                if !items.is_empty() && items.iter().all(is_table) {
                    let base = path.len();
                    let mut out = Vec::with_capacity(items.len());
                    for (i, item) in items.iter().enumerate() {
                        path.push_str(&format!("[{}]", i + 1));
                        rel.push(SegBuf::Index(i));
                        out.push(self.lower(item, rel, path)?);
                        rel.pop();
                        path.truncate(base);
                    }
                    Ok(T::Array(out))
                } else if items.iter().any(has_hints) {
                    self.text(v, inner, rel, path)
                } else {
                    to_toml(inner).map_err(|m| with_path(&m, path))
                }
            }
            Value::Str(s) => match layout {
                None | Some(Layout::Basic) => Ok(T::String(s.clone())),
                Some(_) => self.text(v, inner, rel, path),
            },
            Value::Int(_) | Value::BigInt { .. } => match layout {
                Some(l @ (Layout::Hex | Layout::Octal | Layout::Binary)) => {
                    let text = radix(inner, l, path)?;
                    Integer::from_spelling(&text)
                        .map(T::Integer)
                        .ok_or_else(|| format!("{WHAT}{}: {text} is not a TOML integer", at(path)))
                }
                _ => to_toml_at_path(inner, path),
            },
            other => to_toml_at_path(other, path),
        }
    }

    fn text(
        &mut self,
        v: &Value,
        inner: &Value,
        rel: &[SegBuf],
        path: &mut String,
    ) -> Result<T, String> {
        let (layout, _) = peel(v);
        let text = self.render(v, path, 0)?;
        let want = to_toml_at_path(inner, path);
        self.fixups.push(Fixup {
            at: rel.to_vec(),
            text,
        });
        if let Ok(w) = want {
            self.checks.push(Check {
                at: rel.to_vec(),
                want: Want::Value(w),
                asked: layout.map_or("layout", Layout::name),
            });
        }
        if matches!(inner, Value::Object(_)) {
            self.checks.push(Check {
                at: rel.to_vec(),
                want: Want::Inline,
                asked: "inline",
            });
        }

        Ok(T::Bool(false))
    }

    fn render(&self, v: &Value, path: &mut String, ind: usize) -> Result<String, String> {
        let (layout, inner) = peel(v);
        Ok(match inner {
            Value::Object(entries) => {
                if layout == Some(Layout::Header) {
                    return Err(format!(
                        "{WHAT}{}: a table written as a [header] cannot be inside an inline \
                         table or array; use inline() or leave the layout out",
                        at(path)
                    ));
                }
                if entries.is_empty() {
                    return Ok("{}".to_string());
                }
                let base = path.len();
                let mut parts = Vec::with_capacity(entries.len());
                for (k, item) in entries {
                    if base > 0 {
                        path.push('.');
                    }
                    path.push_str(k);
                    parts.push(format!(
                        "{} = {}",
                        key_text(k),
                        self.render(item, path, ind)?
                    ));
                    path.truncate(base);
                }
                format!("{{ {} }}", parts.join(", "))
            }
            Value::Array(items) => {
                if items.is_empty() {
                    return Ok("[]".to_string());
                }
                let base = path.len();
                let multiline = layout == Some(Layout::Multiline);
                let inner_ind = ind + 2;
                let mut parts = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    path.push_str(&format!("[{}]", i + 1));
                    parts.push(self.render(item, path, if multiline { inner_ind } else { ind })?);
                    path.truncate(base);
                }
                if multiline {
                    let nl = self.style.newline;
                    let pad = " ".repeat(self.style.indent + inner_ind);
                    let close = " ".repeat(self.style.indent + ind);
                    let lines: String = parts.iter().map(|p| format!("{pad}{p},{nl}")).collect();
                    format!("[{nl}{lines}{close}]")
                } else {
                    format!("[{}]", parts.join(", "))
                }
            }
            Value::Str(s) => string_text(s, layout, path)?,
            Value::Int(_) | Value::BigInt { .. } => match layout {
                Some(l @ (Layout::Hex | Layout::Octal | Layout::Binary)) => radix(inner, l, path)?,
                _ => to_toml_at_path(inner, path)?.to_inline_string(),
            },
            other => to_toml_at_path(other, path)?.to_inline_string(),
        })
    }
}

fn to_toml_at_path(v: &Value, path: &str) -> Result<T, String> {
    to_toml(v).map_err(|m| with_path(&m, path))
}

fn with_path(m: &str, path: &str) -> String {
    if path.is_empty() {
        return m.to_string();
    }
    match m.strip_prefix(&format!("{WHAT} at `")) {
        Some(rest) => {
            let (inner, tail) = rest.split_once('`').unwrap_or((rest, ""));
            let glue = if inner.starts_with('[') { "" } else { "." };
            format!("{WHAT} at `{path}{glue}{inner}`{tail}")
        }
        None => match m.strip_prefix(WHAT) {
            Some(rest) => format!("{WHAT} at `{path}`{rest}"),
            None => m.to_string(),
        },
    }
}

fn key_text(k: &str) -> String {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        k.to_string()
    } else {
        T::String(k.to_string()).to_inline_string()
    }
}

fn radix(v: &Value, layout: Layout, path: &str) -> Result<String, String> {
    let i = match v {
        Value::Int(i) => *i,
        Value::BigInt { value: Some(i), .. } => *i,
        _ => {
            return Err(format!(
                "{WHAT}{}: the integer is beyond 64 bits, which TOML cannot hold",
                at(path)
            ));
        }
    };
    let (name, text) = match layout {
        Layout::Hex => ("hex", format!("0x{i:x}")),
        Layout::Octal => ("octal", format!("0o{i:o}")),
        _ => ("binary", format!("0b{i:b}")),
    };
    if i < 0 {
        return Err(format!(
            "{WHAT}{}: a negative integer ({i}) cannot be written in {name} (TOML has no sign \
             on hex, octal and binary integers); leave {name}() out",
            at(path)
        ));
    }
    Ok(text)
}

fn string_text(s: &str, layout: Option<Layout>, path: &str) -> Result<String, String> {
    match layout {
        None | Some(Layout::Basic) => Ok(T::String(s.to_string()).to_inline_string()),
        Some(Layout::Multiline) => Ok(multiline_basic(s)),
        Some(Layout::Literal) => literal(s, false, path),
        Some(Layout::MultilineLiteral) => literal(s, true, path),
        Some(other) => Err(format!(
            "{WHAT}{}: {}() applies to a table, an array or an integer, this is a string",
            at(path),
            other.name()
        )),
    }
}

fn is_control(c: char) -> bool {
    (c.is_control() && c != '\t') || c == '\u{7f}'
}

fn multiline_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 6);
    out.push_str("\"\"\"");
    if s.contains('\n') {
        out.push('\n');
    }
    let mut quotes = 0;
    for c in s.chars() {
        if c == '"' {
            quotes += 1;
            if quotes == 3 {
                out.push_str("\\\"");
                quotes = 0;
            } else {
                out.push('"');
            }
            continue;
        }
        quotes = 0;
        match c {
            '\n' | '\t' => out.push(c),
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if is_control(c) => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push_str("\"\"\"");
    out
}

fn literal(s: &str, multiline: bool, path: &str) -> Result<String, String> {
    let fail = |why: &str, way: &str| {
        Err(format!(
            "{WHAT}{}: this string {why}, which a literal string cannot hold (it has no \
             escapes); use {way}",
            at(path)
        ))
    };
    if let Some(c) = s
        .chars()
        .find(|c| is_control(*c) && *c != '\n' && *c != '\r')
    {
        return fail(
            &format!("has the control character U+{:04X}", c as u32),
            "basic() or multiline() without literal()",
        );
    }
    if s.contains('\r') {
        return fail(
            "has a carriage return",
            "basic() or multiline() without literal()",
        );
    }
    if multiline {
        if s.contains("'''") {
            return fail(
                "has three single quotes in a row",
                "multiline() without literal()",
            );
        }
        let lead = if s.contains('\n') { "\n" } else { "" };
        return Ok(format!("'''{lead}{s}'''"));
    }
    if s.contains('\n') {
        return fail("has a line break", "multiline()");
    }
    if s.contains('\'') {
        return fail(
            "has a single quote",
            "basic() or multiline() without literal()",
        );
    }
    Ok(format!("'{s}'"))
}

fn segs(p: &[SegBuf]) -> Vec<tomlito::Seg<'_>> {
    tomlito::path::segs(p)
}

pub fn to_string(v: &Value, layout: &tomlito::LayoutOptions) -> Result<String, String> {
    use tomlito::edit;
    let who = "toml.to_string";
    let style = TextStyle {
        newline: match layout.newline {
            Some(tomlito::Newline::CrLf) => "\r\n",
            _ => "\n",
        },
        indent: layout.indent.unwrap_or(0),
    };
    let plan = plan(v, style)?;
    let First::Value(root) = &plan.first else {
        return Err(format!(
            "{who}: the root table cannot be written inline (a document is its sections and entries)"
        ));
    };
    let mut tree = root
        .build_with(layout)
        .map_err(|e| format!("{who}: {}", super::build_message(&e)))?;
    for f in &plan.fixups {
        edit::set(&mut tree, &segs(&f.at), f.text.as_str(), layout).map_err(|e| {
            let msg = crate::scripting::fmtpath::render_error(
                crate::scripting::fmtpath::Format::Toml,
                &e,
                crate::scripting::fmtpath::Ctx::default(),
            );
            format!("{who}: {msg}")
        })?;
    }
    let doc = T::from_tree(&tree).ok();
    for c in &plan.checks {
        let node = tomlito::ast::get(&tree, &segs(&c.at)).ok().flatten();
        let inline = matches!(node, Some(tomlito::ast::Node::InlineTable(_)));
        let problem = match &c.want {
            Want::Inline if !inline => Some("it is not written inline there"),
            Want::Header if inline => Some("it is inside an inline table"),
            Want::Value(w) => match doc.as_ref().map(|d| d.get_path(&segs(&c.at))) {
                Some(Some(got)) if got != w => Some("it does not read back as the value written"),
                _ => None,
            },
            _ => None,
        };
        if let Some(why) = problem {
            return Err(format!(
                "{who}: {}: {}() cannot be honoured: {why}",
                crate::scripting::fmtpath::render(&c.at),
                c.asked
            ));
        }
    }
    Ok(tree.emit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: TextStyle<'static> = TextStyle {
        newline: "\n",
        indent: 0,
    };

    fn obj(entries: Vec<(&str, Value)>) -> Value {
        Value::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    fn hinted(l: Layout, v: Value) -> Value {
        Value::Typed(Typed::TomlLayout(l, Box::new(v)))
    }

    #[test]
    fn strings_in_every_style() {
        assert_eq!(string_text("a'b", None, "").unwrap(), "\"a'b\"");
        assert_eq!(literal("C:\\x", false, "").unwrap(), "'C:\\x'");
        assert_eq!(multiline_basic("a\nb"), "\"\"\"\na\nb\"\"\"");
        assert_eq!(multiline_basic("a\"\"\"b"), "\"\"\"a\"\"\\\"b\"\"\"");
        assert_eq!(multiline_basic("t\\\u{1}"), "\"\"\"t\\\\\\u0001\"\"\"");
        assert_eq!(literal("a\nb", true, "").unwrap(), "'''\na\nb'''");
        let e = literal("it's", false, "a.b").unwrap_err();
        assert!(e.contains("at `a.b`") && e.contains("single quote"), "{e}");
        assert!(
            literal("a\nb", false, "")
                .unwrap_err()
                .contains("line break")
        );
        assert!(literal("x'''y", true, "").is_err());
        assert!(literal("\u{1}", true, "").is_err());
    }

    #[test]
    fn radix_refuses_a_negative_number() {
        assert_eq!(radix(&Value::Int(255), Layout::Hex, "").unwrap(), "0xff");
        assert_eq!(radix(&Value::Int(8), Layout::Octal, "").unwrap(), "0o10");
        assert_eq!(radix(&Value::Int(5), Layout::Binary, "").unwrap(), "0b101");
        let e = radix(&Value::Int(-1), Layout::Hex, "a").unwrap_err();
        assert!(e.contains("at `a`") && e.contains("negative"), "{e}");
    }

    #[test]
    fn a_plan_keeps_what_the_crate_writes_and_texts_the_rest() {
        let v = obj(vec![
            ("n", hinted(Layout::Hex, Value::Int(255))),
            ("t", hinted(Layout::Inline, obj(vec![("x", Value::Int(1))]))),
            (
                "s",
                hinted(Layout::Literal, Value::Str("raw\\".to_string())),
            ),
            ("plain", Value::Int(1)),
        ]);
        let p = plan(&v, STYLE).unwrap();
        assert!(matches!(&p.first, First::Value(T::Table(t)) if t.len() == 4));
        assert_eq!(p.fixups.len(), 2);
        assert_eq!(p.fixups[0].text, "{ x = 1 }");
        assert_eq!(p.fixups[1].text, "'raw\\'");

        assert!(
            plan(&obj(vec![("a", Value::Int(1))]), STYLE)
                .unwrap()
                .is_plain()
        );
    }

    #[test]
    fn the_whole_value_as_text_is_the_first_write() {
        let v = hinted(
            Layout::Multiline,
            Value::Array(vec![Value::Int(1), Value::Int(2)]),
        );
        let p = plan(&v, STYLE).unwrap();
        assert!(matches!(&p.first, First::Text(t) if t == "[\n  1,\n  2,\n]"));
        assert!(p.fixups.is_empty());
    }

    #[test]
    fn a_header_cannot_be_inside_inline_text() {
        let v = hinted(
            Layout::Inline,
            obj(vec![(
                "a",
                obj(vec![(
                    "b",
                    hinted(Layout::Header, obj(vec![("c", Value::Int(1))])),
                )]),
            )]),
        );
        let e = plan(&v, STYLE).unwrap_err();
        assert!(e.contains("at `a.b`") && e.contains("[header]"), "{e}");
    }
}
