use mlua::{Function, Lua, Table};

pub mod ansi;
mod table;
mod text;

pub use ansi::{enabled, enabled_for, enabled_stderr};

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn def(fmt: &Table, string: &Table, name: &str, f: Function) -> mlua::Result<()> {
    fmt.set(name, f.clone())?;
    string.set(name, f)
}

pub fn register(lua: &Lua) -> mlua::Result<()> {
    let fmt = lua.create_table()?;
    let string: Table = lua.globals().get("string")?;
    ansi::register(lua, &fmt, &string)?;
    text::register(lua, &fmt, &string)?;
    table::register(lua, &fmt)?;
    lua.globals().set("fmt", fmt)
}

pub fn register_host(lua: &Lua) -> mlua::Result<()> {
    let fmt: Table = lua.globals().get("fmt")?;
    ansi::register_host(lua, &fmt)
}
