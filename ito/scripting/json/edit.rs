use crate::scripting::args::{LuaExt, Methods};
use jsonito::edit::{self, SortOrder};
use jsonito::{DecodeOptions, EditError, KeyBuf, LayoutOptions, Seg, SegBuf, SyntaxTree, ast};
use mlua::{AnyUserData, Function, Lua, Table, UserData, UserDataMethods, Value as LuaValue};

use super::{
    DUPLICATE_KEYS, TRAILING_COMMAS, decode_options, err, layout_options, parse_error,
    parse_options, value, value_error,
};
use crate::scripting::codec;
use crate::scripting::cursor::{self, Comparator, Order, ReadCore};
use crate::scripting::datum::{self, Cx};
use crate::scripting::fmtpath::{self, AsPiece, Ctx, Piece};
use crate::scripting::opts::{INDENT, Kind, MAX_DEPTH, NEWLINE, Opts, int_of};
use crate::scripting::select;
use crate::scripting::trivia::{self, CommentSlot, Gap, TriviaCore};
use crate::scripting::views::{self, View, ViewCore};
use jsonito::Children;
use std::rc::Rc;

const FMT: fmtpath::Format = fmtpath::Format::Json;

const WHO: &str = "json.edit";

pub(super) struct Core {
    tree: SyntaxTree,

    comments: bool,
    decode: DecodeOptions,

    big: crate::scripting::bignum::Big,
    layout: LayoutOptions,
}

pub(super) type Cursor = View<Core>;

impl select::Fields for Core {
    fn field(&self, element: &[SegBuf], name: &str) -> select::Field {
        let mut p = element.to_vec();
        p.push(select::key(name));
        match ast::get(&self.tree, &jsonito::path::segs(&p)) {
            Ok(None) => select::Field::Absent,
            Ok(Some(node)) => jsonito::Value::from_node_with(&node, &self.decode)
                .ok()
                .map(|v| select::Field::Value(value::from_json(&v)))
                .unwrap_or(select::Field::Other),
            Err(_) => select::Field::Other,
        }
    }
}

impl ViewCore for Core {
    const WHO: &'static str = WHO;
    const FMT: fmtpath::Format = FMT;

    fn children(&self, path: &[SegBuf]) -> mlua::Result<Children> {
        ast::children(&self.tree, &jsonito::path::segs(path))
            .map_err(|e| key_error(e, &self.tree.emit()))
    }

    fn exists(&self, path: &[SegBuf]) -> mlua::Result<bool> {
        match ast::get(&self.tree, &jsonito::path::segs(path)) {
            Ok(found) => Ok(found.is_some()),

            Err(jsonito::KeyError::Ambiguous(_)) => Ok(true),
            Err(e) => Err(key_error(e, &self.tree.emit())),
        }
    }
}

impl ReadCore for Core {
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
            EditError::Layout(jsonito::LayoutError::TooWide(x)) => Piece::TooWide(x),
            EditError::Unrepresentable(x) => Piece::Unrepresentable(x),
            EditError::Comment(x) => Piece::Comment(x),
            EditError::Trivia(x) => Piece::Trivia(x),
            EditError::Internal(_) => Piece::Internal,
            _ => return None,
        })
    }
}

impl AsPiece for jsonito::PathError {
    fn piece(&self) -> Option<Piece<'_>> {
        use jsonito::PathError as P;
        Some(match self {
            P::NotFound(x) => Piece::NotFound(x),
            P::IndexOutOfRange(x) => Piece::IndexOutOfRange(x),
            P::WrongKind(x) => Piece::WrongKind(x),
            P::AmbiguousKey(x) => fmtpath::ambiguous_piece(x),
            P::UnsupportedKey(x) => Piece::UnsupportedKey(x),
            P::InvalidInput(x) => Piece::InvalidInput(x),
            _ => return None,
        })
    }
}

impl AsPiece for jsonito::KeyError {
    fn piece(&self) -> Option<Piece<'_>> {
        use jsonito::KeyError as K;
        Some(match self {
            K::Ambiguous(x) => fmtpath::ambiguous_piece(x),
            K::Unsupported(x) => Piece::UnsupportedKey(x),
            K::InvalidPath(x) => Piece::InvalidInput(x),
            _ => return None,
        })
    }
}

