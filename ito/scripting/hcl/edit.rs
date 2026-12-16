use crate::scripting::args::{LuaExt, Methods};
use std::cell::RefCell;
use std::rc::Rc;

use hclito::edit::SortOrder;
use hclito::{Document, EditError, LayoutOptions, Seg, SegBuf, Value as Hv};
use mlua::{
    AnyUserData, Function, Lua, LuaSerdeExt, Table, UserData, UserDataMethods, Value as LuaValue,
};

use super::builder::item_text;
use super::paths::{self, Fail, Res, Step};
use super::{
    LAYOUT_KEYS, READ_KEYS, ReadOpts, Result, decode_doc_split, err, layout_of, located, value,
    value::Fill,
};
use crate::scripting::codec;
use crate::scripting::cursor::{self, Comparator, Order, ReadCore};
use crate::scripting::datum::{self, Cx};
use crate::scripting::fmtpath::{self, AsPiece, Ctx, Piece};
use crate::scripting::opts::{Opts, int_of, type_name};
use crate::scripting::trivia::{self, CommentSlot, Gap, TriviaCore};
use crate::scripting::views::{self, View, ViewCore};
use hclito::Children;

const FMT: fmtpath::Format = fmtpath::Format::Hcl;

pub struct Core {
    doc: Document,
    read: ReadOpts,
    layout: LayoutOptions,
}

pub type HclCursor = View<Core>;

impl ViewCore for Core {
    const WHO: &'static str = "hcl.edit";
    const FMT: fmtpath::Format = FMT;

    fn children(&self, path: &[SegBuf]) -> Result<Children> {
        hclito::ast::children(self.doc.tree(), &segs(path)).map_err(|e| key_err(e, &self.doc))
    }

    fn exists(&self, path: &[SegBuf]) -> Result<bool> {
        self.has(path)
    }

    fn missing_hint(&self, path: &[SegBuf]) -> Option<String> {
        self.through_expression(path)
    }

    fn render(&self, path: &[SegBuf]) -> String {
        self.show(path)
    }

    fn path_value(&self, lua: &Lua, path: &[SegBuf]) -> Result<Table> {
        paths::path_value(lua, &self.doc, self.read.pick, path)
    }

    fn key(&self, path: &[SegBuf]) -> Result<views::Name> {
        use hclito::ast::Node;
        let last = || match path.last() {
            Some(SegBuf::Key(k)) => views::Name::Key(k.clone()),
            Some(SegBuf::Index(i)) => views::Name::Index(*i),
            _ => views::Name::None,
        };
        let s = |x: String| views::Name::Key(itocore::KeyBuf::String(x));
        Ok(match self.node(path)? {
            Some(Node::Block(b)) => s(b.ident()),
            Some(Node::Attribute(a)) => s(a.name()),
            Some(Node::ObjectItem(i)) => i.key_string().map(s).unwrap_or_else(last),
            Some(Node::Body(_)) | None => views::Name::None,
            Some(_) => last(),
        })
    }
}

impl ReadCore for Core {
    fn emit(&self) -> String {
        self.doc.text().to_string()
    }

    fn read_datum(lua: &Lua, ud: &AnyUserData, path: &LuaValue) -> Result<Option<AnyUserData>> {
        read_datum(lua, ud, path.clone())
    }
}

impl Core {
    fn show(&self, path: &[SegBuf]) -> String {
        paths::render(&self.doc, self.read.pick, path)
    }

    fn locate(&self, base: &[SegBuf], steps: &[Step]) -> Result<Located> {
        match paths::resolve(&self.doc, self.read.pick, base, steps) {
            Ok(Res::Found(p)) => Ok(Located::At(p)),
            Ok(Res::Missing { body, step }) => {
                let hint = match &steps[step] {
                    Step::Block(sel) => paths::arity_hint(&self.doc, self.read.pick, &body, sel),
                    Step::Seg(_) => None,
                };
                Ok(Located::Missing(
                    paths::show_steps(&self.doc, self.read.pick, base, steps),
                    hint,
                ))
            }
            Err(Fail::Ambiguous(m) | Fail::Bad(m)) => Err(err(format!("hcl.edit: {m}"))),
        }
    }

    fn writing(
        &mut self,
        base: &[SegBuf],
        steps: &[Step],
        edit: impl FnOnce(&mut Core, &[P]) -> Result<()>,
    ) -> Result<()> {
        let before = self.doc.clone();
        let r = self.place(base, steps).and_then(|p| edit(self, &p));
        if r.is_err() {
            self.doc = before;
        }
        r
    }

