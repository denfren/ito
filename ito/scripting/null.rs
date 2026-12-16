use mlua::{Lua, LuaSerdeExt};

pub fn register(lua: &Lua) -> mlua::Result<()> {
    lua.globals().set("null", lua.null())
}