fn key_error(e: jsonito::KeyError, text: &str) -> mlua::Error {
    err(format!("{WHO}: {}", key_message(&e, text)))
}

fn key_message(e: &jsonito::KeyError, text: &str) -> String {
    fmtpath::render_error(FMT, e, Ctx::doc(text))
}

pub(crate) struct Path(Vec<SegBuf>);

impl Path {
    fn from_lua(lua: &Lua, ud: &AnyUserData, method: &str, t: &LuaValue) -> mlua::Result<Path> {
        let v = t.clone();
        Ok(Path(select::path::<Core>(lua, ud, method, &v)?))
    }

    fn read(lua: &Lua, ud: &AnyUserData, method: &str, t: &LuaValue) -> mlua::Result<Option<Path>> {
        Ok(cursor::read_path::<Core>(lua, ud, method, t)?.map(Path))
    }

    fn segs(&self) -> Vec<Seg<'_>> {
        jsonito::path::segs(&self.0)
    }

    fn render(&self) -> String {
        fmtpath::render(&self.0)
    }
}

fn edit_error(e: EditError, tree: &SyntaxTree, at: &[SegBuf]) -> mlua::Error {
    edit_error_with(e, tree, at, Ctx::default())
}

fn edit_error_with(e: EditError, tree: &SyntaxTree, at: &[SegBuf], extra: Ctx<'_>) -> mlua::Error {
    let text = tree.emit();
    let cx = Ctx {
        text: Some(&text),
        at: Some(at),
        ..extra
    };
    let msg = match &e {
        EditError::RemoveRoot => fmtpath::at(
            "the document's value is not an item of a container, so it cannot be removed",
            at,
        ),
        EditError::MoveRoot => fmtpath::at(
            "the document's value is not an item of a container, so it cannot be moved",
            at,
        ),
        e => fmtpath::render_error(FMT, e, cx),
    };
    err(format!("{WHO}: {msg}"))
}

fn path_error(e: jsonito::PathError, text: &str) -> mlua::Error {
    err(format!(
        "{WHO}: {}",
        fmtpath::render_error(FMT, &e, Ctx::doc(text))
    ))
}

fn plain(lua: &Lua, data: &LuaValue) -> mlua::Result<jsonito::Value> {
    let d = codec::to_data_for(lua, data, "json")?;
    value::to_json(&d).map_err(|m| err(format!("json serialize error: {m}")))
}

impl Core {
    fn need_comments(&self) -> mlua::Result<()> {
        if self.comments {
            Ok(())
        } else {
            Err(err(format!("{WHO}: comments need {{ comments = true }}")))
        }
    }
}

fn with<R>(ud: &AnyUserData, f: impl FnOnce(&mut Core) -> mlua::Result<R>) -> mlua::Result<R> {
    views::write::<Core, _>(ud, f)
}

fn peek<R>(ud: &AnyUserData, f: impl FnOnce(&Core) -> mlua::Result<R>) -> mlua::Result<R> {
    views::read::<Core, _>(ud, f)
}

fn layout_from(opts: Option<LuaValue>) -> mlua::Result<LayoutOptions> {
    let o = Opts::read(
        "json.edit: layout",
        opts,
        &[INDENT, NEWLINE, ("trailing_newline", Kind::Bool)],
    )?;
    let l = layout_options(&o, LayoutOptions::default());
    l.check()
        .map_err(|e| err(format!("json.edit: layout: {}", super::layout_message(&e))))?;
    Ok(l)
}

