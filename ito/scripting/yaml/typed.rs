use mlua::{Lua, Table, Value as LuaValue};

use crate::scripting::args::LuaExt;
use crate::scripting::bignum;
use crate::scripting::ctor::{self, err, items};
use crate::scripting::datum::{self, Fmt};
use crate::scripting::value::{BINARY_TAG, Typed, Value, Yaml};

fn made(lua: &Lua, who: &str, v: Value) -> mlua::Result<LuaValue> {
    ctor::made(lua, who, v, Fmt::Yaml)
}

fn big(digits: &str) -> Result<Value, String> {
    Ok(bignum::big_integer(digits))
}

fn int(v: &LuaValue) -> Result<Value, String> {
    ctor::int(v, big, " (yaml.float)")
}

fn resolve_tag(text: &str) -> Result<String, String> {
    let uri_char = |c: char| c.is_ascii_alphanumeric() || "-#;/?:@&=+$_.~*'()%,[]!".contains(c);
    let check = |s: &str, shorthand: bool| -> Result<(), String> {
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%' {
                let h: String = chars.by_ref().take(2).collect();
                if h.len() != 2 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "`%{h}` is not a percent escape (`%` and two hex digits)"
                    ));
                }
            } else if !uri_char(c) || (shorthand && ",[]!".contains(c)) {
                return Err(format!("`{c}` cannot be in a tag"));
            }
        }
        Ok(())
    };
    if let Some(rest) = text.strip_prefix("!!") {
        if rest.is_empty() {
            return Err("`!!` names no tag".to_string());
        }
        check(rest, true)?;
        return Ok(format!("tag:yaml.org,2002:{rest}"));
    }
    if let Some(rest) = text.strip_prefix("!<") {
        let uri = rest
            .strip_suffix('>')
            .ok_or("a verbatim tag is `!<uri>`, closed with `>`")?;
        if uri.is_empty() {
            return Err("a verbatim tag is empty".to_string());
        }
        check(uri, false)?;
        return Ok(uri.to_string());
    }
    if let Some(rest) = text.strip_prefix('!') {
        if rest.is_empty() {
            return Err(
                "`!` alone is not a tag (a tag is `!name`, `!!name` or `!<uri>`)".to_string(),
            );
        }
        check(rest, true)?;
        return Ok(text.to_string());
    }
    if text.starts_with("tag:") {
        check(text, false)?;
        return Ok(text.to_string());
    }
    Err(format!(
        "`{text}` is not a tag (a tag is `!name`, `!!name`, `!<uri>` or `tag:...`)"
    ))
}

fn data(lua: &Lua, who: &str, v: &LuaValue, what: &str) -> mlua::Result<Value> {
    ctor::data(lua, who, Some(what), v, "yaml")
}

