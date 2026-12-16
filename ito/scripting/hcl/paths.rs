use hclito::ast::{Block, Body, Expr, ExprTree, Item, Node, Part, Pick, Template, TemplateKind};
use hclito::{Document, KeyBuf, SegBuf, SyntaxKind};
use mlua::{Lua, Table, Value as LuaValue};

use super::value::{self, Dup, Holes, Read};
use crate::scripting::codec;
use crate::scripting::datum;
use crate::scripting::fmtpath;
use crate::scripting::select::{Any as HclAny, Filters, show_value, value_eq};
use crate::scripting::value::Value;

#[derive(Debug, Clone)]
pub enum Step {
    Seg(SegBuf),
    Block(BlockSel),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Label {
    Is(String),
    Any,
}

#[derive(Debug, Clone)]
pub enum Match {
    Value(Value),

    Expr(Vec<String>, String),
}

#[derive(Debug, Clone)]
pub struct BlockSel {
    pub ty: String,
    pub labels: Vec<Label>,
    pub f: Filters<Match>,
}

impl BlockSel {
    pub fn exact(&self) -> bool {
        let f = &self.f;
        self.labels.iter().all(|l| matches!(l, Label::Is(_)))
            && f.where_.is_empty()
            && f.where_not.is_empty()
            && f.has.is_empty()
            && f.has_not.is_empty()
            && f.nth.is_none_or(|n| n == 1)
    }

    pub fn head(&self) -> String {
        let mut out = self.ty.clone();
        for l in &self.labels {
            if let Label::Is(s) = l {
                out.push(' ');
                out.push_str(&hclito::quoting::quote_string(s));
            }
        }
        out
    }

    pub fn source(&self) -> String {
        let mut words = vec![format!("{:?}", self.ty)];
        for l in &self.labels {
            words.push(match l {
                Label::Is(s) => format!("{s:?}"),
                Label::Any => "hcl.any".into(),
            });
        }
        let table = |ms: &[(String, Match)]| {
            let inner: Vec<String> = ms
                .iter()
                .map(|(k, m)| match m {
                    Match::Value(v) => format!("{k} = {}", show_value(v)),
                    Match::Expr(_, t) => format!("{k} = hcl.expr({t:?})"),
                })
                .collect();
            format!("{{{}}}", inner.join(", "))
        };
        let names = |ns: &[String]| {
            let q: Vec<String> = ns.iter().map(|n| format!("{n:?}")).collect();
            format!("{{{}}}", q.join(", "))
        };
        let f = &self.f;
        if !f.where_.is_empty() {
            words.push(format!("where = {}", table(&f.where_)));
        }
        if !f.where_not.is_empty() {
            words.push(format!("where_not = {}", table(&f.where_not)));
        }
        if !f.has.is_empty() {
            words.push(format!("has = {}", names(&f.has)));
        }
        if !f.has_not.is_empty() {
            words.push(format!("has_not = {}", names(&f.has_not)));
        }
        if let Some(n) = f.nth {
            words.push(format!("nth = {n}"));
        }
        format!("{{{}}}", words.join(", "))
    }

