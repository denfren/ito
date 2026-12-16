#[derive(Debug, Clone, Default)]
pub struct Argv(pub Vec<String>);

pub fn register(lua: &mlua::Lua, argv: Argv) -> mlua::Result<()> {
    lua.globals().set(
        "argv",
        crate::scripting::codec::array(lua, lua.create_sequence_from(argv.0)?),
    )?;
    Ok(())
}