    fn fill(&mut self, fill: &Fill) -> Result<()> {
        if fill.is_empty() {
            return Ok(());
        }
        let text = fill
            .fill(self.doc.text())
            .map_err(|m| err(format!("hcl.edit: {m}")))?;
        let doc = Document::parse_recover_with(&text, self.doc.options());
        let before = self.doc.diagnostics().len();
        if let Some(e) = doc.diagnostics().get(before) {
            return Err(err(located(
                &text,
                usize::from(e.offset),
                &format!(
                    "hcl.edit: the expression cannot be written there: {}",
                    e.message
                ),
            )));
        }
        self.doc = doc;
        Ok(())
    }

    fn place(&mut self, base: &[SegBuf], steps: &[Step]) -> Result<Vec<P>> {
        for _ in 0..=steps.len() {
            match paths::resolve(&self.doc, self.read.pick, base, steps) {
                Ok(Res::Found(p)) => return Ok(p),
                Ok(Res::Missing { body, step }) => {
                    let shown = paths::show_steps(&self.doc, self.read.pick, base, steps);
                    let Step::Block(sel) = &steps[step] else {
                        unreachable!("only a block step can be missing")
                    };
                    if let Some(hint) = paths::arity_hint(&self.doc, self.read.pick, &body, sel) {
                        return Err(err(format!("hcl.edit: nothing at {shown}{hint}")));
                    }
                    if !sel.exact() {
                        return Err(err(format!(
                            "hcl.edit: nothing at {shown} (a block step with hcl.any, where, \
                             where_not, has, has_not or nth > 1 is never created)"
                        )));
                    }
                    if !matches!(self.node(&body)?, Some(hclito::ast::Node::Block(_))) {
                        return Err(err(format!(
                            "hcl.edit: nothing at {shown} (a top-level block is not created by a \
                             write; add it with c:insert_item)"
                        )));
                    }
                    let layout = self.layout.clone();
                    self.doc
                        .insert_item(
                            &segs(&body),
                            &format!("{} {{\n}}", sel.head()),
                            None,
                            &layout,
                        )
                        .map_err(|e| edit_err(e, &self.doc, &body))?;
                }
                Err(Fail::Ambiguous(m) | Fail::Bad(m)) => {
                    return Err(err(format!("hcl.edit: {m}")));
                }
            }
        }
        Err(err("hcl.edit: a path kept creating blocks (an ito bug)"))
    }

    fn node(&self, path: &[SegBuf]) -> Result<Option<hclito::ast::Node>> {
        hclito::ast::get_with(self.doc.tree(), &segs(path), self.read.pick)
            .map_err(|e| key_err(e, &self.doc))
    }

    fn rename(&mut self, p: &[P], new: LuaValue) -> Result<Option<Vec<P>>> {
        let block = match self.node(p)? {
            Some(hclito::ast::Node::Block(b)) => Some(b),
            _ => None,
        };
        match (block, new) {
            (None, LuaValue::String(s)) => {
                let new = s.to_str()?.to_string();
                self.doc
                    .rename_key(&segs(p), &new)
                    .map_err(|e| edit_err(e, &self.doc, p))
                    .map(|()| None)
            }
            (Some(_), LuaValue::String(_)) => Err(err(format!(
                "hcl.edit: rename_key: {} is a block; give its new type and labels as a list \
                 ({{\"type\", \"label\", ...}}; {{\"type\"}} drops the labels)",
                self.show(p)
            ))),
            (None, LuaValue::Table(_)) => Err(err(format!(
                "hcl.edit: rename_key: {} is not a block; a list names a block's type and labels, \
                 an attribute or key takes a string",
                self.show(p)
            ))),
            (Some(b), LuaValue::Table(t)) => {
                let mut words = Vec::new();
                for (i, v) in t.sequence_values::<LuaValue>().enumerate() {
                    match v? {
                        LuaValue::String(s) => words.push(s.to_str()?.to_string()),
                        other => {
                            return Err(err(format!(
                                "hcl.edit: rename_key: element {} of the new name is {}, not a string",
                                i + 1,
                                type_name(&other)
                            )));
                        }
                    }
                }
                let Some((ty, labels)) = words.split_first() else {
                    return Err(err(
                        "hcl.edit: rename_key: the new name of a block needs at least its type",
                    ));
                };
                if !hclito::quoting::is_identifier(ty) {
                    return Err(err(format!(
                        "hcl.edit: rename_key: {ty:?} is not an identifier, so it cannot be a block type"
                    )));
                }

                let parent: Vec<P> = match p.last() {
                    Some(SegBuf::Index(_)) => p[..p.len() - 1].to_vec(),
                    _ => p[..p.len() - 1 - b.labels().count()].to_vec(),
                };
                let body_items = |doc: &Document| -> Option<Vec<hclito::ast::Item>> {
                    let node = hclito::ast::get_with(doc.tree(), &segs(&parent), self.read.pick)
                        .ok()??;
                    let body = match node {
                        hclito::ast::Node::Body(b) => Some(b),
                        hclito::ast::Node::Block(b) => b.body(),
                        _ => None,
                    }?;
                    Some(body.items().collect())
                };
                let pos = body_items(&self.doc).and_then(|items| {
                    items.iter().position(|i| match i {
                        hclito::ast::Item::Block(x) => x.range() == b.range(),
                        _ => false,
                    })
                });
                let start = b.range().start;
                let end = b
                    .labels()
                    .last()
                    .map(|l| l.range().end)
                    .unwrap_or(start + b.ident().len());
                let mut text = ty.clone();
                for l in labels {
                    text.push(' ');
                    text.push_str(&hclito::quoting::quote_string(l));
                }
                self.doc
                    .apply(vec![hclito::edit::TextEdit { start, end, text }])
                    .map_err(|e| edit_err(e, &self.doc, p))?;
                let to = pos.and_then(|pos| match body_items(&self.doc)?.into_iter().nth(pos)? {
                    hclito::ast::Item::Block(nb) => Some(paths::block_flat(
                        &self.doc,
                        self.read.pick,
                        &parent,
                        pos,
                        &nb,
                    )),
                    _ => None,
                });
                Ok(to)
            }
            (_, LuaValue::Nil) => Err(err("hcl.edit: rename_key: the new key is missing")),
            (_, other) => Err(err(format!(
                "hcl.edit: rename_key: the new key must be a string (for a block, a list of its \
                 type and labels), got {}",
                type_name(&other)
            ))),
        }
    }

