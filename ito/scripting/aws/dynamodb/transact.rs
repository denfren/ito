use crate::scripting::args::{LuaExt, Methods};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::transact_get_items::TransactGetItemsError;
use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
use aws_sdk_dynamodb::types::{
    AttributeValue, CancellationReason, ConditionCheck, Delete, Get, Put, ReturnConsumedCapacity,
    TransactGetItem, TransactWriteItem, Update,
};
use mlua::{
    AnyUserData, Lua, LuaSerdeExt, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};

use super::batch::{capacity_units, finish, key_arg, projection_arg, some_map};
use super::item;
use super::value::{BigNumbers, item_from_map, item_to_map, with_big_numbers};
use super::{ClientSource, answer, expr, table_missing, table_name};
use crate::scripting::aws::{array, err_in, sdk_err};

type Map = HashMap<String, AttributeValue>;

const MAX_ACTIONS: usize = 100;

#[derive(Default)]
struct Opts {
    condition: Option<String>,
    projection: Option<String>,
    names: HashMap<String, String>,
    values: Map,
}

fn parse_opts(lua: &Lua, ctx: &str, opts: Option<Table>, allowed: &[&str]) -> LuaResult<Opts> {
    let mut out = Opts::default();
    let Some(t) = opts else { return Ok(out) };
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair?;
        let Value::String(k) = &k else {
            return Err(err_in(ctx, "options must be keyed by name"));
        };
        let k = k.to_str()?.to_string();
        if !allowed.contains(&k.as_str()) {
            return Err(err_in(
                ctx,
                format!(
                    "unknown option '{k}' (expected one of: {})",
                    allowed.join(", ")
                ),
            ));
        }
        let table_of = |v: &Value| match v {
            Value::Table(t) => Ok(t.clone()),
            other => Err(err_in(
                ctx,
                format!("option '{k}' must be a table, got {}", other.type_name()),
            )),
        };
        match k.as_str() {
            "condition" => {
                let Value::String(s) = &v else {
                    return Err(err_in(ctx, "option 'condition' must be a string"));
                };
                let s = s.to_str()?.to_string();
                if s.trim().is_empty() {
                    return Err(err_in(ctx, "option 'condition' must not be empty"));
                }
                out.condition = Some(s);
            }
            "projection" => out.projection = Some(projection_arg(ctx, v)?),
            "names" => out.names = expr::names(ctx, &table_of(&v)?)?,
            "values" => out.values = expr::values(lua, ctx, &table_of(&v)?)?,
            _ => unreachable!("filtered by `allowed`"),
        }
    }
    Ok(out)
}

fn expression(ctx: &str, s: String) -> LuaResult<String> {
    if s.trim().is_empty() {
        return Err(err_in(ctx, "the expression must not be empty"));
    }
    Ok(s)
}

fn build_err(ctx: &str, e: impl std::fmt::Display) -> mlua::Error {
    err_in(ctx, e)
}

fn put_action(table: String, item: Map, o: Opts) -> LuaResult<TransactWriteItem> {
    let p = Put::builder()
        .table_name(table)
        .set_item(Some(item))
        .set_condition_expression(o.condition)
        .set_expression_attribute_names(some_map(o.names))
        .set_expression_attribute_values(some_map(o.values))
        .build()
        .map_err(|e| build_err("dynamodb.transact_write:put", e))?;
    Ok(TransactWriteItem::builder().put(p).build())
}

fn delete_action(table: String, key: Map, o: Opts) -> LuaResult<TransactWriteItem> {
    let d = Delete::builder()
        .table_name(table)
        .set_key(Some(key))
        .set_condition_expression(o.condition)
        .set_expression_attribute_names(some_map(o.names))
        .set_expression_attribute_values(some_map(o.values))
        .build()
        .map_err(|e| build_err("dynamodb.transact_write:delete", e))?;
    Ok(TransactWriteItem::builder().delete(d).build())
}

