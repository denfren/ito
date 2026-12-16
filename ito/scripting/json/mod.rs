mod edit;
mod typed;
pub mod value;

use crate::scripting::args::LuaExt;
use jsonito::{
    DecodeOptions, DuplicateKeys, LayoutOptions, ParseError, ParseOptions, ValueError,
    ValueErrorKind,
};
use mlua::{Lua, Table, Value as LuaValue};

use super::codec;
use crate::scripting::bignum;
use crate::scripting::fmtpath;
use crate::scripting::opts::{self, INDENT, Kind, MAX_DEPTH, NEWLINE, Opts, PRETTY, Spec};

pub(crate) const DUPLICATE_KEYS: Spec = (
    "duplicate_keys",
    Kind::Enum(&["error", "keep", "first", "last"]),
);

pub(crate) const TRAILING_COMMAS: Spec = ("trailing_commas", Kind::Bool);

pub(crate) fn parse_options(o: &Opts) -> ParseOptions {
    let mut p = ParseOptions::default()
        .with_allow_trailing_commas(o.bool("trailing_commas").unwrap_or(false));
    if let Some(d) = o.int("max_depth") {
        p = p.with_max_depth(d);
    }
    p
}

pub(crate) fn decode_options(o: &Opts) -> DecodeOptions {
    let d = match o.str("duplicate_keys") {
        Some("keep") => DuplicateKeys::Keep,
        Some("first") => DuplicateKeys::First,
        Some("last") => DuplicateKeys::Last,
        _ => DuplicateKeys::Error,
    };
    DecodeOptions::default().with_duplicate_keys(d)
}

pub(crate) fn layout_options(o: &Opts, mut l: LayoutOptions) -> LayoutOptions {
    if let Some(n) = o.int("indent") {
        l = l.with_indent(n);
    }
    if let Some(n) = opts::newline(o) {
        l = l.with_newline(n);
    }
    if let Some(t) = o.bool("trailing_newline") {
        l = l.with_trailing_newline(t);
    }
    l
}

