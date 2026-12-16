use std::ops::Range;

use hclito::ast::{Body, Expr, Item, Template};
use hclito::value::{TemplatePiece, template_parts, template_text};
use hclito::{Document, Number, ParseOptions, Value as Hv};

use crate::scripting::bignum::at;
use crate::scripting::value::{EXACT_INT, Typed, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dup {
    First,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    Spec,

    Plain,
}

pub struct From<'a> {
    pub dup: Dup,
    pub read: Read,
    pub holes: &'a Holes,
    pub text: &'a str,
}

fn escape(s: &str) -> String {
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

pub fn from_hcl(v: &Hv, cx: &From<'_>) -> Result<Value, String> {
    walk_from(v, cx, &mut String::new())
}

fn walk_from(v: &Hv, cx: &From<'_>, path: &mut String) -> Result<Value, String> {
    let spec = cx.read == Read::Spec;
    Ok(match v {
        Hv::Null => Value::Null,
        Hv::Bool(b) => Value::Bool(*b),
        Hv::String(s) => match cx.holes.expr(s) {
            Some(e) => Value::Str(spec_text(e, cx.text)?),
            None if spec => Value::Str(escape(s)),
            None => Value::Str(s.clone()),
        },
        Hv::Number(n) => number(n, cx.read),
        Hv::Array(items) => {
            let base = path.len();
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(walk_from(item, cx, path)?);
                path.truncate(base);
            }
            Value::Array(out)
        }
        Hv::Object(entries) => {
            let base = path.len();
            let mut out: Vec<(String, Value)> = Vec::with_capacity(entries.len());
            for (k, item) in entries {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(k);
                let converted = walk_from(item, cx, path)?;
                path.truncate(base);
                let k = if spec { escape(k) } else { k.clone() };
                match out.iter_mut().find(|(ok, _)| *ok == k) {
                    None => out.push((k, converted)),
                    Some(slot) if cx.dup == Dup::Last => slot.1 = converted,
                    Some(_) => {}
                }
            }
            Value::Object(out)
        }
    })
}

pub(super) fn number(n: &Number, read: Read) -> Value {
    let s = n.spelling();
    let digits = s
        .trim_start_matches('-')
        .bytes()
        .all(|b| b.is_ascii_digit());
    let exact = match n.as_i64() {
        Some(i) => (i.unsigned_abs() <= EXACT_INT as u64).then_some(Value::Int(i)),

        None if digits => None,
        None => n
            .as_f64()
            .filter(|f| f.is_finite() && !(*f == 0.0 && !n.is_zero()))
            .map(Value::Float),
    };
    match (exact, read) {
        (Some(v), _) => v,
        (None, Read::Spec) => Value::Str(format!("${{{s}}}")),
        (None, Read::Plain) if digits || n.as_i64().is_some() => Value::BigInt {
            spelling: s.to_string(),
            value: n.as_i64(),
        },
        (None, Read::Plain) => Value::BigFloat(s.to_string()),
    }
}

#[derive(Debug, Default)]
pub struct Fill {
    prefix: String,
    exprs: Vec<super::expr::Expr>,
}

impl Fill {
    pub fn is_empty(&self) -> bool {
        self.exprs.is_empty()
    }

    pub fn multiline(&self) -> bool {
        self.exprs
            .iter()
            .any(|e| e.text().is_ok_and(|t| t.contains('\n')))
    }

    pub fn fill(&self, text: &str) -> Result<String, String> {
        let mut out = text.to_string();
        for (i, e) in self.exprs.iter().enumerate() {
            let needle = hclito::quoting::quote_string(&format!("{}{i}", self.prefix));
            let Some(at) = out
                .find(&needle)
                .filter(|_| out.matches(&needle).count() == 1)
            else {
                return Err("an expression could not be placed".to_string());
            };
            let mut t = e.text()?;

            let after = &out[at + needle.len()..];
            if t.ends_with('\n') && (after.starts_with('\n') || after.starts_with("\r\n")) {
                t.pop();
            }
            out.replace_range(at..at + needle.len(), &t);
        }
        Ok(out)
    }
}

pub fn to_hcl(v: &Value, avoid: &str) -> Result<(Hv, Fill), String> {
    let mut holes = Fill::default();
    let mut hay = String::from(avoid);
    strings_of(v, &mut hay);
    let mark = ('\u{1}'..='\u{8}')
        .chain('\u{E000}'..='\u{F8FF}')
        .find(|c| !hay.contains(*c))
        .unwrap_or('\u{1}');
    holes.prefix = format!("{mark}hole:");
    let hv = walk_to(v, &mut String::new(), &mut holes)?;
    Ok((hv, holes))
}

