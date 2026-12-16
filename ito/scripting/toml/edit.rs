use crate::scripting::args::Methods;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, UserData, UserDataMethods, Value as LuaValue};
use tomlito::edit::{self, SortOrder, TableStyle};
use tomlito::{
    DecodeOptions, EditError, LayoutOptions, Seg, SegBuf, SyntaxTree, Value as TomlValue,
};

use super::{codec, hints, layout_edit, located, value};
use crate::scripting::cursor::{self, Comparator, Order, ReadCore};
use crate::scripting::datum::{self, Cx};
use crate::scripting::fmtpath::{self, AsPiece, Ctx, Piece};
use crate::scripting::opts::int_of;
use crate::scripting::select;
use crate::scripting::trivia::{self, CommentSlot, Gap, TriviaCore};
use crate::scripting::views::{self, View, ViewCore};
use tomlito::Children;

const FMT: fmtpath::Format = fmtpath::Format::Toml;

const WHO: &str = "toml.edit";

pub type Cursor = View<Edit>;

impl select::Fields for Edit {
    fn field(&self, element: &[SegBuf], name: &str) -> select::Field {
        let mut p = element.to_vec();
        p.push(select::key(name));
        let Ok(doc) = self.decoded() else {
            return select::Field::Other;
        };
        match doc.get_path(&segs(&p)) {
            None => select::Field::Absent,
            Some(v) => select::Field::Value(value::from_toml(v)),
        }
    }
}

fn read_datum(lua: &Lua, ud: &AnyUserData, path: &LuaValue) -> mlua::Result<Option<AnyUserData>> {
    let Some(path) = read_opt(lua, ud, "get", path)? else {
        return Ok(None);
    };
    views::read::<Edit, _>(ud, |e| {
        let doc = e.decoded()?;
        let Some(v) = doc.get_path(&segs(&path)) else {
            return Ok(None);
        };
        let at = if path.is_empty() {
            String::new()
        } else {
            fmtpath::render(&path)
        };
        let cx = Rc::new(Cx {
            origin: datum::Fmt::Toml,
            who: WHO.to_string(),
            conv: codec::Conv {
                big: e.big,
                ..Default::default()
            },
        });
        datum::make(lua, value::from_toml(v), cx, &at).map(Some)
    })
}

fn read_opt(
    lua: &Lua,
    ud: &AnyUserData,
    method: &str,
    t: &LuaValue,
) -> mlua::Result<Option<Vec<SegBuf>>> {
    let Some(path) = cursor::read_path::<Edit>(lua, ud, method, t)? else {
        return Ok(None);
    };
    for seg in &path {
        if let SegBuf::Key(k) = seg {
            k.as_key().require_string("TOML").map_err(|e| {
                err(fmtpath::message(
                    FMT,
                    Piece::UnsupportedKey(&e),
                    Ctx::default(),
                ))
            })?;
        }
    }
    Ok(Some(path))
}

impl ViewCore for Edit {
    const WHO: &'static str = WHO;
    const FMT: fmtpath::Format = FMT;

    fn children(&self, path: &[SegBuf]) -> mlua::Result<Children> {
        tomlito::ast::children(&self.tree, &segs(path)).map_err(|e| key_error(e, &self.tree, path))
    }
}

impl ReadCore for Edit {
    fn emit(&self) -> String {
        self.tree.emit()
    }

    fn read_datum(
        lua: &Lua,
        ud: &AnyUserData,
        path: &LuaValue,
    ) -> mlua::Result<Option<AnyUserData>> {
        read_datum(lua, ud, path)
    }
}

pub struct Edit {
    tree: SyntaxTree,
    decode: DecodeOptions,
    big: crate::scripting::bignum::Big,
    layout: LayoutOptions,
}

impl Edit {
    pub fn new(
        tree: SyntaxTree,
        decode: DecodeOptions,
        big: crate::scripting::bignum::Big,
    ) -> Self {
        Edit {
            tree,
            decode,
            big,
            layout: LayoutOptions::default(),
        }
    }

    fn decoded(&self) -> mlua::Result<TomlValue> {
        TomlValue::from_tree_with(&self.tree, &self.decode).map_err(|e| {
            let text = self.tree.emit();
            located(WHO, &text, e.offset, &e.message)
        })
    }
}