pub(crate) fn err(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

pub(crate) fn parse_error(who: &str, e: &ParseError, text: &str) -> mlua::Error {
    err(format!(
        "{who}: {}",
        fmtpath::located(&e.message, text, u32::from(e.offset) as usize)
    ))
}

pub(crate) fn layout_message(e: &jsonito::LayoutError) -> String {
    match e {
        jsonito::LayoutError::TooWide(x) => fmtpath::too_wide(x),
        _ => fmtpath::UNHANDLED.to_string(),
    }
}

fn build_message(e: &jsonito::BuildError) -> String {
    match e {
        jsonito::BuildError::Layout(l) => layout_message(l),
        jsonito::BuildError::TooDeep { max_depth } => {
            format!("the value nests deeper than {max_depth} levels")
        }
        jsonito::BuildError::Internal(_) => fmtpath::INTERNAL.to_string(),
        _ => fmtpath::UNHANDLED.to_string(),
    }
}

pub(crate) fn value_error(who: &str, e: &ValueError, text: &str) -> mlua::Error {
    let mut msg = fmtpath::located(&e.message, text, u32::from(e.offset) as usize);
    if e.kind == ValueErrorKind::DuplicateKey {
        msg.push_str(
            " (set `duplicate_keys` to \"first\", \"last\" or \"keep\" to read it; \
             `json.edit` reads such a document as it is)",
        );
    }
    err(format!("{who}: {msg}"))
}

fn parse(lua: &Lua, text: &str, opts: Option<Table>) -> mlua::Result<LuaValue> {
    const WHO: &str = "json.parse";
    let o = Opts::read(
        WHO,
        opts.map(LuaValue::Table),
        &[
            MAX_DEPTH,
            DUPLICATE_KEYS,
            TRAILING_COMMAS,
            ("documents", Kind::Bool),
            bignum::SPEC,
        ],
    )?;
    let big = bignum::Big::of(&o);
    let documents = o.bool("documents").unwrap_or(false);
    let popts = parse_options(&o).with_multiple_documents(documents);
    let tree = jsonito::parse_with(text, &popts).map_err(|e| parse_error(WHO, &e, text))?;
    let dopts = decode_options(&o);
    let convert = |v: &jsonito::Value| {
        let plain = value::from_json(v);
        codec::to_lua_conv(
            lua,
            &plain,
            &codec::Conv {
                big,
                ..Default::default()
            },
            "",
        )
        .map_err(|m| err(format!("{WHO}: {m}")))
    };
    if documents {
        let docs = jsonito::Value::from_stream_with(&tree, &dopts)
            .map_err(|e| value_error(WHO, &e, text))?;
        let t = lua.create_table_with_capacity(docs.len(), 0)?;
        for (i, d) in docs.iter().enumerate() {
            t.raw_set(i + 1, convert(d)?)?;
        }
        t.set_metatable(Some(mlua::LuaSerdeExt::array_metatable(lua)))?;
        Ok(LuaValue::Table(t))
    } else {
        let v = jsonito::Value::from_tree_with(&tree, &dopts)
            .map_err(|e| value_error(WHO, &e, text))?;
        convert(&v)
    }
}

fn to_string(lua: &Lua, data: &LuaValue, opts: Option<Table>) -> mlua::Result<String> {
    const WHO: &str = "json.to_string";
    let o = Opts::read(
        WHO,
        opts.map(LuaValue::Table),
        &[
            PRETTY,
            INDENT,
            NEWLINE,
            ("trailing_newline", Kind::Bool),
            ("documents", Kind::Bool),
        ],
    )?;
    let plain = codec::to_data_for(lua, data, "json")?;
    let documents = o.bool("documents").unwrap_or(false);

    let pretty_indent = o.pretty_indent(2);
    let pretty = pretty_indent.is_some();
    let mut layout = LayoutOptions::default();
    if let Some(width) = pretty_indent {
        layout = layout.with_indent(width).with_trailing_newline(true);
    }
    if documents {
        layout = LayoutOptions::default().with_trailing_newline(true);
        if pretty {
            return Err(err(format!(
                "{WHO}: `documents` writes one compact value per line, it cannot be `pretty`"
            )));
        }
    }
    let layout = layout_options(&o, layout);

    let to_json = |v: &super::value::Value| {
        value::to_json(v).map_err(|m| err(format!("json serialize error: {m}")))
    };
    let out = if documents {
        let super::value::Value::Array(items) = &plain else {
            return Err(err(format!("{WHO}: `documents` needs an array of values")));
        };
        let docs = items
            .iter()
            .map(to_json)
            .collect::<mlua::Result<Vec<_>>>()?;
        jsonito::Value::to_multi_string_with(&docs, &layout)
    } else {
        to_json(&plain)?.to_json_string_with(&layout)
    };
    out.map_err(|e| err(format!("{WHO}: {}", build_message(&e))))
}

pub fn register(lua: &Lua) -> mlua::Result<()> {
    let module = lua.create_table()?;
    module.set("any", crate::scripting::select::any(lua)?)?;
    module.set(
        "parse",
        lua.function(
            "json.parse",
            |lua, (text, opts): (mlua::LuaString, Option<Table>)| {
                parse(lua, &codec::text_arg("json.parse", &text)?, opts)
            },
        )?,
    )?;
    module.set(
        "to_string",
        lua.function(
            "json.to_string",
            |lua, (data, opts): (LuaValue, Option<Table>)| to_string(lua, &data, opts),
        )?,
    )?;
    edit::register(lua, &module)?;
    typed::register(lua, &module)?;
    lua.globals().set("json", module)?;
    Ok(())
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

    fn fail(src: &str) -> String {
        lua().load(src).eval::<LuaValue>().unwrap_err().to_string()
    }

    #[test]
    fn unknown_and_mistyped_options_are_errors() {
        let e = fail("return json.parse('1', {nope = 1})");
        assert!(
            e.contains("json.parse: bad option `nope` (expected `max_depth`: integer >= 1"),
            "{e}"
        );
        assert!(
            fail("return json.parse('1', {max_depth = 'x'})").contains("bad option `max_depth`")
        );
        assert!(fail("return json.to_string({}, {pretty = 1})").contains("bad option `pretty`"));
        assert!(
            fail("return json.to_string({}, {newline = 'cr'})").contains("bad option `newline`")
        );
    }

    #[test]
    fn parse_error_has_line_and_column() {
        let e = fail("return json.parse('{\\n  \"a\": ,\\n}')");
        assert!(
            e.contains("json.parse:") && e.contains("at line 2, column 8"),
            "{e}"
        );
    }

    #[test]
    fn duplicate_keys_modes() {
        let e = fail(r#"return json.parse('{"a":1,"a":2}')"#);
        assert!(e.contains("duplicate_keys"), "{e}");
        assert_eq!(
            ev::<i64>(r#"return json.parse('{"a":1,"a":2}', {duplicate_keys = "first"}).a"#),
            1
        );
        assert_eq!(
            ev::<i64>(r#"return json.parse('{"a":1,"a":2}', {duplicate_keys = "last"}).a"#),
            2
        );
        assert_eq!(
            ev::<i64>(r#"return json.parse('{"a":1,"a":2}', {duplicate_keys = "keep"}).a"#),
            2
        );
    }

    #[test]
    fn max_depth() {
        assert!(fail("return json.parse('[[[1]]]', {max_depth = 2})").contains("json.parse:"));
        assert_eq!(
            ev::<i64>("return json.parse('[[1]]', {max_depth = 2})[1][1]"),
            1
        );
    }

    #[test]
    fn trailing_commas_are_opt_in() {
        assert!(fail("return json.parse('[1,2,]')").contains("trailing comma is not allowed"));
        assert_eq!(
            ev::<i64>("return #json.parse('[1,2,]', {trailing_commas = true})"),
            2
        );
        assert_eq!(
            ev::<i64>("return json.parse('{\"a\":1,}', {trailing_commas = true}).a"),
            1
        );
        assert!(fail("return json.parse('[,]', {trailing_commas = true})").contains("json.parse:"));
        assert!(
            fail("return json.parse('[1]', {trailing_commas = 1})").contains("trailing_commas")
        );

        assert_eq!(
            ev::<String>(
                "local c = json.edit('[1, 2,]', {trailing_commas = true}); \
                 c:insert({}, nil, 3); return c:to_string()"
            ),
            "[1, 2, 3,]"
        );
        assert!(fail("return json.edit('[1,]')").contains("json.edit:"));
    }

    #[test]
    fn documents_both_ways() {
        assert_eq!(
            ev::<i64>("return #json.parse('1\\n{\"a\":2}\\n', {documents = true})"),
            2
        );
        assert!(fail("return json.parse('1 2')").contains("json.parse:"));
        assert_eq!(
            ev::<String>("return json.to_string({1, {a = 2}}, {documents = true})"),
            "1\n{\"a\":2}\n"
        );
        assert!(fail("return json.to_string({a = 1}, {documents = true})").contains("array"));
    }

    #[test]
    fn pretty_indent_newline() {
        assert_eq!(
            ev::<String>("return json.to_string({a = {1}})"),
            r#"{"a":[1]}"#
        );
        assert_eq!(
            ev::<String>("return json.to_string({a = {1}}, {pretty = true})"),
            "{\n  \"a\": [\n    1\n  ]\n}\n"
        );
        assert_eq!(
            ev::<String>("return json.to_string({a = 1}, {indent = 4})"),
            "{\n    \"a\": 1\n}\n"
        );
        assert_eq!(
            ev::<String>(
                "return json.to_string({a = 1}, {pretty = true, trailing_newline = false})"
            ),
            "{\n  \"a\": 1\n}"
        );
        assert_eq!(
            ev::<String>("return json.to_string({a = 1}, {indent = 1, newline = 'crlf'})"),
            "{\r\n \"a\": 1\r\n}\r\n"
        );
        assert!(fail("return json.to_string({}, {indent = 99})").contains("too wide"));
    }

    #[test]
    fn serialize_errors_name_the_path() {
        let e = fail("return json.to_string({a = {0/0}})");
        assert!(e.contains("NaN has no JSON form at `a[1]`"), "{e}");
        assert!(fail("return json.to_string({a = {1, x = 2}})").contains("mixed table"));
    }

    #[test]
    fn null_and_array_marker_round_trip() {
        assert_eq!(
            ev::<String>("return json.to_string(json.parse('{\"a\":[],\"b\":null}'))"),
            r#"{"a":[],"b":null}"#
        );
        assert!(ev::<bool>("return json.parse('[null]')[1] == null"));
    }
}