fn read_datum(lua: &Lua, ud: &AnyUserData, path: &LuaValue) -> mlua::Result<Option<AnyUserData>> {
    let Some(p) = Path::read(lua, ud, "get", path)? else {
        return Ok(None);
    };
    peek(ud, |this| {
        let text = this.tree.emit();
        let cx = Rc::new(Cx {
            origin: datum::Fmt::Json,
            who: WHO.to_string(),
            conv: codec::Conv {
                big: this.big,
                ..Default::default()
            },
        });
        let at = if p.segs().is_empty() {
            String::new()
        } else {
            p.render()
        };
        let decoded = match ast::get(&this.tree, &p.segs()) {
            Ok(Some(node)) => match jsonito::Value::from_node_with(&node, &this.decode) {
                Ok(v) => v,
                Err(e) => {
                    return datum::refused_err(lua, value_error(WHO, &e, &text), cx).map(Some);
                }
            },
            Ok(None) => return Ok(None),

            Err(ke) => {
                let ke = key_message(&ke, &text);
                let whole = jsonito::Value::from_tree_with(&this.tree, &this.decode)
                    .map_err(|e| match e.kind {
                        jsonito::ValueErrorKind::DuplicateKey => err(format!(
                            "{WHO}: {ke} (reading `{}`; set `duplicate_keys` to \"first\", \"last\" or \"keep\" in `json.edit` to read it)",
                            p.render()
                        )),
                        _ => value_error(WHO, &e, &text),
                    })?;
                match whole.get_path(&p.segs()) {
                    Ok(Some(v)) => v.clone(),
                    Ok(None) => return Ok(None),

                    Err(_) => return Err(err(format!("{WHO}: {ke} (reading `{}`)", p.render()))),
                }
            }
        };
        datum::make(lua, value::from_json_spelled(&decoded), cx, &at).map(Some)
    })
}

impl UserData for Cursor {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(mlua::MetaMethod::Type, "Cursor");
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        let m = &mut Methods::new(m, "c");
        cursor::register_reads::<Core, _>(m);
        views::register::<Core, _>(m, select::place::<Core>);
        select::register::<Core, _>(m);
        trivia::register::<Core, _>(m);

        m.add_function("get_raw", |lua, (ud, path): (AnyUserData, LuaValue)| {
            let Some(p) = Path::read(lua, &ud, "get_raw", &path)? else {
                return Ok(None);
            };
            peek(&ud, |this| match ast::get(&this.tree, &p.segs()) {
                Ok(found) => {
                    Ok(found.map(|n| jsonito::ast::AstNode::syntax(&n).text().to_string()))
                }
                Err(e) => Err(err(format!(
                    "{WHO}: {} (reading `{}`)",
                    key_message(&e, &this.tree.emit()),
                    p.render()
                ))),
            })
        });

        m.add_function("has", |lua, (ud, path): (AnyUserData, LuaValue)| {
            cursor::has_path::<Core>(lua, &ud, &path, |this, p| {
                match ast::get(&this.tree, &jsonito::path::segs(p)) {
                    Ok(found) => Ok(found.is_some()),
                    Err(jsonito::KeyError::Ambiguous(_)) => Ok(true),
                    Err(e) => Err(key_error(e, &this.tree.emit())),
                }
            })
        });

        m.add_function(
            "set",
            |lua, (ud, path, data): (AnyUserData, LuaValue, LuaValue)| {
                let p = Path::from_lua(lua, &ud, "set", &path)?;
                codec::check_not_nil(WHO, "set", &data, true)?;
                let v = plain(lua, &data)?;
                views::edit::<Core>(ud, |c| {
                    let l = c.layout.clone();
                    edit::set(&mut c.tree, &p.segs(), &v, &l)
                        .map_err(|e| edit_error(e, &c.tree, &p.0))
                })
            },
        );

        m.add_function(
            "set_raw",
            |lua, (ud, path, text): (AnyUserData, LuaValue, LuaValue)| {
                let p = Path::from_lua(lua, &ud, "set_raw", &path)?;
                let text = codec::string_arg(WHO, "set_raw", "the text", text)?;
                views::edit::<Core>(ud, |c| {
                    let l = c.layout.clone();
                    edit::set(&mut c.tree, &p.segs(), text.as_str(), &l).map_err(|e| {
                        edit_error_with(e, &c.tree, &p.0, Ctx::default().and_input(&text))
                    })
                })
            },
        );