fn err(msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("{WHO}: {msg}"))
}

fn less(who: &str, f: &mlua::Function, a: &str, b: &str) -> mlua::Result<bool> {
    match f.call::<LuaValue>((a, b))? {
        LuaValue::Boolean(b) => Ok(b),
        LuaValue::Nil => Ok(false),
        other => Err(mlua::Error::runtime(format!(
            "{who}: sort: the comparator must return a boolean, got {}",
            other.type_name()
        ))),
    }
}

fn path_arg(lua: &Lua, ud: &AnyUserData, method: &str, t: &LuaValue) -> mlua::Result<Vec<SegBuf>> {
    select::path::<Edit>(lua, ud, method, t)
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
            EditError::Layout(tomlito::LayoutError::TooWide(x)) => Piece::TooWide(x),
            EditError::Unrepresentable(x) => Piece::Unrepresentable(x),
            EditError::Comment(x) => Piece::Comment(x),
            EditError::Trivia(x) => Piece::Trivia(x),
            EditError::Internal(_) => Piece::Internal,
            _ => return None,
        })
    }
}

impl AsPiece for tomlito::ast::KeyError {
    fn piece(&self) -> Option<Piece<'_>> {
        use tomlito::ast::KeyError as K;
        Some(match self {
            K::NotFound(x) => Piece::NotFound(x),
            K::IndexOutOfRange(x) => Piece::IndexOutOfRange(x),
            K::WrongKind(x) => Piece::WrongKind(x),
            K::Ambiguous(x) => fmtpath::ambiguous_piece(x),
            K::UnsupportedKey(x) => Piece::UnsupportedKey(x),
            K::InvalidPath(x) => Piece::InvalidInput(x),
            _ => return None,
        })
    }
}

fn edit_err(e: EditError, tree: &SyntaxTree, at: &[SegBuf]) -> mlua::Error {
    edit_err_with(e, tree, at, Ctx::default())
}

fn edit_err_with(e: EditError, tree: &SyntaxTree, at: &[SegBuf], extra: Ctx<'_>) -> mlua::Error {
    let text = tree.emit();
    let cx = Ctx {
        text: Some(&text),
        at: Some(at),
        ..extra
    };
    let msg = match &e {
        EditError::RemoveRoot => fmtpath::at("the document cannot be removed", at),
        e => fmtpath::render_error(FMT, e, cx),
    };
    err(msg)
}

fn check_parent(e: &mut Edit, path: &[SegBuf]) -> mlua::Result<()> {
    let Some((_, parent)) = path.split_last() else {
        return Ok(());
    };
    let doc = e.decoded()?;
    for n in 1..=parent.len() {
        let prefix = &path[..n];
        if doc.get_path(&segs(prefix)).is_some() {
            continue;
        }
        let above = doc.get_path(&segs(&path[..n - 1]));

        if n == 1 || above.is_some_and(|v| v.is_table() || v.is_array()) {
            return Err(edit_err(
                EditError::NotFound(tomlito::NotFound::new(prefix.to_vec())),
                &e.tree,
                path,
            ));
        }
        break;
    }
    Ok(())
}

fn segs(path: &[SegBuf]) -> Vec<Seg<'_>> {
    tomlito::path::segs(path)
}

fn pos_arg(what: &str, v: &LuaValue) -> mlua::Result<usize> {
    int_of(v)
        .filter(|n| *n >= 1)
        .map(|n| n as usize - 1)
        .ok_or_else(|| err(format!("bad {what} (expected an integer >= 1)")))
}

struct Data {
    plain: TomlValue,
    hinted: Option<crate::scripting::value::Value>,
}

fn data_arg(lua: &Lua, v: &LuaValue) -> mlua::Result<Data> {
    let data = codec::to_data_for(lua, v, "toml")?;
    let plain = value::to_toml(&data).map_err(mlua::Error::runtime)?;
    let hinted = hints::has_hints(&data).then_some(data);
    Ok(Data { plain, hinted })
}

enum How<'a> {
    Set,
    Member(&'a str, Option<usize>),
    Element(Option<usize>),
}