    fn through_expression(&self, path: &[SegBuf]) -> Option<String> {
        use hclito::ast::{Expr, Node};
        if !matches!(self.node(path), Ok(None)) {
            return None;
        }
        for split in (1..path.len()).rev() {
            let at = &path[..split];
            let expr = match self.node(at) {
                Ok(Some(Node::Attribute(a))) => a.value().and_then(|v| v.parse().expr()),
                Ok(Some(Node::ObjectItem(i))) => i.value(),
                Ok(Some(Node::Expr(e))) => Some(e),
                Ok(Some(_)) => return None,
                _ => continue,
            };
            let mut e = expr?;
            while let Expr::Paren(p) = &e {
                e = p.inner()?;
            }
            let what = match &e {
                Expr::Tuple(_) | Expr::Object(_) => return None,
                Expr::Call(c) => format!("a call to `{}`", c.name()),
                Expr::String(_) | Expr::Heredoc(_) => "a string".to_string(),
                Expr::Literal(_) => "a literal".to_string(),
                _ => "an expression".to_string(),
            };
            return Some(format!(
                "; {} is {what}, not a list or an object, so nothing inside it is addressable \
                 (read its text with `c:get_raw({})`)",
                self.show(at),
                paths::lua_source(&self.doc, self.read.pick, at)
            ));
        }
        None
    }

    fn labels(&self, path: &[SegBuf]) -> Result<Option<Vec<String>>> {
        let Some(hclito::ast::Node::Block(b)) = self.node(path)? else {
            return Ok(None);
        };
        Ok(Some(
            b.labels()
                .map(|l| match hclito::value::label_text(&l) {
                    Ok(Some(t)) => t,
                    _ => l.text().to_string(),
                })
                .collect(),
        ))
    }
}

type P = SegBuf;

fn segs(p: &[P]) -> Vec<Seg<'_>> {
    itocore::segs(p)
}

enum Located {
    At(Vec<P>),

    Missing(String, Option<String>),
}

fn steps_arg(lua: &Lua, v: &LuaValue) -> Result<Vec<Step>> {
    paths::parse(lua, v).map_err(|m| {
        err(format!(
            "hcl.edit: bad path ({m}); a path is an array of strings, integers >= 1 and block \
             steps {{type, label...}}"
        ))
    })
}

fn target(lua: &Lua, ud: &AnyUserData, v: &LuaValue) -> Result<(Vec<P>, Vec<Step>)> {
    let steps = steps_arg(lua, v)?;
    let base = views::absolute::<Core>(ud, "path", Vec::new())?;
    Ok((base, steps))
}

fn read_path(lua: &Lua, ud: &AnyUserData, v: LuaValue) -> Result<Option<Vec<P>>> {
    let (base, steps) = target(lua, ud, &v)?;
    match peek(ud, |c| c.locate(&base, &steps))? {
        Located::At(p) => Ok(Some(p)),
        Located::Missing(shown, Some(hint)) => {
            Err(err(format!("hcl.edit: nothing at {shown}{hint}")))
        }
        Located::Missing(_, None) => Ok(None),
    }
}

