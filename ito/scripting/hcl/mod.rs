mod builder;
mod edit;
pub mod expr;
mod paths;
pub(crate) mod typed;
pub mod value;

use crate::scripting::args::LuaExt;
use hclito::ast::Pick;
use hclito::{DecodeOptions, Document, DuplicateKeys, LayoutOptions, ParseOptions};
use mlua::{Lua, Table, Value as LuaValue};

use crate::scripting::codec;
use crate::scripting::opts::{
    self, INDENT, Kind, MAX_DEPTH, NEWLINE, Opts, PRETTY, Spec, type_name,
};

use self::value::Dup;

pub use builder::{HclBlock, HclBody};
pub use edit::HclCursor;
pub use expr::HclExpr;

type Result<T> = mlua::Result<T>;

pub(crate) fn err(msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(msg.to_string())
}

pub(crate) fn layout_message(e: &hclito::LayoutError) -> String {
    match e {
        hclito::LayoutError::TooWide(x) => crate::scripting::fmtpath::too_wide(x),
        _ => crate::scripting::fmtpath::UNHANDLED.to_string(),
    }
}

pub(crate) fn build_message(e: &hclito::BuildError) -> String {
    use crate::scripting::fmtpath;
    match e {
        hclito::BuildError::NotAnObject => "only an object can be a body".to_string(),
        hclito::BuildError::InvalidKey { key } => {
            format!("{key:?} is not an identifier, so it cannot be an attribute name")
        }
        hclito::BuildError::TooDeep { max_depth } => {
            format!("the value nests deeper than {max_depth} levels")
        }
        hclito::BuildError::Layout(l) => format!("invalid layout: {}", layout_message(l)),
        hclito::BuildError::InvalidTemplate { message } => {
            format!("the value cannot be written as a valid template: {message}")
        }
        hclito::BuildError::Internal(_) => fmtpath::INTERNAL.to_string(),
        _ => fmtpath::UNHANDLED.to_string(),
    }
}

pub(crate) fn located(text: &str, offset: usize, message: &str) -> String {
    crate::scripting::fmtpath::located(message, text, offset)
}

pub(crate) const LAYOUT_KEYS: &[Spec] = &[PRETTY, INDENT, NEWLINE, ("align_equals", Kind::Bool)];

pub(crate) fn layout_of(o: &Opts) -> LayoutOptions {
    let mut l = LayoutOptions::default();
    if let Some(n) = o.int("indent") {
        l = l.with_indent(n);
    }
    if let Some(n) = opts::newline(o) {
        l = l.with_newline(n);
    }
    if let Some(b) = o.bool("align_equals") {
        l = l.with_align_equals(b);
    }
    l
}

pub(crate) struct ReadOpts {
    pub parse: ParseOptions,
    pub decode: DecodeOptions,
    pub dup: Dup,

    pub pick: hclito::ast::Pick,
}

pub(crate) const READ_KEYS: &[Spec] = &[
    MAX_DEPTH,
    ("duplicate_keys", Kind::Enum(&["error", "first", "last"])),
];

impl ReadOpts {
    pub(crate) fn new(o: &Opts) -> ReadOpts {
        let mut parse = ParseOptions::default();
        let mut decode = DecodeOptions::default();
        if let Some(n) = o.int("max_depth") {
            parse = parse.with_max_depth(n);
        }

        let (keys, dup, pick) = match o.str("duplicate_keys") {
            Some("last") => (DuplicateKeys::Last, Dup::Last, Pick::Last),
            Some("first") => (DuplicateKeys::Keep, Dup::First, Pick::First),
            _ => (DuplicateKeys::Error, Dup::Last, Pick::Error),
        };
        decode = decode.with_duplicate_keys(keys);
        ReadOpts {
            parse,
            decode,
            dup,
            pick,
        }
    }
}

