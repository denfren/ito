use mlua::{Result as LuaResult, Value};

pub(crate) fn err_in(ctx: &str, msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(format!("{ctx}: {msg}"))
}

pub(crate) fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = s.source();
    }
    out
}

pub(crate) fn strict_bool(ctx: &str, what: &str, v: &Value) -> LuaResult<bool> {
    match v {
        Value::Boolean(b) => Ok(*b),
        other => Err(err_in(
            ctx,
            format!("{what} expects a boolean, got {}", other.type_name()),
        )),
    }
}
