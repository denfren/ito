mod admin;
mod batch;

pub(crate) mod expr;
mod item;
mod query;
mod tables;
mod transact;
pub(crate) mod value;

use mlua::{Lua, MultiValue, Result as LuaResult, Table, Value};

use super::{ClientSource, err_in, non_empty, respond};

pub(crate) fn module(lua: &Lua, source: ClientSource) -> LuaResult<Table> {
    let exports = lua.create_table()?;
    value::register(lua, &exports)?;
    tables::register(lua, &exports, &source)?;
    admin::register(lua, &exports, &source)?;
    item::register(lua, &exports, &source)?;
    query::register(lua, &exports, &source)?;
    batch::register(lua, &exports, &source)?;
    transact::register(lua, &exports, &source)?;
    Ok(exports)
}

pub(crate) fn table_name(ctx: &str, name: String) -> LuaResult<String> {
    let name = non_empty(ctx, name)?;
    let ok = (3..=255).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if !ok {
        return Err(err_in(
            ctx,
            format!(
                "'{name}' is not a valid table name (3–255 characters of letters, digits, \
                 '_', '.' and '-')"
            ),
        ));
    }
    Ok(name)
}

pub(crate) fn table_missing(
    e: &impl aws_smithy_types::error::metadata::ProvideErrorMetadata,
) -> bool {
    e.code() == Some("ResourceNotFoundException")
}

pub(crate) fn answer(lua: &Lua, code: &str) -> LuaResult<MultiValue> {
    let resp = respond(lua, false, Value::Nil)?;
    if let Some(Value::Table(env)) = resp.iter().next() {
        env.raw_set("code", code)?;
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_names_follow_dynamodb_rules() {
        assert_eq!(
            table_name("f", "users-v1.prod_a".into()).unwrap(),
            "users-v1.prod_a"
        );
        for bad in ["", "ab", "has space", "semi;colon", &"x".repeat(256)] {
            let e = table_name("dynamodb.f", bad.into())
                .unwrap_err()
                .to_string();
            assert!(e.contains("dynamodb.f:"), "{bad}: {e}");
        }
    }

    #[test]
    fn answer_carries_the_code_and_no_data() {
        let lua = Lua::new();
        let resp = answer(&lua, "ResourceNotFound").unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let Value::Table(env) = &v[0] else { panic!() };
        assert!(!env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<String>("code").unwrap(), "ResourceNotFound");
        assert!(v[1].is_nil());
    }
}