fn read_datum(lua: &Lua, ud: &AnyUserData, v: LuaValue) -> Result<Option<AnyUserData>> {
    match read_path(lua, ud, v)? {
        Some(p) => peek(ud, |c| c.get(lua, &p)),
        None => Ok(None),
    }
}

fn path_arg(lua: &Lua, ud: &AnyUserData, v: LuaValue) -> Result<Vec<P>> {
    let (base, steps) = target(lua, ud, &v)?;
    match peek(ud, |c| c.locate(&base, &steps))? {
        Located::At(p) => Ok(p),
        Located::Missing(shown, hint) => Err(err(format!(
            "hcl.edit: nothing at {shown}{}",
            hint.unwrap_or_default()
        ))),
    }
}

fn view_path(lua: &Lua, ud: &AnyUserData, _who: &str, v: &LuaValue) -> Result<Vec<P>> {
    path_arg(lua, ud, v.clone())
}

impl AsPiece for EditError {
    fn piece(&self) -> Option<Piece<'_>> {
        Some(match self {
            EditError::NotFound(x) => Piece::NotFound(x),
            EditError::IndexOutOfRange(x) => Piece::IndexOutOfRange(x),
            EditError::WrongKind(x) => Piece::WrongKind(x),
            EditError::AmbiguousKey(x) => fmtpath::ambiguous_piece(x),
            EditError::KeyExists(x) => Piece::KeyExists(x),
            EditError::UnsupportedKey(x) => Piece::UnsupportedKey(x),
            EditError::InvalidInput(x) => Piece::InvalidInput(x),
            EditError::Layout(hclito::LayoutError::TooWide(x)) => Piece::TooWide(x),
            EditError::Unrepresentable(x) => Piece::Unrepresentable(x),
            EditError::Comment(x) => Piece::Comment(x),
            EditError::Trivia(x) => Piece::Trivia(x),
            EditError::Internal(_) => Piece::Internal,
            _ => return None,
        })
    }
}

impl AsPiece for hclito::KeyError {
    fn piece(&self) -> Option<Piece<'_>> {
        use hclito::KeyError as K;
        Some(match self {
            K::NotFound(x) => Piece::NotFound(x),
            K::IndexOutOfRange(x) => Piece::IndexOutOfRange(x),
            K::WrongKind(x) => Piece::WrongKind(x),
            K::Ambiguous(x) => fmtpath::ambiguous_piece(x),
            K::Unsupported(x) => Piece::UnsupportedKey(x),
            K::InvalidPath(x) => Piece::InvalidInput(x),
            _ => return None,
        })
    }
}

fn unparsable(source: &hclito::ParseError) -> String {
    format!(
        "the path runs through a value that does not parse: {}",
        source.message
    )
}

fn edit_err(e: EditError, doc: &Document, at: &[SegBuf]) -> mlua::Error {
    edit_err_with(e, doc, at, Ctx::default())
}

fn edit_err_with(e: EditError, doc: &Document, at: &[SegBuf], extra: Ctx<'_>) -> mlua::Error {
    let cx = Ctx {
        text: Some(doc.text()),
        at: Some(at),
        ..extra
    };
    let msg = match &e {
        EditError::RemoveRoot => fmtpath::at("the document itself cannot be removed", at),
        EditError::UnparsableValue { source } => fmtpath::at(&unparsable(source), at),
        e => fmtpath::render_error(FMT, e, cx),
    };

    let pick = hclito::ast::Pick::Error;
    let msg = (1..=at.len())
        .rev()
        .map(|n| &at[..n])
        .find_map(|prefix| {
            let flat = fmtpath::render(prefix);
            msg.contains(&flat)
                .then(|| msg.replace(&flat, &paths::render(doc, pick, prefix)))
        })
        .unwrap_or(msg);
    err(format!("hcl.edit: {msg}"))
}

pub(super) fn key_message(e: &hclito::KeyError, doc: &Document) -> String {
    match e {
        hclito::KeyError::UnparsableValue { source } => unparsable(source),
        e => fmtpath::render_error(FMT, e, Ctx::doc(doc.text())),
    }
}

fn key_err(e: hclito::KeyError, doc: &Document) -> mlua::Error {
    err(format!("hcl.edit: {}", key_message(&e, doc)))
}

fn data_arg(lua: &Lua, v: &LuaValue) -> Result<(Hv, Fill)> {
    let data = codec::to_data_for(lua, v, "hcl")?;

    value::to_hcl(&data, "").map_err(|m| err(format!("hcl serialize error: {m}")))
}

fn fragment_arg(lua: &Lua, who: &str, v: &LuaValue) -> Result<Fragment> {
    match v {
        LuaValue::Nil => Err(err(format!(
            "hcl.edit: {who}: the value is missing (nil); to remove the item use c:remove, \
             to write null use the `null` sentinel"
        ))),
        _ => {
            let (hv, fill) = data_arg(lua, v)?;
            Ok(Fragment::Value(hv, fill))
        }
    }
}

