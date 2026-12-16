mod builders;
mod edit;
mod hints;
pub(crate) mod typed;
pub(crate) mod value;

use crate::scripting::args::LuaExt;
use mlua::{Lua, Table, Value as LuaValue};
use tomlito::{DecodeOptions, DuplicateKeys, LayoutOptions, ParseOptions, Value as TomlValue};

use super::codec::{self, text_arg};
use crate::scripting::opts::{self, INDENT, Kind, MAX_DEPTH, NEWLINE, Opts, PRETTY, Spec};

pub fn register(lua: &Lua) -> mlua::Result<()> {
    let module = lua.create_table()?;
    module.set("any", crate::scripting::select::any(lua)?)?;

    module.set(
        "parse",
        lua.function(
            "toml.parse",
            |lua, (text, opts): (mlua::LuaString, Option<Table>)| {
                let text = text_arg("toml.parse", &text)?;
                let opts = ReadOpts::parse(opts, "toml.parse")?;
                let tree = tomlito::parse_with(&text, &opts.parse)
                    .map_err(|e| located("toml.parse", &text, e.offset, &e.message))?;
                let value = TomlValue::from_tree_with(&tree, &opts.decode)
                    .map_err(|e| located("toml.parse", &text, e.offset, &e.message))?;
                let data = value::from_toml(&value);
                let conv = codec::Conv {
                    big: opts.big,
                    ..Default::default()
                };
                codec::to_lua_conv(lua, &data, &conv, "")
                    .map_err(|m| mlua::Error::runtime(format!("toml.parse: {m}")))
            },
        )?,
    )?;

    module.set(
        "to_string",
        lua.function(
            "toml.to_string",
            |lua, (data, opts): (LuaValue, Option<Table>)| {
                let layout = layout_opts(opts)?;
                let data = codec::to_data_for(lua, &data, "toml")?;
                if !matches!(data, crate::scripting::value::Value::Object(_)) {
                    return Err(mlua::Error::runtime(format!(
                        "toml.to_string: expected a table, got {}",
                        value::kind_name(&data)
                    )));
                }
                let toml = value::to_toml(&data).map_err(mlua::Error::runtime)?;
                if !hints::has_hints(&data) {
                    return toml.to_toml_string_with(&layout).map_err(|e| {
                        mlua::Error::runtime(format!("toml.to_string: {}", build_message(&e)))
                    });
                }
                hints::to_string(&data, &layout).map_err(mlua::Error::runtime)
            },
        )?,
    )?;

    module.set(
        "edit",
        lua.function(
            "toml.edit",
            |lua, (text, opts): (mlua::LuaString, Option<Table>)| {
                let text = text_arg("toml.edit", &text)?;
                let opts = ReadOpts::parse(opts, "toml.edit")?;
                let tree = tomlito::parse_with(&text, &opts.parse)
                    .map_err(|e| located("toml.edit", &text, e.offset, &e.message))?;
                lua.create_userdata(crate::scripting::views::View::root(edit::Edit::new(
                    tree,
                    opts.decode,
                    opts.big,
                )))
            },
        )?,
    )?;

    typed::register(lua, &module)?;
    builders::register(lua, &module)?;

    lua.globals().set("toml", module)?;
    Ok(())
}

pub(crate) fn layout_message(e: &tomlito::LayoutError) -> String {
    match e {
        tomlito::LayoutError::TooWide(x) => crate::scripting::fmtpath::too_wide(x),
        _ => crate::scripting::fmtpath::UNHANDLED.to_string(),
    }
}

pub(crate) fn build_message(e: &tomlito::BuildError) -> String {
    use crate::scripting::fmtpath;
    match e {
        tomlito::BuildError::RootNotTable { .. } => {
            "the root of a document must be a table".to_string()
        }
        tomlito::BuildError::TooDeep { max_depth } => {
            format!("the value nests deeper than {max_depth} levels")
        }
        tomlito::BuildError::Layout(l) => layout_message(l),
        tomlito::BuildError::Internal { .. } => fmtpath::INTERNAL.to_string(),
        _ => fmtpath::UNHANDLED.to_string(),
    }
}

pub(crate) fn located(
    who: &str,
    text: &str,
    offset: tomlito::TextSize,
    message: &str,
) -> mlua::Error {
    mlua::Error::runtime(format!(
        "{who}: {}",
        crate::scripting::fmtpath::located(message, text, u32::from(offset) as usize)
    ))
}

const BLANK_LINES: Spec = ("blank_lines", Kind::Bool);

const LAYOUT: &[Spec] = &[INDENT, NEWLINE, BLANK_LINES];
const TO_STRING: &[Spec] = &[PRETTY, INDENT, NEWLINE, BLANK_LINES];
const READ: &[Spec] = &[
    MAX_DEPTH,
    ("duplicate_keys", Kind::Enum(&["error", "last"])),
    crate::scripting::bignum::SPEC,
];

