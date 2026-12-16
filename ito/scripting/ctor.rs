use mlua::{Lua, Table, Value as LuaValue};

use crate::scripting::datum::{self, Fmt};
use crate::scripting::opts::int_of;
use crate::scripting::value::Value;
use crate::scripting::{bignum, codec};

pub fn err(who: &str, msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("{who}: {msg}"))
}

pub fn made(lua: &Lua, who: &str, v: Value, origin: Fmt) -> mlua::Result<LuaValue> {
    Ok(LuaValue::UserData(datum::made(lua, v, origin, who)?))
}

pub fn data(
    lua: &Lua,
    who: &str,
    what: Option<&str>,
    v: &LuaValue,
    fmt: &str,
) -> mlua::Result<Value> {
    codec::to_data_for_msg(lua, v, fmt).map_err(|m| match what {
        Some(what) => err(who, format!("{what}: {m}")),
        None => err(who, m),
    })
}

pub fn items(who: &str, t: &Table) -> mlua::Result<Vec<LuaValue>> {
    let len = t.raw_len();
    let mut n = 0usize;
    for pair in t.pairs::<LuaValue, LuaValue>() {
        pair?;
        n += 1;
    }
    if n != len {
        return Err(err(who, "expected a list of items, {a, b, c}"));
    }
    (1..=len).map(|i| t.raw_get(i)).collect()
}

fn digits(text: &str) -> Option<String> {
    let (neg, rest) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let trimmed = rest.trim_start_matches('0');
    Some(match (trimmed.is_empty(), neg) {
        (true, _) => "0".to_string(),
        (false, true) => format!("-{trimmed}"),
        (false, false) => trimmed.to_string(),
    })
}

pub fn int(
    v: &LuaValue,
    wide: fn(&str) -> Result<Value, String>,
    fractional: &str,
) -> Result<Value, String> {
    match v {
        LuaValue::String(s) => {
            let text = s.to_str().map_err(|_| "the digits are not valid UTF-8")?;
            let d = digits(&text).ok_or_else(|| {
                format!("`{text}` is not an integer (digits with an optional sign)")
            })?;
            match d.parse::<i64>() {
                Ok(i) => Ok(bignum::integer(i, &d)),
                Err(_) => wide(&d),
            }
        }
        other => match int_of(other) {
            Some(i) => Ok(Value::Int(i)),
            None => match other {
                LuaValue::Number(n) if n.fract() == 0.0 => Err(format!(
                    "{n} is beyond 2^53, which a number does not hold exactly; pass the digits \
                     as a string"
                )),
                LuaValue::Number(n) => Err(format!("{n} is not an integer{fractional}")),
                o => Err(format!(
                    "expected an integer or its digits as a string, got {}",
                    o.type_name()
                )),
            },
        },
    }
}

pub fn string(lua: &Lua, who: &str, origin: Fmt, v: LuaValue) -> mlua::Result<LuaValue> {
    match v {
        LuaValue::String(s) => {
            let s = s
                .to_str()
                .map_err(|_| err(who, "the string is not valid UTF-8"))?;
            made(lua, who, Value::Str(s.to_string()), origin)
        }
        other => Err(err(
            who,
            format!("expected a string, got {}", other.type_name()),
        )),
    }
}
