use std::cell::RefCell;
use std::rc::Rc;

use hclito::Number;
use hclito::ast::{self, Expr as Ast};
use hclito::quoting::{is_identifier, quote_string};
use hclito::value::{TemplatePiece, template_parts};
use hclito::{SyntaxKind, SyntaxNode};

use crate::scripting::value::{Typed, Value};

pub const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum Lit {
    Null,
    Bool(bool),

    Num(String),
    Str(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Root {
    Name(String),

    Expr(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Attr(String),

    Index(Expr),

    Legacy(String),

    Splat,

    AttrSplat,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Str(String),

    Expr(Expr),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Strip {
    pub left: bool,
    pub right: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),

    Interp(Expr, Strip),

    If(Expr, Strip),

    Else(Strip),

    EndIf(Strip),

    For {
        key: Option<String>,
        value: String,
        collection: Expr,
        strip: Strip,
    },

    EndFor(Strip),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heredoc {
    pub marker: String,

    pub indent: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct For {
    pub key_var: Option<String>,
    pub value_var: String,
    pub collection: Expr,

    pub key: Option<Expr>,
    pub value: Expr,

    pub group: bool,
    pub cond: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Lit(Lit),
    Traversal {
        root: Root,
        steps: Vec<Step>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
        expand: bool,
    },
    Template {
        parts: Vec<Part>,
        heredoc: Option<Heredoc>,
    },
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Unary(String, Box<Expr>),
    Binary(Box<Expr>, String, Box<Expr>),
    Paren(Box<Expr>),
    Tuple(Vec<Expr>),
    Object(Vec<(Key, Expr)>),
    For(Box<For>),
}

pub const UNARY: &[&str] = &["-", "!"];
pub const BINARY: &[&str] = &[
    "+", "-", "*", "/", "%", "==", "!=", "<", "<=", ">", ">=", "&&", "||",
];

pub fn name_ok(s: &str) -> bool {
    is_identifier(s) && !matches!(s, "true" | "false" | "null")
}

pub fn function_ok(s: &str) -> bool {
    !s.is_empty() && s.split("::").all(name_ok)
}

fn binary_prec(op: &str) -> u8 {
    match op {
        "||" => 1,
        "&&" => 2,
        "==" | "!=" => 3,
        "<" | "<=" | ">" | ">=" => 4,
        "+" | "-" => 5,
        _ => 6,
    }
}

const ATOM: u8 = 10;

impl Expr {
    pub fn kind(&self) -> &'static str {
        match self {
            Expr::Lit(_) => "literal",
            Expr::Traversal { .. } => "traversal",
            Expr::Call { .. } => "call",
            Expr::Template { .. } => "template",
            Expr::Cond(..) => "conditional",
            Expr::Unary(..) => "unop",
            Expr::Binary(..) => "binop",
            Expr::Paren(_) => "paren",
            Expr::Tuple(_) => "tuple",
            Expr::Object(_) => "object",
            Expr::For(_) => "for",
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Expr::Lit(_) => "hcl.literal",
            Expr::Traversal { .. } => "hcl.traversal",
            Expr::Call { .. } => "hcl.call",
            Expr::Template { .. } => "hcl.template",
            Expr::Cond(..) => "hcl.conditional",
            Expr::Unary(..) => "hcl.unop",
            Expr::Binary(..) => "hcl.binop",
            Expr::Paren(_) => "hcl.paren",
            Expr::Tuple(_) => "hcl.tuple",
            Expr::Object(_) => "hcl.object",
            Expr::For(_) => "hcl.for",
        }
    }

    fn prec(&self) -> u8 {
        match self {
            Expr::Cond(..) => 0,
            Expr::Binary(_, op, _) => binary_prec(op),
            Expr::Unary(..) => 7,
            _ => ATOM,
        }
    }

    fn is_heredoc(&self) -> bool {
        matches!(
            self,
            Expr::Template {
                heredoc: Some(_),
                ..
            }
        )
    }

    pub fn depth(&self) -> usize {
        let kids = |it: &mut dyn Iterator<Item = &Expr>| it.map(Expr::depth).max().unwrap_or(0);
        1 + match self {
            Expr::Lit(_) => 0,
            Expr::Traversal { root, steps } => {
                let r = match root {
                    Root::Name(_) => 0,
                    Root::Expr(e) => e.depth(),
                };
                let s = steps
                    .iter()
                    .filter_map(|s| match s {
                        Step::Index(e) => Some(e.depth()),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0);
                r.max(s)
            }
            Expr::Call { args, .. } => kids(&mut args.iter()),
            Expr::Template { parts, .. } => parts
                .iter()
                .filter_map(|p| match p {
                    Part::Interp(e, _) | Part::If(e, _) => Some(e.depth()),
                    Part::For { collection, .. } => Some(collection.depth()),
                    _ => None,
                })
                .max()
                .unwrap_or(0),
            Expr::Cond(a, b, c) => a.depth().max(b.depth()).max(c.depth()),
            Expr::Unary(_, e) | Expr::Paren(e) => e.depth(),
            Expr::Binary(a, _, b) => a.depth().max(b.depth()),
            Expr::Tuple(items) => kids(&mut items.iter()),
            Expr::Object(entries) => entries
                .iter()
                .map(|(k, v)| {
                    let kd = match k {
                        Key::Expr(e) => e.depth(),
                        Key::Str(_) => 0,
                    };
                    kd.max(v.depth())
                })
                .max()
                .unwrap_or(0),
            Expr::For(f) => {
                let mut d = f.collection.depth().max(f.value.depth());
                if let Some(k) = &f.key {
                    d = d.max(k.depth());
                }
                if let Some(c) = &f.cond {
                    d = d.max(c.depth());
                }
                d
            }
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.depth() > MAX_DEPTH {
            return Err(format!("nested more than {MAX_DEPTH} levels deep"));
        }
        self.text().map(|_| ())
    }

    pub fn text(&self) -> Result<String, String> {
        if self.depth() > MAX_DEPTH {
            return Err(format!("nested more than {MAX_DEPTH} levels deep"));
        }
        print(self)
    }

    pub fn spec(&self) -> Result<String, String> {
        Ok(match self {
            Expr::Lit(Lit::Str(s)) => escape_spec(s),
            Expr::Template { parts, heredoc: _ } => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        Part::Text(t) => out.push_str(&escape_spec(t)),
                        other => out.push_str(&sequence(other)?),
                    }
                }
                out
            }
            other => format!("${{{}}}", other.text()?),
        })
    }
}

fn escape_spec(s: &str) -> String {
    s.replace("${", "$${").replace("%{", "%%{")
}

fn operand(e: &Expr, min: u8, nl_ok: bool) -> Result<String, String> {
    let t = print(e)?;
    if e.prec() < min || (e.is_heredoc() && !nl_ok) {
        Ok(format!("({t})"))
    } else {
        Ok(t)
    }
}

fn print(e: &Expr) -> Result<String, String> {
    Ok(match e {
        Expr::Lit(Lit::Null) => "null".to_string(),
        Expr::Lit(Lit::Bool(b)) => b.to_string(),
        Expr::Lit(Lit::Num(n)) => n.clone(),
        Expr::Lit(Lit::Str(s)) => quote_string(s),
        Expr::Traversal { root, steps } => {
            let mut out = match root {
                Root::Name(n) => {
                    if !name_ok(n) {
                        return Err(format!("`{n}` is not a variable name"));
                    }
                    n.clone()
                }
                Root::Expr(r) => operand(r, ATOM, false)?,
            };
            for s in steps {
                match s {
                    Step::Attr(n) => {
                        if !is_identifier(n) {
                            return Err(format!("`{n}` is not an attribute name"));
                        }
                        out.push('.');
                        out.push_str(n);
                    }
                    Step::Index(i) => {
                        out.push('[');
                        out.push_str(&operand(i, 0, true)?);
                        out.push(']');
                    }
                    Step::Legacy(d) => {
                        if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
                            return Err(format!("`{d}` is not an index"));
                        }
                        out.push('.');
                        out.push_str(d);
                    }
                    Step::Splat => out.push_str("[*]"),
                    Step::AttrSplat => out.push_str(".*"),
                }
            }
            out
        }
        Expr::Call { name, args, expand } => {
            if !function_ok(name) {
                return Err(format!("`{name}` is not a function name"));
            }
            if *expand && args.is_empty() {
                return Err("an expanded argument needs an argument".to_string());
            }
            let items = args
                .iter()
                .map(|a| operand(a, 0, true))
                .collect::<Result<Vec<_>, _>>()?;
            format!(
                "{name}({}{})",
                items.join(", "),
                if *expand { "..." } else { "" }
            )
        }
        Expr::Template { parts, heredoc } => template(parts, heredoc.as_ref())?,
        Expr::Cond(c, t, f) => format!(
            "{} ? {} : {}",
            operand(c, 1, false)?,
            operand(t, 0, false)?,
            operand(f, 0, false)?
        ),
        Expr::Unary(op, x) => {
            if !UNARY.contains(&op.as_str()) {
                return Err(format!("`{op}` is not a unary operator (- or !)"));
            }
            format!("{op}{}", operand(x, 7, false)?)
        }
        Expr::Binary(a, op, b) => {
            if !BINARY.contains(&op.as_str()) {
                return Err(format!("`{op}` is not a binary operator"));
            }
            let p = binary_prec(op);
            format!(
                "{} {op} {}",
                operand(a, p, false)?,
                operand(b, p + 1, false)?
            )
        }
        Expr::Paren(x) => format!("({})", operand(x, 0, true)?),
        Expr::Tuple(items) => {
            let items = items
                .iter()
                .map(|a| operand(a, 0, true))
                .collect::<Result<Vec<_>, _>>()?;
            format!("[{}]", items.join(", "))
        }
        Expr::Object(entries) => {
            let mut out = String::from("{");
            let mut prev_nl = true;
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 && !prev_nl {
                    out.push_str(", ");
                }
                let key = match k {
                    Key::Str(s) => hclito::quoting::format_key(s),
                    Key::Expr(Expr::Paren(x)) => format!("({})", operand(x, 0, true)?),
                    Key::Expr(x) => format!("({})", operand(x, 0, true)?),
                };
                let val = operand(v, 0, true)?;
                prev_nl = val.ends_with('\n');
                out.push_str(&format!("{key} = {val}"));
            }
            out.push('}');
            out
        }
        Expr::For(f) => {
            for v in [&f.value_var].into_iter().chain(f.key_var.as_ref()) {
                if !name_ok(v) {
                    return Err(format!("`{v}` is not a variable name"));
                }
            }
            let vars = match &f.key_var {
                Some(k) => format!("{k}, {}", f.value_var),
                None => f.value_var.clone(),
            };
            let mut out = format!("for {vars} in {} : ", operand(&f.collection, 0, true)?);
            match &f.key {
                Some(k) => {
                    out.push_str(&format!(
                        "{} => {}{}",
                        operand(k, 0, true)?,
                        operand(&f.value, 0, true)?,
                        if f.group { "..." } else { "" }
                    ));
                }
                None => {
                    if f.group {
                        return Err("grouping (`...`) is for the object form".to_string());
                    }
                    out.push_str(&operand(&f.value, 0, true)?);
                }
            }
            if let Some(c) = &f.cond {
                out.push_str(&format!(" if {}", operand(c, 0, true)?));
            }
            let (open, close) = if f.key.is_some() {
                ('{', '}')
            } else {
                ('[', ']')
            };
            format!("{open}{out}{close}")
        }
    })
}

fn sequence(p: &Part) -> Result<String, String> {
    let wrap = |open: char, body: String, s: &Strip| {
        format!(
            "{open}{{{}{body}{}}}",
            if s.left { "~ " } else { "" },
            if s.right { " ~" } else { "" }
        )
    };
    Ok(match p {
        Part::Interp(e, s) => wrap('$', operand(e, 0, true)?, s),
        Part::If(e, s) => wrap('%', format!("if {}", operand(e, 0, true)?), s),
        Part::Else(s) => wrap('%', "else".to_string(), s),
        Part::EndIf(s) => wrap('%', "endif".to_string(), s),
        Part::EndFor(s) => wrap('%', "endfor".to_string(), s),
        Part::For {
            key,
            value,
            collection,
            strip,
        } => {
            for v in [value].into_iter().chain(key.as_ref()) {
                if !name_ok(v) {
                    return Err(format!("`{v}` is not a variable name"));
                }
            }
            let vars = match key {
                Some(k) => format!("{k}, {value}"),
                None => value.clone(),
            };
            wrap(
                '%',
                format!("for {vars} in {}", operand(collection, 0, true)?),
                strip,
            )
        }
        Part::Text(_) => unreachable!("text is not a sequence"),
    })
}

fn escape_text(s: &str, quoted: bool, before_sequence: bool) -> Result<String, String> {
    let mut out = if quoted {
        let q = quote_string(s);
        q[1..q.len() - 1].to_string()
    } else {
        s.replace("${", "$${").replace("%{", "%%{")
    };
    if before_sequence && (s.ends_with('$') || s.ends_with('%')) {
        if !quoted {
            return Err(
                "a text that ends with `$` or `%` right before an interpolation or directive \
                 cannot be written in a heredoc"
                    .to_string(),
            );
        }
        let last = out.pop().unwrap_or('$');
        out.push_str(&format!("\\u{:04X}", last as u32));
    }
    Ok(out)
}

fn template(parts: &[Part], heredoc: Option<&Heredoc>) -> Result<String, String> {
    let mut open: Vec<&'static str> = Vec::new();
    let mut seen_else: Vec<bool> = Vec::new();
    for p in parts {
        match p {
            Part::If(..) => {
                open.push("if");
                seen_else.push(false);
            }
            Part::For { .. } => {
                open.push("for");
                seen_else.push(false);
            }
            Part::Else(_) => match (open.last(), seen_else.last_mut()) {
                (Some(&"if"), Some(e)) if !*e => *e = true,
                (Some(&"if"), _) => return Err("a second `else` in one `if`".to_string()),
                _ => return Err("`else` outside an `if`".to_string()),
            },
            Part::EndIf(_) => {
                if open.pop() != Some("if") {
                    return Err("`endif` without an `if`".to_string());
                }
                seen_else.pop();
            }
            Part::EndFor(_) => {
                if open.pop() != Some("for") {
                    return Err("`endfor` without a `for`".to_string());
                }
                seen_else.pop();
            }
            _ => {}
        }
    }
    if let Some(k) = open.last() {
        return Err(format!("`{k}` is not closed (`end{k}`)"));
    }

    let mut merged: Vec<Part> = Vec::new();
    for p in parts {
        match (merged.last_mut(), p) {
            (Some(Part::Text(a)), Part::Text(b)) => a.push_str(b),
            (_, p) => merged.push(p.clone()),
        }
    }
    merged.retain(|p| !matches!(p, Part::Text(t) if t.is_empty()));
    let mut body = String::new();
    for (i, p) in merged.iter().enumerate() {
        match p {
            Part::Text(t) => body.push_str(&escape_text(
                t,
                heredoc.is_none(),
                matches!(merged.get(i + 1), Some(n) if !matches!(n, Part::Text(_))),
            )?),
            other => body.push_str(&sequence(other)?),
        }
    }
    let Some(h) = heredoc else {
        return Ok(format!("\"{body}\""));
    };
    if !is_identifier(&h.marker) {
        return Err(format!("`{}` is not a heredoc marker", h.marker));
    }
    if !merged.is_empty() && !matches!(merged.last(), Some(Part::Text(t)) if t.ends_with('\n')) {
        return Err("the text of a heredoc must end with a line break".to_string());
    }
    for p in &merged {
        if let Part::Text(t) = p
            && t.lines().any(|l| l.trim() == h.marker)
        {
            return Err(format!(
                "a line of the heredoc is its marker `{}`; choose another marker",
                h.marker
            ));
        }
    }
    Ok(format!(
        "<<{}{}\n{body}{}\n",
        if h.indent { "-" } else { "" },
        h.marker,
        h.marker
    ))
}

pub fn from_value(v: &Value) -> Result<Expr, String> {
    from_value_in(v, &mut String::new(), 0)
}

fn from_value_in(v: &Value, path: &mut String, depth: usize) -> Result<Expr, String> {
    let at = |path: &str| {
        if path.is_empty() {
            String::new()
        } else {
            format!(" at `{path}`")
        }
    };
    if depth > MAX_DEPTH {
        return Err(format!(
            "nested more than {MAX_DEPTH} levels deep{}",
            at(path)
        ));
    }
    Ok(match v {
        Value::Null => Expr::Lit(Lit::Null),
        Value::Bool(b) => Expr::Lit(Lit::Bool(*b)),
        Value::Int(i) => Expr::Lit(Lit::Num(Number::from_i64(*i).spelling().to_string())),
        Value::Float(f) => match Number::from_f64(*f) {
            Some(n) => Expr::Lit(Lit::Num(n.spelling().to_string())),
            None => return Err(format!("{f} has no HCL form{}", at(path))),
        },
        Value::BigInt { spelling, .. } | Value::BigFloat(spelling) => {
            match Number::from_spelling(spelling) {
                Some(n) => Expr::Lit(Lit::Num(n.spelling().to_string())),
                None => return Err(format!("number {spelling} has no HCL form{}", at(path))),
            }
        }
        Value::Str(s) => Expr::Lit(Lit::Str(s.clone())),
        Value::Array(items) => {
            let base = path.len();
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(from_value_in(item, path, depth + 1)?);
                path.truncate(base);
            }
            Expr::Tuple(out)
        }
        Value::Object(entries) => {
            let base = path.len();
            let mut out = Vec::with_capacity(entries.len());
            for (k, item) in entries {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(k);
                out.push((Key::Str(k.clone()), from_value_in(item, path, depth + 1)?));
                path.truncate(base);
            }
            Expr::Object(out)
        }
        Value::Typed(Typed::Hcl(h)) => h.snapshot(),
        Value::Typed(t) => return Err(format!("{}{}", t.refusal("hcl"), at(path))),
    })
}

