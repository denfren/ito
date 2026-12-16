use std::cell::RefCell;
use std::rc::Rc;

use itocore::{Children, KeyBuf, NodeKind, SegBuf, WrongKind};
use mlua::{AnyUserData, Lua, LuaSerdeExt, UserData, UserDataMethods, Value as LuaValue};

use super::args::Methods;
use super::fmtpath::{self, Format, Piece};

pub trait ViewCore: 'static {
    const WHO: &'static str;
    const FMT: Format;

    fn children(&self, path: &[SegBuf]) -> mlua::Result<Children>;

    fn exists(&self, path: &[SegBuf]) -> mlua::Result<bool> {
        Ok(!matches!(self.children(path)?, Children::Missing))
    }

    fn render(&self, path: &[SegBuf]) -> String {
        fmtpath::render(path)
    }

    fn path_value(&self, lua: &Lua, path: &[SegBuf]) -> mlua::Result<mlua::Table> {
        fmtpath::path_value(lua, path)
    }

    fn missing_hint(&self, _path: &[SegBuf]) -> Option<String> {
        None
    }

    fn blocked(&self, _path: &[SegBuf]) -> Option<String> {
        None
    }

    fn key(&self, path: &[SegBuf]) -> mlua::Result<Name> {
        Ok(match path.last() {
            Some(SegBuf::Key(k)) => Name::Key(k.clone()),
            Some(SegBuf::Index(i)) => Name::Index(*i),
            _ => Name::None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Name {
    Key(KeyBuf),
    Index(usize),
    None,
}

impl Name {
    fn into_lua(self, lua: &Lua) -> mlua::Result<LuaValue> {
        match self {
            Name::Key(k) => fmtpath::key_value(lua, &k),
            Name::Index(i) => Ok(LuaValue::Integer(i as i64 + 1)),
            Name::None => Ok(LuaValue::Nil),
        }
    }
}

pub struct View<C> {
    core: Rc<RefCell<C>>,
    base: Vec<SegBuf>,

    root: bool,
}

impl<C> View<C> {
    pub fn root(core: C) -> Self {
        View {
            core: Rc::new(RefCell::new(core)),
            base: Vec::new(),
            root: true,
        }
    }
}

fn parts<C: ViewCore>(ud: &AnyUserData) -> mlua::Result<(Rc<RefCell<C>>, Vec<SegBuf>)> {
    let v = ud.borrow::<View<C>>()?;
    Ok((v.core.clone(), v.base.clone()))
}

fn busy<C: ViewCore>() -> mlua::Error {
    mlua::Error::runtime(format!(
        "{}: the text is being edited; a callback of an edit cannot use the cursor or its views",
        C::WHO
    ))
}

fn stale<C: ViewCore>(core: &C, base: &[SegBuf]) -> mlua::Result<()> {
    if !base.is_empty() && !core.exists(base)? {
        return Err(mlua::Error::runtime(format!(
            "{}: nothing at {}",
            C::WHO,
            core.render(base)
        )));
    }
    Ok(())
}

pub fn absolute<C: ViewCore>(
    ud: &AnyUserData,
    who: &str,
    rel: Vec<SegBuf>,
) -> mlua::Result<Vec<SegBuf>> {
    let v = ud.borrow::<View<C>>()?;
    if !v.base.is_empty() && matches!(rel.first(), Some(SegBuf::Document(_))) {
        return Err(mlua::Error::runtime(format!(
            "{}: {who}: a path relative to a view cannot start with {{document = n}}: the view at {} \
             is inside one document (use the root cursor, or a view of the stream's root)",
            C::WHO,
            fmtpath::render(&v.base)
        )));
    }
    let mut p = v.base.clone();
    p.extend(rel);
    Ok(p)
}

pub fn rebase<C: ViewCore>(ud: &AnyUserData, base: Vec<SegBuf>) -> mlua::Result<()> {
    let mut v = ud.borrow_mut::<View<C>>()?;
    if !v.root {
        v.base = base;
    }
    Ok(())
}

pub fn read<C: ViewCore, R>(
    ud: &AnyUserData,
    f: impl FnOnce(&C) -> mlua::Result<R>,
) -> mlua::Result<R> {
    let (core, base) = parts::<C>(ud)?;
    let c = core.try_borrow().map_err(|_| busy::<C>())?;
    stale(&*c, &base)?;
    f(&c)
}

pub fn write<C: ViewCore, R>(
    ud: &AnyUserData,
    f: impl FnOnce(&mut C) -> mlua::Result<R>,
) -> mlua::Result<R> {
    let (core, base) = parts::<C>(ud)?;
    let mut c = core.try_borrow_mut().map_err(|_| busy::<C>())?;
    stale(&*c, &base)?;
    f(&mut c)
}

pub fn edit<C: ViewCore>(
    ud: AnyUserData,
    f: impl FnOnce(&mut C) -> mlua::Result<()>,
) -> mlua::Result<AnyUserData> {
    write::<C, _>(&ud, f)?;
    Ok(ud)
}

pub fn to_string<C: ViewCore>(
    ud: &AnyUserData,
    text: impl FnOnce(&C) -> String,
) -> mlua::Result<String> {
    if !ud.borrow::<View<C>>()?.root {
        return Err(mlua::Error::runtime(format!(
            "{}: to_string is only available on the root cursor; a view addresses a place in the \
             text, not a text of its own",
            C::WHO
        )));
    }
    read(ud, |c| Ok(text(c)))
}

pub fn display<C: ViewCore>(
    this: &View<C>,
    text: impl FnOnce(&C) -> String,
) -> mlua::Result<String> {
    let c = this.core.try_borrow().map_err(|_| busy::<C>())?;
    if !this.root {
        return Ok(format!("<{} view at {}>", C::WHO, c.render(&this.base)));
    }
    Ok(text(&c))
}

fn new_view<C: ViewCore>(lua: &Lua, ud: &AnyUserData, base: Vec<SegBuf>) -> mlua::Result<LuaValue>
where
    View<C>: UserData,
{
    let (core, _) = parts::<C>(ud)?;
    Ok(LuaValue::UserData(lua.create_userdata(View::<C> {
        core,
        base,
        root: false,
    })?))
}

pub fn view_list<C: ViewCore>(
    lua: &Lua,
    ud: &AnyUserData,
    bases: Vec<Vec<SegBuf>>,
) -> mlua::Result<mlua::Table>
where
    View<C>: UserData,
{
    let out = lua.create_table_with_capacity(bases.len(), 0)?;
    for (i, base) in bases.into_iter().enumerate() {
        out.raw_set(i + 1, new_view::<C>(lua, ud, base)?)?;
    }
    out.set_metatable(Some(lua.array_metatable()))?;
    Ok(out)
}

pub type PathFn = fn(&Lua, &AnyUserData, &str, &LuaValue) -> mlua::Result<Vec<SegBuf>>;

pub fn register<C, M>(methods: &mut Methods<'_, M>, parse: PathFn)
where
    C: ViewCore,
    View<C>: UserData,
    M: UserDataMethods<View<C>>,
{
    methods.add_function("at", move |lua, (ud, path): (AnyUserData, LuaValue)| {
        let abs = parse(lua, &ud, "at", &path)?;
        read::<C, _>(&ud, |c| {
            if !c.exists(&abs)? {
                return Err(mlua::Error::runtime(format!(
                    "{}: nothing at {}{}",
                    C::WHO,
                    c.render(&abs),
                    c.missing_hint(&abs).unwrap_or_default()
                )));
            }
            Ok(())
        })?;
        new_view::<C>(lua, &ud, abs)
    });

    methods.add_function("path", |lua, ud: AnyUserData| {
        let base = ud.borrow::<View<C>>()?.base.clone();
        read::<C, _>(&ud, |c| c.path_value(lua, &base))
    });

    methods.add_function("key", |lua, ud: AnyUserData| {
        let base = ud.borrow::<View<C>>()?.base.clone();
        let name = read::<C, _>(&ud, |c| {
            if base.is_empty() {
                Ok(Name::None)
            } else {
                c.key(&base)
            }
        })?;
        name.into_lua(lua)
    });

    methods.add_function("items", move |lua, (ud, path): (AnyUserData, LuaValue)| {
        let abs = parse(lua, &ud, "items", &path)?;
        let (found, hint, shown) = read::<C, _>(&ud, |c| {
            Ok((c.children(&abs)?, c.missing_hint(&abs), c.render(&abs)))
        })?;
        let hint = hint.unwrap_or_default();
        let kids = match found {
            Children::Paths(p) => p,
            Children::Missing => {
                return Err(mlua::Error::runtime(format!(
                    "{}: nothing at {}{}",
                    C::WHO,
                    shown,
                    hint
                )));
            }
            Children::Leaf(kind) => {
                let e = WrongKind::new(abs.clone(), &[NodeKind::Mapping, NodeKind::Sequence], kind);
                return Err(mlua::Error::runtime(format!(
                    "{}: items: {}{hint}",
                    C::WHO,
                    fmtpath::message(C::FMT, Piece::WrongKind(&e), fmtpath::Ctx::default())
                )));
            }
            _ => Vec::new(),
        };
        let out = lua.create_table()?;
        for (i, rel) in kids.into_iter().enumerate() {
            let mut base = abs.clone();
            base.extend(rel);
            out.raw_set(i + 1, new_view::<C>(lua, &ud, base)?)?;
        }
        out.set_metatable(Some(lua.array_metatable()))?;
        Ok(out)
    });
}