enum Frag<'a> {
    Value(&'a TomlValue),
    Text(&'a str),
}

impl Edit {
    fn text_style(&self) -> hints::TextStyle<'static> {
        let newline = match self.layout.newline {
            Some(tomlito::Newline::CrLf) => "\r\n",
            Some(_) => "\n",
            None => {
                let text = self.tree.emit();
                match text.find('\n') {
                    Some(i) if i > 0 && text.as_bytes()[i - 1] == b'\r' => "\r\n",
                    _ => "\n",
                }
            }
        };
        hints::TextStyle {
            newline,
            indent: self.layout.indent.unwrap_or(0),
        }
    }

    fn first_write(&mut self, frag: Frag<'_>, how: &How<'_>, path: &[SegBuf]) -> mlua::Result<()> {
        let p = segs(path);
        let layout = &self.layout;
        let r = match (frag, how) {
            (Frag::Value(v), How::Set) => edit::set(&mut self.tree, &p, v, layout),
            (Frag::Text(t), How::Set) => edit::set(&mut self.tree, &p, t, layout),
            (Frag::Value(v), How::Member(k, at)) => {
                edit::insert_member(&mut self.tree, &p, k, v, *at, layout)
            }
            (Frag::Text(t), How::Member(k, at)) => {
                edit::insert_member(&mut self.tree, &p, k, t, *at, layout)
            }
            (Frag::Value(v), How::Element(at)) => {
                edit::insert_element(&mut self.tree, &p, v, *at, layout)
            }
            (Frag::Text(t), How::Element(at)) => {
                edit::insert_element(&mut self.tree, &p, t, *at, layout)
            }
        };
        r.map_err(|x| edit_err(x, &self.tree, path))
    }

    fn write(&mut self, data: &Data, how: How<'_>, path: &[SegBuf]) -> mlua::Result<()> {
        let Some(hinted) = &data.hinted else {
            return self.first_write(Frag::Value(&data.plain), &how, path);
        };
        let plan = hints::plan(hinted, self.text_style()).map_err(mlua::Error::runtime)?;
        let backup = self.tree.clone();
        let r = self.write_plan(&plan, &how, path);
        if r.is_err() {
            self.tree = backup;
        }
        r
    }

    fn write_plan(
        &mut self,
        plan: &hints::Plan,
        how: &How<'_>,
        path: &[SegBuf],
    ) -> mlua::Result<()> {
        let landing: Vec<SegBuf> = match how {
            How::Set => path.to_vec(),
            How::Member(k, _) => {
                let mut p = path.to_vec();
                p.push(SegBuf::Key(tomlito::KeyBuf::String((*k).to_string())));
                p
            }
            How::Element(at) => {
                let n = match at {
                    Some(i) => *i,
                    None => match self.decoded()?.get_path(&segs(path)) {
                        Some(TomlValue::Array(a)) => a.len(),
                        _ => 0,
                    },
                };
                let mut p = path.to_vec();
                p.push(SegBuf::Index(n));
                p
            }
        };
        match &plan.first {
            hints::First::Value(v) => self.first_write(Frag::Value(v), how, path)?,
            hints::First::Text(t) => self.first_write(Frag::Text(t), how, path)?,
        }
        let abs = |rel: &[SegBuf]| -> Vec<SegBuf> {
            let mut p = landing.clone();
            p.extend_from_slice(rel);
            p
        };
        for f in &plan.fixups {
            let at = abs(&f.at);
            edit::set(&mut self.tree, &segs(&at), f.text.as_str(), &self.layout)
                .map_err(|x| edit_err(x, &self.tree, &at))?;
        }
        if plan.checks.is_empty() {
            return Ok(());
        }

        let doc = self.decoded().ok();
        for c in &plan.checks {
            let at = abs(&c.at);
            let shown = fmtpath::render(&at);
            let node = tomlito::ast::get(&self.tree, &segs(&at)).ok().flatten();
            let inline = matches!(node, Some(tomlito::ast::Node::InlineTable(_)));
            let problem = match &c.want {
                hints::Want::Inline if !inline => Some(
                    "the document writes a table there as a section (an element of an array of \
                     tables always is), not inline",
                ),
                hints::Want::Header if inline => {
                    Some("the place is inside an inline table, which holds no [header] sections")
                }
                hints::Want::Value(w) => match doc.as_ref().map(|d| d.get_path(&segs(&at))) {
                    Some(Some(got)) if got != w => {
                        Some("what the document holds there is not the value that was written")
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(why) = problem {
                return Err(err(format!(
                    "{shown}: {}() cannot be honoured: {why}",
                    c.asked
                )));
            }
        }
        Ok(())
    }
}

enum Slot {
    Key(String),
    Index(usize),
    Append,
}

fn slot_arg(v: &LuaValue, at: &Option<LuaValue>) -> mlua::Result<(Slot, Option<usize>)> {
    let at = match at {
        None | Some(LuaValue::Nil) => None,
        Some(v) => Some(pos_arg("position `at`", v)?),
    };
    match v {
        LuaValue::String(s) => {
            let key = s.to_str().map_err(|_| err("key is not valid UTF-8"))?;
            Ok((Slot::Key(key.to_string()), at))
        }
        LuaValue::Nil => match at {
            None => Ok((Slot::Append, None)),
            Some(_) => Err(err("`at` is only for inserting a key")),
        },
        v => {
            if at.is_some() {
                return Err(err("`at` is only for inserting a key"));
            }
            Ok((Slot::Index(pos_arg("array position", v)?), None))
        }
    }
}

fn key_error(
    x: tomlito::ast::KeyError,
    tree: &tomlito::SyntaxTree,
    path: &[SegBuf],
) -> mlua::Error {
    let text = tree.emit();
    err(fmtpath::render_error(FMT, &x, Ctx::at(path).and_doc(&text)))
}

impl TriviaCore for Edit {
    type Path = Vec<SegBuf>;
    const GAPS: &'static [Gap] = &Gap::ALL;

    const SLOTS: &'static [CommentSlot] = &[CommentSlot::Leading, CommentSlot::Trailing];

    fn read_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Option<Vec<SegBuf>>> {
        path_arg(lua, ud, method, v).map(Some)
    }

    fn write_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Vec<SegBuf>> {
        path_arg(lua, ud, method, v)
    }

    fn gap(&self, path: &Vec<SegBuf>, gap: Gap) -> mlua::Result<Option<Vec<String>>> {
        let s = segs(path);
        let read = match gap {
            Gap::Before => tomlito::ast::trivia_before(&self.tree, &s),
            Gap::After => tomlito::ast::trivia_after(&self.tree, &s),
            Gap::Inside => tomlito::ast::trivia_inside(&self.tree, &s),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        };
        match read {
            Err(x) if x.is_not_found() => Ok(None),
            other => other.map_err(|x| key_error(x, &self.tree, path)),
        }
    }

    fn set_gap(&mut self, path: &Vec<SegBuf>, gap: Gap, lines: &[String]) -> mlua::Result<()> {
        let s = segs(path);
        match gap {
            Gap::Before => edit::set_trivia_before(&mut self.tree, &s, lines),
            Gap::After => edit::set_trivia_after(&mut self.tree, &s, lines),
            Gap::Inside => edit::set_trivia_inside(&mut self.tree, &s, lines),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        }
        .map_err(|x| edit_err(x, &self.tree, path))
    }

    fn comment(&self, path: &Vec<SegBuf>, slot: CommentSlot) -> mlua::Result<Option<String>> {
        let s = segs(path);
        let read = match slot {
            CommentSlot::Leading => tomlito::ast::leading_comment(&self.tree, &s),
            CommentSlot::Trailing => tomlito::ast::trailing_comment(&self.tree, &s),
            CommentSlot::Key => unreachable!("toml has no key comments"),
        };
        match read {
            Err(x) if x.is_not_found() => Ok(None),
            other => other.map_err(|x| key_error(x, &self.tree, path)),
        }
    }

    fn write_comment(
        &mut self,
        path: &Vec<SegBuf>,
        slot: CommentSlot,
        text: Option<&str>,
    ) -> mlua::Result<()> {
        let s = segs(path);
        let r = match (slot, text) {
            (CommentSlot::Leading, Some(t)) => edit::set_leading_comment(&mut self.tree, &s, t),
            (CommentSlot::Leading, None) => edit::remove_leading_comment(&mut self.tree, &s),
            (CommentSlot::Trailing, Some(t)) => edit::set_trailing_comment(&mut self.tree, &s, t),
            (CommentSlot::Trailing, None) => edit::remove_trailing_comment(&mut self.tree, &s),
            (CommentSlot::Key, _) => unreachable!("toml has no key comments"),
        };
        r.map_err(|x| {
            edit_err_with(
                x,
                &self.tree,
                path,
                Ctx::default().and_removing(text.is_none()),
            )
        })
    }
}

impl UserData for Cursor {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(mlua::MetaMethod::Type, "Cursor");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "c");
        cursor::register_reads::<Edit, _>(methods);
        views::register::<Edit, _>(methods, select::place::<Edit>);
        select::register::<Edit, _>(methods);
        trivia::register::<Edit, _>(methods);

        methods.add_function("get_raw", |lua, (ud, path): (AnyUserData, LuaValue)| {
            let Some(path) = read_opt(lua, &ud, "get_raw", &path)? else {
                return Ok(None);
            };
            views::read::<Edit, _>(&ud, |e| {
                match tomlito::ast::get(&e.tree, &segs(&path)) {
                    Ok(Some(n)) => {
                        return Ok(Some(tomlito::ast::AstNode::syntax(&n).text().to_string()));
                    }
                    Ok(None) => {}
                    Err(x) => return Err(err(x)),
                }
                if e.decoded()?.get_path(&segs(&path)).is_some() {
                    return Err(err(format!(
                        "get_raw: {} is a table that is not written in one place (a section or \
                         dotted keys); read its entries",
                        fmtpath::render(&path)
                    )));
                }
                Ok(None)
            })
        });

        methods.add_function("has", |lua, (ud, path): (AnyUserData, LuaValue)| {
            cursor::has_path::<Edit>(lua, &ud, &path, |e, path| {
                Ok(e.decoded()?.get_path(&segs(path)).is_some())
            })
        });

        methods.add_function(
            "set",
            |lua, (ud, path, data): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "set", &path)?;
                codec::check_not_nil("toml.edit", "set", &data, false)?;
                let v = data_arg(lua, &data)?;
                views::edit::<Edit>(ud, |e| {
                    check_parent(e, &path)?;
                    e.write(&v, How::Set, &path)
                })
            },
        );

        methods.add_function(
            "set_raw",
            |lua, (ud, path, text): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "set_raw", &path)?;
                let text = codec::string_arg("toml.edit", "set_raw", "the text", text)?;
                views::edit::<Edit>(ud, |e| {
                    check_parent(e, &path)?;
                    edit::set(&mut e.tree, &segs(&path), text.as_str(), &e.layout).map_err(|x| {
                        edit_err_with(x, &e.tree, &path, Ctx::default().and_input(&text))
                    })
                })
            },
        );

        methods.add_function(
            "insert",
            |lua,
             (ud, path, slot, data, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<LuaValue>,
            )| {
                let path = path_arg(lua, &ud, "insert", &path)?;
                let (slot, at) = slot_arg(&slot, &at)?;
                codec::check_not_nil("toml.edit", "insert", &data, false)?;
                let v = data_arg(lua, &data)?;
                views::edit::<Edit>(ud, |e| match &slot {
                    Slot::Key(k) => e.write(&v, How::Member(k, at), &path),
                    Slot::Index(i) => e.write(&v, How::Element(Some(*i)), &path),
                    Slot::Append => e.write(&v, How::Element(None), &path),
                })
            },
        );

        methods.add_function(
            "insert_raw",
            |lua,
             (ud, path, slot, text, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<LuaValue>,
            )| {
                let path = path_arg(lua, &ud, "insert_raw", &path)?;
                let text = codec::string_arg("toml.edit", "insert_raw", "the text", text)?;
                let (slot, at) = slot_arg(&slot, &at)?;
                views::edit::<Edit>(ud, |e| {
                    let r = match slot {
                        Slot::Key(k) => edit::insert_member(
                            &mut e.tree,
                            &segs(&path),
                            &k,
                            text.as_str(),
                            at,
                            &e.layout,
                        ),
                        Slot::Index(i) => edit::insert_element(
                            &mut e.tree,
                            &segs(&path),
                            text.as_str(),
                            Some(i),
                            &e.layout,
                        ),
                        Slot::Append => edit::insert_element(
                            &mut e.tree,
                            &segs(&path),
                            text.as_str(),
                            None,
                            &e.layout,
                        ),
                    };
                    r.map_err(|x| edit_err_with(x, &e.tree, &path, Ctx::default().and_input(&text)))
                })
            },
        );

        methods.add_function(
            "remove",
            |lua, (ud, path, opts): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let path = path_arg(lua, &ud, "remove", &path)?;
                let o = trivia::remove_options("toml.edit: remove", opts)?;
                views::edit::<Edit>(ud, |e| {
                    edit::remove_with(&mut e.tree, &segs(&path), &o)
                        .map_err(|x| edit_err(x, &e.tree, &path))
                })
            },
        );

        methods.add_function(
            "rename_key",
            |lua, (ud, path, new): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "rename_key", &path)?;
                let new = codec::string_arg("toml.edit", "rename_key", "the new key", new)?;
                let base = views::absolute::<Edit>(&ud, "rename_key", Vec::new())?;
                let ud = views::edit::<Edit>(ud, |e| {
                    edit::rename_key(&mut e.tree, &segs(&path), &new)
                        .map_err(|x| edit_err(x, &e.tree, &path))
                })?;

                cursor::rebase_renamed::<Edit>(&ud, &base, &path, tomlito::KeyBuf::String(new))?;
                Ok(ud)
            },
        );

        methods.add_function(
            "move",
            |lua, (ud, path, to): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "move", &path)?;
                let to = cursor::move_target(WHO, to)?;
                views::edit::<Edit>(ud, |e| {
                    let r = match path.last() {
                        None => return Err(err("cannot move the document")),

                        Some(SegBuf::Index(_)) => edit::move_element(&mut e.tree, &segs(&path), to),
                        Some(_) => edit::move_member(&mut e.tree, &segs(&path), to),
                    };
                    r.map_err(|x| edit_err(x, &e.tree, &path))
                })
            },
        );

        methods.add_function(
            "sort",
            |lua, (ud, path, order): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let path = path_arg(lua, &ud, "sort", &path)?;
                views::edit::<Edit>(ud, |e| {
                    let r = match cursor::order_arg(WHO, order.as_ref())? {
                        Order::Asc => {
                            edit::sort_members(&mut e.tree, &segs(&path), SortOrder::Ascending)
                        }
                        Order::Desc => {
                            edit::sort_members(&mut e.tree, &segs(&path), SortOrder::Descending)
                        }
                        Order::By(f) => {
                            let before = e.tree.clone();
                            let by = Comparator::new(|a: &str, b: &str| less(WHO, f, a, b));
                            let r = edit::sort_members_by(&mut e.tree, &segs(&path), |a, b| {
                                by.cmp(a, b)
                            });
                            by.finish(|| e.tree = before)?;
                            r
                        }
                    };
                    r.map_err(|x| edit_err(x, &e.tree, &path))
                })
            },
        );

        methods.add_function(
            "layout",
            |_, (ud, opts): (AnyUserData, Option<LuaValue>)| {
                views::edit::<Edit>(ud, |e| {
                    let mut layout = LayoutOptions::default();
                    layout_edit(&mut layout, opts)?;
                    layout.check().map_err(|e| err(super::layout_message(&e)))?;
                    e.layout = layout;
                    Ok(())
                })
            },
        );

        methods.add_function(
            "restyle",
            |lua, (ud, path, style): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "restyle", &path)?;
                let style = codec::string_arg("toml.edit", "restyle", "the style", style)?;
                let style = match style.as_str() {
                    "section" => TableStyle::Section,
                    "inline" => TableStyle::Inline,
                    "dotted" => TableStyle::Dotted,
                    other => {
                        return Err(err(format!(
                            "bad style `{other}` (expected \"section\", \"inline\" or \"dotted\")"
                        )));
                    }
                };
                views::edit::<Edit>(ud, |e| {
                    edit::restyle(&mut e.tree, &segs(&path), style, &e.layout)
                        .map_err(|x| edit_err(x, &e.tree, &path))
                })
            },
        );
    }
}