pub fn lit_value(l: &Lit) -> Value {
    match l {
        Lit::Null => Value::Null,
        Lit::Bool(b) => Value::Bool(*b),
        Lit::Str(s) => Value::Str(s.clone()),
        Lit::Num(n) => match Number::from_spelling(n) {
            Some(num) => super::value::number(&num, super::value::Read::Plain),
            None => Value::Str(n.clone()),
        },
    }
}

#[derive(Debug)]
pub struct HclExpr(Rc<RefCell<Expr>>);

impl Clone for HclExpr {
    fn clone(&self) -> Self {
        HclExpr(Rc::new(RefCell::new(self.0.borrow().clone())))
    }
}

impl PartialEq for HclExpr {
    fn eq(&self, other: &Self) -> bool {
        *self.0.borrow() == *other.0.borrow()
    }
}

impl HclExpr {
    pub fn new(e: Expr) -> HclExpr {
        debug_assert!(!matches!(e, Expr::Lit(_)), "a literal is a core value");
        HclExpr(Rc::new(RefCell::new(e)))
    }

    pub fn clone_handle(&self) -> HclExpr {
        HclExpr(self.0.clone())
    }

    pub fn snapshot(&self) -> Expr {
        self.0.borrow().clone()
    }

    pub fn with<R>(&self, f: impl FnOnce(&Expr) -> R) -> R {
        f(&self.0.borrow())
    }

