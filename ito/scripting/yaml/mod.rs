mod comment;
mod edit;
mod typed;
pub mod value;

use crate::scripting::args::LuaExt;
use mlua::{Lua, LuaSerdeExt, Table, Value as LuaValue};
use yamlito::{BigNumbers, LayoutOptions, MergeKeys, ParseOptions, PlainDups};

use super::codec;
use crate::scripting::fmtpath::INTERNAL;
use crate::scripting::opts::{self, INDENT, Kind, NEWLINE, Opts, PRETTY, Spec};
use value::ParseOpts;

fn rt(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

pub(crate) const PARSE: &[Spec] = &[
    ("max_depth", Kind::Int(0)),
    ("duplicate_keys", Kind::Enum(&["error", "first", "last"])),
    crate::scripting::bignum::SPEC,
    ("merge_keys", Kind::Enum(&["error", "on", "literal"])),
    ("tags", Kind::Enum(&["error", "strip"])),
    ("documents", Kind::Bool),
];

pub(crate) const EDIT: &[Spec] = match PARSE.split_last() {
    Some((_, rest)) => rest,
    None => PARSE,
};

pub(crate) const TO_STRING: &[Spec] = &[
    PRETTY,
    INDENT,
    NEWLINE,
    ("seq_indent", Kind::Int(0)),
    ("documents", Kind::Bool),
];

pub(crate) const LAYOUT: &[Spec] = &[INDENT, NEWLINE, ("seq_indent", Kind::Int(0))];

pub(crate) fn parse_opts(o: &Opts) -> (ParseOptions, ParseOpts) {
    let mut popts = ParseOptions::default();
    if let Some(n) = o.int("max_depth") {
        popts.max_depth = n;
    }
    let mut conv = ParseOpts::default();
    match o.str("duplicate_keys") {
        Some("first") => conv.duplicate_keys = PlainDups::FirstWins,
        Some("last") => conv.duplicate_keys = PlainDups::LastWins,
        _ => {}
    }
    if o.str("big_numbers") == Some("string") {
        conv.big_numbers = BigNumbers::Str;
    }
    match o.str("merge_keys") {
        Some("on") => conv.merge_keys = MergeKeys::On,
        Some("literal") => conv.merge_keys = MergeKeys::Literal,
        _ => {}
    }
    conv.strip_tags = o.str("tags") == Some("strip");
    (popts, conv)
}

pub(crate) fn layout_opts(who: &str, o: &Opts) -> mlua::Result<LayoutOptions> {
    let mut layout = LayoutOptions::default();
    if let Some(n) = o.int("indent") {
        layout = layout.with_indent(n);
    }
    if let Some(n) = o.int("seq_indent") {
        layout = layout.with_seq_indent(n);
    }
    if let Some(n) = opts::newline(o) {
        layout = layout.with_newline(n);
    }
    layout
        .check()
        .map_err(|e| rt(format!("{who}: {}", edit::layout_message(&e))))?;
    Ok(layout)
}

fn parse(lua: &Lua, text: &str, opts: Option<LuaValue>) -> mlua::Result<LuaValue> {
    const WHO: &str = "yaml.parse";
    let o = Opts::read(WHO, opts, PARSE)?;
    let (popts, conv) = parse_opts(&o);
    let tree = yamlito::parse_with(text, &popts)
        .map_err(|e| rt(format!("{WHO}: {}", value::parse_refusal(&e).render(text))))?;
    let decode = conv.decode_typed();
    let fail = |r: value::Refusal, doc: Option<usize>| {
        let of = doc
            .map(|i| format!("document {}: ", i + 1))
            .unwrap_or_default();
        rt(format!("{WHO}: {of}{}", r.render(text)))
    };
    if o.bool("documents") == Some(true) {
        let docs = yamlito::Value::from_stream_with(&tree, &decode)
            .map_err(|e| fail(value::decode_refusal(&e), None))?;
        let out = lua.create_table_with_capacity(docs.len(), 0)?;
        for (i, doc) in docs.iter().enumerate() {
            let v = value::from_yaml_parsed(doc, &conv).map_err(|r| fail(r, Some(i)))?;
            let plain = codec::to_lua_conv(lua, &v, &conv.conv(), "")
                .map_err(|m| rt(format!("{WHO}: document {}: {m}", i + 1)))?;
            out.raw_set(i + 1, plain)?;
        }
        out.set_metatable(Some(lua.array_metatable()))?;
        Ok(LuaValue::Table(out))
    } else {
        let y = yamlito::Value::from_tree_with(&tree, &decode)
            .map_err(|e| fail(value::decode_refusal(&e), None))?;
        let v = value::from_yaml_parsed(&y, &conv).map_err(|r| fail(r, None))?;
        codec::to_lua_conv(lua, &v, &conv.conv(), "").map_err(|m| rt(format!("{WHO}: {m}")))
    }
}

fn to_string(lua: &Lua, data: LuaValue, opts: Option<LuaValue>) -> mlua::Result<String> {
    const WHO: &str = "yaml.to_string";
    const WHAT: &str = "yaml serialize error";
    let o = Opts::read(WHO, opts, TO_STRING)?;

    let layout = layout_opts(WHO, &o)?;
    let data = codec::to_data_for(lua, &data, "yaml")?;
    if o.bool("documents") == Some(true) {
        let docs = match data {
            crate::scripting::value::Value::Array(docs) => docs,

            crate::scripting::value::Value::Object(o) if o.is_empty() => Vec::new(),
            _ => {
                return Err(rt(format!(
                    "{WHAT}: {WHO} with `documents = true` takes an array of values"
                )));
            }
        };
        let mut built = Vec::new();
        for d in &docs {
            built.push(value::to_yaml_holes(d).map_err(rt)?);
        }
        let values: Vec<_> = built.iter().map(|b| b.value.clone()).collect();
        let text = yamlito::Value::to_multi_string_with(&values, &layout)
            .map_err(|e| rt(format!("{WHAT}: {}", build_message(&e))))?;
        let (mut holes, mut styles) = (Vec::new(), Vec::new());
        for (i, b) in built.iter().enumerate() {
            let at = |p: &[yamlito::SegBuf]| {
                let mut at = vec![yamlito::SegBuf::Document(i)];
                at.extend(p.iter().cloned());
                at
            };
            holes.extend(b.holes.iter().map(|h| (at(&h.path), h.spelling.clone())));
            styles.extend(b.styles.iter().map(|(p, st)| (at(p), *st)));
        }
        restyle(text, &layout, &holes, &styles)
    } else {
        let built = value::to_yaml_holes(&data).map_err(rt)?;
        let text = built
            .value
            .to_yaml_string_with(&layout)
            .map_err(|e| rt(format!("{WHAT}: {}", build_message(&e))))?;
        let holes: Vec<_> = built
            .holes
            .iter()
            .map(|h| (h.path.clone(), h.spelling.clone()))
            .collect();
        restyle(text, &layout, &holes, &built.styles)
    }
}

fn restyle(
    text: String,
    layout: &LayoutOptions,
    holes: &[(Vec<yamlito::SegBuf>, String)],
    styles: &[(Vec<yamlito::SegBuf>, crate::scripting::value::Style)],
) -> mlua::Result<String> {
    if styles.is_empty() && holes.is_empty() {
        return Ok(text);
    }
    let fail = |m: String| rt(format!("yaml serialize error: {m}"));
    let mut tree = yamlito::parse(&text).map_err(|_| fail(INTERNAL.to_string()))?;
    for (at, spelling) in holes {
        let segs = yamlito::path::segs(at);
        yamlito::edit::set(&mut tree, &segs, spelling.as_str(), layout)
            .map_err(|e| fail(edit::refusal(e)))?;
    }
    edit::apply_styles(&mut tree, layout, &[], styles).map_err(fail)?;
    Ok(tree.emit())
}

fn build_message(e: &yamlito::BuildError) -> String {
    use yamlito::BuildError as B;
    match e {
        B::TooDeep { max_depth } => format!("the value nests deeper than {max_depth} levels"),
        B::Layout(l) => edit::layout_message(l),
        B::Unparseable(_) => crate::scripting::fmtpath::INTERNAL.to_string(),

        _ => crate::scripting::fmtpath::UNHANDLED.to_string(),
    }
}

pub fn register(lua: &Lua) -> mlua::Result<()> {
    let module: Table = lua.create_table()?;
    module.set("any", crate::scripting::select::any(lua)?)?;
    module.set(
        "parse",
        lua.function(
            "yaml.parse",
            |lua, (text, opts): (mlua::LuaString, Option<LuaValue>)| {
                parse(lua, &codec::text_arg("yaml.parse", &text)?, opts)
            },
        )?,
    )?;
    module.set(
        "to_string",
        lua.function(
            "yaml.to_string",
            |lua, (data, opts): (LuaValue, Option<LuaValue>)| to_string(lua, data, opts),
        )?,
    )?;
    module.set(
        "edit",
        lua.function(
            "yaml.edit",
            |_, (text, opts): (mlua::LuaString, Option<LuaValue>)| {
                edit::new_cursor(&codec::text_arg("yaml.edit", &text)?, opts)
            },
        )?,
    )?;
    typed::register(lua, &module)?;
    lua.globals().set("yaml", module)?;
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

    fn eval<T: mlua::FromLuaMulti>(src: &str) -> T {
        lua()
            .load(src)
            .eval()
            .unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    fn err(src: &str) -> String {
        match lua().load(src).eval::<LuaValue>() {
            Ok(_) => panic!("expected an error: {src}"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn unknown_and_mistyped_options_are_errors() {
        let e = err(r#"return yaml.parse("a: 1", {bogus = true})"#);
        assert!(
            e.contains("yaml.parse: bad option `bogus` (expected `max_depth`: integer >= 0"),
            "{e}"
        );
        let e = err(r#"return yaml.parse("a: 1", {tags = "weird"})"#);
        assert!(e.contains("bad option `tags` (expected `max_depth`"), "{e}");
        let e = err(r#"return yaml.parse("a: 1", {documents = "yes"})"#);
        assert!(e.contains("bad option `documents`"), "{e}");
        let e = err(r#"return yaml.to_string({}, {pretty = 1})"#);
        assert!(e.contains("yaml.to_string: bad option `pretty`"), "{e}");
        let e = err(r#"return yaml.edit("a: 1", {documents = true})"#);
        assert!(e.contains("yaml.edit: bad option `documents`"), "{e}");
        let e = err(r#"return yaml.to_string({}, 3)"#);
        assert!(e.contains("options must be a table"), "{e}");
    }

    #[test]
    fn parse_errors_carry_line_and_column() {
        let e = err("return yaml.parse('a: 1\\nb: [')");
        assert!(
            e.contains("yaml.parse: ") && e.contains("at line 2, column"),
            "{e}"
        );
        let e = err("return yaml.parse('a: 1\\na: 2\\n')");
        assert!(
            e.contains("key \"a\" occurs twice") && e.contains("duplicate_keys"),
            "{e}"
        );
        let e = err("return yaml.parse('a:\\n  b: [x]\\n', {max_depth = 1})");
        assert!(e.contains("nesting deeper than 1 levels"), "{e}");
    }

    #[test]
    fn parse_converts_like_the_other_codecs() {
        let ok: bool = eval(
            r#"
            local t = yaml.parse("n: ~\ne:\ns: []\nm: {}\nl: [1, 2.5, x, true]\n")
            assert(t.n == null and t.e == null, "null is the null sentinel")
            assert(getmetatable(t.s) == getmetatable(table.array()), "array marker on a sequence")
            assert(getmetatable(t.l) == getmetatable(table.array()), "array marker on a sequence")
            assert(getmetatable(t.m) == nil, "no marker on a mapping")
            assert(#t.l == 4 and t.l[1] == 1 and t.l[2] == 2.5 and t.l[3] == "x" and t.l[4] == true)
            assert(yaml.parse("") == null and yaml.parse("---") == null)
            local t = yaml.parse("1: a\n2: b\n")
            assert(type(next(t)) == "string" and #t == 0, "a mapping with keys 1..n stays a mapping")
            return true
            "#,
        );
        assert!(ok);
    }

    #[test]
    fn documents_option_gives_an_array() {
        let (n, a, b): (i64, i64, i64) = eval(
            r#"local d = yaml.parse("a: 1\n---\na: 2\n", {documents = true})
               return #d, d[1].a, d[2].a"#,
        );
        assert_eq!((n, a, b), (2, 1, 2));
        let empty: bool = eval(
            r#"return getmetatable(yaml.parse("", {documents = true})) == getmetatable(table.array())"#,
        );
        assert!(empty);
        let e = err(r#"return yaml.parse("a: 1\n---\na: 2\n")"#);
        assert!(e.contains("documents = true"), "{e}");
        let e = err("return yaml.parse('a: 1\\n---\\nb: 1\\nb: 2\\n', {documents = true})");
        assert!(e.contains("document 2"), "{e}");
    }

    #[test]
    fn parse_options_opt_out_of_strictness() {
        let s: String = eval(
            r#"
            local d = yaml.parse("a: 1\na: 2\n", {duplicate_keys = "last"})
            local f = yaml.parse("a: 1\na: 2\n", {duplicate_keys = "first"})
            local t = yaml.parse("a: !Ref x\n", {tags = "strip"})
            local b = yaml.parse("n: 18446744073709551616\n", {big_numbers = "string"})
            local m = yaml.parse("a: &x {k: 1}\nb: {<<: *x}\n", {merge_keys = "on"})
            local l = yaml.parse("a: &x {k: 1}\nb: {<<: *x}\n", {merge_keys = "literal"})
            return table.concat({d.a, f.a, t.a, b.n, m.b.k, tostring(l.b["<<"].k)}, ",")
            "#,
        );
        assert_eq!(s, "2,1,x,18446744073709551616,1,1");
    }

    #[test]
    fn to_string_sorts_keys_and_follows_the_codec_rules() {
        let out: String = eval(
            r#"return yaml.to_string({zeta = 1, alpha = {m = 1, b = 2}, beta = 3, Gamma = 4})"#,
        );
        assert_eq!(out, "Gamma: 4\nalpha:\n  b: 2\n  m: 1\nbeta: 3\nzeta: 1\n");
        let out: String = eval(
            r#"return yaml.to_string({nothing = null, e = {}, s = table.array(), l = {1, "x", true}, f = 1.5, i = 3})"#,
        );
        assert_eq!(
            out,
            "e: {}\nf: 1.5\ni: 3\nl:\n  - 1\n  - x\n  - true\nnothing: null\ns: []\n"
        );
        let scalars: String = eval(
            r#"return yaml.to_string("x") .. yaml.to_string(null) .. yaml.to_string(nil) .. yaml.to_string({1})"#,
        );
        assert_eq!(scalars, "x\nnull\nnull\n- 1\n");
        let e = err(r#"return yaml.to_string({a = {b = print}})"#);
        assert!(
            e.contains("yaml serialize error at `a.b`: a function cannot be represented"),
            "{e}"
        );
        let e = err("local t = {} t.t = t return yaml.to_string(t)");
        assert!(e.contains("nested too deeply"), "{e}");
    }

    #[test]
    fn to_string_layout_options() {
        let out: String =
            eval(r#"return yaml.to_string({a = {b = {1}}}, {indent = 4, seq_indent = 0})"#);
        assert_eq!(out, "a:\n    b:\n    - 1\n");

        let (a, b): (String, String) =
            eval(r#"return yaml.to_string({a = {1}}), yaml.to_string({a = {1}}, {pretty = true})"#);
        assert_eq!(a, b);
        let out: String = eval(r#"return yaml.to_string({a = 1, b = 2}, {newline = "crlf"})"#);
        assert_eq!(out, "a: 1\r\nb: 2\r\n");
        let e = err(r#"return yaml.to_string({a = 1}, {indent = 0})"#);
        assert!(
            e.contains("yaml.to_string: indent 0 cannot be written"),
            "{e}"
        );
        let e = err(r#"return yaml.to_string({a = 1}, {seq_indent = 12})"#);
        assert!(
            e.contains("yaml.to_string: seq_indent 12 is too wide"),
            "{e}"
        );
    }

    #[test]
    fn to_string_documents() {
        let out: String = eval(
            r#"return yaml.to_string({{zeta = 1, alpha = 2}, {b = {d = 1, c = 2}, a = 1}}, {documents = true})"#,
        );
        assert_eq!(out, "alpha: 2\nzeta: 1\n---\na: 1\nb:\n  c: 2\n  d: 1\n");
        let empty: (String, String) = eval(
            r#"return yaml.to_string({}, {documents = true}), yaml.to_string(table.array(), {documents = true})"#,
        );
        assert_eq!(empty, (String::new(), String::new()));
        let e = err(r#"return yaml.to_string({a = 1}, {documents = true})"#);
        assert!(e.contains("takes an array of values"), "{e}");
    }

    #[test]
    fn strings_that_look_like_other_types_round_trip() {
        let ok: bool = eval(
            r#"
            local v = {a = "1", b = "true", c = "null", d = "", e = "x: y", f = "- z", g = "1.5", h = "yes"}
            local back = yaml.parse(yaml.to_string(v))
            for k, x in pairs(v) do assert(back[k] == x, k) end
            return true
            "#,
        );
        assert!(ok);
    }
}

#[cfg(test)]
mod array_marker_tests {
    use super::*;
    use mlua::LuaSerdeExt;

    fn marked(src: &str) -> bool {
        let lua = Lua::new();
        register(&lua).unwrap();
        let t: mlua::Table = lua.load(src).eval().unwrap();
        t.metatable().is_some_and(|m| m == lua.array_metatable())
    }

    #[test]
    fn empty_lists_are_marked() {
        for src in [
            "return yaml.edit('a: {}'):get({'a'}):keys()",
            "return yaml.edit('a: []'):items({'a'})",
            "return yaml.edit('a: []'):select({'zz', any})",
            "return yaml.edit('a: 1\\n'):fix('trim_trailing_whitespace').skipped",
            "return yaml.parse('[]')",
            "return yaml.parse('a: []').a",
            "return yaml.parse('', {documents = true})",
        ] {
            assert!(marked(src), "{src}");
        }
    }
}