    pub fn show(&self) -> String {
        let mut out = self.ty.clone();
        for l in &self.labels {
            out.push(' ');
            match l {
                Label::Is(s) => out.push_str(&format!("{s:?}")),
                Label::Any => out.push_str("<any>"),
            }
        }
        let opts = self.f.show_opts(|m| match m {
            Match::Value(v) => show_value(v),
            Match::Expr(_, t) => t.clone(),
        });
        if !opts.is_empty() {
            out.push_str(&format!(" [{}]", opts.join(", ")));
        }
        out
    }
}

pub fn parse(lua: &Lua, v: &LuaValue) -> Result<Vec<Step>, String> {
    let LuaValue::Table(t) = v else {
        if v.is_nil() {
            return Err("got nil; the path is required: `{}` is the cursor or view itself".into());
        }
        return Err(format!("got {}", crate::scripting::opts::type_name(v)));
    };
    let len = t.raw_len();
    let n = t.pairs::<LuaValue, LuaValue>().count();
    if n != len {
        return Err("not a sequence".to_string());
    }
    let mut out = Vec::with_capacity(len);
    for i in 1..=len {
        let v: LuaValue = t.raw_get(i).map_err(|e| e.to_string())?;
        out.push(match &v {
            LuaValue::Table(b) if b.raw_len() > 0 => Step::Block(block_step(lua, b, i)?),
            LuaValue::Table(b) if b.pairs::<LuaValue, LuaValue>().next().is_none() => {
                return Err(format!(
                    "element {i} is an empty table; a block step is {{type, label...}}"
                ));
            }
            other => Step::Seg(fmtpath::element(
                lua,
                other,
                i,
                false,
                fmtpath::Format::Hcl,
            )?),
        });
    }
    Ok(out)
}

const OPTIONS: &str = "`nth`, `where`, `where_not`, `has`, `has_not`";

fn block_step(lua: &Lua, t: &Table, pos: usize) -> Result<BlockSel, String> {
    let at = |m: String| format!("element {pos} (a block step): {m}");
    let len = t.raw_len();
    let mut words = Vec::with_capacity(len);
    for i in 1..=len {
        let v: LuaValue = t.raw_get(i).map_err(|e| e.to_string())?;
        words.push(match v {
            LuaValue::String(s) => Label::Is(
                s.to_str()
                    .map_err(|_| at(format!("item {i} is not valid UTF-8")))?
                    .to_string(),
            ),
            LuaValue::UserData(ud) if ud.borrow::<HclAny>().is_ok() && i > 1 => Label::Any,
            LuaValue::UserData(ud) if ud.borrow::<HclAny>().is_ok() => {
                return Err(at(
                    "hcl.any is only for labels; the first item is the block type".into(),
                ));
            }
            LuaValue::Table(_) => {
                return Err(at(format!(
                    "item {i} is a table: this element looks like a whole path (view:path() \
                     returns a path; pass it as it is, or add steps to a copy of it)"
                )));
            }
            other => {
                return Err(at(format!(
                    "item {i} is {}; the type and labels are strings (hcl.any for any one label)",
                    crate::scripting::opts::type_name(&other)
                )));
            }
        });
    }
    let Label::Is(ty) = words.remove(0) else {
        unreachable!("the type is checked above")
    };
    if !hclito::quoting::is_identifier(&ty) {
        return Err(at(format!(
            "{ty:?} is not an identifier, so it is no block type"
        )));
    }
    let mut sel = BlockSel {
        ty,
        labels: words,
        f: Filters::default(),
    };
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let key = match &k {
            LuaValue::Integer(i) if *i >= 1 && (*i as usize) <= len => continue,
            LuaValue::String(s) => s.to_string_lossy().to_string(),
            other => {
                return Err(at(format!(
                    "unexpected key {}; the options are {OPTIONS}",
                    crate::scripting::opts::type_name(other)
                )));
            }
        };
        if !sel
            .f
            .set_option(&key, &v, "attribute", |v| matches(lua, v))
            .map_err(&at)?
        {
            return Err(at(format!(
                "unknown option `{key}`; the options are {OPTIONS}"
            )));
        }
    }
    Ok(sel)
}