pub(crate) fn decode_doc(
    who: &str,
    doc: &Document,
    path: Option<&[hclito::Seg<'_>]>,
    r: &ReadOpts,
    read: value::Read,
) -> Result<Option<crate::scripting::value::Value>> {
    decode_doc_split(who, doc, path, r, read)?
        .map(|v| v.map_err(|u| u.error))
        .transpose()
}

pub(crate) struct Unreadable {
    pub error: mlua::Error,

    pub expr: bool,
}

pub(crate) fn decode_doc_split(
    who: &str,
    doc: &Document,
    path: Option<&[hclito::Seg<'_>]>,
    r: &ReadOpts,
    read: value::Read,
) -> Result<Option<std::result::Result<crate::scripting::value::Value, Unreadable>>> {
    let original = doc.text();
    let (sanitized, repl, holes) = if read == value::Read::Spec {
        let (text, repl, holes) = value::placeholder_expressions(doc);
        (
            Some(Document::parse_recover_with(&text, doc.options())),
            repl,
            holes,
        )
    } else {
        (None, Vec::new(), value::Holes::default())
    };
    let d = sanitized.as_ref().unwrap_or(doc);
    let fail = |e: hclito::ValueError| {
        let expr = matches!(
            e.kind,
            hclito::ValueErrorKind::NeedsEvaluation | hclito::ValueErrorKind::Template
        );
        let offset = value::map_offset(&repl, usize::from(e.offset));
        let hint = if e.kind == hclito::ValueErrorKind::NeedsEvaluation
            || e.kind == hclito::ValueErrorKind::Template
        {
            "; read its text with `c:get_raw(path)`"
        } else {
            ""
        };
        Unreadable {
            error: err(located(
                original,
                offset,
                &format!("{who}: {}{hint}", e.message),
            )),
            expr,
        }
    };
    let decoded = match path {
        None => match d.value_with(&r.decode) {
            Ok(v) => v,
            Err(e) => return Ok(Some(Err(fail(e)))),
        },
        Some(p) => {
            let node = hclito::ast::get_with(d.tree(), p, r.pick).map_err(|e| match &e {
                hclito::KeyError::Ambiguous(_) => err(format!(
                    "{who}: {} (reading `{}`; set `duplicate_keys` to \"first\" or \"last\" in `hcl.edit` to read it)",
                    edit::key_message(&e, doc),
                    crate::scripting::fmtpath::render(&hclito::path::to_bufs(p)),
                )),
                other => err(format!("{who}: {}", edit::key_message(other, doc))),
            })?;
            let Some(node) = node else { return Ok(None) };
            match hclito::Value::from_node_with(&node, &r.decode) {
                Ok(v) => v,
                Err(e) => return Ok(Some(Err(fail(e)))),
            }
        }
    };
    let cx = value::From {
        dup: r.dup,
        read,
        holes: &holes,
        text: original,
    };
    Ok(Some(value::from_hcl(&decoded, &cx).map_err(|m| {
        Unreadable {
            error: match path {
                Some(p) if !p.is_empty() => err(format!(
                    "{who}: get {}: {m}",
                    crate::scripting::fmtpath::render(&hclito::path::to_bufs(p))
                )),
                _ => err(format!("{who}: {m}")),
            },
            expr: false,
        }
    })))
}

fn parse(lua: &Lua, text: String, opts: Option<LuaValue>) -> Result<LuaValue> {
    let o = Opts::read("hcl.parse", opts, READ_KEYS)?;
    let r = ReadOpts::new(&o);
    let doc = Document::parse_with(&text, &r.parse).map_err(|e| {
        err(located(
            &text,
            usize::from(e.offset),
            &format!("hcl.parse: {}", e.message),
        ))
    })?;
    let v = decode_doc("hcl.parse", &doc, None, &r, value::Read::Spec)?.expect("the root exists");
    codec::to_lua(lua, &v)
}

fn to_string(lua: &Lua, data: LuaValue, opts: Option<LuaValue>, body: bool) -> Result<String> {
    let who = if body {
        "hcl.to_body_string"
    } else {
        "hcl.to_string"
    };
    let o = Opts::read(who, opts, LAYOUT_KEYS)?;
    let layout = layout_of(&o);
    if body && !matches!(&data, LuaValue::Table(_)) {
        return Err(err(format!(
            "{who}: expected a table, got {}",
            type_name(&data)
        )));
    }
    let v = codec::to_data_for(lua, &data, "hcl")?;
    if body && !v.is_object() {
        return Err(err(format!("{who}: expected a table, got array")));
    }
    let (hv, fill) = value::to_hcl(&v, "").map_err(|m| err(format!("hcl serialize error: {m}")))?;
    let out = if body {
        hv.to_hcl_template_string_with(&layout)
    } else {
        hv.to_expr_template_string_with(&layout)
    };
    let out = out.map_err(|e| err(format!("{who}: {}", build_message(&e))))?;
    fill.fill(&out).map_err(|m| err(format!("{who}: {m}")))
}

pub fn register(lua: &Lua) -> Result<()> {
    let module: Table = lua.create_table()?;

    module.set(
        "parse",
        lua.function(
            "hcl.parse",
            |lua, (text, opts): (String, Option<LuaValue>)| parse(lua, text, opts),
        )?,
    )?;
    module.set(
        "to_string",
        lua.function(
            "hcl.to_string",
            |lua, (data, opts): (LuaValue, Option<LuaValue>)| to_string(lua, data, opts, false),
        )?,
    )?;
    module.set(
        "to_body_string",
        lua.function(
            "hcl.to_body_string",
            |lua, (data, opts): (LuaValue, Option<LuaValue>)| to_string(lua, data, opts, true),
        )?,
    )?;
    edit::register(lua, &module)?;
    builder::register(lua, &module)?;
    typed::register(lua, &module)?;

    lua.globals().set("hcl", module)?;
    Ok(())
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
            "return hcl.edit('a = []'):items({'a'})",
            "return hcl.edit('b {}'):select({{'b'}})[1]:labels()",
            "return hcl.edit(''):select({'zz', any})",
            "return hcl.parse('a = []').a",
        ] {
            assert!(marked(src), "{src}");
        }
    }

    #[test]
    fn nested_label_lists_are_marked() {
        assert!(marked(
            "return hcl.edit('x {}'):select({{'x'}})[1]:labels()"
        ));
    }
}
