use mlua::{Lua, Table, Value as LuaValue};

use super::value::to_toml;
use crate::scripting::args::LuaExt;
use crate::scripting::ctor::{self, err, items};
use crate::scripting::datum::Fmt;
use crate::scripting::value::Value;

fn made(lua: &Lua, who: &str, v: Value) -> mlua::Result<LuaValue> {
    ctor::made(lua, who, v, Fmt::Toml)
}

fn data(lua: &Lua, who: &str, what: Option<&str>, v: &LuaValue) -> mlua::Result<Value> {
    let d = ctor::data(lua, who, what, v, "toml")?;

    to_toml(&d).map_err(|m| match what {
        Some(what) => err(who, format!("{what}: {m}")),
        None => err(who, m),
    })?;
    Ok(d)
}

fn refuse_big(digits: &str) -> Result<Value, String> {
    Err(format!(
        "{digits} is beyond 64 bits, which TOML cannot hold"
    ))
}

pub fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "table",
        lua.function("toml.table", |lua, t: Table| {
            const W: &str = "toml.table";
            let d = data(lua, W, None, &LuaValue::Table(t))?;
            if !matches!(d, Value::Object(_)) {
                return Err(err(
                    W,
                    "expected a table of keys, {a = 1}, got a list (use toml.array)",
                ));
            }
            made(lua, W, d)
        })?,
    )?;
    module.set(
        "array",
        lua.function("toml.array", |lua, t: Table| {
            const W: &str = "toml.array";
            let mut out = Vec::new();
            for (i, item) in items(W, &t)?.iter().enumerate() {
                out.push(data(lua, W, Some(&format!("item {}", i + 1)), item)?);
            }
            made(lua, W, Value::Array(out))
        })?,
    )?;
    module.set(
        "string",
        lua.function("toml.string", |lua, v: LuaValue| {
            ctor::string(lua, "toml.string", Fmt::Toml, v)
        })?,
    )?;
    module.set(
        "int",
        lua.function("toml.int", |lua, v: LuaValue| {
            made(
                lua,
                "toml.int",
                ctor::int(&v, refuse_big, "").map_err(|m| err("toml.int", m))?,
            )
        })?,
    )?;
    Ok(())
}
