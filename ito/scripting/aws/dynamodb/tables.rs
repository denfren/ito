use crate::scripting::args::{LuaExt, Methods};
use std::sync::{Arc, Mutex};

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::types::{
    GlobalSecondaryIndexDescription, KeySchemaElement, LocalSecondaryIndexDescription, Projection,
    TableDescription,
};
use mlua::{AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};

use super::{ClientSource, answer, table_name};
use crate::scripting::aws::{array, date_to_string, err_in, respond, sdk_err};

struct DescribeTable {
    client: Client,
    name: String,
}

impl UserData for DescribeTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.describe_table");
        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, name) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.name.clone())
            };
            match client.describe_table().table_name(&name).send().await {
                Ok(out) => {
                    let desc = out.table.ok_or_else(|| {
                        err_in("dynamodb.describe_table", "the response carried no table")
                    })?;
                    respond(&lua, true, Value::Table(table_to_lua(&lua, &desc)?))
                }
                Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                    answer(&lua, "ResourceNotFound")
                }
                Err(e) => Err(sdk_err("dynamodb.describe_table", e)),
            }
        });
    }
}

#[derive(Default, Clone)]
struct ListState {
    prefix: Option<String>,
    max_items: Option<usize>,
}

struct ListTables {
    client: Client,
    state: Arc<Mutex<ListState>>,
}

impl UserData for ListTables {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.list_tables");
        methods.add_function("prefix", |_, (ud, p): (AnyUserData, String)| {
            let p = crate::scripting::aws::non_empty("dynamodb.list_tables:prefix", p)?;
            ud.borrow::<Self>()?.state.lock().unwrap().prefix = Some(p);
            Ok(ud)
        });

        methods.add_function("max_items", |_, (ud, n): (AnyUserData, i64)| {
            if n <= 0 {
                return Err(err_in(
                    "dynamodb.list_tables:max_items",
                    format!("must be positive, got {n}"),
                ));
            }
            ud.borrow::<Self>()?.state.lock().unwrap().max_items = Some(n as usize);
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let out = lua.create_table()?;
            let mut count = 0usize;
            let mut truncated = false;
            let mut pages = client.list_tables().into_paginator().send();
            'walk: while let Some(page) = pages.next().await {
                let page = page.map_err(|e| sdk_err("dynamodb.list_tables", e))?;
                let more = page.last_evaluated_table_name.is_some();
                for name in page.table_names.unwrap_or_default() {
                    if state
                        .prefix
                        .as_deref()
                        .is_some_and(|p| !name.starts_with(p))
                    {
                        continue;
                    }
                    if state.max_items.is_some_and(|max| count >= max) {
                        truncated = true;
                        break 'walk;
                    }
                    count += 1;
                    out.raw_set(count, name)?;
                }
                if !more {
                    break;
                }
            }

            let resp = respond(&lua, true, Value::Table(array(&lua, out)))?;
            if let Some(Value::Table(env)) = resp.iter().next() {
                env.raw_set("truncated", truncated)?;
                env.raw_set("count", count)?;
            }
            Ok(resp)
        });
    }
}

fn key_schema(lua: &Lua, ks: &[KeySchemaElement]) -> LuaResult<Table> {
    let out = lua.create_table()?;
    for (i, k) in ks.iter().enumerate() {
        let e = lua.create_table()?;
        e.raw_set("name", k.attribute_name.as_str())?;
        e.raw_set("key_type", k.key_type.as_str())?;
        out.raw_set(i + 1, e)?;
    }
    Ok(array(lua, out))
}

fn projection(lua: &Lua, p: Option<&Projection>) -> LuaResult<Option<Table>> {
    let Some(p) = p else { return Ok(None) };
    let t = lua.create_table()?;
    if let Some(ty) = &p.projection_type {
        t.raw_set("type", ty.as_str())?;
    }
    let attrs = lua.create_table()?;
    for (i, a) in p
        .non_key_attributes
        .clone()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        attrs.raw_set(i + 1, a)?;
    }
    t.raw_set("non_key_attributes", array(lua, attrs))?;
    Ok(Some(t))
}

fn gsi(lua: &Lua, g: &GlobalSecondaryIndexDescription) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if let Some(n) = &g.index_name {
        t.raw_set("name", n.as_str())?;
    }
    t.raw_set(
        "key_schema",
        key_schema(lua, g.key_schema.as_deref().unwrap_or_default())?,
    )?;
    if let Some(p) = projection(lua, g.projection.as_ref())? {
        t.raw_set("projection", p)?;
    }
    if let Some(s) = &g.index_status {
        t.raw_set("status", s.as_str())?;
    }
    if let Some(v) = g.item_count {
        t.raw_set("item_count", v)?;
    }
    if let Some(v) = g.index_size_bytes {
        t.raw_set("size_bytes", v)?;
    }
    if let Some(v) = &g.index_arn {
        t.raw_set("arn", v.as_str())?;
    }
    Ok(t)
}