fn strings_of(v: &Value, out: &mut String) {
    match v {
        Value::Str(s) => out.push_str(s),
        Value::Array(items) => items.iter().for_each(|i| strings_of(i, out)),
        Value::Object(entries) => {
            for (k, i) in entries {
                out.push_str(k);
                strings_of(i, out);
            }
        }
        _ => {}
    }
}

fn walk_to(v: &Value, path: &mut String, holes: &mut Fill) -> Result<Hv, String> {
    Ok(match v {
        Value::Null => Hv::Null,
        Value::Bool(b) => Hv::Bool(*b),
        Value::Int(i) => Hv::Number(Number::from_i64(*i)),
        Value::Float(f) => match Number::from_f64(*f) {
            Some(n) => Hv::Number(n),
            None => return Err(format!("{f} has no HCL form{}", at(path))),
        },
        Value::Str(s) => Hv::String(s.clone()),
        Value::BigInt { spelling, value } => {
            match Number::from_spelling(spelling).or_else(|| value.map(Number::from_i64)) {
                Some(n) => Hv::Number(n),
                None => return Err(format!("integer {spelling} has no HCL form{}", at(path))),
            }
        }
        Value::BigFloat(spelling) => match Number::from_spelling(spelling) {
            Some(n) => Hv::Number(n),
            None => return Err(format!("number {spelling} has no HCL form{}", at(path))),
        },
        Value::Typed(Typed::Hcl(h)) => {
            let e = h.snapshot();
            e.text().map_err(|m| format!("{m}{}", at(path)))?;
            let hole = format!("{}{}", holes.prefix, holes.exprs.len());
            holes.exprs.push(e);
            Hv::String(hole)
        }

        Value::Typed(t) => {
            return Err(format!(
                "a {} cannot be written to hcl{}",
                t.type_name(),
                at(path)
            ));
        }
        Value::Array(items) => {
            let base = path.len();
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(walk_to(item, path, holes)?);
                path.truncate(base);
            }
            Hv::Array(out)
        }
        Value::Object(entries) => {
            let base = path.len();
            let mut out = Vec::with_capacity(entries.len());
            for (k, item) in entries {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(k);
                out.push((k.clone(), walk_to(item, path, holes)?));
                path.truncate(base);
            }
            Hv::Object(out)
        }
    })
}

#[derive(Debug, Clone)]
pub struct Repl {
    pub range: Range<usize>,
    pub new_len: usize,
}

#[derive(Debug, Default)]
pub struct Holes {
    prefix: String,
    exprs: Vec<Expr>,
}

impl Holes {
    fn expr(&self, s: &str) -> Option<&Expr> {
        if self.exprs.is_empty() {
            return None;
        }
        self.exprs
            .get(s.strip_prefix(&self.prefix)?.parse::<usize>().ok()?)
    }
}

pub fn placeholder_expressions(doc: &Document) -> (String, Vec<Repl>, Holes) {
    let text = doc.text();

    let lower = text.to_ascii_lowercase();
    let mark = ('\u{1}'..='\u{8}')
        .chain('\u{E000}'..='\u{F8FF}')
        .find(|c| {
            let n = *c as u32;
            !text.contains(*c)
                && !lower.contains(&format!("\\u{n:04x}"))
                && !lower.contains(&format!("\\u{n:08x}"))
        })
        .unwrap_or('\u{1}');
    let prefix = format!("{mark}hole:");
    let mut found: Vec<Expr> = Vec::new();
    body_raw(&doc.body(), doc.options(), &mut found);
    found.sort_by_key(|e| e.range().start);
    let (mut out, mut last, mut repl, mut exprs) = (String::new(), 0, Vec::new(), Vec::new());
    for e in found {
        let r = e.range();
        if r.start < last {
            continue;
        }
        out.push_str(&text[last..r.start]);
        let quoted = hclito::quoting::quote_string(&format!("{prefix}{}", exprs.len()));
        repl.push(Repl {
            range: r.clone(),
            new_len: quoted.len(),
        });
        out.push_str(&quoted);
        exprs.push(e);
        last = r.end;
    }
    out.push_str(&text[last..]);
    (out, repl, Holes { prefix, exprs })
}