pub fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "int",
        lua.function("yaml.int", |lua, v: LuaValue| {
            made(lua, "yaml.int", int(&v).map_err(|m| err("yaml.int", m))?)
        })?,
    )?;
    module.set(
        "float",
        lua.function("yaml.float", |lua, v: LuaValue| {
            let f = match v {
                LuaValue::Number(n) => n,
                LuaValue::Integer(i) => i as f64,
                other => {
                    return Err(err(
                        "yaml.float",
                        format!("expected a number, got {}", other.type_name()),
                    ));
                }
            };
            made(lua, "yaml.float", Value::Float(f))
        })?,
    )?;
    module.set(
        "bool",
        lua.function("yaml.bool", |lua, v: LuaValue| match v {
            LuaValue::Boolean(b) => made(lua, "yaml.bool", Value::Bool(b)),
            other => Err(err(
                "yaml.bool",
                format!("expected a boolean, got {}", other.type_name()),
            )),
        })?,
    )?;
    module.set(
        "null",
        lua.function("yaml.null", |lua, ()| made(lua, "yaml.null", Value::Null))?,
    )?;
    module.set(
        "string",
        lua.function("yaml.string", |lua, v: LuaValue| {
            ctor::string(lua, "yaml.string", Fmt::Yaml, v)
        })?,
    )?;
    module.set(
        "binary",
        lua.function("yaml.binary", |lua, v: LuaValue| match v {
            LuaValue::String(s) => made(
                lua,
                "yaml.binary",
                Value::Typed(Typed::Yaml(Yaml::Binary(s.as_bytes().to_vec()))),
            ),
            other => Err(err(
                "yaml.binary",
                format!("expected the bytes as a string, got {}", other.type_name()),
            )),
        })?,
    )?;
    module.set(
        "tagged",
        lua.function("yaml.tagged", |lua, (tag, v): (LuaValue, LuaValue)| {
            const W: &str = "yaml.tagged";
            let LuaValue::String(tag) = tag else {
                return Err(err(W, "the tag must be a string"));
            };
            let tag = tag
                .to_str()
                .map_err(|_| err(W, "the tag is not valid UTF-8"))?;
            let tag = resolve_tag(&tag).map_err(|m| err(W, m))?;
            if matches!(v, LuaValue::Nil) {
                return Err(err(W, "the value is missing (nil); use `null` for a null"));
            }
            let value = data(lua, W, &v, "the value")?;
            if let Some(name) = tag.strip_prefix("tag:yaml.org,2002:")
                && tag != BINARY_TAG
                && ["str", "int", "float", "bool", "null", "map", "seq"].contains(&name)
            {
                return Err(err(
                    W,
                    format!("!!{name} is a tag of the Core schema: write the value itself"),
                ));
            }
            if matches!(
                value.unhinted(),
                Value::Typed(Typed::Yaml(Yaml::Tagged { .. } | Yaml::Binary(_)))
            ) {
                return Err(err(W, "the value is tagged already; a node has one tag"));
            }
            if tag == BINARY_TAG {
                let Value::Str(text) = value.unhinted() else {
                    return Err(err(
                        W,
                        "!!binary marks the base64 text of the bytes (or use yaml.binary)",
                    ));
                };
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    compact.as_bytes(),
                )
                .map_err(|_| err(W, "the text of !!binary is not base64"))?;
                return made(lua, W, Value::Typed(Typed::Yaml(Yaml::Binary(bytes))));
            }
            made(
                lua,
                W,
                Value::Typed(Typed::Yaml(Yaml::Tagged {
                    tag,
                    value: Box::new(value),
                })),
            )
        })?,
    )?;
    module.set(
        "seq",
        lua.function("yaml.seq", |lua, t: Table| {
            const W: &str = "yaml.seq";
            let mut out = Vec::new();
            for (i, item) in items(W, &t)?.iter().enumerate() {
                out.push(data(lua, W, item, &format!("item {}", i + 1))?);
            }
            made(lua, W, Value::Array(out))
        })?,
    )?;
    module.set(
        "map",
        lua.function("yaml.map", |lua, t: Table| {
            const W: &str = "yaml.map";
            let mut pairs: Vec<(Value, Value)> = Vec::new();
            for (i, entry) in items(W, &t)?.iter().enumerate() {
                let n = i + 1;
                let LuaValue::Table(e) = entry else {
                    return Err(err(W, format!("entry {n} must be a pair {{key, value}}")));
                };
                let parts = items(W, e)?;
                let [k, v] = parts.as_slice() else {
                    return Err(err(W, format!("entry {n} must be a pair {{key, value}}")));
                };
                if matches!(k, LuaValue::Nil) || matches!(v, LuaValue::Nil) {
                    return Err(err(
                        W,
                        format!("entry {n} has a nil (use `null` for a null)"),
                    ));
                }
                let key = data(lua, W, k, &format!("the key of entry {n}"))?;
                let value = data(lua, W, v, &format!("the value of entry {n}"))?;
                if let Some(j) = pairs.iter().position(|(k2, _)| datum::same(k2, &key)) {
                    return Err(err(
                        W,
                        format!("entries {} and {n} have the same key", j + 1),
                    ));
                }
                pairs.push((key, value));
            }
            made(lua, W, Value::mapping(pairs))
        })?,
    )?;
    Ok(())
}