    pub fn with_mut<R>(&self, f: impl FnOnce(&mut Expr) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }

    pub fn kind(&self) -> &'static str {
        self.0.borrow().kind()
    }
}

pub fn plain_value(e: &Expr) -> Option<Value> {
    Some(match e {
        Expr::Lit(l) => lit_value(l),
        Expr::Tuple(items) => Value::Array(items.iter().map(plain_value).collect::<Option<_>>()?),
        Expr::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| match k {
                    Key::Str(s) => Some((s.clone(), plain_value(v)?)),
                    Key::Expr(_) => None,
                })
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

pub fn to_value(e: Expr) -> Value {
    match e {
        Expr::Lit(l) => lit_value(&l),
        other => Value::Typed(Typed::Hcl(HclExpr::new(other))),
    }
}

pub type ReadError = (usize, String);

pub fn from_node(node: &ast::Node) -> Option<Result<Expr, ReadError>> {
    let e = match node {
        ast::Node::Attribute(a) => a.value()?.parse().expr()?,
        ast::Node::ObjectItem(i) => i.value()?,
        ast::Node::Expr(e) => e.clone(),
        _ => return None,
    };
    Some(from_ast(&e))
}

pub fn from_ast(e: &Ast) -> Result<Expr, ReadError> {
    conv(e, 0)
}

pub fn parse_expr(text: &str) -> Result<Expr, ReadError> {
    const HEAD: &str = "x = ";
    let t = text.trim();
    if t.is_empty() {
        return Err((0, "empty expression".to_string()));
    }
    let src = format!("{HEAD}{t}\n");
    let lead = text.len() - text.trim_start().len();
    let shift = |off: usize| off.saturating_sub(HEAD.len()) + lead;
    let doc = hclito::Document::parse_recover(&src);
    if let Some(e) = doc.diagnostics().first() {
        return Err((shift(usize::from(e.offset)), e.message.clone()));
    }
    let body = doc.body();
    let mut items = body.items();
    let attr = match (items.next(), items.next()) {
        (Some(ast::Item::Attribute(a)), None) => a,
        _ => return Err((lead, "not a single expression".to_string())),
    };
    let Some(raw) = attr.value() else {
        return Err((lead, "empty expression".to_string()));
    };
    let tree = raw.parse();
    let Some(e) = tree.expr() else {
        return Err((lead, "empty expression".to_string()));
    };
    conv(&e, 0).map_err(|(o, m)| (shift(o), m))
}

fn conv(e: &Ast, depth: usize) -> Result<Expr, ReadError> {
    let at = e.range().start;
    if depth > MAX_DEPTH {
        return Err((at, format!("nested more than {MAX_DEPTH} levels deep")));
    }
    let sub = |e: Option<Ast>| -> Result<Expr, ReadError> {
        conv(&e.ok_or((at, "missing operand".to_string()))?, depth + 1)
    };
    let postfix = |object: Option<Ast>, step: Step| -> Result<Expr, ReadError> {
        let base = sub(object)?;
        Ok(match base {
            Expr::Traversal { root, mut steps } => {
                steps.push(step);
                Expr::Traversal { root, steps }
            }
            other => Expr::Traversal {
                root: Root::Expr(Box::new(other)),
                steps: vec![step],
            },
        })
    };
    Ok(match e {
        Ast::Literal(l) => match l.text().as_str() {
            "null" => Expr::Lit(Lit::Null),
            "true" => Expr::Lit(Lit::Bool(true)),
            "false" => Expr::Lit(Lit::Bool(false)),
            n => Expr::Lit(Lit::Num(n.to_string())),
        },
        Ast::Variable(v) => Expr::Traversal {
            root: Root::Name(v.name()),
            steps: Vec::new(),
        },
        Ast::String(s) => template_of(&s.template(), depth)?,
        Ast::Heredoc(h) => template_of(&h.template(), depth)?,
        Ast::Tuple(t) => Expr::Tuple(
            t.elements()
                .map(|x| conv(&x, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Ast::Object(o) => {
            let mut entries = Vec::new();
            for item in o.items() {
                let key = item
                    .key()
                    .ok_or((item.range().start, "an entry has no key".to_string()))?;
                let k = match (&key, item.key_string()) {
                    (Ast::Paren(_), _) | (_, None) => Key::Expr(conv(&key, depth + 1)?),
                    (_, Some(s)) => Key::Str(s),
                };
                let v = conv(
                    &item
                        .value()
                        .ok_or((item.range().start, "an entry has no value".to_string()))?,
                    depth + 1,
                )?;
                entries.push((k, v));
            }
            Expr::Object(entries)
        }
        Ast::Call(c) => Expr::Call {
            name: c.name(),
            args: c
                .args()
                .map(|x| conv(&x, depth + 1))
                .collect::<Result<_, _>>()?,
            expand: c.is_expanded(),
        },
        Ast::Index(i) => {
            let idx = sub(i.index())?;
            postfix(i.object(), Step::Index(idx))?
        }
        Ast::Attr(a) => {
            let name = a.name().ok_or((at, "missing attribute name".to_string()))?;
            postfix(a.object(), Step::Attr(name))?
        }
        Ast::LegacyIndex(i) => {
            let d = i.index().ok_or((at, "missing index".to_string()))?;
            postfix(i.object(), Step::Legacy(d))?
        }
        Ast::Splat(s) => postfix(
            s.object(),
            if s.is_full() {
                Step::Splat
            } else {
                Step::AttrSplat
            },
        )?,
        Ast::Unary(u) => Expr::Unary(u.op().text().to_string(), Box::new(sub(u.operand())?)),
        Ast::Binary(b) => Expr::Binary(
            Box::new(sub(b.lhs())?),
            b.op()
                .ok_or((at, "missing operator".to_string()))?
                .text()
                .to_string(),
            Box::new(sub(b.rhs())?),
        ),
        Ast::Conditional(c) => Expr::Cond(
            Box::new(sub(c.condition())?),
            Box::new(sub(c.if_true())?),
            Box::new(sub(c.if_false())?),
        ),
        Ast::Paren(p) => Expr::Paren(Box::new(sub(p.inner())?)),
        Ast::For(f) => {
            let (key_var, value_var) = f.vars();
            let value_var = value_var.ok_or((at, "missing iteration variable".to_string()))?;
            let object = f.is_object();
            let (key, value) = if object {
                (Some(sub(f.result_key())?), sub(f.result_value())?)
            } else {
                (None, sub(f.result_key())?)
            };
            Expr::For(Box::new(For {
                key_var,
                value_var,
                collection: sub(f.collection())?,
                key,
                value,
                group: f.is_grouped(),
                cond: f.condition().map(|c| conv(&c, depth + 1)).transpose()?,
            }))
        }
    })
}

fn strip_of(node: &SyntaxNode) -> Strip {
    let mut s = Strip::default();
    let mut seen_body = false;
    for el in node.children_with_tokens() {
        match el.kind() {
            SyntaxKind::RAW => seen_body = true,
            SyntaxKind::TILDE if seen_body => s.right = true,
            SyntaxKind::TILDE => s.left = true,
            _ => {}
        }
    }
    s
}

fn template_of(t: &ast::Template, depth: usize) -> Result<Expr, ReadError> {
    let range = t.range();
    let pieces = template_parts(t).map_err(|e| (usize::from(e.offset), e.message))?;
    let inner = |tree: Option<ast::ExprTree>, at: usize| -> Result<Expr, ReadError> {
        let tree = tree.ok_or((at, "empty sequence".to_string()))?;
        if let Some(e) = tree.errors().first() {
            return Err((usize::from(e.offset), e.message.clone()));
        }
        let e = tree.expr().ok_or((at, "empty sequence".to_string()))?;
        conv(&e, depth + 1)
    };
    let mut parts = Vec::new();
    for p in pieces {
        parts.push(match p {
            TemplatePiece::Text(s) => Part::Text(s),
            TemplatePiece::Interpolation(seq) => Part::Interp(
                inner(seq.expr(), seq.range().start)?,
                strip_of(seq.syntax()),
            ),
            TemplatePiece::Directive(seq) => {
                let info = seq.directive();
                if let Some(e) = info.errors.first() {
                    return Err((e.offset.into(), e.message.clone()));
                }
                let strip = strip_of(seq.syntax());
                match info.keyword.as_str() {
                    "if" => Part::If(inner(seq.directive_expr(), seq.range().start)?, strip),
                    "else" => Part::Else(strip),
                    "endif" => Part::EndIf(strip),
                    "endfor" => Part::EndFor(strip),
                    "for" => {
                        let raw = seq
                            .raw()
                            .ok_or((seq.range().start, "empty directive".to_string()))?;
                        let expr_start = info.expr.as_ref().map_or(raw.range().end, |r| r.start);
                        let head = &raw.text()[..expr_start - raw.range().start];
                        let head = head.trim_start().strip_prefix("for").unwrap_or(head);
                        let head = head.trim_end();
                        let head = head.strip_suffix("in").unwrap_or(head);
                        let names: Vec<&str> = head.split(',').map(str::trim).collect();
                        let (key, value) = match names.as_slice() {
                            [v] => (None, (*v).to_string()),
                            [k, v] => (Some((*k).to_string()), (*v).to_string()),
                            _ => return Err((seq.range().start, "bad for directive".to_string())),
                        };
                        Part::For {
                            key,
                            value,
                            collection: inner(seq.directive_expr(), seq.range().start)?,
                            strip,
                        }
                    }
                    other => {
                        return Err((seq.range().start, format!("`{other}` is not a directive")));
                    }
                }
            }
            _ => continue,
        });
    }

    if t.is_heredoc() {
        let first = t
            .tree()
            .root()
            .first_token()
            .map(|x| x.text().to_string())
            .unwrap_or_default();
        let head = first.lines().next().unwrap_or("");
        let head = head.strip_prefix("<<").unwrap_or(head);
        let (indent, marker) = match head.strip_prefix('-') {
            Some(m) => (true, m.trim()),
            None => (false, head.trim()),
        };
        return Ok(Expr::Template {
            parts,
            heredoc: Some(Heredoc {
                marker: marker.to_string(),
                indent,
            }),
        });
    }
    let _ = range;
    if parts.iter().all(|p| matches!(p, Part::Text(_))) {
        let s: String = parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => t.as_str(),
                _ => "",
            })
            .collect();
        return Ok(Expr::Lit(Lit::Str(s)));
    }
    Ok(Expr::Template {
        parts,
        heredoc: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(src: &str) -> String {
        parse_expr(src)
            .unwrap_or_else(|e| panic!("{src}: {e:?}"))
            .text()
            .unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    #[test]
    fn every_shape_prints_and_reads_back_the_same() {
        for src in [
            "var.q",
            "var.q[1].r",
            "a[*].b.c",
            "a.*.b",
            "f(x).y",
            "(a + b).c",
            "lookup(m, \"k\", null)",
            "f(a, b...)",
            "ns::f(1)",
            "a ? b : c",
            "a ? b : c ? d : e",
            "-a",
            "!a",
            "a + b * c",
            "(a + b) * c",
            "a - (b - c)",
            "a && b || c",
            "(a)",
            "[a, 1, \"x\"]",
            "{a = var.x, \"b c\" = 2, (var.k) = 3}",
            "[for v in l : upper(v)]",
            "[for k, v in m : v if k != \"x\"]",
            "{for k, v in m : k => v...}",
            "\"a-${var.x}-b\"",
            "\"${~ x ~}\"",
            "\"%{if x}a%{else}b%{endif}\"",
            "\"%{for k, v in m}${k}%{endfor}\"",
            "<<EOT\nhello ${var.x}\nEOT\n",
            "<<-EOT\nhello\nEOT\n",
        ] {
            let once = rt(src);
            assert_eq!(rt(&once), once, "{src} -> {once}");
        }
    }

    #[test]
    fn the_printer_adds_the_parentheses_the_tree_needs() {
        let a = |n: &str| Expr::Traversal {
            root: Root::Name(n.into()),
            steps: vec![],
        };
        let sum = Expr::Binary(Box::new(a("a")), "+".into(), Box::new(a("b")));
        let prod = Expr::Binary(Box::new(sum), "*".into(), Box::new(a("c")));
        assert_eq!(prod.text().unwrap(), "(a + b) * c");
        let neg = Expr::Unary("-".into(), Box::new(prod));
        assert_eq!(neg.text().unwrap(), "-((a + b) * c)");
        let c = Expr::Cond(
            Box::new(Expr::Cond(
                Box::new(a("x")),
                Box::new(a("y")),
                Box::new(a("z")),
            )),
            Box::new(a("p")),
            Box::new(a("q")),
        );
        assert_eq!(c.text().unwrap(), "(x ? y : z) ? p : q");
    }

    #[test]
    fn a_string_with_no_sequence_is_a_literal_and_the_text_a_template() {
        assert_eq!(
            parse_expr("\"abc\"").unwrap(),
            Expr::Lit(Lit::Str("abc".into()))
        );
        assert!(matches!(
            parse_expr("\"a${b}\"").unwrap(),
            Expr::Template { .. }
        ));
    }

    #[test]
    fn invalid_text_names_where() {
        let (off, msg) = parse_expr("a +").unwrap_err();
        assert!(off <= 3, "{off}");
        assert!(!msg.is_empty());
        assert!(parse_expr("a b").is_err());
        assert!(parse_expr("").is_err());
        assert!(parse_expr("a\nb = 1").is_err());
    }

    #[test]
    fn templates_are_checked_when_written() {
        let t = |parts, heredoc| Expr::Template { parts, heredoc };
        assert!(t(vec![Part::Else(Strip::default())], None).text().is_err());
        assert!(
            t(
                vec![Part::If(Expr::Lit(Lit::Bool(true)), Strip::default())],
                None
            )
            .text()
            .is_err()
        );
        let h = Heredoc {
            marker: "EOT".into(),
            indent: false,
        };
        assert!(
            t(vec![Part::Text("a".into())], Some(h.clone()))
                .text()
                .is_err()
        );
        assert_eq!(
            t(vec![Part::Text("a\n".into())], Some(h)).text().unwrap(),
            "<<EOT\na\nEOT\n"
        );

        let e = t(
            vec![
                Part::Text("cost $".into()),
                Part::Interp(
                    Expr::Traversal {
                        root: Root::Name("x".into()),
                        steps: vec![],
                    },
                    Strip::default(),
                ),
            ],
            None,
        );
        let text = e.text().unwrap();
        assert_eq!(text, "\"cost \\u0024${x}\"");
        assert_eq!(parse_expr(&text).unwrap(), e);
    }
}
