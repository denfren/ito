use std::collections::HashMap;

use aws_sdk_dynamodb::types::AttributeValue;
use mlua::{Lua, Result as LuaResult, Table, Value};

use super::value::to_attr;
use crate::scripting::aws::err_in;

pub(crate) fn names(ctx: &str, t: &Table) -> LuaResult<HashMap<String, String>> {
    let mut out = HashMap::new();
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair?;
        let (Value::String(k), Value::String(v)) = (&k, &v) else {
            return Err(err_in(
                ctx,
                "expected a table of '#name' = \"attribute\" strings",
            ));
        };
        let (k, v) = (k.to_str()?.to_string(), v.to_str()?.to_string());
        if !k.starts_with('#') || k.len() < 2 || v.is_empty() {
            return Err(err_in(
                ctx,
                format!("'{k}' is not a valid name placeholder (write \"#name\" = \"attribute\")"),
            ));
        }
        out.insert(k, v);
    }
    Ok(out)
}

pub(crate) fn values(
    lua: &Lua,
    ctx: &str,
    t: &Table,
) -> LuaResult<HashMap<String, AttributeValue>> {
    let mut out = HashMap::new();
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair?;
        let Value::String(k) = &k else {
            return Err(err_in(
                ctx,
                "expected a table keyed by ':placeholder' strings",
            ));
        };
        let k = k.to_str()?.to_string();
        if !k.starts_with(':') || k.len() < 2 {
            return Err(err_in(
                ctx,
                format!("'{k}' is not a valid value placeholder (write \":name\" = value)"),
            ));
        }
        let a = to_attr(lua, &v, &k).map_err(|e| err_in(ctx, e))?;
        out.insert(k, a);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(lua: &Lua, src: &str) -> Table {
        lua.load(src).eval().unwrap()
    }

    #[test]
    fn names_are_checked() {
        let lua = Lua::new();
        let ok = names("f", &table(&lua, "return {['#a'] = 'status'}")).unwrap();
        assert_eq!(ok["#a"], "status");
        for bad in [
            "{a = 'x'}",
            "{['#'] = 'x'}",
            "{['#a'] = ''}",
            "{['#a'] = 1}",
            "{'x'}",
        ] {
            assert!(
                names("f", &table(&lua, &format!("return {bad}"))).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn values_convert_like_attributes() {
        let lua = Lua::new();
        let v = values(&lua, "f", &table(&lua, "return {[':n'] = 5, [':s'] = 'x'}")).unwrap();
        assert_eq!(v[":n"], AttributeValue::N("5".into()));
        assert_eq!(v[":s"], AttributeValue::S("x".into()));
        assert!(values(&lua, "f", &table(&lua, "return {n = 5}")).is_err());
        let e = values(
            &lua,
            "dynamodb.q:values",
            &table(&lua, "return {[':f'] = print}"),
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("dynamodb.q:values") && e.contains(":f"), "{e}");
    }
}