        m.add_function(
            "insert",
            |lua,
             (ud, path, at_or_key, data, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<i64>,
            )| {
                let p = Path::from_lua(lua, &ud, "insert", &path)?;
                codec::check_not_nil(WHO, "insert", &data, true)?;
                let v = plain(lua, &data)?;
                insert(lua, &ud, &p, "insert", &at_or_key, at, Ins::Value(&v))?;
                Ok(ud)
            },
        );

        m.add_function(
            "insert_raw",
            |lua,
             (ud, path, at_or_key, text, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<i64>,
            )| {
                let p = Path::from_lua(lua, &ud, "insert_raw", &path)?;
                let text = codec::string_arg(WHO, "insert_raw", "the text", text)?;
                insert(lua, &ud, &p, "insert_raw", &at_or_key, at, Ins::Raw(&text))?;
                Ok(ud)
            },
        );

        m.add_function(
            "remove",
            |lua, (ud, path, opts): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let p = Path::from_lua(lua, &ud, "remove", &path)?;
                let o = trivia::remove_options("json.edit: remove", opts)?;
                views::edit::<Core>(ud, |c| {
                    edit::remove_with(&mut c.tree, &p.segs(), &o)
                        .map_err(|e| edit_error(e, &c.tree, &p.0))
                })
            },
        );

        m.add_function(
            "rename_key",
            |lua, (ud, path, new): (AnyUserData, LuaValue, LuaValue)| {
                let p = Path::from_lua(lua, &ud, "rename_key", &path)?;
                let base = views::absolute::<Core>(&ud, "rename_key", Vec::new())?;
                let new = match string_key(lua, "rename_key", &new)? {
                    Some(k) => k,
                    None if new.is_nil() => {
                        return Err(err(format!("{WHO}: rename_key: the new key is missing")));
                    }
                    None => {
                        return Err(err(format!(
                            "{WHO}: rename_key: the new key must be a string, got {}",
                            new.type_name()
                        )));
                    }
                };
                with(&ud, |c| {
                    edit::rename_key(&mut c.tree, &p.segs(), &new)
                        .map_err(|e| edit_error(e, &c.tree, &p.0))
                })?;

                cursor::rebase_renamed::<Core>(&ud, &base, &p.0, KeyBuf::String(new))?;
                Ok(ud)
            },
        );

        m.add_function(
            "move",
            |lua, (ud, path, to): (AnyUserData, LuaValue, LuaValue)| {
                let p = Path::from_lua(lua, &ud, "move", &path)?;
                let to = cursor::move_target(WHO, to)?;
                views::edit::<Core>(ud, |c| {
                    if p.0.is_empty() {
                        return Err(err(format!("{WHO}: move: the root cannot be moved")));
                    }

                    let parent = p.segs()[..p.0.len() - 1].to_vec();
                    let in_object =
                        matches!(ast::get(&c.tree, &parent), Ok(Some(ast::Node::Object(_))));
                    let r = if in_object || matches!(p.0.last(), Some(SegBuf::Key(_))) {
                        edit::move_member(&mut c.tree, &p.segs(), to)
                    } else {
                        edit::move_element(&mut c.tree, &p.segs(), to)
                    };
                    r.map_err(|e| edit_error(e, &c.tree, &p.0))
                })
            },
        );

        m.add_function(
            "sort",
            |lua, (ud, path, order): (AnyUserData, LuaValue, LuaValue)| {
                let p = Path::from_lua(lua, &ud, "sort", &path)?;
                views::edit::<Core>(ud, |c| {
                    let r = match cursor::order_arg(WHO, Some(&order))? {
                        Order::Asc => {
                            edit::sort_members(&mut c.tree, &p.segs(), SortOrder::Ascending)
                        }
                        Order::Desc => {
                            edit::sort_members(&mut c.tree, &p.segs(), SortOrder::Descending)
                        }
                        Order::By(f) => {
                            let before = c.tree.clone();
                            let by = Comparator::new(|a: &str, b: &str| less(f, a, b));
                            let r =
                                edit::sort_members_by(&mut c.tree, &p.segs(), |a, b| by.cmp(a, b));
                            by.finish(|| c.tree = before)?;
                            r
                        }
                    };
                    r.map_err(|e| edit_error(e, &c.tree, &p.0))
                })
            },
        );

        m.add_function(
            "layout",
            |_, (ud, opts): (AnyUserData, Option<LuaValue>)| {
                let l = layout_from(opts)?;
                views::edit::<Core>(ud, |c| {
                    c.layout = l;
                    Ok(())
                })
            },
        );
    }
}