fn matches(lua: &Lua, v: &LuaValue) -> Result<Vec<(String, Match)>, String> {
    let LuaValue::Table(t) = v else {
        return Err("expected a table {attribute = value}".into());
    };
    let mut out = Vec::new();
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let LuaValue::String(k) = k else {
            return Err("the keys are attribute names (strings)".into());
        };
        let k = k.to_string_lossy().to_string();
        let m = match &v {
            LuaValue::UserData(ud)
                if datum::node_of(ud).is_some_and(|n| n.with_expr(|_| ()).is_some()) =>
            {
                let text = datum::node_of(ud)
                    .and_then(|n| n.with_expr(|e| e.text()))
                    .unwrap_or_else(|| Err("not an expression".to_string()))
                    .map_err(|m| format!("{k}: {m}"))?;
                let tree = ExprTree::parse(&text);
                let e = match (tree.errors().first(), tree.expr()) {
                    (None, Some(e)) => e,
                    (Some(err), _) => {
                        return Err(format!("{k}: `{text}` does not parse: {}", err.message));
                    }
                    (None, None) => return Err(format!("{k}: `{text}` is empty")),
                };
                Match::Expr(tokens(&e), text)
            }
            _ => Match::Value(codec::to_data(lua, &v, "where").map_err(|e| {
                let e = e.to_string();
                if e.contains("userdata") {
                    format!("{k}: {e}")
                } else {
                    e
                }
            })?),
        };
        out.push((k, m));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub fn tokens(e: &Expr) -> Vec<String> {
    let mut out = Vec::new();
    for t in e
        .syntax()
        .descendants_with_tokens()
        .filter_map(|x| x.into_token())
    {
        let kind = t.kind();
        if kind.is_trivia() {
            continue;
        }
        if kind == SyntaxKind::STRING || kind == SyntaxKind::HEREDOC {
            let k = if kind == SyntaxKind::STRING {
                TemplateKind::Quoted
            } else {
                TemplateKind::Heredoc
            };
            template_tokens(&Template::parse(t.text(), k), &mut out);
        } else {
            out.push(t.text().to_string());
        }
    }
    out
}

fn template_tokens(t: &Template, out: &mut Vec<String>) {
    out.push("\"".into());
    for p in t.parts() {
        match p {
            Part::Literal(l) => out.push(format!("text:{}", l.text())),
            Part::Interpolation(seq) => {
                out.push("${".into());
                if let Some(e) = seq.expr().and_then(|x| x.expr()) {
                    out.extend(tokens(&e));
                }
                out.push("}".into());
            }
            Part::Directive(seq) => {
                let text: String = seq
                    .raw()
                    .map(|r| r.text().split_whitespace().collect())
                    .unwrap_or_default();
                out.push(format!("%{{{text}}}"));
            }
        }
    }
    out.push("\"".into());
}

fn label_text(l: &hclito::ast::Label) -> String {
    match hclito::value::label_text(l) {
        Ok(Some(t)) => t,
        _ => l.text().to_string(),
    }
}

fn block_labels(b: &Block) -> Vec<String> {
    b.labels().map(|l| label_text(&l)).collect()
}

fn attr_matches(b: &Block, name: &str, m: &Match) -> bool {
    let Some(raw) = b
        .body()
        .and_then(|body| body.attributes_named(name).next())
        .and_then(|a| a.value())
    else {
        return false;
    };
    match m {
        Match::Value(v) => {
            let Ok(hv) = hclito::Value::from_raw(&raw) else {
                return false;
            };
            let cx = value::From {
                dup: Dup::Last,
                read: Read::Plain,
                holes: &Holes::default(),
                text: "",
            };
            value::from_hcl(&hv, &cx).is_ok_and(|x| value_eq(&x, v))
        }
        Match::Expr(toks, _) => {
            let tree = raw.parse();
            tree.expr().is_some_and(|e| tokens(&e) == *toks)
        }
    }
}

fn has_attr(b: &Block, name: &str) -> bool {
    b.body()
        .is_some_and(|body| body.attributes_named(name).next().is_some())
}

fn candidates(body: &Body, sel: &BlockSel) -> Vec<(usize, Block)> {
    body.items()
        .enumerate()
        .filter_map(|(pos, item)| match item {
            Item::Block(b) => Some((pos, b)),
            Item::Attribute(_) => None,
        })
        .filter(|(_, b)| {
            if b.ident() != sel.ty {
                return false;
            }
            let labels = block_labels(b);
            labels.len() == sel.labels.len()
                && labels.iter().zip(&sel.labels).all(|(l, s)| match s {
                    Label::Is(x) => l == x,
                    Label::Any => true,
                })
                && sel.f.where_.iter().all(|(k, m)| attr_matches(b, k, m))
                && sel.f.where_not.iter().all(|(k, m)| !attr_matches(b, k, m))
                && sel.f.has.iter().all(|k| has_attr(b, k))
                && sel.f.has_not.iter().all(|k| !has_attr(b, k))
        })
        .collect()
}

pub enum Res {
    Found(Vec<SegBuf>),

    Missing { body: Vec<SegBuf>, step: usize },
}

pub enum Fail {
    Ambiguous(String),

    Bad(String),
}

fn body_at(doc: &Document, pick: Pick, path: &[SegBuf]) -> Option<Option<Body>> {
    match hclito::ast::get_with(doc.tree(), &itocore::segs(path), pick) {
        Ok(Some(Node::Body(b))) => Some(Some(b)),
        Ok(Some(Node::Block(b))) => Some(b.body()),
        _ => None,
    }
}

pub fn block_flat(
    doc: &Document,
    pick: Pick,
    body: &[SegBuf],
    pos: usize,
    b: &Block,
) -> Vec<SegBuf> {
    let mut by_name = body.to_vec();
    by_name.push(SegBuf::Key(KeyBuf::String(b.ident())));
    for l in block_labels(b) {
        by_name.push(SegBuf::Key(KeyBuf::String(l)));
    }
    if let Ok(Some(Node::Block(found))) =
        hclito::ast::get_with(doc.tree(), &itocore::segs(&by_name), pick)
        && found.range() == b.range()
    {
        return by_name;
    }
    let mut by_pos = body.to_vec();
    by_pos.push(SegBuf::Index(pos));
    by_pos
}

fn step_matches(
    doc: &Document,
    pick: Pick,
    cur: &[SegBuf],
    sel: &BlockSel,
) -> Result<Vec<Vec<SegBuf>>, Fail> {
    let Some(body) = body_at(doc, pick, cur) else {
        return Err(Fail::Bad(format!(
            "the block step {} needs the document or a block, but {} is neither",
            sel.show(),
            render(doc, pick, cur)
        )));
    };
    let Some(body) = body else {
        return Ok(Vec::new());
    };
    let found = candidates(&body, sel);
    let picked: Vec<(usize, Block)> = match sel.f.nth {
        Some(n) => found.into_iter().nth(n - 1).into_iter().collect(),
        None => found,
    };
    Ok(picked
        .iter()
        .map(|(pos, b)| block_flat(doc, pick, cur, *pos, b))
        .collect())
}

fn step_source(step: &Step) -> String {
    match step {
        Step::Block(b) => b.source(),
        Step::Seg(seg) => fmtpath::lua_path(std::slice::from_ref(seg))
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_string(),
    }
}

fn string_names_blocks(
    doc: &Document,
    pick: Pick,
    cur: &[SegBuf],
    steps: &[Step],
    i: usize,
) -> Option<String> {
    let Step::Seg(SegBuf::Key(KeyBuf::String(k))) = &steps[i] else {
        return None;
    };
    let body = body_at(doc, pick, cur)??;
    if body.attributes_named(k).next().is_some() {
        return None;
    }
    let arities: Vec<Vec<String>> = body.blocks_of_type(k).map(|b| block_labels(&b)).collect();
    if arities.is_empty() {
        return None;
    }
    let following: Vec<&str> = steps[i + 1..]
        .iter()
        .map_while(|s| match s {
            Step::Seg(SegBuf::Key(KeyBuf::String(x))) => Some(x.as_str()),
            _ => None,
        })
        .collect();
    let n = arities
        .iter()
        .find(|l| l.len() <= following.len() && l.iter().zip(&following).all(|(a, b)| a == b))
        .map(|l| l.len())
        .unwrap_or_else(|| arities[0].len().min(following.len()));
    let mut words = vec![format!("{k:?}")];
    words.extend(following[..n].iter().map(|l| format!("{l:?}")));
    let mut parts: Vec<String> = steps[..i].iter().map(step_source).collect();
    parts.push(format!("{{{}}}", words.join(", ")));
    parts.extend(steps[i + 1 + n..].iter().map(step_source));
    let wanted = arities[0].len();
    let short = if n < wanted {
        format!(" (its blocks have {wanted} label(s): add the rest, or hcl.any for any one)")
    } else {
        String::new()
    };
    Some(format!(
        "{k} names blocks: a path names a block with a table step, write {{{}}}{short}",
        parts.join(", ")
    ))
}

pub fn arity_hint(doc: &Document, pick: Pick, body: &[SegBuf], sel: &BlockSel) -> Option<String> {
    let given: Vec<&str> = sel
        .labels
        .iter()
        .map(|l| match l {
            Label::Is(s) => Some(s.as_str()),
            Label::Any => None,
        })
        .collect::<Option<_>>()?;
    let body = body_at(doc, pick, body)??;
    let longer: Vec<Vec<String>> = body
        .blocks_of_type(&sel.ty)
        .map(|b| block_labels(&b))
        .filter(|l| l.len() != given.len() && l.iter().zip(&given).all(|(a, b)| a == b))
        .collect();
    let first = longer.first()?;
    let shown: Vec<String> = longer
        .iter()
        .take(3)
        .map(|l| {
            let mut out = sel.ty.clone();
            for x in l {
                out.push_str(&format!(" {x:?}"));
            }
            out
        })
        .collect();
    Some(format!(
        "; {} has no block with {} label(s), but blocks with {} ({}{}): give exactly its labels, or hcl.any for any one",
        sel.show(),
        given.len(),
        first.len(),
        shown.join(", "),
        if longer.len() > 3 { ", ..." } else { "" }
    ))
}

pub fn resolve(doc: &Document, pick: Pick, base: &[SegBuf], steps: &[Step]) -> Result<Res, Fail> {
    let mut cur = base.to_vec();
    for (i, step) in steps.iter().enumerate() {
        match step {
            Step::Seg(seg) => {
                if let Some(m) = string_names_blocks(doc, pick, &cur, steps, i) {
                    return Err(Fail::Bad(m));
                }
                cur.push(seg.clone());
            }
            Step::Block(sel) => {
                let mut found = step_matches(doc, pick, &cur, sel)?;
                match found.len() {
                    0 => return Ok(Res::Missing { body: cur, step: i }),
                    1 => cur = found.remove(0),
                    n => {
                        let place = if cur.is_empty() {
                            "the document".to_string()
                        } else {
                            render(doc, pick, &cur)
                        };
                        return Err(Fail::Ambiguous(format!(
                            "{} matches {n} blocks in {place}; pick one with nth = 1..{n}, or \
                             narrow it with where, where_not, has or has_not",
                            sel.show(),
                        )));
                    }
                }
            }
        }
    }
    Ok(Res::Found(cur))
}

pub fn resolve_all(
    doc: &Document,
    pick: Pick,
    base: &[SegBuf],
    steps: &[Step],
) -> Result<Vec<Vec<SegBuf>>, String> {
    let mut paths = vec![base.to_vec()];
    for (i, step) in steps.iter().enumerate() {
        let mut next = Vec::new();
        for cur in paths {
            match step {
                Step::Seg(seg) => {
                    if let Some(m) = string_names_blocks(doc, pick, &cur, steps, i) {
                        return Err(m);
                    }
                    let mut p = cur;
                    p.push(seg.clone());
                    next.push(p);
                }
                Step::Block(sel) => match step_matches(doc, pick, &cur, sel) {
                    Ok(found) => next.extend(found),
                    Err(Fail::Bad(m) | Fail::Ambiguous(m)) => return Err(m),
                },
            }
        }
        paths = next;
    }
    Ok(paths
        .into_iter()
        .filter(|p| {
            matches!(
                hclito::ast::get_with(doc.tree(), &itocore::segs(p), pick),
                Ok(Some(_)) | Err(hclito::KeyError::Ambiguous(_))
            )
        })
        .collect())
}

pub fn show_steps(doc: &Document, pick: Pick, base: &[SegBuf], steps: &[Step]) -> String {
    let mut out = if base.is_empty() {
        String::new()
    } else {
        render(doc, pick, base)
    };
    for s in steps {
        let part = match s {
            Step::Block(b) => b.show(),
            Step::Seg(seg) => fmtpath::render(std::slice::from_ref(seg)),
        };
        if !out.is_empty() && !part.starts_with('[') {
            out.push('.');
        }
        out.push_str(&part);
    }
    if out.is_empty() {
        "the root".into()
    } else {
        out
    }
}

pub enum Canon {
    Seg(SegBuf),
    Block {
        ty: String,
        labels: Vec<String>,
        nth: Option<usize>,
    },
}

fn canon_block(body: &Body, b: &Block) -> Canon {
    let labels = block_labels(b);
    let alike: Vec<Block> = body
        .blocks_of_type(&b.ident())
        .filter(|x| block_labels(x) == labels)
        .collect();
    let nth = (alike.len() > 1)
        .then(|| {
            alike
                .iter()
                .position(|x| x.range() == b.range())
                .map(|i| i + 1)
        })
        .flatten();
    Canon::Block {
        ty: b.ident(),
        labels,
        nth,
    }
}

pub fn canonical(doc: &Document, pick: Pick, flat: &[SegBuf]) -> Vec<Canon> {
    let node = |p: &[SegBuf]| {
        hclito::ast::get_with(doc.tree(), &itocore::segs(p), pick)
            .ok()
            .flatten()
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < flat.len() {
        let cur = &flat[..i];
        let body = body_at(doc, pick, cur).flatten();
        if let Some(body) = body {
            match &flat[i] {
                SegBuf::Index(pos) => {
                    if let Some(Item::Block(b)) = body.items().nth(*pos) {
                        out.push(canon_block(&body, &b));
                        i += 1;
                        continue;
                    }
                }

                SegBuf::Key(_) if !matches!(node(&flat[..=i]), Some(Node::Attribute(_))) => {
                    if let Some(j) = (i + 1..=flat.len())
                        .find(|&j| matches!(node(&flat[..j]), Some(Node::Block(_))))
                        && let Some(Node::Block(b)) = node(&flat[..j])
                    {
                        out.push(canon_block(&body, &b));
                        i = j;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(Canon::Seg(flat[i].clone()));
        i += 1;
    }
    out
}

pub fn render(doc: &Document, pick: Pick, flat: &[SegBuf]) -> String {
    let mut out = String::new();
    for c in canonical(doc, pick, flat) {
        let part = match c {
            Canon::Seg(s) => fmtpath::render(std::slice::from_ref(&s)),
            Canon::Block { ty, labels, nth } => {
                let mut p = ty;
                for l in labels {
                    p.push_str(&format!(" {l:?}"));
                }
                if let Some(n) = nth {
                    p.push_str(&format!(" [nth = {n}]"));
                }
                p
            }
        };
        if !out.is_empty() && !part.starts_with('[') {
            out.push('.');
        }
        out.push_str(&part);
    }
    if out.is_empty() {
        "the root".into()
    } else {
        out
    }
}

pub fn lua_source(doc: &Document, pick: Pick, flat: &[SegBuf]) -> String {
    let parts: Vec<String> = canonical(doc, pick, flat)
        .into_iter()
        .map(|c| match c {
            Canon::Seg(s) => fmtpath::lua_path(std::slice::from_ref(&s))
                .trim_start_matches('{')
                .trim_end_matches('}')
                .to_string(),
            Canon::Block { ty, labels, nth } => {
                let mut words: Vec<String> = std::iter::once(ty)
                    .chain(labels)
                    .map(|w| format!("{w:?}"))
                    .collect();
                if let Some(n) = nth {
                    words.push(format!("nth = {n}"));
                }
                format!("{{{}}}", words.join(", "))
            }
        })
        .collect();
    format!("{{{}}}", parts.join(", "))
}

pub fn path_value(lua: &Lua, doc: &Document, pick: Pick, flat: &[SegBuf]) -> mlua::Result<Table> {
    use mlua::LuaSerdeExt;
    let out = lua.create_table()?;
    for (i, c) in canonical(doc, pick, flat).into_iter().enumerate() {
        let v = match c {
            Canon::Seg(s) => {
                fmtpath::path_value(lua, std::slice::from_ref(&s))?.raw_get::<LuaValue>(1)?
            }
            Canon::Block { ty, labels, nth } => {
                let t = lua.create_sequence_from(std::iter::once(ty).chain(labels))?;
                if let Some(n) = nth {
                    t.raw_set("nth", n as i64)?;
                }
                LuaValue::Table(t)
            }
        };
        out.raw_set(i + 1, v)?;
    }
    out.set_metatable(Some(lua.array_metatable()))?;
    Ok(out)
}
