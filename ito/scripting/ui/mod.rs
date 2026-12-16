pub mod progress;
pub mod prompt;

use mlua::{Lua, Result as LuaResult, Table};

pub fn register(lua: &Lua) -> LuaResult<()> {
    progress::reset();
    let module = lua.create_table()?;

    let prompt_table: Table = prompt::module(lua)?;
    module.set("prompt", prompt_table)?;

    let progress_table: Table = progress::module(lua)?;
    module.set("progress", progress_table)?;

    lua.globals().set("ui", module)?;
    Ok(())
}