fn update_action(table: String, key: Map, expr: String, o: Opts) -> LuaResult<TransactWriteItem> {
    let u = Update::builder()
        .table_name(table)
        .set_key(Some(key))
        .update_expression(expr)
        .set_condition_expression(o.condition)
        .set_expression_attribute_names(some_map(o.names))
        .set_expression_attribute_values(some_map(o.values))
        .build()
        .map_err(|e| build_err("dynamodb.transact_write:update", e))?;
    Ok(TransactWriteItem::builder().update(u).build())
}

fn check_action(
    table: String,
    key: Map,
    condition: String,
    o: Opts,
) -> LuaResult<TransactWriteItem> {
    let c = ConditionCheck::builder()
        .table_name(table)
        .set_key(Some(key))
        .condition_expression(condition)
        .set_expression_attribute_names(some_map(o.names))
        .set_expression_attribute_values(some_map(o.values))
        .build()
        .map_err(|e| build_err("dynamodb.transact_write:check", e))?;
    Ok(TransactWriteItem::builder().condition_check(c).build())
}

fn get_action(table: String, key: Map, o: Opts) -> LuaResult<TransactGetItem> {
    let g = Get::builder()
        .table_name(table)
        .set_key(Some(key))
        .set_projection_expression(o.projection)
        .set_expression_attribute_names(some_map(o.names))
        .build()
        .map_err(|e| build_err("dynamodb.transact_get:get", e))?;
    Ok(TransactGetItem::builder().get(g).build())
}

fn failed(r: &CancellationReason) -> bool {
    r.code().is_some_and(|c| c != "None")
}

fn cancel_code(reasons: &[CancellationReason]) -> &'static str {
    if reasons
        .iter()
        .any(|r| r.code() == Some("ConditionalCheckFailed"))
    {
        "ConditionalCheckFailed"
    } else {
        "TransactionCanceled"
    }
}

fn reasons_table(lua: &Lua, reasons: &[CancellationReason]) -> LuaResult<Table> {
    let out = lua.create_table()?;
    let mut n = 0;
    for (i, r) in reasons.iter().enumerate().filter(|(_, r)| failed(r)) {
        let e = lua.create_table()?;
        e.raw_set("index", i + 1)?;
        e.raw_set("code", r.code().unwrap_or(""))?;
        if let Some(m) = r.message() {
            e.raw_set("message", m)?;
        }
        n += 1;
        out.raw_set(n, e)?;
    }
    Ok(array(lua, out))
}

fn cancellation(lua: &Lua, reasons: &[CancellationReason]) -> LuaResult<mlua::MultiValue> {
    let resp = answer(lua, cancel_code(reasons))?;
    if let Some(Value::Table(env)) = resp.iter().next() {
        env.raw_set("reasons", reasons_table(lua, reasons)?)?;
    }
    Ok(resp)
}

fn add_action<T: 'static, S>(
    ud: &AnyUserData,
    ctx: &str,
    pick: impl Fn(&mut S) -> &mut Vec<T>,
    state: impl Fn(&AnyUserData) -> LuaResult<Arc<Mutex<S>>>,
    action: T,
) -> LuaResult<()> {
    let s = state(ud)?;
    let mut s = s.lock().unwrap();
    let list = pick(&mut s);
    if list.len() >= MAX_ACTIONS {
        return Err(err_in(
            ctx,
            format!("a transaction holds at most {MAX_ACTIONS} actions"),
        ));
    }
    list.push(action);
    Ok(())
}

#[derive(Default)]
struct WriteState {
    actions: Vec<TransactWriteItem>,
    token: Option<String>,
    capacity: bool,
}

struct TransactWrite {
    client: Client,
    state: Arc<Mutex<WriteState>>,
}

impl TransactWrite {
    fn add(ud: &AnyUserData, ctx: &str, a: TransactWriteItem) -> LuaResult<()> {
        add_action(
            ud,
            ctx,
            |s: &mut WriteState| &mut s.actions,
            |u| Ok(u.borrow::<Self>()?.state.clone()),
            a,
        )
    }
}

