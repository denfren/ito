use crate::scripting::args::LuaExt;
use mlua::{Lua, LuaSerdeExt, Table};

use super::bignum::{self, Big};
use super::datum;
use super::value::{EXACT_INT as EXACT, Json, MAX_DEPTH, Typed, Value, Yaml};

use mlua::Value as LuaValue;

pub fn register_array(lua: &Lua) -> mlua::Result<()> {
    let table: Table = lua.globals().get("table")?;
    table.set(
        "array",
        lua.function("table.array", |lua, t: Option<Table>| {
            let t = match t {
                Some(t) => t,
                None => lua.create_table()?,
            };
            t.set_metatable(Some(lua.array_metatable()))?;
            Ok(t)
        })?,
    )
}

pub(crate) fn text_arg(who: &str, s: &mlua::LuaString) -> mlua::Result<String> {
    s.to_str()
        .map(|s| s.to_string())
        .map_err(|_| mlua::Error::runtime(format!("{who}: text is not valid UTF-8")))
}

pub fn array(lua: &Lua, t: Table) -> Table {
    let _ = t.set_metatable(Some(lua.array_metatable()));
    t
}

pub struct Array<T>(pub Vec<T>);

impl<T: mlua::IntoLua> mlua::IntoLua for Array<T> {
    fn into_lua(self, lua: &Lua) -> mlua::Result<LuaValue> {
        Ok(LuaValue::Table(array(
            lua,
            lua.create_sequence_from(self.0)?,
        )))
    }
}

impl<T> From<Vec<T>> for Array<T> {
    fn from(v: Vec<T>) -> Self {
        Array(v)
    }
}

pub fn to_data(lua: &Lua, value: &LuaValue, what: &str) -> mlua::Result<Value> {
    convert(lua, value, what, None)
}

pub fn to_data_for(lua: &Lua, value: &LuaValue, fmt: &str) -> mlua::Result<Value> {
    convert(lua, value, &format!("{fmt} serialize error"), Some(fmt))
}

fn convert(lua: &Lua, value: &LuaValue, what: &str, own: Option<&str>) -> mlua::Result<Value> {
    convert_msg(lua, value, what, own).map_err(mlua::Error::runtime)
}

pub fn to_data_for_msg(lua: &Lua, value: &LuaValue, fmt: &str) -> Result<Value, String> {
    convert_msg(lua, value, &format!("{fmt} serialize error"), Some(fmt))
}

