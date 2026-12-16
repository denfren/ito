use std::cell::RefCell;
use std::cmp::Ordering;

use itocore::{KeyBuf, SegBuf};
use mlua::{AnyUserData, Function, Lua, MetaMethod, UserData, UserDataMethods, Value as LuaValue};

use super::args::Methods;
use super::select::{self, Fields};
use super::views::{self, View, ViewCore};
use super::{codec, datum};

pub(crate) trait ReadCore: ViewCore {
    fn emit(&self) -> String;

    fn read_datum(
        lua: &Lua,
        ud: &AnyUserData,
        path: &LuaValue,
    ) -> mlua::Result<Option<AnyUserData>>;
}

pub(crate) fn register_reads<C, M>(methods: &mut Methods<'_, M>)
where
    C: ReadCore,
    View<C>: UserData,
    M: UserDataMethods<View<C>>,
{
    methods.add_function("to_string", |_, ud: AnyUserData| {
        views::to_string::<C>(&ud, |c| c.emit())
    });
    methods.add_meta_method(MetaMethod::ToString, |_, this: &View<C>, ()| {
        views::display(this, |c: &C| c.emit())
    });

    methods.add_function("get", |lua, (ud, path): (AnyUserData, LuaValue)| {
        Ok(C::read_datum(lua, &ud, &path)?.map_or(LuaValue::Nil, LuaValue::UserData))
    });

    methods.add_function(
        "parse",
        |lua, (ud, path): (AnyUserData, Option<LuaValue>)| {
            let path =
                path.unwrap_or_else(|| LuaValue::Table(lua.create_table().expect("a table")));
            match C::read_datum(lua, &ud, &path)? {
                Some(d) => datum::parse_node(lua, &datum::node_of(&d).expect("a datum")),
                None => Ok(LuaValue::Nil),
            }
        },
    );
}

pub(crate) fn read_path<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    method: &str,
    v: &LuaValue,
) -> mlua::Result<Option<Vec<SegBuf>>>
where
    View<C>: UserData,
{
    match select::locate::<C>(lua, ud, method, v)? {
        select::Located::At(p) => Ok(Some(p)),
        select::Located::Missing(_) => Ok(None),
        select::Located::Ambiguous(m) | select::Located::Blocked(m) => Err(mlua::Error::runtime(m)),
    }
}

pub(crate) fn has_path<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    v: &LuaValue,
    check: impl FnOnce(&C, &[SegBuf]) -> mlua::Result<bool>,
) -> mlua::Result<bool>
where
    View<C>: UserData,
{
    let path = match select::locate::<C>(lua, ud, "has", v)? {
        select::Located::At(p) => p,
        select::Located::Missing(_) | select::Located::Blocked(_) => return Ok(false),
        select::Located::Ambiguous(_) => return Ok(true),
    };
    views::read::<C, _>(ud, |c| check(c, &path))
}

pub(crate) fn position(who: &str, method: &str, what: &str, v: i64) -> mlua::Result<usize> {
    if v < 1 {
        return Err(mlua::Error::runtime(format!(
            "{who}: {method}: {what} must be an integer >= 1, got {v}"
        )));
    }
    Ok((v - 1) as usize)
}

pub(crate) fn opt_position(
    who: &str,
    method: &str,
    what: &str,
    v: Option<LuaValue>,
) -> mlua::Result<Option<usize>> {
    match v {
        None | Some(LuaValue::Nil) => Ok(None),
        Some(v) => {
            let n = codec::int_arg(who, method, what, v)?;
            position(who, method, what, n).map(Some)
        }
    }
}

pub(crate) fn move_target(who: &str, to: LuaValue) -> mlua::Result<usize> {
    let to = codec::int_arg(who, "move", "the target position", to)?;
    position(who, "move", "the target position", to)
}

pub(crate) fn rebase_renamed<C: ViewCore>(
    ud: &AnyUserData,
    base: &[SegBuf],
    path: &[SegBuf],
    new: KeyBuf,
) -> mlua::Result<()> {
    if matches!(path.last(), Some(SegBuf::Key(_))) && base == path {
        let mut to = path.to_vec();
        *to.last_mut().expect("not empty") = SegBuf::Key(new);
        views::rebase::<C>(ud, to)?;
    }
    Ok(())
}

pub(crate) enum Order<'a> {
    Asc,
    Desc,
    By(&'a Function),
}

pub(crate) fn order_arg<'a>(who: &str, order: Option<&'a LuaValue>) -> mlua::Result<Order<'a>> {
    let bad = |what: String| {
        mlua::Error::runtime(format!(
            "{who}: sort: bad order {what} (expected \"asc\", \"desc\" or a function)"
        ))
    };
    match order {
        None | Some(LuaValue::Nil) => Ok(Order::Asc),
        Some(LuaValue::String(s)) => match &*s.to_string_lossy() {
            "asc" => Ok(Order::Asc),
            "desc" => Ok(Order::Desc),
            other => Err(bad(format!("`{other}`"))),
        },
        Some(LuaValue::Function(f)) => Ok(Order::By(f)),
        Some(other) => Err(bad(format!("of type {}", other.type_name()))),
    }
}

pub(crate) struct Comparator<L> {
    less: L,
    failure: RefCell<Option<mlua::Error>>,
}

impl<L> Comparator<L> {
    pub(crate) fn new(less: L) -> Self {
        Comparator {
            less,
            failure: RefCell::new(None),
        }
    }

    pub(crate) fn cmp<I: ?Sized>(&self, a: &I, b: &I) -> Ordering
    where
        L: Fn(&I, &I) -> mlua::Result<bool>,
    {
        let less = |x: &I, y: &I| {
            if self.failure.borrow().is_some() {
                return false;
            }
            (self.less)(x, y).unwrap_or_else(|e| {
                *self.failure.borrow_mut() = Some(e);
                false
            })
        };
        if less(a, b) {
            Ordering::Less
        } else if less(b, a) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }

    pub(crate) fn finish(self, rollback: impl FnOnce()) -> mlua::Result<()> {
        match self.failure.into_inner() {
            Some(e) => {
                rollback();
                Err(e)
            }
            None => Ok(()),
        }
    }
}