impl UserData for TransactWrite {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.transact_write");
        methods.add_function(
            "put",
            |lua, (ud, table, item, opts): (AnyUserData, String, Value, Option<Table>)| {
                let ctx = "dynamodb.transact_write:put";
                let table = table_name(ctx, table)?;
                let item = item_to_map(lua, &item).map_err(|e| err_in(ctx, e))?;
                let o = parse_opts(lua, ctx, opts, &["condition", "names", "values"])?;
                Self::add(&ud, ctx, put_action(table, item, o)?)?;
                Ok(ud)
            },
        );

        methods.add_function(
            "delete",
            |lua, (ud, table, key, opts): (AnyUserData, String, Value, Option<Table>)| {
                let ctx = "dynamodb.transact_write:delete";
                let table = table_name(ctx, table)?;
                let key = key_arg(lua, ctx, &key)?;
                let o = parse_opts(lua, ctx, opts, &["condition", "names", "values"])?;
                Self::add(&ud, ctx, delete_action(table, key, o)?)?;
                Ok(ud)
            },
        );

        methods.add_function(
            "update",
            |lua,
             (ud, table, key, spec, opts): (AnyUserData, String, Value, Value, Option<Table>)| {
                let ctx = "dynamodb.transact_write:update";
                let table = table_name(ctx, table)?;
                let key = key_arg(lua, ctx, &key)?;
                let mut o = parse_opts(lua, ctx, opts, &["condition", "names", "values"])?;

                let e = match spec {
                    Value::String(s) => expression(ctx, s.to_str()?.to_string())?,
                    Value::Table(t) => {
                        item::reserved_check_names(ctx, o.names.keys())?;
                        item::reserved_check_values(ctx, o.values.keys())?;
                        let (text, names, values) = item::update_spec(lua, ctx, &t)?;
                        o.names.extend(names);
                        o.values.extend(values);
                        text
                    }
                    other => {
                        return Err(err_in(
                            ctx,
                            format!(
                                "expected an update expression string or a spec table, got {}",
                                other.type_name()
                            ),
                        ));
                    }
                };
                Self::add(&ud, ctx, update_action(table, key, e, o)?)?;
                Ok(ud)
            },
        );

        methods.add_function(
            "check",
            |lua,
             (ud, table, key, cond, opts): (AnyUserData, String, Value, String, Option<Table>)| {
                let ctx = "dynamodb.transact_write:check";
                let table = table_name(ctx, table)?;
                let key = key_arg(lua, ctx, &key)?;
                let cond = expression(ctx, cond)?;
                let o = parse_opts(lua, ctx, opts, &["names", "values"])?;
                Self::add(&ud, ctx, check_action(table, key, cond, o)?)?;
                Ok(ud)
            },
        );

        methods.add_function("token", |_, (ud, t): (AnyUserData, String)| {
            let ctx = "dynamodb.transact_write:token";
            if t.is_empty() || t.len() > 36 {
                return Err(err_in(ctx, "the token must be 1–36 characters"));
            }
            ud.borrow::<Self>()?.state.lock().unwrap().token = Some(t);
            Ok(ud)
        });