fn convert_msg(
    lua: &Lua,
    value: &LuaValue,
    what: &str,
    own: Option<&str>,
) -> Result<Value, String> {
    let mut path = String::new();
    let cx = Cx { lua, own };
    walk(&cx, value, &mut path, 0).map_err(|(at, msg)| {
        let at = if at.is_empty() {
            String::new()
        } else {
            format!(" at `{at}`")
        };
        format!("{what}{at}: {msg}")
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Conv {
    pub big: Big,

    pub tags: Tags,

    pub dups: Dups,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tags {
    #[default]
    Strip,

    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Dups {
    #[default]
    Error,
    First,
    Last,
}

pub fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<LuaValue> {
    to_lua_conv(lua, v, &Conv::default(), "").map_err(mlua::Error::runtime)
}

pub fn to_lua_conv(lua: &Lua, v: &Value, conv: &Conv, at: &str) -> Result<LuaValue, String> {
    walk_lua(lua, v, conv, &mut at.to_string())
}

fn walk_lua(lua: &Lua, v: &Value, conv: &Conv, path: &mut String) -> Result<LuaValue, String> {
    let lerr = |e: mlua::Error| e.to_string();
    let v = v.unhinted();
    Ok(match v {
        Value::Typed(Typed::Yaml(Yaml::Tagged { tag, value })) => match conv.tags {
            Tags::Strip => walk_lua(lua, value, conv, path)?,
            Tags::Error => {
                return Err(format!(
                    "the tag {} has no Luau form{} (the option `tags = \"strip\"` drops the tag)",
                    show_tag(tag),
                    bignum::at(path)
                ));
            }
        },
        Value::Typed(Typed::Yaml(Yaml::Map(pairs))) => {
            let t = lua
                .create_table_with_capacity(0, pairs.len())
                .map_err(lerr)?;
            let base = path.len();
            let mut seen: Vec<String> = Vec::new();
            for (k, item) in pairs {
                let key = key_text(k, conv, path)?;
                if base > 0 {
                    path.push('.');
                }
                path.push_str(&key);
                let dup = seen.contains(&key);
                if dup && conv.dups == Dups::Error {
                    path.truncate(base);
                    return Err(format!(
                        "key {key:?} occurs twice once the keys are strings{} (the option \
                         `duplicate_keys = \"last\"` (or \"first\") keeps one of them)",
                        bignum::at(path)
                    ));
                }
                if dup && conv.dups == Dups::First {
                    path.truncate(base);
                    continue;
                }
                seen.push(key.clone());
                t.raw_set(key.as_str(), walk_lua(lua, item, conv, path)?)
                    .map_err(lerr)?;
                path.truncate(base);
            }
            LuaValue::Table(t)
        }
        Value::Typed(Typed::Yaml(_)) => {
            let text = match v {
                Value::Typed(t) => t.plain(),
                _ => String::new(),
            };
            LuaValue::String(lua.create_string(text).map_err(lerr)?)
        }
        Value::Null => lua.null(),
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Int(i) => match i32::try_from(*i) {
            Ok(i) => LuaValue::Integer(i.into()),
            Err(_) => LuaValue::Number(*i as f64),
        },
        Value::Float(f) => LuaValue::Number(*f),
        Value::Str(s) => LuaValue::String(lua.create_string(s).map_err(lerr)?),
        Value::BigInt { spelling, .. } | Value::BigFloat(spelling) => {
            let float = matches!(v, Value::BigFloat(_));
            let text = bignum::plain_text(spelling, float, path, conv.big)?;
            LuaValue::String(lua.create_string(text).map_err(lerr)?)
        }
        Value::Typed(t) => LuaValue::String(lua.create_string(t.plain()).map_err(lerr)?),
        Value::Array(items) => {
            let t = lua
                .create_table_with_capacity(items.len(), 0)
                .map_err(lerr)?;
            let base = path.len();
            for (i, v) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                t.raw_set(i + 1, walk_lua(lua, v, conv, path)?)
                    .map_err(lerr)?;
                path.truncate(base);
            }
            t.set_metatable(Some(lua.array_metatable())).map_err(lerr)?;
            LuaValue::Table(t)
        }
        Value::Object(entries) => {
            let t = lua
                .create_table_with_capacity(0, entries.len())
                .map_err(lerr)?;
            let base = path.len();
            for (k, v) in entries {
                if base > 0 {
                    path.push('.');
                }
                path.push_str(k);
                t.raw_set(k.as_str(), walk_lua(lua, v, conv, path)?)
                    .map_err(lerr)?;
                path.truncate(base);
            }
            LuaValue::Table(t)
        }
    })
}

pub fn show_tag(tag: &str) -> String {
    match tag.strip_prefix("tag:yaml.org,2002:") {
        Some(rest) if !rest.is_empty() => format!("!!{rest}"),
        _ if tag.starts_with('!') => tag.to_string(),
        _ => format!("!<{tag}>"),
    }
}

fn key_text(k: &Value, conv: &Conv, path: &str) -> Result<String, String> {
    Ok(match k.unhinted() {
        Value::Str(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::BigInt { spelling, .. } | Value::BigFloat(spelling) => spelling.clone(),
        Value::Float(f) => yamlito::Value::Float(*f)
            .canonical_scalar_text()
            .unwrap_or_else(|| f.to_string()),
        Value::Typed(Typed::Yaml(Yaml::Tagged { tag, value })) => match conv.tags {
            Tags::Strip => key_text(value, conv, path)?,
            Tags::Error => {
                return Err(format!(
                    "the tag {} has no Luau form{} (the option `tags = \"strip\"` drops the tag)",
                    show_tag(tag),
                    bignum::at(path)
                ));
            }
        },
        Value::Typed(Typed::Yaml(Yaml::Binary(_))) => k.unhinted().plain_text().unwrap_or_default(),
        _ => {
            return Err(format!(
                "a mapping key that is a sequence or a mapping has no Luau form{} \
                 (read it with `get`, which keeps it)",
                bignum::at(path)
            ));
        }
    })
}

pub fn string_arg(who: &str, method: &str, what: &str, v: LuaValue) -> mlua::Result<String> {
    match v {
        LuaValue::String(s) => Ok(s.to_str()?.to_string()),
        LuaValue::Nil => Err(mlua::Error::runtime(format!(
            "{who}: {method}: {what} is missing"
        ))),
        other => Err(mlua::Error::runtime(format!(
            "{who}: {method}: {what} must be a string, got {}",
            other.type_name()
        ))),
    }
}

pub fn int_arg(who: &str, method: &str, what: &str, v: LuaValue) -> mlua::Result<i64> {
    match v {
        LuaValue::Integer(i) => Ok(i),
        LuaValue::Number(n) if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 => {
            Ok(n as i64)
        }
        LuaValue::Nil => Err(mlua::Error::runtime(format!(
            "{who}: {method}: {what} is missing"
        ))),
        other => Err(mlua::Error::runtime(format!(
            "{who}: {method}: {what} must be an integer, got {}",
            other.type_name()
        ))),
    }
}

pub fn check_not_nil(who: &str, method: &str, v: &LuaValue, has_null: bool) -> mlua::Result<()> {
    if !matches!(v, LuaValue::Nil) {
        return Ok(());
    }
    let null = if has_null {
        ", to write null use the `null` sentinel"
    } else {
        " (TOML has no null)"
    };
    Err(mlua::Error::runtime(format!(
        "{who}: {method}: the value is missing (nil); to remove the item use c:remove{null}"
    )))
}

type Fail = (String, String);

fn fail<T>(path: &str, msg: impl Into<String>) -> Result<T, Fail> {
    Err((path.to_string(), msg.into()))
}

struct Cx<'a> {
    lua: &'a Lua,
    own: Option<&'a str>,
}

fn walk(cx: &Cx, v: &LuaValue, path: &mut String, depth: usize) -> Result<Value, Fail> {
    if depth > MAX_DEPTH {
        return fail(path, "nested too deeply (cyclic table?)");
    }
    match v {
        LuaValue::Nil => Ok(Value::Null),
        LuaValue::LightUserData(_) if *v == cx.lua.null() => Ok(Value::Null),
        LuaValue::Boolean(b) => Ok(Value::Bool(*b)),
        LuaValue::Integer(i) => Ok(Value::Int(*i)),
        LuaValue::Number(n) => Ok(if n.fract() == 0.0 && n.abs() <= EXACT {
            Value::Int(*n as i64)
        } else {
            Value::Float(*n)
        }),
        LuaValue::String(s) => match s.to_str() {
            Ok(s) => Ok(Value::Str(s.to_string())),
            Err(_) => fail(path, "string is not valid UTF-8"),
        },
        LuaValue::Table(t) => table(cx, t, path, depth),
        LuaValue::UserData(ud) => match datum::node_of(ud) {
            Some(node) => {
                let v = node.to_value().map_err(|m| {
                    (
                        path.clone(),
                        format!("a {} cannot be written: {m}", node.type_name()),
                    )
                })?;
                foreign(v, cx.own, path)
            }
            None => fail(path, "a userdata cannot be represented"),
        },
        other => fail(
            path,
            format!("a {} cannot be represented", other.type_name()),
        ),
    }
}

fn foreign(v: Value, own: Option<&str>, path: &mut String) -> Result<Value, Fail> {
    let base = path.len();
    Ok(match v {
        Value::Typed(Typed::Yaml(Yaml::Hinted(style, inner))) => {
            let inner = foreign(*inner, own, path)?;
            match own {
                Some(f) if f != "yaml" => inner,
                _ => Value::Typed(Typed::Yaml(Yaml::Hinted(style, Box::new(inner)))),
            }
        }

        Value::Typed(Typed::Json(Json::Spelled(text, inner))) => {
            let inner = foreign(*inner, own, path)?;
            match own {
                Some(f) if f != "json" => inner,
                _ => Value::Typed(Typed::Json(Json::Spelled(text, Box::new(inner)))),
            }
        }

        Value::Typed(Typed::TomlLayout(layout, inner)) => {
            let inner = foreign(*inner, own, path)?;
            match own {
                Some(f) if f != "toml" => inner,
                _ => Value::Typed(Typed::TomlLayout(layout, Box::new(inner))),
            }
        }
        Value::Typed(t) if own.is_some_and(|f| f != t.format()) => {
            return fail(path, t.refusal(own.unwrap_or_default()));
        }
        Value::Typed(Typed::Yaml(Yaml::Tagged { tag, value })) => {
            let value = foreign(*value, own, path)?;
            Value::Typed(Typed::Yaml(Yaml::Tagged {
                tag,
                value: Box::new(value),
            }))
        }
        Value::Typed(Typed::Yaml(Yaml::Map(pairs))) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (i, (k, item)) in pairs.into_iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push((k, foreign(item, own, path)?));
                path.truncate(base);
            }
            Value::Typed(Typed::Yaml(Yaml::Map(out)))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(foreign(item, own, path)?);
                path.truncate(base);
            }
            Value::Array(out)
        }
        Value::Object(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, item) in entries {
                if base > 0 {
                    path.push('.');
                }
                path.push_str(&k);
                out.push((k.clone(), foreign(item, own, path)?));
                path.truncate(base);
            }
            Value::Object(out)
        }
        other => other,
    })
}

