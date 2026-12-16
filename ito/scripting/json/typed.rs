use mlua::{Lua, Table, Value as LuaValue};

use super::value;
use crate::scripting::args::LuaExt;
use crate::scripting::datum::{self, Fmt};
use crate::scripting::value::Value;

fn err(msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("json.number: {msg}"))
}

fn number(v: &LuaValue) -> Result<Value, String> {
    match v {
        LuaValue::String(s) => {
            let text = s.to_str().map_err(|_| "the text is not valid UTF-8")?;
            let n = jsonito::Number::from_spelling(&text).ok_or_else(|| {
                format!(
                    "`{text}` is not a JSON number (digits with an optional `-`, a fraction \
                     and an exponent: `-12`, `0.50`, `1e-7`; no `+`, no leading zeros, no \
                     spaces)"
                )
            })?;

            Ok(value::number(&n, true))
        }
        LuaValue::Integer(i) => Ok(Value::Int(*i)),
        LuaValue::Number(n) if n.is_nan() => Err("NaN has no JSON form".to_string()),
        LuaValue::Number(n) if n.is_infinite() => Err("infinity has no JSON form".to_string()),
        LuaValue::Number(n) => {
            let n = *n;
            Ok(
                if n.fract() == 0.0 && n.abs() <= crate::scripting::value::EXACT_INT {
                    Value::Int(n as i64)
                } else {
                    Value::Float(n)
                },
            )
        }
        other => Err(format!(
            "expected a number or its digits as a string, got {}",
            other.type_name()
        )),
    }
}

pub fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "number",
        lua.function("json.number", |lua, v: LuaValue| {
            let n = number(&v).map_err(err)?;
            Ok(LuaValue::UserData(datum::made(
                lua,
                n,
                Fmt::Json,
                "json.number",
            )?))
        })?,
    )?;
    Ok(())
}