        methods.add_function("return_capacity", |_, ud: AnyUserData| {
            ud.borrow::<Self>()?.state.lock().unwrap().capacity = true;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let ctx = "dynamodb.transact_write";
            let (client, items, token, capacity) = {
                let this = ud.borrow::<Self>()?;
                let s = this.state.lock().unwrap();
                (
                    this.client.clone(),
                    s.actions.clone(),
                    s.token.clone(),
                    s.capacity,
                )
            };
            if items.is_empty() {
                return Err(err_in(
                    ctx,
                    "no actions; add some with :put/:update/:delete/:check",
                ));
            }
            let count = items.len();
            let res = client
                .transact_write_items()
                .set_transact_items(Some(items))
                .set_client_request_token(token)
                .set_return_consumed_capacity(capacity.then_some(ReturnConsumedCapacity::Total))
                .send()
                .await;
            match res {
                Ok(out) => finish(
                    &lua,
                    Value::Nil,
                    count,
                    capacity.then(|| capacity_units(out.consumed_capacity())),
                ),
                Err(e) => {
                    let reasons = match &e {
                        SdkError::ServiceError(se) => match se.err() {
                            TransactWriteItemsError::TransactionCanceledException(c) => {
                                Some(c.cancellation_reasons().to_vec())
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    match reasons {
                        Some(r) => cancellation(&lua, &r),
                        None if table_missing(&e) => answer(&lua, "ResourceNotFound"),
                        None => Err(sdk_err(ctx, e)),
                    }
                }
            }
        });
    }
}

#[derive(Default)]
struct GetState {
    actions: Vec<TransactGetItem>,
    capacity: bool,
    big_numbers: BigNumbers,
}

struct TransactGet {
    client: Client,
    state: Arc<Mutex<GetState>>,
}

impl UserData for TransactGet {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.transact_get");
        methods.add_function(
            "get",
            |lua, (ud, table, key, opts): (AnyUserData, String, Value, Option<Table>)| {
                let ctx = "dynamodb.transact_get:get";
                let table = table_name(ctx, table)?;
                let key = key_arg(lua, ctx, &key)?;
                let o = parse_opts(lua, ctx, opts, &["projection", "names"])?;
                let a = get_action(table, key, o)?;
                add_action(
                    &ud,
                    ctx,
                    |s: &mut GetState| &mut s.actions,
                    |u| Ok(u.borrow::<Self>()?.state.clone()),
                    a,
                )?;
                Ok(ud)
            },
        );

        methods.add_function("return_capacity", |_, ud: AnyUserData| {
            ud.borrow::<Self>()?.state.lock().unwrap().capacity = true;
            Ok(ud)
        });

        methods.add_function("big_numbers", |_, (ud, mode): (AnyUserData, String)| {
            let m = BigNumbers::parse("dynamodb.transact_get:big_numbers", &mode)?;
            ud.borrow::<Self>()?.state.lock().unwrap().big_numbers = m;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let ctx = "dynamodb.transact_get";
            let (client, items, capacity, big) = {
                let this = ud.borrow::<Self>()?;
                let s = this.state.lock().unwrap();
                (
                    this.client.clone(),
                    s.actions.clone(),
                    s.capacity,
                    s.big_numbers,
                )
            };
            if items.is_empty() {
                return Err(err_in(ctx, "no actions; add some with :get"));
            }
            let count = items.len();
            let res = client
                .transact_get_items()
                .set_transact_items(Some(items))
                .set_return_consumed_capacity(capacity.then_some(ReturnConsumedCapacity::Total))
                .send()
                .await;
            match res {
                Ok(out) => {
                    let data = lua.create_table()?;
                    with_big_numbers(big, || {
                        for (i, r) in out.responses().iter().enumerate() {
                            let v = match r.item() {
                                Some(m) => Value::Table(item_from_map(&lua, m)?),
                                None => lua.null(),
                            };
                            data.raw_set(i + 1, v)?;
                        }
                        Ok::<_, mlua::Error>(())
                    })?;
                    finish(
                        &lua,
                        Value::Table(array(&lua, data)),
                        count,
                        capacity.then(|| capacity_units(out.consumed_capacity())),
                    )
                }
                Err(e) => {
                    let reasons = match &e {
                        SdkError::ServiceError(se) => match se.err() {
                            TransactGetItemsError::TransactionCanceledException(c) => {
                                Some(c.cancellation_reasons().to_vec())
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    match reasons {
                        Some(r) => cancellation(&lua, &r),
                        None if table_missing(&e) => answer(&lua, "ResourceNotFound"),
                        None => Err(sdk_err(ctx, e)),
                    }
                }
            }
        });
    }
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    let c = source.clone();
    exports.raw_set(
        "transact_get",
        lua.async_function("dynamodb.transact_get", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(TransactGet {
                    client: c.dynamodb().await,
                    state: Arc::new(Mutex::new(GetState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "transact_write",
        lua.async_function("dynamodb.transact_write", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(TransactWrite {
                    client: c.dynamodb().await,
                    state: Arc::new(Mutex::new(WriteState::default())),
                })
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
            super::super::value::register(&lua, &ddb)?;
            register(&lua, &ddb, &explicit())?;
            lua.globals().set("ddb", ddb)?;
            lua.load(src).eval_async::<T>().await
        })
    }

    fn err(src: &'static str) -> String {
        eval::<Value>(src).unwrap_err().to_string()
    }

    fn reason(code: &str, msg: Option<&str>) -> CancellationReason {
        CancellationReason::builder()
            .code(code)
            .set_message(msg.map(String::from))
            .build()
    }

    #[test]
    fn transact_write_chains_and_accumulates() {
        assert!(
            eval::<bool>(
                "local t = ddb.transact_write() \
                 return t:put('users', {id = 'a'}, {condition = 'attribute_not_exists(id)'})\
                 :update('counters', {id = 'c'}, 'ADD n :one', {values = {[':one'] = 1}})\
                 :delete('old', {id = 'z'}, {names = {['#s'] = 'state'}})\
                 :check('flags', {id = 'f'}, 'enabled = :t', {values = {[':t'] = true}})\
                 :token('abc'):return_capacity() == t"
            )
            .unwrap()
        );
        assert!(
            eval::<bool>(
                "local t = ddb.transact_get() \
                 return t:get('users', {id = 'a'}):get('orders', {id = 7}, {projection = {'a'}})\
                 :return_capacity() == t"
            )
            .unwrap()
        );
    }

    #[test]
    fn setters_validate_and_prefix_errors() {
        for (src, want) in [
            (
                "return ddb.transact_write():put('ab', {id = 'a'})",
                "dynamodb.transact_write:put",
            ),
            (
                "return ddb.transact_write():put('users', 'x')",
                "dynamodb.transact_write:put",
            ),
            (
                "return ddb.transact_write():put('users', {id = 'a'}, {conditon = 'x'})",
                "unknown option 'conditon'",
            ),
            (
                "return ddb.transact_write():put('users', {id = 'a'}, {condition = ''})",
                "must not be empty",
            ),
            (
                "return ddb.transact_write():put('users', {id = 'a'}, {values = {x = 1}})",
                "dynamodb.transact_write:put",
            ),
            (
                "return ddb.transact_write():put('users', {id = 'a'}, {names = {a = 'x'}})",
                "dynamodb.transact_write:put",
            ),
            (
                "return ddb.transact_write():delete('users', {})",
                "at least one attribute",
            ),
            (
                "return ddb.transact_write():update('users', {id = 1}, '')",
                "dynamodb.transact_write:update",
            ),
            (
                "return ddb.transact_write():check('users', {id = 1}, 'x', {condition = 'y'})",
                "unknown option 'condition'",
            ),
            (
                "return ddb.transact_write():token('')",
                "dynamodb.transact_write:token",
            ),
            (
                "return ddb.transact_write():token(string.rep('x', 37))",
                "1–36 characters",
            ),
            (
                "return ddb.transact_get():get('users', {})",
                "dynamodb.transact_get:get",
            ),
            (
                "return ddb.transact_get():get('users', {id = 1}, {values = {}})",
                "unknown option 'values'",
            ),
            (
                "return ddb.transact_get():get('users', {id = 1}, {projection = ''})",
                "dynamodb.transact_get:get",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn the_action_limit_is_enforced_at_the_setter() {
        let e = err("local t = ddb.transact_write() \
             for i = 1, 101 do t:delete('users', {id = i}) end return t");
        assert!(
            e.contains("dynamodb.transact_write:delete: a transaction holds at most 100 actions"),
            "{e}"
        );
        assert!(
            eval::<bool>(
                "local t = ddb.transact_get() \
                 for i = 1, 100 do t:get('users', {id = i}) end return true"
            )
            .unwrap()
        );
    }

    #[test]
    fn sending_nothing_raises() {
        assert!(
            err("return ddb.transact_write():send()")
                .contains("dynamodb.transact_write: no actions")
        );
        assert!(
            err("return ddb.transact_get():send()").contains("dynamodb.transact_get: no actions")
        );
    }

    #[test]
    fn actions_carry_their_expressions_and_values() {
        let lua = Lua::new();
        let t = |s: &str| -> Table { lua.load(s).eval().unwrap() };
        let o = parse_opts(
            &lua,
            "f",
            Some(t(
                "return {condition = 'a = :v', names = {['#a'] = 'x'}, values = {[':v'] = 3}}",
            )),
            &["condition", "names", "values"],
        )
        .unwrap();
        let item: Map = [("id".to_string(), AttributeValue::S("a".into()))].into();
        let a = put_action("users".into(), item.clone(), o).unwrap();
        let p = a.put().unwrap();
        assert_eq!(p.table_name(), "users");
        assert_eq!(p.condition_expression(), Some("a = :v"));
        assert_eq!(p.expression_attribute_names().unwrap()["#a"], "x");
        assert_eq!(
            p.expression_attribute_values().unwrap()[":v"],
            AttributeValue::N("3".into())
        );

        let u = update_action(
            "users".into(),
            item.clone(),
            "SET a = :v".into(),
            Opts::default(),
        )
        .unwrap();
        let u = u.update().unwrap();
        assert_eq!(u.update_expression(), "SET a = :v");
        assert!(u.expression_attribute_values().is_none());
        assert!(u.condition_expression().is_none());

        let c = check_action("users".into(), item.clone(), "x".into(), Opts::default()).unwrap();
        assert_eq!(c.condition_check().unwrap().condition_expression(), "x");
        let d = delete_action("users".into(), item.clone(), Opts::default()).unwrap();
        assert!(d.delete().is_some());
        let g = get_action(
            "users".into(),
            item,
            Opts {
                projection: Some("a, b".into()),
                ..Opts::default()
            },
        )
        .unwrap();
        assert_eq!(g.get().unwrap().projection_expression(), Some("a, b"));
    }

    #[test]
    fn a_failed_condition_is_an_answer_with_reasons() {
        let reasons = vec![
            reason("None", None),
            reason(
                "ConditionalCheckFailed",
                Some("The conditional request failed"),
            ),
            reason("TransactionConflict", None),
        ];
        assert_eq!(cancel_code(&reasons), "ConditionalCheckFailed");
        let lua = Lua::new();
        let resp = cancellation(&lua, &reasons).unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let Value::Table(env) = &v[0] else { panic!() };
        assert!(!env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<String>("code").unwrap(), "ConditionalCheckFailed");
        assert!(v[1].is_nil());
        let rs: Table = env.get("reasons").unwrap();
        assert_eq!(rs.raw_len(), 2, "the passing action is not listed");
        let first: Table = rs.get(1).unwrap();
        assert_eq!(first.get::<usize>("index").unwrap(), 2);
        assert_eq!(
            first.get::<String>("code").unwrap(),
            "ConditionalCheckFailed"
        );
        assert_eq!(
            first.get::<String>("message").unwrap(),
            "The conditional request failed"
        );
        let second: Table = rs.get(2).unwrap();
        assert_eq!(second.get::<usize>("index").unwrap(), 3);
        assert!(second.get::<Option<String>>("message").unwrap().is_none());
    }

    #[test]
    fn other_cancellations_are_answers_too() {
        let lua = Lua::new();
        let reasons = vec![
            reason("None", None),
            reason("TransactionConflict", Some("busy")),
            reason("ThrottlingError", None),
        ];
        assert_eq!(cancel_code(&reasons), "TransactionCanceled");
        let resp = cancellation(&lua, &reasons).unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let Value::Table(env) = &v[0] else { panic!() };
        assert!(!env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<String>("code").unwrap(), "TransactionCanceled");
        let rs: Table = env.get("reasons").unwrap();
        assert_eq!(rs.raw_len(), 2);
        let first: Table = rs.get(1).unwrap();
        assert_eq!(first.get::<String>("code").unwrap(), "TransactionConflict");
        assert_eq!(first.get::<String>("message").unwrap(), "busy");
    }
}