fn is_int_key(k: &LuaValue) -> bool {
    match k {
        LuaValue::Integer(_) => true,
        LuaValue::Number(n) => n.fract() == 0.0,
        _ => false,
    }
}

fn table(cx: &Cx, t: &Table, path: &mut String, depth: usize) -> Result<Value, Fail> {
    let marked = t.metatable().is_some_and(|m| m == cx.lua.array_metatable());
    let len = t.raw_len();
    let (mut keyed, mut ints, mut n) = (Vec::new(), 0usize, 0usize);
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let Ok((k, v)) = pair else {
            return fail(path, "unreadable table");
        };
        n += 1;
        if let LuaValue::String(s) = &k {
            let Ok(s) = s.to_str() else {
                return fail(path, "key is not valid UTF-8");
            };
            keyed.push((s.to_string(), v));
        } else if is_int_key(&k) {
            ints += 1;
        } else {
            return fail(path, format!("a {} cannot be a key", k.type_name()));
        }
    }
    let seq = if marked {
        if !keyed.is_empty() || ints != len {
            return fail(path, "array-marked table has keys that are not 1..n");
        }
        true
    } else if n == 0 {
        false
    } else if keyed.is_empty() {
        if ints != len {
            return fail(
                path,
                "table has integer keys that are not a sequence 1..n (sparse?)",
            );
        }
        true
    } else if ints > 0 {
        return fail(
            path,
            format!(
                "mixed table ({ints} array items and {} string keys)",
                keyed.len()
            ),
        );
    } else {
        false
    };
    let base = path.len();
    Ok(if seq {
        let mut items = Vec::with_capacity(len);
        for i in 1..=len {
            path.push_str(&format!("[{i}]"));
            let v: LuaValue = t.raw_get(i).map_err(|e| (path.clone(), e.to_string()))?;
            items.push(walk(cx, &v, path, depth + 1)?);
            path.truncate(base);
        }
        Value::Array(items)
    } else {
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let mut entries = Vec::with_capacity(keyed.len());
        for (k, v) in keyed {
            if base > 0 {
                path.push('.');
            }
            path.push_str(&k);
            let d = walk(cx, &v, path, depth + 1)?;
            entries.push((k, d));
            path.truncate(base);
        }
        Value::Object(entries)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripting::value::Typed;

    fn lua() -> Lua {
        let lua = Lua::new();
        crate::scripting::null::register(&lua).unwrap();
        register_array(&lua).unwrap();
        lua
    }

    fn data(src: &str) -> Result<Value, String> {
        let lua = lua();
        let v: LuaValue = lua.load(src).eval().unwrap();
        to_data(&lua, &v, "t").map_err(|e| {
            e.to_string()
                .trim_start_matches("runtime error: ")
                .to_string()
        })
    }

    #[test]
    fn scalars_and_sorted_keys() {
        assert_eq!(
            data(r#"return {b = 1, a = {2.5, "x", true}, c = null}"#).unwrap(),
            Value::Object(vec![
                (
                    "a".into(),
                    Value::Array(vec![
                        Value::Float(2.5),
                        Value::Str("x".into()),
                        Value::Bool(true)
                    ])
                ),
                ("b".into(), Value::Int(1)),
                ("c".into(), Value::Null),
            ])
        );
    }

    #[test]
    fn empty_table_is_map_unless_marked() {
        assert_eq!(data("return {}").unwrap(), Value::Object(vec![]));
        assert_eq!(data("return table.array()").unwrap(), Value::Array(vec![]));
    }

    #[test]
    fn errors_name_the_path() {
        assert_eq!(
            data("return {a = {1, 2, x = 3}}").unwrap_err(),
            "t at `a`: mixed table (2 array items and 1 string keys)"
        );
        assert!(
            data("return {a = {[1] = 1, [3] = 3}}")
                .unwrap_err()
                .contains("sparse")
        );
        assert_eq!(
            data("return {a = {print}}").unwrap_err(),
            "t at `a[1]`: a function cannot be represented"
        );
        assert!(
            data("local t = {} t.t = t return t")
                .unwrap_err()
                .contains("nested too deeply")
        );
        assert!(
            data("local t = table.array() t.x = 1 return t")
                .unwrap_err()
                .contains("array-marked")
        );
    }

    #[test]
    fn to_lua_marks_arrays() {
        let lua = lua();
        let v = Value::Object(vec![
            ("a".into(), Value::Array(vec![])),
            ("n".into(), Value::Null),
        ]);
        lua.globals().set("v", to_lua(&lua, &v).unwrap()).unwrap();
        lua.load(r#"assert(v.n == null) assert(getmetatable(v.a) ~= nil) assert(getmetatable(v) == nil)"#)
            .exec()
            .unwrap();
        let back = to_data(&lua, &lua.globals().get::<LuaValue>("v").unwrap(), "t").unwrap();
        assert_eq!(back, v);
    }

    fn lua_with_toml() -> Lua {
        let lua = lua();
        crate::scripting::toml::register(&lua).unwrap();
        lua
    }

    fn data_with_toml(src: &str, fmt: &str) -> Result<Value, String> {
        let lua = lua_with_toml();
        let v: LuaValue = lua.load(src).eval().unwrap();
        to_data_for(&lua, &v, fmt).map_err(|e| {
            e.to_string()
                .trim_start_matches("runtime error: ")
                .to_string()
        })
    }

    #[test]
    fn typed_values_walk_at_any_depth() {
        let v = data_with_toml(
            "return {a = {toml.date('2024-01-02'), {b = toml.time('01:02:03')}}}",
            "toml",
        )
        .unwrap();
        let date = Typed::Toml("2024-01-02".parse().unwrap());
        let time = Typed::Toml("01:02:03".parse().unwrap());
        assert_eq!(
            v,
            Value::Object(vec![(
                "a".into(),
                Value::Array(vec![
                    Value::Typed(date),
                    Value::Object(vec![("b".into(), Value::Typed(time))])
                ])
            )])
        );
    }

    #[test]
    fn a_foreign_typed_value_is_refused_naming_the_path() {
        assert_eq!(
            data_with_toml("return {a = {b = {toml.date('2024-01-02')}}}", "yaml").unwrap_err(),
            "yaml serialize error at `a.b[1]`: a toml.date cannot be written to yaml"
        );
        assert_eq!(
            data_with_toml("return toml.time('01:02:03')", "json").unwrap_err(),
            "json serialize error: a toml.time cannot be written to json"
        );
    }

    #[test]
    fn a_value_userdata_is_data_and_foreign_kinds_inside_it_are_refused_at_their_path() {
        let lua = lua_with_toml();
        lua.globals()
            .set(
                "c",
                lua.load("return toml.edit('[m]\\nxs = [1, 07:32:00]\\n')")
                    .eval::<LuaValue>()
                    .unwrap(),
            )
            .unwrap();
        let v: LuaValue = lua.load("return {v = c:get({'m'})}").eval().unwrap();

        let own = to_data_for(&lua, &v, "toml").unwrap();
        let xs = own.get("v").unwrap().get("xs").unwrap();
        assert!(matches!(xs.get_index(1), Some(Value::Typed(_))));

        let e = to_data_for(&lua, &v, "json").unwrap_err().to_string();
        assert!(
            e.contains("json serialize error at `v.xs[2]`: a toml.time cannot be written to json"),
            "{e}"
        );
    }

    #[test]
    fn to_lua_gives_a_typed_value_its_text_and_a_big_number_the_option() {
        let lua = lua();
        let v = Value::Array(vec![
            Value::Typed(Typed::Toml("2024-01-02".parse().unwrap())),
            Value::BigInt {
                spelling: "0xffff_ffff_ffff".into(),
                value: Some(0xffff_ffff_ffff),
            },
        ]);
        let e = to_lua_conv(&lua, &v, &Conv::default(), "a").unwrap_err();
        assert!(e.contains("at `a[2]`") && e.contains("big_numbers"), "{e}");
        let conv = Conv {
            big: Big::Str,
            ..Default::default()
        };
        let LuaValue::Table(t) = to_lua_conv(&lua, &v, &conv, "").unwrap() else {
            panic!()
        };
        assert_eq!(t.get::<String>(1).unwrap(), "2024-01-02");
        assert_eq!(t.get::<String>(2).unwrap(), "0xffff_ffff_ffff");
    }

    #[test]
    fn other_userdata_is_not_representable() {
        let lua = lua_with_toml();
        let v: LuaValue = lua.load("return {x = toml.edit('')}").eval().unwrap();
        let e = to_data(&lua, &v, "t").unwrap_err().to_string();
        assert!(
            e.contains("t at `x`: a userdata cannot be represented"),
            "{e}"
        );
    }
}