fn peek<R>(this: &AnyUserData, f: impl FnOnce(&Core) -> Result<R>) -> Result<R> {
    views::read::<Core, _>(this, f)
}

impl Core {
    fn new(text: &str, opts: Option<LuaValue>) -> Result<HclCursor> {
        let o = Opts::read("hcl.edit", opts, READ_KEYS)?;
        let read = ReadOpts::new(&o);
        let doc = Document::parse_with(text, &read.parse).map_err(|e| {
            err(located(
                text,
                usize::from(e.offset),
                &format!("hcl.edit: {}", e.message),
            ))
        })?;
        Ok(View::root(Core {
            doc,
            read,
            layout: LayoutOptions::default(),
        }))
    }

    fn get(&self, lua: &Lua, p: &[P]) -> Result<Option<AnyUserData>> {
        use hclito::ast::Node;
        let what = match self.node(p) {
            Ok(Some(Node::Body(_))) => Some("the document"),
            Ok(Some(Node::Block(_))) => Some("a block"),
            _ => None,
        };
        if let Some(what) = what {
            let at = if p.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.show(p))
            };
            return Err(err(format!(
                "hcl.edit: get: {what}{at} is not a value; `get` reads attribute values. \
                 List a body with `c:items(path)` or `c:select(path)`, \
                 or read the whole document with `hcl.parse`"
            )));
        }
        if let Some(hint) = self.through_expression(p) {
            return Err(err(format!(
                "hcl.edit: get: nothing at {}{hint}",
                self.show(p)
            )));
        }
        let s = segs(p);
        let found = decode_doc_split(
            "hcl.edit",
            &self.doc,
            Some(&s),
            &self.read,
            value::Read::Plain,
        )?;
        let cx = Rc::new(Cx {
            origin: datum::Fmt::Hcl,
            who: "hcl.edit".to_string(),
            conv: codec::Conv {
                big: crate::scripting::bignum::Big::Raw,
                ..Default::default()
            },
        });
        let at = if p.is_empty() {
            String::new()
        } else {
            self.show(p)
        };
        match found {
            Some(Ok(v)) => datum::make(lua, v, cx, &at).map(Some),

            Some(Err(u)) if u.expr => {
                let node = hclito::ast::get_with(self.doc.tree(), &s, self.read.pick)
                    .ok()
                    .flatten();
                match node.as_ref().and_then(super::expr::from_node) {
                    Some(Ok(e)) => datum::make(lua, super::expr::to_value(e), cx, &at).map(Some),
                    Some(Err((off, m))) => datum::refused_err(
                        lua,
                        err(located(self.doc.text(), off, &format!("hcl.edit: {m}"))),
                        cx,
                    )
                    .map(Some),
                    None => datum::refused_err(lua, u.error, cx).map(Some),
                }
            }
            Some(Err(u)) => datum::refused_err(lua, u.error, cx).map(Some),
            None => Ok(None),
        }
    }

    fn get_raw(&self, p: &[P]) -> Result<Option<String>> {
        use hclito::ast::Node;
        let s = segs(p);
        let node = match hclito::ast::get_with(self.doc.tree(), &s, self.read.pick) {
            Ok(n) => n,
            Err(e) => return Err(key_err(e, &self.doc)),
        };
        if node.is_none()
            && let Some(hint) = self.missing_hint(p)
        {
            return Err(err(format!(
                "hcl.edit: get_raw: nothing at {}{hint}",
                self.show(p)
            )));
        }
        let text = self.doc.text();
        Ok(node.map(|n| match &n {
            Node::Attribute(a) => a
                .value()
                .map(|v| v.text().trim_end().to_string())
                .unwrap_or_default(),
            Node::ObjectItem(i) => i
                .value()
                .map(|v| text[v.range()].to_string())
                .unwrap_or_default(),
            other => text[other.range()].to_string(),
        }))
    }

    fn has(&self, p: &[P]) -> Result<bool> {
        let s = segs(p);
        match hclito::ast::get_with(self.doc.tree(), &s, self.read.pick) {
            Ok(n) => Ok(n.is_some()),
            Err(hclito::KeyError::Ambiguous(_)) => Ok(true),
            Err(e) => Err(key_err(e, &self.doc)),
        }
    }

    fn move_to(&mut self, p: &[P], to: usize) -> Result<()> {
        let s = segs(p);
        let element = matches!(self.doc.get(&s), Ok(Some(hclito::ast::Node::Expr(_))));
        let r = if element {
            self.doc.move_element(&s, to, &self.layout)
        } else {
            self.doc.move_member(&s, to, &self.layout)
        };
        r.map_err(|e| edit_err(e, &self.doc, p))
    }

    fn sort(&mut self, p: &[P], order: Option<LuaValue>) -> Result<()> {
        let s = segs(p);
        let r = match cursor::order_arg(Core::WHO, order.as_ref())? {
            Order::Asc => self
                .doc
                .sort_members(&s, SortOrder::Ascending, &self.layout),
            Order::Desc => self
                .doc
                .sort_members(&s, SortOrder::Descending, &self.layout),
            Order::By(f) => return self.sort_by(p, f),
        };
        r.map_err(|e| edit_err(e, &self.doc, p))
    }

    fn sort_by(&mut self, p: &[P], f: &Function) -> Result<()> {
        let s = &segs(p)[..];
        let by = Comparator::new(|a: &str, b: &str| sort_less(f, a, b));

        let mut work = self.doc.clone();
        let layout = self.layout.clone();
        let r = work.sort_members_by(s, |a, b| by.cmp(a, b), &layout);
        by.finish(|| ())?;
        r.map_err(|e| edit_err(e, &self.doc, p))?;
        self.doc = work;
        Ok(())
    }

    fn insert(
        &mut self,
        p: &[P],
        key: LuaValue,
        at: Option<LuaValue>,
        what: Fragment,
    ) -> Result<()> {
        let s = segs(p);
        let at = cursor::opt_position(Core::WHO, "insert", "`at`", at)?;
        let l = &self.layout;
        let r = match (&key, &what) {
            (LuaValue::String(k), Fragment::Value(v, _)) => {
                self.doc.insert_member(&s, &k.to_str()?, v, at, l)
            }
            (LuaValue::String(k), Fragment::Raw(t)) => {
                self.doc.insert_member(&s, &k.to_str()?, t.as_str(), at, l)
            }
            (other, what) => {
                if at.is_some() {
                    return Err(err(
                        "hcl.edit: insert: `at` is only for a key; an element is placed by its position",
                    ));
                }
                let index = match other {
                    LuaValue::Nil => None,
                    v => match int_of(v) {
                        Some(n) => Some(cursor::position(Core::WHO, "insert", "the position", n)?),
                        None => {
                            return Err(err(
                                "hcl.edit: insert: expected a key (string) or a position (integer >= 1)",
                            ));
                        }
                    },
                };
                match what {
                    Fragment::Value(v, _) => self.doc.insert_element(&s, v, index, l),
                    Fragment::Raw(t) => self.doc.insert_element(&s, t.as_str(), index, l),
                }
            }
        };
        r.map_err(|e| edit_err_with(e, &self.doc, p, what.input()))?;
        match &what {
            Fragment::Value(_, fill) => self.fill(fill),
            Fragment::Raw(_) => Ok(()),
        }
    }
}

