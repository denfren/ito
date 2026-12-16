use itocore::{BlankPolicy, RemoveOptions};
use mlua::{AnyUserData, Lua, LuaSerdeExt, UserData, UserDataMethods, Value as LuaValue};

use super::args::Methods;
use super::opts::{Kind, Opts, Spec, type_name};
use super::views::{self, View, ViewCore};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Gap {
    Before,
    After,
    Inside,

    Comma,
}

impl Gap {
    pub(crate) const ALL: [Gap; 3] = [Gap::Before, Gap::After, Gap::Inside];

    pub(crate) fn method(self) -> &'static str {
        match self {
            Gap::Before => "trivia_before",
            Gap::After => "trivia_after",
            Gap::Inside => "trivia_inside",
            Gap::Comma => "trivia_comma",
        }
    }

    pub(crate) fn set_method(self) -> &'static str {
        match self {
            Gap::Before => "set_trivia_before",
            Gap::After => "set_trivia_after",
            Gap::Inside => "set_trivia_inside",
            Gap::Comma => "set_trivia_comma",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CommentSlot {
    Leading,
    Trailing,
    Key,
}

impl CommentSlot {
    pub(crate) const ALL: [CommentSlot; 3] = [
        CommentSlot::Leading,
        CommentSlot::Trailing,
        CommentSlot::Key,
    ];

    pub(crate) fn methods(self) -> (&'static str, &'static str, &'static str) {
        match self {
            CommentSlot::Leading => ("comment", "set_comment", "remove_comment"),
            CommentSlot::Trailing => (
                "trailing_comment",
                "set_trailing_comment",
                "remove_trailing_comment",
            ),
            CommentSlot::Key => ("key_comment", "set_key_comment", "remove_key_comment"),
        }
    }
}

pub(crate) trait TriviaCore: ViewCore {
    type Path;

    const GAPS: &'static [Gap];

    const SLOTS: &'static [CommentSlot];

    fn read_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Option<Self::Path>>;

    fn write_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Self::Path>;

    fn gap(&self, path: &Self::Path, gap: Gap) -> mlua::Result<Option<Vec<String>>>;
    fn set_gap(&mut self, path: &Self::Path, gap: Gap, lines: &[String]) -> mlua::Result<()>;
    fn comment(&self, path: &Self::Path, slot: CommentSlot) -> mlua::Result<Option<String>>;

    fn write_comment(
        &mut self,
        path: &Self::Path,
        slot: CommentSlot,
        text: Option<&str>,
    ) -> mlua::Result<()>;
}

pub(crate) fn register<C, M>(methods: &mut Methods<'_, M>)
where
    C: TriviaCore,
    View<C>: UserData,
    M: UserDataMethods<View<C>>,
{
    for &slot in C::SLOTS {
        let (read, set, remove) = slot.methods();

        methods.add_function(read, move |lua, (ud, path): (AnyUserData, LuaValue)| {
            let Some(p) = C::read_path(lua, &ud, read, &path)? else {
                return Ok(LuaValue::Nil);
            };
            match views::read::<C, _>(&ud, |c| c.comment(&p, slot))? {
                Some(t) => Ok(LuaValue::String(lua.create_string(t)?)),
                None => Ok(LuaValue::Nil),
            }
        });
        methods.add_function(
            set,
            move |lua, (ud, path, text): (AnyUserData, LuaValue, Option<LuaValue>)| {
                path_given(C::WHO, set, &path)?;
                let text = text_arg(C::WHO, set, remove, text.as_ref())?;
                let p = C::write_path(lua, &ud, set, &path)?;
                views::edit::<C>(ud, |c| c.write_comment(&p, slot, Some(&text)))
            },
        );
        methods.add_function(remove, move |lua, (ud, path): (AnyUserData, LuaValue)| {
            let p = C::write_path(lua, &ud, remove, &path)?;
            views::edit::<C>(ud, |c| c.write_comment(&p, slot, None))
        });
    }
    for &gap in C::GAPS {
        methods.add_function(
            gap.method(),
            move |lua, (ud, path): (AnyUserData, LuaValue)| {
                let Some(p) = C::read_path(lua, &ud, gap.method(), &path)? else {
                    return Ok(LuaValue::Nil);
                };
                match views::read::<C, _>(&ud, |c| c.gap(&p, gap))? {
                    Some(l) => lines_to_lua(lua, l),
                    None => Ok(LuaValue::Nil),
                }
            },
        );

        methods.add_function(
            gap.set_method(),
            move |lua, (ud, path, lines): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let p = C::write_path(lua, &ud, gap.set_method(), &path)?;
                let lines = lines_arg(C::WHO, gap, lines.as_ref())?;
                views::edit::<C>(ud, |c| c.set_gap(&p, gap, &lines))
            },
        );
    }
}

pub(crate) fn path_given(who: &str, method: &str, path: &LuaValue) -> mlua::Result<()> {
    if path.is_nil() {
        return Err(mlua::Error::runtime(format!(
            "{who}: {method}: bad path (got nil; the path is required: `{{}}` is the cursor or \
             view itself)"
        )));
    }
    Ok(())
}

pub(crate) fn text_arg(
    who: &str,
    set: &str,
    remove: &str,
    v: Option<&LuaValue>,
) -> mlua::Result<String> {
    match v {
        Some(LuaValue::String(s)) => s.to_str().map(|s| s.to_string()).map_err(|_| {
            mlua::Error::runtime(format!("{who}: {set}: the comment is not valid UTF-8"))
        }),
        None | Some(LuaValue::Nil) => Err(mlua::Error::runtime(format!(
            "{who}: {set}: expected (path, text): the comment text is missing (`\"\"` writes a bare marker; to remove the comment use {remove})"
        ))),
        Some(other) => Err(mlua::Error::runtime(format!(
            "{who}: {set}: the comment must be a string, got {}",
            type_name(other)
        ))),
    }
}

pub(crate) fn lines_arg(who: &str, gap: Gap, v: Option<&LuaValue>) -> mlua::Result<Vec<String>> {
    let method = gap.set_method();
    let bad = |why: String| {
        mlua::Error::runtime(format!(
            "{who}: {method}: expected (path, lines), lines an array of strings, one per line (`{{}}` is no trivia at all): {why}"
        ))
    };
    let v = match v {
        None | Some(LuaValue::Nil) => return Err(bad("the lines are missing".into())),
        Some(v) => v,
    };
    let LuaValue::Table(t) = v else {
        return Err(bad(format!("got {}", type_name(v))));
    };
    let len = t.raw_len();
    let mut count = 0usize;
    for pair in t.pairs::<LuaValue, LuaValue>() {
        pair?;
        count += 1;
    }
    if count != len {
        return Err(bad("the table has keys that are not 1..n".into()));
    }
    let mut out = Vec::with_capacity(len);
    for i in 1..=len {
        match t.raw_get::<LuaValue>(i)? {
            LuaValue::String(s) => out.push(
                s.to_str()
                    .map_err(|_| bad(format!("entry {i} is not valid UTF-8")))?
                    .to_string(),
            ),
            other => return Err(bad(format!("entry {i} is a {}", type_name(&other)))),
        }
    }
    Ok(out)
}

pub(crate) fn lines_to_lua(lua: &Lua, lines: Vec<String>) -> mlua::Result<LuaValue> {
    let t = lua.create_table()?;
    for (i, l) in lines.into_iter().enumerate() {
        t.raw_set(i + 1, l)?;
    }
    t.set_metatable(Some(lua.array_metatable()))?;
    Ok(LuaValue::Table(t))
}

const BLANK: Kind = Kind::EnumOrFalse(&["collapse", "remove"]);

pub(crate) const REMOVE_SPEC: &[Spec] = &[
    ("comment", Kind::Bool),
    ("blank_before", BLANK),
    ("blank_after", BLANK),
];

pub(crate) fn remove_options(who: &str, opts: Option<LuaValue>) -> mlua::Result<RemoveOptions> {
    let o = Opts::read(who, opts, REMOVE_SPEC)?;
    let policy = |name: &str| match (o.str(name), o.bool(name)) {
        (Some("remove"), _) => BlankPolicy::Remove,
        (_, Some(false)) => BlankPolicy::Keep,
        _ => BlankPolicy::Collapse,
    };
    Ok(RemoveOptions {
        comment: o.bool("comment").unwrap_or(true),
        blank_before: policy("blank_before"),
        blank_after: policy("blank_after"),
    })
}