fn less(f: &Function, a: &str, b: &str) -> mlua::Result<bool> {
    match f.call::<LuaValue>((a, b))? {
        LuaValue::Boolean(b) => Ok(b),
        LuaValue::Nil => Ok(false),
        other => Err(err(format!(
            "{WHO}: sort: the comparator must return a boolean, got {}",
            other.type_name()
        ))),
    }
}

enum Ins<'a> {
    Value(&'a jsonito::Value),
    Raw(&'a str),
}

fn string_key(lua: &Lua, method: &str, v: &LuaValue) -> mlua::Result<Option<String>> {
    match fmtpath::key_arg(lua, v) {
        None => Ok(None),
        Some(Err(why)) => Err(err(format!("{WHO}: {method}: {why}"))),
        Some(Ok(KeyBuf::String(s))) => Ok(Some(s)),
        Some(Ok(other)) => Err(err(format!(
            "{WHO}: {method}: {}",
            jsonito::UnsupportedKey::new(other, "JSON")
        ))),
    }
}

fn insert(
    lua: &Lua,
    ud: &AnyUserData,
    p: &Path,
    method: &str,
    key_or_index: &LuaValue,
    at: Option<i64>,
    what: Ins<'_>,
) -> mlua::Result<()> {
    with(ud, |c| {
        let l = c.layout.clone();
        let segs = p.segs();
        let r = match key_or_index {
            LuaValue::String(_) | LuaValue::UserData(_) => {
                let k = string_key(lua, method, key_or_index)?.expect("a string or a table");
                let at = at
                    .map(|a| cursor::position(WHO, method, "`at`", a))
                    .transpose()?;
                match what {
                    Ins::Value(v) => edit::insert_member(&mut c.tree, &segs, &k, v, at, &l),
                    Ins::Raw(t) => edit::insert_member(&mut c.tree, &segs, &k, t, at, &l),
                }
            }
            LuaValue::Nil | LuaValue::Integer(_) | LuaValue::Number(_) => {
                if at.is_some() {
                    return Err(err(format!(
                        "{WHO}: {method}: `at` only applies to an object; into an array the index is the position"
                    )));
                }
                let at = match key_or_index {
                    LuaValue::Nil => None,
                    v => match int_of(v) {
                        Some(i) => Some(cursor::position(WHO, method, "the index", i)?),
                        None => {
                            return Err(err(format!(
                                "{WHO}: {method}: the index must be an integer"
                            )));
                        }
                    },
                };
                match what {
                    Ins::Value(v) => edit::insert_element(&mut c.tree, &segs, v, at, &l),
                    Ins::Raw(t) => edit::insert_element(&mut c.tree, &segs, t, at, &l),
                }
            }
            other => {
                return Err(err(format!(
                    "{WHO}: {method}: the second argument is a string key (object) or an integer position (array), got a {}",
                    other.type_name()
                )));
            }
        };
        let input = match what {
            Ins::Raw(t) => Ctx::default().and_input(t),
            Ins::Value(_) => Ctx::default(),
        };
        r.map_err(|e| edit_error_with(e, &c.tree, &p.0, input))
    })
}

impl TriviaCore for Core {
    type Path = Path;
    const GAPS: &'static [Gap] = &[Gap::Before, Gap::After, Gap::Inside, Gap::Comma];
    const SLOTS: &'static [CommentSlot] = &CommentSlot::ALL;

    fn read_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Option<Path>> {
        Path::from_lua(lua, ud, method, v).map(Some)
    }

    fn write_path(lua: &Lua, ud: &AnyUserData, method: &str, v: &LuaValue) -> mlua::Result<Path> {
        Path::from_lua(lua, ud, method, v)
    }

    fn gap(&self, p: &Path, gap: Gap) -> mlua::Result<Option<Vec<String>>> {
        let segs = p.segs();
        let read = match gap {
            Gap::Before => ast::trivia_before(&self.tree, &segs),
            Gap::After => ast::trivia_after(&self.tree, &segs),
            Gap::Inside => ast::trivia_inside(&self.tree, &segs),
            Gap::Comma => ast::trivia_comma(&self.tree, &segs),
        };
        match read {
            Err(e) if e.is_not_found() => Ok(None),
            other => other.map_err(|e| path_error(e, &self.tree.emit())),
        }
    }

    fn set_gap(&mut self, p: &Path, gap: Gap, lines: &[String]) -> mlua::Result<()> {
        if lines.iter().any(|l| {
            let l = l.trim_start();
            l.starts_with("//") || l.starts_with("/*")
        }) {
            self.need_comments()?;
        }
        let segs = p.segs();
        let o = edit::TriviaOptions::default().with_comments(self.comments);
        match gap {
            Gap::Before => edit::set_trivia_before_with(&mut self.tree, &segs, lines, &o),
            Gap::After => edit::set_trivia_after_with(&mut self.tree, &segs, lines, &o),
            Gap::Inside => edit::set_trivia_inside_with(&mut self.tree, &segs, lines, &o),
            Gap::Comma => edit::set_trivia_comma_with(&mut self.tree, &segs, lines, &o),
        }
        .map_err(|e| edit_error(e, &self.tree, &p.0))
    }

    fn comment(&self, p: &Path, slot: CommentSlot) -> mlua::Result<Option<String>> {
        let segs = p.segs();
        let read = match slot {
            CommentSlot::Leading => ast::leading_comment(&self.tree, &segs),
            CommentSlot::Trailing => ast::trailing_comment(&self.tree, &segs),
            CommentSlot::Key => ast::key_comment(&self.tree, &segs),
        };

        match read {
            Err(e) if e.is_not_found() => Ok(None),
            other => other.map_err(|e| path_error(e, &self.tree.emit())),
        }
    }

    fn write_comment(
        &mut self,
        p: &Path,
        slot: CommentSlot,
        text: Option<&str>,
    ) -> mlua::Result<()> {
        self.need_comments()?;
        let segs = p.segs();
        let r = match (slot, text) {
            (CommentSlot::Leading, Some(t)) => edit::set_leading_comment(&mut self.tree, &segs, t),
            (CommentSlot::Leading, None) => edit::remove_leading_comment(&mut self.tree, &segs),
            (CommentSlot::Trailing, Some(t)) => {
                edit::set_trailing_comment(&mut self.tree, &segs, t)
            }
            (CommentSlot::Trailing, None) => edit::remove_trailing_comment(&mut self.tree, &segs),
            (CommentSlot::Key, Some(t)) => edit::set_key_comment(&mut self.tree, &segs, t),
            (CommentSlot::Key, None) => edit::remove_key_comment(&mut self.tree, &segs),
        };
        r.map_err(|e| {
            edit_error_with(
                e,
                &self.tree,
                &p.0,
                Ctx::default().and_removing(text.is_none()),
            )
        })
    }
}

pub(super) fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "edit",
        lua.function(
            "json.edit",
            |_, (text, opts): (mlua::LuaString, Option<Table>)| {
                let text = text
                    .to_str()
                    .map_err(|_| err(format!("{WHO}: text is not valid UTF-8")))?
                    .to_string();
                let o = Opts::read(
                    WHO,
                    opts.map(LuaValue::Table),
                    &[
                        MAX_DEPTH,
                        DUPLICATE_KEYS,
                        TRAILING_COMMAS,
                        ("comments", Kind::Bool),
                        crate::scripting::bignum::SPEC,
                    ],
                )?;
                let tree = jsonito::parse_with(&text, &parse_options(&o))
                    .map_err(|e| parse_error(WHO, &e, &text))?;

                Ok(View::root(Core {
                    tree,
                    comments: o.bool("comments").unwrap_or(false),
                    decode: decode_options(&o),
                    big: crate::scripting::bignum::Big::of(&o),
                    layout: LayoutOptions::default(),
                }))
            },
        )?,
    )
}