enum Fragment {
    Value(Hv, Fill),
    Raw(String),
}

impl Fragment {
    fn input(&self) -> Ctx<'_> {
        match self {
            Fragment::Raw(t) => Ctx::default().and_input(t),
            Fragment::Value(..) => Ctx::default(),
        }
    }
}

fn sort_less(f: &Function, a: &str, b: &str) -> Result<bool> {
    match f.call::<LuaValue>((a, b))? {
        LuaValue::Boolean(b) => Ok(b),
        LuaValue::Nil => Ok(false),
        other => Err(err(format!(
            "hcl.edit: sort: the comparator must return a boolean, got {}",
            type_name(&other)
        ))),
    }
}

impl UserData for HclCursor {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(mlua::MetaMethod::Type, "Cursor");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "c");
        cursor::register_reads::<Core, _>(methods);
        views::register::<Core, _>(methods, view_path);
        trivia::register::<Core, _>(methods);

        methods.add_function("has", |lua, (this, p): (AnyUserData, LuaValue)| {
            let (base, steps) = target(lua, &this, &p)?;
            peek(&this, |c| {
                match paths::resolve(&c.doc, c.read.pick, &base, &steps) {
                    Ok(Res::Found(p)) => c.has(&p),
                    Ok(Res::Missing { .. }) => Ok(false),
                    Err(Fail::Ambiguous(_)) => Ok(true),
                    Err(Fail::Bad(m)) if m.contains("names blocks") => {
                        let _ = m;
                        Ok(false)
                    }
                    Err(Fail::Bad(m)) => Err(err(format!("hcl.edit: {m}"))),
                }
            })
        });
        methods.add_function(
            "get_raw",
            |lua, (this, p): (AnyUserData, LuaValue)| match read_path(lua, &this, p)? {
                Some(p) => peek(&this, |c| c.get_raw(&p)),
                None => Ok(None),
            },
        );

        methods.add_function("labels", |lua, this: AnyUserData| {
            let base = views::absolute::<Core>(&this, "labels", Vec::new())?;
            let labels = peek(&this, |c| c.labels(&base))?;
            match labels {
                None => Ok(LuaValue::Nil),
                Some(l) => {
                    let t = lua.create_sequence_from(l)?;
                    t.set_metatable(Some(lua.array_metatable()))?;
                    Ok(LuaValue::Table(t))
                }
            }
        });

        methods.add_function("select", |lua, (this, p): (AnyUserData, LuaValue)| {
            let (base, steps) = target(lua, &this, &p)?;
            let found = peek(&this, |c| {
                paths::resolve_all(&c.doc, c.read.pick, &base, &steps)
                    .map_err(|m| err(format!("hcl.edit: select: {m}")))
            })?;
            views::view_list::<Core>(lua, &this, found)
        });
        methods.add_function(
            "set",
            |lua, (this, p, data): (AnyUserData, LuaValue, LuaValue)| {
                let (base, steps) = target(lua, &this, &p)?;
                let v = fragment_arg(lua, "set", &data)?;
                views::edit::<Core>(this, |c| {
                    c.writing(&base, &steps, |c, p| {
                        let s = segs(p);
                        let layout = c.layout.clone();
                        match &v {
                            Fragment::Value(v, _) => c.doc.set(&s, v, &layout),
                            Fragment::Raw(t) => c.doc.set(&s, t.as_str(), &layout),
                        }
                        .map_err(|e| edit_err_with(e, &c.doc, p, v.input()))?;
                        match &v {
                            Fragment::Value(_, fill) => c.fill(fill),
                            Fragment::Raw(_) => Ok(()),
                        }
                    })
                })
            },
        );
        methods.add_function(
            "set_raw",
            |lua, (this, p, text): (AnyUserData, LuaValue, LuaValue)| {
                let (base, steps) = target(lua, &this, &p)?;
                let text = codec::string_arg("hcl.edit", "set_raw", "the text", text)?;
                views::edit::<Core>(this, |c| {
                    c.writing(&base, &steps, |c, p| {
                        let s = segs(p);
                        let layout = c.layout.clone();
                        c.doc.set(&s, text.as_str(), &layout).map_err(|e| {
                            edit_err_with(e, &c.doc, p, Ctx::default().and_input(&text))
                        })
                    })
                })
            },
        );
        methods.add_function(
            "insert",
            |lua,
             (this, p, key, data, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<LuaValue>,
            )| {
                let (base, steps) = target(lua, &this, &p)?;
                let v = fragment_arg(lua, "insert", &data)?;
                views::edit::<Core>(this, |c| {
                    c.writing(&base, &steps, |c, p| c.insert(p, key, at, v))
                })
            },
        );
        methods.add_function(
            "insert_raw",
            |lua,
             (this, p, key, text, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<LuaValue>,
            )| {
                let (base, steps) = target(lua, &this, &p)?;
                let text = codec::string_arg("hcl.edit", "insert_raw", "the text", text)?;
                views::edit::<Core>(this, |c| {
                    c.writing(&base, &steps, |c, p| {
                        c.insert(p, key, at, Fragment::Raw(text))
                    })
                })
            },
        );
        methods.add_function(
            "insert_item",
            |lua, (this, p, item, at): (AnyUserData, LuaValue, LuaValue, Option<LuaValue>)| {
                let (base, steps) = target(lua, &this, &p)?;
                let at = cursor::opt_position(Core::WHO, "insert_item", "`at`", at)?;
                views::edit::<Core>(this, |c| {
                    c.writing(&base, &steps, |c, p| {
                        let text = match item_text(&item, c.layout.clone()) {
                            Some(r) => r?,
                            None => match &item {
                                LuaValue::String(s) => s.to_str()?.to_string(),
                                other => {
                                    return Err(err(format!(
                                        "hcl.edit: insert_item: expected text or a builder, got {}",
                                        type_name(other)
                                    )));
                                }
                            },
                        };
                        let s = segs(p);
                        let layout = c.layout.clone();
                        c.doc.insert_item(&s, &text, at, &layout).map_err(|e| {
                            edit_err_with(e, &c.doc, p, Ctx::default().and_input(&text))
                        })
                    })
                })
            },
        );
        methods.add_function(
            "remove",
            |lua, (this, p, opts): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let o = trivia::remove_options("hcl.edit: remove", opts)?;
                let p = path_arg(lua, &this, p)?;
                views::edit::<Core>(this, |c| {
                    let s = segs(&p);
                    c.doc
                        .remove_with(&s, &o)
                        .map_err(|e| edit_err(e, &c.doc, &p))
                })
            },
        );
        methods.add_function(
            "rename_key",
            |lua, (this, p, new): (AnyUserData, LuaValue, LuaValue)| {
                let p = path_arg(lua, &this, p)?;
                let base = views::absolute::<Core>(&this, "rename_key", Vec::new())?;
                let moved = RefCell::new(None);
                let this = views::edit::<Core>(this, |c| {
                    *moved.borrow_mut() = c.rename(&p, new)?;
                    Ok(())
                })?;

                if let Some(to) = moved.into_inner()
                    && base == p
                {
                    views::rebase::<Core>(&this, to)?;
                }
                Ok(this)
            },
        );
        methods.add_function(
            "move",
            |lua, (this, p, to): (AnyUserData, LuaValue, LuaValue)| {
                let p = path_arg(lua, &this, p)?;
                let to = cursor::move_target(Core::WHO, to)?;
                views::edit::<Core>(this, |c| c.move_to(&p, to))
            },
        );
        methods.add_function(
            "sort",
            |lua, (this, p, order): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let p = path_arg(lua, &this, p)?;
                views::edit::<Core>(this, |c| c.sort(&p, order))
            },
        );
        methods.add_function(
            "layout",
            |_, (this, opts): (AnyUserData, Option<LuaValue>)| {
                let o = Opts::read("hcl.edit: layout", opts, LAYOUT_KEYS)?;
                let l = layout_of(&o);
                l.check()
                    .map_err(|e| err(format!("hcl.edit: layout: {}", super::layout_message(&e))))?;
                views::edit::<Core>(this, |c| {
                    c.layout = l;
                    Ok(())
                })
            },
        );
    }
}

