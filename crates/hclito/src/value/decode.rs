use crate::ast::*;
use crate::error::{ValueError, ValueErrorKind as K};
use crate::scalar;
use crate::syntax::{SyntaxKind::*, SyntaxTree};

use super::{Number, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DuplicateKeys {
    #[default]
    Error,

    Last,

    Keep,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodeOptions {
    pub duplicate_keys: DuplicateKeys,
}

impl DecodeOptions {
    #[must_use]
    pub fn with_duplicate_keys(mut self, d: DuplicateKeys) -> Self {
        self.duplicate_keys = d;
        self
    }
}

pub(crate) fn decode(tree: &SyntaxTree, o: &DecodeOptions) -> Result<Value, ValueError> {
    if let Some(e) = tree.structure_errors().first() {
        return Err(ValueError::from_parse(e));
    }
    decode_body(&Root::new(tree).body(), o)
}

pub(crate) fn decode_node(node: &Node, o: &DecodeOptions) -> Result<Value, ValueError> {
    match node {
        Node::Body(b) => decode_body(b, o),
        Node::Block(b) => match b.body() {
            Some(bd) => decode_body(&bd, o),
            None => Ok(Value::Object(vec![])),
        },
        Node::Attribute(a) => {
            let v = a.value().ok_or_else(|| {
                ValueError::new(K::Malformed, a.range(), "attribute has no value")
            })?;
            decode_raw(&v, o)
        }
        Node::ObjectItem(i) => {
            let v = i.value().ok_or_else(|| {
                ValueError::new(K::Malformed, i.range(), "object entry has no value")
            })?;
            decode_expr(&v, o)
        }
        Node::Expr(e) => decode_expr(e, o),
    }
}

pub(crate) fn decode_raw(raw: &RawExpr, o: &DecodeOptions) -> Result<Value, ValueError> {
    let et = raw.parse();
    if let Some(e) = et.errors().first() {
        return Err(ValueError::from_parse(e));
    }
    match et.expr() {
        Some(e) => decode_expr(&e, o),
        None => Err(ValueError::new(K::Syntax, raw.range(), "no expression")),
    }
}

pub(crate) fn decode_expr(e: &Expr, o: &DecodeOptions) -> Result<Value, ValueError> {
    expr_at(e, 0, o)
}

fn expr_at(e: &Expr, depth: usize, o: &DecodeOptions) -> Result<Value, ValueError> {
    let at = e.range();
    let err = |k, m: &str| ValueError::new(k, at.clone(), m);
    let limit = e.ctx().opts.effective_max_depth();
    if depth > limit {
        return Err(ValueError::new(
            K::DepthLimit { max_depth: limit },
            at,
            format!("values are nested deeper than {limit} levels"),
        ));
    }
    match e {
        Expr::Literal(l) => match l.text().as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" => Ok(Value::Null),
            n => Number::from_spelling(n)
                .map(Value::Number)
                .ok_or_else(|| err(K::Number, &format!("number {n} is out of range"))),
        },
        Expr::String(s) => string_value(&s.template()),
        Expr::Heredoc(h) => string_value(&h.template()),
        Expr::Paren(p) => match p.inner() {
            Some(i) => expr_at(&i, depth + 1, o),
            None => Err(err(K::Syntax, "empty parentheses")),
        },
        Expr::Unary(u) if u.op().kind() == MINUS => {
            match u.operand().map(|x| expr_at(&x, depth + 1, o)) {
                Some(Ok(Value::Number(n))) => Ok(Value::Number(n.negated())),

                Some(Err(e)) if e.kind != K::NeedsEvaluation => Err(e),
                _ => Err(err(
                    K::NeedsEvaluation,
                    "`-` is only a literal in front of a number",
                )),
            }
        }
        Expr::Tuple(t) => t
            .elements()
            .map(|x| expr_at(&x, depth + 1, o))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Expr::Object(ob) => {
            let mut entries: Vec<(String, String, Value)> = Vec::new();
            for item in ob.items() {
                let key = item.key_string().ok_or_else(|| {
                    ValueError::new(
                        K::NeedsEvaluation,
                        item.range(),
                        "object key is not a literal",
                    )
                })?;
                let spelling = item
                    .key()
                    .map(|k| k.syntax().text().to_string())
                    .unwrap_or_else(|| key.clone());
                let value = item.value().ok_or_else(|| {
                    ValueError::new(K::Malformed, item.range(), "object entry has no value")
                })?;
                let value = expr_at(&value, depth + 1, o)?;
                match entries.iter().position(|(k, _, _)| k == &spelling) {
                    None => entries.push((spelling, key, value)),
                    Some(i) => match o.duplicate_keys {
                        DuplicateKeys::Error => {
                            return Err(ValueError::new(
                                K::DuplicateKey,
                                item.range(),
                                format!("object key {key:?} is defined twice"),
                            ));
                        }
                        DuplicateKeys::Last => entries[i].2 = value,
                        DuplicateKeys::Keep => entries.push((spelling, key, value)),
                    },
                }
            }
            Ok(Value::Object(
                entries.into_iter().map(|(_, k, v)| (k, v)).collect(),
            ))
        }
        _ => Err(err(
            K::NeedsEvaluation,
            "not a literal: this needs evaluation (variable, call, operator, `for`, …)",
        )),
    }
}

pub fn template_text(t: &Template) -> Result<Option<String>, ValueError> {
    if let Some(e) = t.errors().first() {
        return Err(ValueError::from_parse(e));
    }
    let Some(raw) = t.literal() else {
        return Ok(None);
    };
    scalar::literal_text(&raw, t.is_heredoc(), t.is_indented_heredoc())
        .map(Some)
        .map_err(|m| ValueError::new(K::Syntax, t.range(), m))
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TemplatePiece {
    Text(String),

    Interpolation(Sequence),

    Directive(Sequence),
}

pub fn template_parts(t: &Template) -> Result<Vec<TemplatePiece>, ValueError> {
    if let Some(e) = t.errors().first() {
        return Err(ValueError::from_parse(e));
    }
    let at = t.range();
    let bad = |m: String| ValueError::new(K::Syntax, at.clone(), m);
    let parts: Vec<Part> = t.parts().collect();
    let mut out = Vec::with_capacity(parts.len());
    if t.is_indented_heredoc() {
        const HOLD: char = '\u{E000}';
        let mut raw = String::new();
        for p in &parts {
            match p {
                Part::Literal(tok) if tok.text().contains(HOLD) => {
                    return Err(bad("heredoc text holds U+E000".into()));
                }
                Part::Literal(tok) => raw.push_str(tok.text()),
                _ => raw.push(HOLD),
            }
        }
        let decoded = scalar::literal_text(&raw, true, true).map_err(&bad)?;
        let mut runs = decoded.split(HOLD);
        let push_run = |out: &mut Vec<TemplatePiece>, run: Option<&str>| {
            if let Some(r) = run.filter(|r| !r.is_empty()) {
                out.push(TemplatePiece::Text(r.to_string()));
            }
        };
        push_run(&mut out, runs.next());
        for p in parts {
            match p {
                Part::Literal(_) => {}
                Part::Interpolation(s) => {
                    out.push(TemplatePiece::Interpolation(s));
                    push_run(&mut out, runs.next());
                }
                Part::Directive(s) => {
                    out.push(TemplatePiece::Directive(s));
                    push_run(&mut out, runs.next());
                }
            }
        }
        return Ok(out);
    }
    for p in parts {
        match p {
            Part::Literal(tok) => {
                let s = scalar::literal_text(tok.text(), t.is_heredoc(), false).map_err(&bad)?;
                if !s.is_empty() {
                    out.push(TemplatePiece::Text(s));
                }
            }
            Part::Interpolation(s) => out.push(TemplatePiece::Interpolation(s)),
            Part::Directive(s) => out.push(TemplatePiece::Directive(s)),
        }
    }
    Ok(out)
}

pub fn label_text(l: &Label) -> Result<Option<String>, ValueError> {
    match l {
        Label::Ident(t) => Ok(Some(t.text().to_string())),
        Label::String(s) => template_text(&s.template()),
    }
}

fn string_value(t: &Template) -> Result<Value, ValueError> {
    match template_text(t) {
        Ok(Some(s)) => Ok(Value::String(s)),
        Ok(None) => {
            let at = t
                .parts()
                .find_map(|p| match p {
                    Part::Interpolation(s) | Part::Directive(s) => Some(s.range()),
                    Part::Literal(_) => None,
                })
                .unwrap_or_else(|| t.range());
            Err(ValueError::new(
                K::Template,
                at,
                "text contains a template sequence (`${…}`/`%{…}`), which is not a literal; write `$${`/`%%{` for the text itself",
            ))
        }
        Err(e) => Err(e),
    }
}

enum Slot {
    Attr(Value),
    Labels(Level, usize),
    Bodies(Vec<Value>),
}

#[derive(Default)]
struct Level {
    entries: Vec<(String, Slot)>,
    index: std::collections::HashMap<String, Vec<usize>>,
}

impl Level {
    fn push(&mut self, key: String, slot: Slot) -> usize {
        let at = self.entries.len();
        self.index.entry(key.clone()).or_default().push(at);
        self.entries.push((key, slot));
        at
    }

    fn positions(&self, key: &str) -> &[usize] {
        self.index.get(key).map_or(&[], Vec::as_slice)
    }
}

impl Slot {
    fn into_value(self) -> Value {
        match self {
            Slot::Attr(v) => v,
            Slot::Labels(level, _) => Value::Object(
                level
                    .entries
                    .into_iter()
                    .map(|(k, s)| (k, s.into_value()))
                    .collect(),
            ),
            Slot::Bodies(mut b) if b.len() == 1 => b.remove(0),
            Slot::Bodies(b) => Value::Array(b),
        }
    }
}

fn decode_body(body: &Body, o: &DecodeOptions) -> Result<Value, ValueError> {
    let mut top = Level::default();
    for item in body.items() {
        match item {
            Item::Attribute(a) => {
                let name = a.name();
                let at = a.range();
                let raw = a.value().ok_or_else(|| {
                    ValueError::new(K::Malformed, at.clone(), "attribute has no value")
                })?;
                let value = decode_raw(&raw, o)?;
                match top.positions(&name).first().copied() {
                    None => {
                        top.push(name, Slot::Attr(value));
                    }
                    Some(i) => match o.duplicate_keys {
                        DuplicateKeys::Error => {
                            return Err(if matches!(top.entries[i].1, Slot::Attr(_)) {
                                ValueError::new(
                                    K::DuplicateKey,
                                    at,
                                    format!("{name:?} is defined twice"),
                                )
                            } else {
                                ValueError::new(
                                    K::AttributeBlockClash,
                                    at,
                                    format!("{name:?} is both an attribute and a block"),
                                )
                            });
                        }
                        DuplicateKeys::Last => top.entries[i].1 = Slot::Attr(value),
                        DuplicateKeys::Keep => {
                            top.push(name, Slot::Attr(value));
                        }
                    },
                }
            }
            Item::Block(b) => {
                let at = b.range();
                let mut path = vec![b.ident()];
                for l in b.labels() {
                    match label_text(&l) {
                        Ok(Some(t)) => path.push(t),
                        Ok(None) => {
                            return Err(ValueError::new(
                                K::Malformed,
                                l.range(),
                                "block label is not a plain string",
                            ));
                        }
                        Err(e) => return Err(e),
                    }
                }
                let inner = match b.body() {
                    Some(bd) => decode_body(&bd, o)?,
                    None => Value::Object(vec![]),
                };
                place(&mut top, &path, inner, o.duplicate_keys).map_err(|(k, m)| {
                    ValueError::new(k, at, format!("block {:?}: {m}", path.join(" ")))
                })?;
            }
        }
    }
    Ok(Slot::Labels(top, 0).into_value())
}

fn place(
    level: &mut Level,
    path: &[String],
    body: Value,
    dup: DuplicateKeys,
) -> Result<(), (crate::ValueErrorKind, &'static str)> {
    let (head, rest) = path.split_first().expect("path has the block type");
    let fresh = || {
        if rest.is_empty() {
            Slot::Bodies(vec![])
        } else {
            Slot::Labels(Level::default(), rest.len())
        }
    };

    let found = {
        let at = level.positions(head);
        at.iter()
            .rev()
            .copied()
            .find(|&i| !matches!(level.entries[i].1, Slot::Attr(_)))
            .or_else(|| at.first().copied())
    };
    let idx = match found {
        None => level.push(head.clone(), fresh()),
        Some(i) if matches!(level.entries[i].1, Slot::Attr(_)) => match dup {
            DuplicateKeys::Error => {
                return Err((
                    K::AttributeBlockClash,
                    "clashes with an attribute of the same name",
                ));
            }
            DuplicateKeys::Last => {
                level.entries[i].1 = fresh();
                i
            }
            DuplicateKeys::Keep => level.push(head.clone(), fresh()),
        },
        Some(i) => i,
    };
    match (&mut level.entries[idx].1, rest.is_empty()) {
        (Slot::Bodies(b), true) => {
            b.push(body);
            Ok(())
        }
        (Slot::Labels(inner, arity), false) => {
            if *arity != rest.len() {
                return Err((
                    K::BlockShapeClash,
                    "is used with a different number of labels",
                ));
            }
            place(inner, rest, body, dup)
        }
        _ => Err((K::BlockShapeClash, "is used both with and without labels")),
    }
}