pub(crate) fn apply_layout(layout: &mut LayoutOptions, o: &Opts) {
    if let Some(n) = o.int("indent") {
        layout.indent = Some(n);
    }
    if let Some(n) = opts::newline(o) {
        layout.newline = Some(n);
    }
    if let Some(b) = o.bool("blank_lines") {
        layout.blank_lines = Some(b);
    }
}

pub(crate) fn layout_edit(layout: &mut LayoutOptions, opts: Option<LuaValue>) -> mlua::Result<()> {
    let o = Opts::read("toml.edit: layout", opts, LAYOUT)?;
    apply_layout(layout, &o);
    Ok(())
}

fn layout_opts(opts: Option<Table>) -> mlua::Result<LayoutOptions> {
    let o = Opts::read("toml.to_string", opts.map(LuaValue::Table), TO_STRING)?;
    let mut layout = LayoutOptions::default();
    apply_layout(&mut layout, &o);
    Ok(layout)
}

pub(crate) struct ReadOpts {
    pub parse: ParseOptions,
    pub decode: DecodeOptions,
    pub big: crate::scripting::bignum::Big,
}

impl ReadOpts {
    pub fn parse(opts: Option<Table>, who: &str) -> mlua::Result<Self> {
        let o = Opts::read(who, opts.map(LuaValue::Table), READ)?;
        let mut parse = ParseOptions::default();
        let mut decode = DecodeOptions::default();
        if let Some(n) = o.int("max_depth") {
            parse.max_depth = n;
        }
        if o.str("duplicate_keys") == Some("last") {
            decode.duplicate_keys = DuplicateKeys::Last;
        }
        Ok(ReadOpts {
            parse,
            decode,
            big: crate::scripting::bignum::Big::of(&o),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> Lua {
        let lua = Lua::new();
        crate::scripting::null::register(&lua).unwrap();
        codec::register_array(&lua).unwrap();
        register(&lua).unwrap();
        lua
    }

    fn ev<T: mlua::FromLua>(src: &str) -> T {
        lua().load(src).eval().unwrap()
    }

    fn err(src: &str) -> String {
        lua().load(src).eval::<LuaValue>().unwrap_err().to_string()
    }

    #[test]
    fn round_trip_with_empty_array() {
        let out: String = ev(r#"return toml.to_string(toml.parse("a = []\n[t]\nb = 1\n"))"#);
        assert_eq!(out, "a = []\n\n[t]\nb = 1\n");
    }

    #[test]
    fn datetime_is_a_string() {
        assert_eq!(
            ev::<String>(r#"return toml.parse("d = 1979-05-27T07:32:00Z").d"#),
            "1979-05-27T07:32:00Z"
        );
    }

    #[test]
    fn null_and_non_table_raise() {
        assert!(err("return toml.to_string({a = {b = null}})").contains("`a.b`: TOML has no null"));
        assert!(
            err("return toml.to_string(table.array())")
                .contains("toml.to_string: expected a table, got array")
        );
        assert!(err("return toml.to_string(1)").contains("got number"));
        assert!(err("return toml.to_string({1, x = 2})").contains("mixed"));
    }

    #[test]
    fn parse_error_has_line_and_column() {
        let e = err("return toml.parse('a = 1\\nb = ')");
        assert!(e.contains("toml.parse: "), "{e}");
        assert!(e.contains("at line 2, column"), "{e}");
    }

    #[test]
    fn duplicate_keys_option() {
        assert!(err("return toml.parse('a = 1\\na = 2')").contains("toml.parse"));
        assert_eq!(
            ev::<i64>("return toml.parse('a = 1\\na = 2', {duplicate_keys = 'last'}).a"),
            2
        );
    }

    #[test]
    fn unknown_and_mistyped_options_raise() {
        assert!(
            err("return toml.parse('', {x = 1})").contains("bad option `x` (expected `max_depth`")
        );
        assert!(err("return toml.parse('', {max_depth = 'a'})").contains("bad option `max_depth`"));
        assert!(err("return toml.to_string({}, {nope = true})").contains("bad option `nope`"));
        assert!(err("return toml.edit('', {pretty = true})").contains("toml.edit: bad option"));
        assert!(err("return toml.to_string({}, {indent = 99})").contains("too wide"));
    }

    #[test]
    fn layout_options() {
        let s: String =
            ev("return toml.to_string({a = 1, t = {b = 2}}, {indent = 2, blank_lines = false})");
        assert_eq!(s, "a = 1\n[t]\n  b = 2\n");
        let s: String = ev("return toml.to_string({a = 1}, {newline = 'crlf', pretty = true})");
        assert_eq!(s, "a = 1\r\n");
    }
}