impl TriviaCore for Core {
    type Path = Vec<P>;
    const GAPS: &'static [Gap] = &Gap::ALL;
    const SLOTS: &'static [CommentSlot] = &CommentSlot::ALL;

    fn read_path(
        lua: &Lua,
        ud: &AnyUserData,
        _method: &str,
        v: &LuaValue,
    ) -> Result<Option<Vec<P>>> {
        read_path(lua, ud, v.clone())
    }

    fn write_path(lua: &Lua, ud: &AnyUserData, _method: &str, v: &LuaValue) -> Result<Vec<P>> {
        path_arg(lua, ud, v.clone())
    }

    fn gap(&self, p: &Vec<P>, gap: Gap) -> Result<Option<Vec<String>>> {
        let s = segs(p);
        let read = match gap {
            Gap::Before => self.doc.trivia_before(&s),
            Gap::After => self.doc.trivia_after(&s),
            Gap::Inside => self.doc.trivia_inside(&s),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        };

        match read {
            Err(e) if e.is_not_found() => Ok(None),
            other => other.map_err(|e| key_err(e, &self.doc)),
        }
    }

    fn set_gap(&mut self, p: &Vec<P>, gap: Gap, lines: &[String]) -> Result<()> {
        let s = segs(p);
        match gap {
            Gap::Before => self.doc.set_trivia_before(&s, lines),
            Gap::After => self.doc.set_trivia_after(&s, lines),
            Gap::Inside => self.doc.set_trivia_inside(&s, lines),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        }
        .map_err(|e| edit_err(e, &self.doc, p))
    }