fn spec_text(e: &Expr, text: &str) -> Result<String, String> {
    let template = |t: &Template| -> Result<String, String> {
        match template_text(t) {
            Ok(Some(s)) => return Ok(escape(&s)),
            Ok(None) => {}
            Err(e) => return Err(e.message),
        }
        let mut out = String::new();
        for piece in template_parts(t).map_err(|e| e.message)? {
            match piece {
                TemplatePiece::Text(s) => out.push_str(&escape(&s)),
                TemplatePiece::Interpolation(seq) | TemplatePiece::Directive(seq) => {
                    out.push_str(&text[seq.range()])
                }
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        Ok(out)
    };
    match e {
        Expr::String(s) => template(&s.template()),
        Expr::Heredoc(h) => template(&h.template()),
        other => Ok(format!("${{{}}}", &text[other.range()])),
    }
}

pub fn map_offset(repl: &[Repl], offset: usize) -> usize {
    let mut delta: isize = 0;
    for r in repl {
        let new_start = (r.range.start as isize + delta) as usize;
        let new_end = new_start + r.new_len;
        if offset < new_start {
            break;
        }
        if offset < new_end {
            return r.range.start;
        }
        delta += r.new_len as isize - r.range.len() as isize;
    }
    (offset as isize - delta).max(0) as usize
}

fn body_raw(body: &Body, o: &ParseOptions, out: &mut Vec<Expr>) {
    for item in body.items() {
        match item {
            Item::Attribute(a) => {
                if let Some(raw) = a.value() {
                    let et = raw.parse_with(o);
                    if et.errors().is_empty()
                        && let Some(e) = et.expr()
                    {
                        expr_raw(&e, out);
                    }
                }
            }
            Item::Block(b) => {
                if let Some(bd) = b.body() {
                    body_raw(&bd, o, out);
                }
            }
        }
    }
}

fn expr_raw(e: &Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::Literal(l) => {
            let t = l.text();
            let number = t.bytes().next().is_some_and(|b| b.is_ascii_digit());
            if number && Number::from_spelling(&t).is_none() {
                out.push(e.clone());
            }
        }
        Expr::String(s) => {
            if !matches!(template_text(&s.template()), Ok(Some(_)) | Err(_)) {
                out.push(e.clone());
            }
        }
        Expr::Heredoc(h) => {
            if !matches!(template_text(&h.template()), Ok(Some(_)) | Err(_)) {
                out.push(e.clone());
            }
        }
        Expr::Paren(p) => {
            let mut inner = Vec::new();
            if let Some(i) = p.inner() {
                expr_raw(&i, &mut inner);
            }
            if !inner.is_empty() {
                out.push(e.clone());
            }
        }
        Expr::Unary(u) => {
            let number = u.op().text() == "-"
                && matches!(u.operand(), Some(Expr::Literal(l)) if Number::from_spelling(&l.text()).is_some());
            if !number {
                out.push(e.clone());
            }
        }
        Expr::Tuple(t) => t.elements().for_each(|x| expr_raw(&x, out)),
        Expr::Object(o) => {
            let items: Vec<_> = o.items().collect();
            if items
                .iter()
                .all(|i| i.key_string().is_some() && i.value().is_some())
            {
                items
                    .iter()
                    .filter_map(|i| i.value())
                    .for_each(|v| expr_raw(&v, out));
            } else {
                out.push(e.clone());
            }
        }
        other => out.push(other.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(v: &Hv, dup: Dup) -> Result<Value, String> {
        from_hcl(
            v,
            &From {
                dup,
                read: Read::Plain,
                holes: &Holes::default(),
                text: "",
            },
        )
    }

    fn spec(text: &str) -> Value {
        let doc = Document::parse(text).unwrap();
        let (q, _, holes) = placeholder_expressions(&doc);
        let v = Hv::parse(&q).unwrap();
        from_hcl(
            &v,
            &From {
                dup: Dup::Last,
                read: Read::Spec,
                holes: &holes,
                text,
            },
        )
        .unwrap()
    }

    fn s(x: &str) -> Value {
        Value::Str(x.into())
    }

    fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
        v.get(k).unwrap_or_else(|| panic!("no {k} in {v:?}"))
    }

    #[test]
    fn numbers() {
        let v = Hv::parse("a = 1\nb = 1.5\nc = 1e3\nd = 9007199254740992\n").unwrap();
        let v = plain(&v, Dup::Last).unwrap();
        assert_eq!(v.get("a"), Some(&Value::Int(1)));
        assert_eq!(v.get("b"), Some(&Value::Float(1.5)));
        assert_eq!(v.get("c"), Some(&Value::Int(1000)));
        assert_eq!(v.get("d"), Some(&Value::Int(9007199254740992)));
    }

    #[test]
    fn big_numbers_are_one_interpolation_templates_or_an_error() {
        let v = spec(
            "a = { b = [1, 9007199254740993] }\nc = 123456789012345678901234567890\nd = 1e999\n",
        );
        assert_eq!(
            get(get(&v, "a"), "b"),
            &Value::Array(vec![Value::Int(1), s("${9007199254740993}")])
        );
        assert_eq!(get(&v, "c"), &s("${123456789012345678901234567890}"));
        assert_eq!(get(&v, "d"), &s("${1e999}"));

        let p = plain(
            &Hv::parse("a = { b = [1, 9007199254740993] }\n").unwrap(),
            Dup::Last,
        )
        .unwrap();
        assert_eq!(
            get(get(&p, "a"), "b"),
            &Value::Array(vec![
                Value::Int(1),
                Value::BigInt {
                    spelling: "9007199254740993".into(),
                    value: Some(9007199254740993)
                }
            ])
        );
        let lua = mlua::Lua::new();
        let conv = crate::scripting::codec::Conv {
            big: crate::scripting::bignum::Big::Raw,
            ..Default::default()
        };
        let e = crate::scripting::codec::to_lua_conv(&lua, &p, &conv, "").unwrap_err();
        assert!(e.contains("`a.b[2]`") && e.contains("c:get_raw"), "{e}");
    }

    #[test]
    fn nan_has_no_form() {
        let v = Value::Object(vec![(
            "a".into(),
            Value::Array(vec![Value::Float(f64::NAN)]),
        )]);
        let e = to_hcl(&v, "").unwrap_err();
        assert!(e.contains("`a[1]`"), "{e}");
    }

    #[test]
    fn duplicates_first_or_last() {
        let v = Hv::Object(vec![("x".into(), Hv::from(1)), ("x".into(), Hv::from(2))]);
        assert_eq!(
            plain(&v, Dup::First).unwrap().get("x"),
            Some(&Value::Int(1))
        );
        assert_eq!(plain(&v, Dup::Last).unwrap().get("x"), Some(&Value::Int(2)));
    }

    #[test]
    fn expressions_are_templates_and_literals_stay_literal() {
        let v = spec(
            "a = var.x\nb = [1, f(2), \"p-${q}\"]\nc = { k = 1 + 2, j = 3 }\nd = -1\ne = (a + b)\nf = \"var.x\"\ng = \"$${not} %%{this}\"\nh = \"${var.x}\"\n",
        );
        assert_eq!(get(&v, "a"), &s("${var.x}"));
        assert_eq!(
            get(&v, "b"),
            &Value::Array(vec![Value::Int(1), s("${f(2)}"), s("p-${q}")])
        );
        assert_eq!(get(get(&v, "c"), "k"), &s("${1 + 2}"));
        assert_eq!(get(get(&v, "c"), "j"), &Value::Int(3));
        assert_eq!(get(&v, "d"), &Value::Int(-1));
        assert_eq!(get(&v, "e"), &s("${(a + b)}"));

        assert_eq!(get(&v, "f"), &s("var.x"));
        assert_eq!(get(&v, "g"), &s("$${not} %%{this}"));

        assert_eq!(get(&v, "h"), &s("${var.x}"));
    }

    #[test]
    fn templates_decode_their_text_and_keep_their_sequences() {
        let v = spec(
            "a = \"x\\t${var.y} $${z}\"\nb = <<-EOT\n    x ${var.y}\n      %{ if c }z%{ endif }\n  EOT\n",
        );
        assert_eq!(get(&v, "a"), &s("x\t${var.y} $${z}"));
        assert_eq!(get(&v, "b"), &s("x ${var.y}\n  %{ if c }z%{ endif }\n"));
    }

    #[test]
    fn keys_are_templates_too() {
        let v = spec("a = { \"k$${x}\" = 1 }\n");
        assert_eq!(
            get(&v, "a"),
            &Value::Object(vec![("k$${x}".into(), Value::Int(1))])
        );
    }

    #[test]
    fn a_text_holding_the_first_marks_gets_another_placeholder() {
        let v = spec("a = \"\\u0001hole:0\"\nb = var.x\n");
        assert_eq!(get(&v, "a"), &s("\u{1}hole:0"));
        assert_eq!(get(&v, "b"), &s("${var.x}"));
    }

    #[test]
    fn offsets_map_back() {
        let text = "a = var.x\nb = 1\nc = 1 +\n";
        let doc = Document::parse_recover(text);
        let (q, repl, holes) = placeholder_expressions(&doc);
        assert_eq!(holes.exprs.len(), 1);
        let b_new = q.find("b = 1").unwrap();
        assert_eq!(map_offset(&repl, b_new), text.find("b = 1").unwrap());
        assert_eq!(map_offset(&repl, 5), 4);
    }
}