fn lsi(lua: &Lua, l: &LocalSecondaryIndexDescription) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if let Some(n) = &l.index_name {
        t.raw_set("name", n.as_str())?;
    }
    t.raw_set(
        "key_schema",
        key_schema(lua, l.key_schema.as_deref().unwrap_or_default())?,
    )?;
    if let Some(p) = projection(lua, l.projection.as_ref())? {
        t.raw_set("projection", p)?;
    }
    if let Some(v) = l.item_count {
        t.raw_set("item_count", v)?;
    }
    if let Some(v) = l.index_size_bytes {
        t.raw_set("size_bytes", v)?;
    }
    if let Some(v) = &l.index_arn {
        t.raw_set("arn", v.as_str())?;
    }
    Ok(t)
}

fn table_to_lua(lua: &Lua, d: &TableDescription) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if let Some(v) = &d.table_name {
        t.raw_set("name", v.as_str())?;
    }
    if let Some(v) = &d.table_status {
        t.raw_set("status", v.as_str())?;
    }
    if let Some(v) = &d.table_arn {
        t.raw_set("arn", v.as_str())?;
    }
    if let Some(v) = d.item_count {
        t.raw_set("item_count", v)?;
    }
    if let Some(v) = d.table_size_bytes {
        t.raw_set("size_bytes", v)?;
    }
    if let Some(v) = d.creation_date_time.as_ref().and_then(date_to_string) {
        t.raw_set("creation_time", v)?;
    }
    if let Some(v) = d.deletion_protection_enabled {
        t.raw_set("deletion_protection", v)?;
    }
    if let Some(v) = d
        .table_class_summary
        .as_ref()
        .and_then(|s| s.table_class.as_ref())
    {
        t.raw_set("table_class", v.as_str())?;
    }

    let mode = d
        .billing_mode_summary
        .as_ref()
        .and_then(|s| s.billing_mode.as_ref())
        .map_or("PROVISIONED", |m| m.as_str());
    t.raw_set("billing_mode", mode)?;
    if let Some(p) = &d.provisioned_throughput {
        let pt = lua.create_table()?;
        pt.raw_set("read", p.read_capacity_units.unwrap_or(0))?;
        pt.raw_set("write", p.write_capacity_units.unwrap_or(0))?;
        t.raw_set("provisioned_throughput", pt)?;
    }

    t.raw_set(
        "key_schema",
        key_schema(lua, d.key_schema.as_deref().unwrap_or_default())?,
    )?;

    let attrs = lua.create_table()?;
    for (i, a) in d
        .attribute_definitions
        .clone()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let e = lua.create_table()?;
        e.raw_set("name", a.attribute_name.as_str())?;
        e.raw_set("type", a.attribute_type.as_str())?;
        attrs.raw_set(i + 1, e)?;
    }
    t.raw_set("attribute_definitions", array(lua, attrs))?;

    let globals = lua.create_table()?;
    for (i, g) in d
        .global_secondary_indexes
        .clone()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        globals.raw_set(i + 1, gsi(lua, g)?)?;
    }
    t.raw_set("global_secondary_indexes", array(lua, globals))?;

    let locals = lua.create_table()?;
    for (i, l) in d
        .local_secondary_indexes
        .clone()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        locals.raw_set(i + 1, lsi(lua, l)?)?;
    }
    t.raw_set("local_secondary_indexes", array(lua, locals))?;
    Ok(t)
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    let c = source.clone();
    exports.raw_set(
        "describe_table",
        lua.async_function("dynamodb.describe_table", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.describe_table", name)?;
                Ok(DescribeTable {
                    client: c.dynamodb().await,
                    name,
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "list_tables",
        lua.async_function("dynamodb.list_tables", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(ListTables {
                    client: c.dynamodb().await,
                    state: Arc::new(Mutex::new(ListState::default())),
                })
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_dynamodb::types::{
        AttributeDefinition, BillingMode, BillingModeSummary, KeyType, ProjectionType,
        ProvisionedThroughputDescription, ScalarAttributeType, TableStatus,
    };
    use std::rc::Rc;

    fn explicit() -> ClientSource {
        let config = aws_config::SdkConfig::builder()
            .behavior_version(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new("eu-west-1"))
            .build();
        ClientSource::Explicit {
            config: Rc::new(config),
            path_style: false,
        }
    }

    fn eval<T: mlua::FromLuaMulti + 'static>(src: &'static str) -> LuaResult<T> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let lua = Lua::new();
            let ddb = lua.create_table()?;
            register(&lua, &ddb, &explicit())?;
            lua.globals().set("ddb", ddb)?;
            lua.load(src).eval_async::<T>().await
        })
    }

    fn key(name: &str, ty: KeyType) -> KeySchemaElement {
        KeySchemaElement::builder()
            .attribute_name(name)
            .key_type(ty)
            .build()
            .unwrap()
    }

    #[test]
    fn describe_table_validates_the_name_at_the_entry_call() {
        for bad in ["''", "'x'", "'a b'"] {
            let e = eval::<Value>(Box::leak(
                format!("return ddb.describe_table({bad})").into_boxed_str(),
            ))
            .unwrap_err()
            .to_string();
            assert!(e.contains("dynamodb.describe_table:"), "{bad}: {e}");
        }
        let e = eval::<Value>("return ddb.describe_table()")
            .unwrap_err()
            .to_string();
        assert!(!e.is_empty());
    }

    #[test]
    fn builders_chain_and_validate_at_the_setter() {
        assert!(
            eval::<bool>("local b = ddb.list_tables() return b:prefix('a'):max_items(3) == b")
                .unwrap()
        );
        for (src, want) in [
            (
                "return ddb.list_tables():max_items(0)",
                "dynamodb.list_tables:max_items",
            ),
            ("return ddb.list_tables():max_items(-1)", "must be positive"),
            (
                "return ddb.list_tables():prefix('')",
                "dynamodb.list_tables:prefix",
            ),
        ] {
            let e = eval::<Value>(src).unwrap_err().to_string();
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn describes_a_table() {
        let lua = Lua::new();
        let d = TableDescription::builder()
            .table_name("users")
            .table_status(TableStatus::Active)
            .item_count(12)
            .table_size_bytes(345)
            .creation_date_time(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .key_schema(key("id", KeyType::Hash))
            .key_schema(key("ts", KeyType::Range))
            .attribute_definitions(
                AttributeDefinition::builder()
                    .attribute_name("id")
                    .attribute_type(ScalarAttributeType::S)
                    .build()
                    .unwrap(),
            )
            .billing_mode_summary(
                BillingModeSummary::builder()
                    .billing_mode(BillingMode::PayPerRequest)
                    .build(),
            )
            .provisioned_throughput(
                ProvisionedThroughputDescription::builder()
                    .read_capacity_units(0)
                    .write_capacity_units(0)
                    .build(),
            )
            .global_secondary_indexes(
                GlobalSecondaryIndexDescription::builder()
                    .index_name("by-email")
                    .key_schema(key("email", KeyType::Hash))
                    .projection(
                        Projection::builder()
                            .projection_type(ProjectionType::All)
                            .build(),
                    )
                    .build(),
            )
            .build();
        lua.globals()
            .set("t", table_to_lua(&lua, &d).unwrap())
            .unwrap();
        lua.load(
            r#"
            assert(t.name == "users" and t.status == "ACTIVE")
            assert(t.item_count == 12 and t.size_bytes == 345)
            assert(t.creation_time == "2023-11-14T22:13:20Z")
            assert(t.billing_mode == "PAY_PER_REQUEST")
            assert(#t.key_schema == 2 and t.key_schema[2].key_type == "RANGE")
            assert(t.attribute_definitions[1].type == "S")
            assert(t.global_secondary_indexes[1].name == "by-email")
            assert(t.global_secondary_indexes[1].projection.type == "ALL")
            assert(#t.local_secondary_indexes == 0)
            assert(getmetatable(t.local_secondary_indexes) ~= nil)
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn a_sparse_description_still_has_array_lists() {
        let lua = Lua::new();
        let t = table_to_lua(&lua, &TableDescription::builder().build()).unwrap();
        assert_eq!(t.get::<String>("billing_mode").unwrap(), "PROVISIONED");
        for k in [
            "key_schema",
            "attribute_definitions",
            "global_secondary_indexes",
            "local_secondary_indexes",
        ] {
            let l: Table = t.get(k).unwrap();
            assert_eq!(l.raw_len(), 0, "{k}");
            assert!(l.metatable().is_some(), "{k}");
        }
    }
}