    fn comment(&self, p: &Vec<P>, slot: CommentSlot) -> Result<Option<String>> {
        let s = segs(p);
        let tree = self.doc.tree();
        let read = match slot {
            CommentSlot::Leading => hclito::ast::leading_comment(tree, &s),
            CommentSlot::Trailing => hclito::ast::trailing_comment(tree, &s),
            CommentSlot::Key => hclito::ast::key_comment(tree, &s),
        };

        match read {
            Err(e) if e.is_not_found() => Ok(None),
            other => other.map_err(|e| key_err(e, &self.doc)),
        }
    }

    fn write_comment(&mut self, p: &Vec<P>, slot: CommentSlot, text: Option<&str>) -> Result<()> {
        let s = segs(p);
        let r = match (slot, text) {
            (CommentSlot::Leading, Some(t)) => self.doc.set_leading_comment(&s, t),
            (CommentSlot::Leading, None) => self.doc.remove_leading_comment(&s),
            (CommentSlot::Trailing, Some(t)) => self.doc.set_trailing_comment(&s, t),
            (CommentSlot::Trailing, None) => self.doc.remove_trailing_comment(&s),
            (CommentSlot::Key, Some(t)) => self.doc.set_key_comment(&s, t),
            (CommentSlot::Key, None) => self.doc.remove_key_comment(&s),
        };
        r.map_err(|e| edit_err_with(e, &self.doc, p, Ctx::default().and_removing(text.is_none())))
    }
}

pub fn register(lua: &Lua, module: &Table) -> Result<()> {
    module.set(
        "edit",
        lua.function("hcl.edit", |_, (text, opts): (String, Option<LuaValue>)| {
            Core::new(&text, opts)
        })?,
    )?;
    Ok(())
}
