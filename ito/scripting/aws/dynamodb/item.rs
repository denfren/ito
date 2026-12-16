use crate::scripting::args::{LuaExt, Methods};
use std::collections::HashMap;
use std::marker::PhantomData;

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::delete_item::builders::DeleteItemFluentBuilder;
use aws_sdk_dynamodb::operation::get_item::builders::GetItemFluentBuilder;
use aws_sdk_dynamodb::operation::put_item::builders::PutItemFluentBuilder;
use aws_sdk_dynamodb::operation::update_item::builders::UpdateItemFluentBuilder;
use aws_sdk_dynamodb::types::{
    AttributeValue, ConsumedCapacity, ReturnConsumedCapacity, ReturnValue,
};
use mlua::{
    AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};

use super::value::{BigNumbers, item_from_map, item_to_map, to_attr, with_big_numbers};
use super::{ClientSource, answer, expr, table_name};
use crate::scripting::aws::{BoxError, err_in, format_error_chain, non_empty, respond};

const RESERVED_NAME: &str = "#ito_";
const RESERVED_VALUE: &str = ":ito_";

trait Kind: 'static {
    const NAME: &'static str;

    const READS: bool = false;

    const WRITES: bool = false;

    const RETURN_OLD: bool = false;

    const UPDATES: bool = false;
}

struct Get;
struct Put;
struct Delete;
struct Update;

impl Kind for Get {
    const NAME: &'static str = "get_item";
    const READS: bool = true;
}
impl Kind for Put {
    const NAME: &'static str = "put_item";
    const WRITES: bool = true;
    const RETURN_OLD: bool = true;
}
impl Kind for Delete {
    const NAME: &'static str = "delete_item";
    const WRITES: bool = true;
    const RETURN_OLD: bool = true;
}
impl Kind for Update {
    const NAME: &'static str = "update_item";
    const WRITES: bool = true;
    const UPDATES: bool = true;
}

#[derive(Clone, Default)]
struct State {
    names: HashMap<String, String>,
    values: HashMap<String, AttributeValue>,
    condition: Option<String>,
    consistent: bool,
    projection: Option<String>,
    capacity: Option<ReturnConsumedCapacity>,
    return_values: Option<ReturnValue>,
    big_numbers: BigNumbers,
    set: Vec<String>,
    remove: Vec<String>,
    add: Vec<String>,
    delete: Vec<String>,
}

struct Op<K> {
    client: Client,
    table: String,
    payload: HashMap<String, AttributeValue>,
    st: State,
    _kind: PhantomData<K>,
}

fn ctx<K: Kind>() -> String {
    format!("dynamodb.{}", K::NAME)
}

fn mctx<K: Kind>(method: &str) -> String {
    format!("dynamodb.{}:{method}", K::NAME)
}

fn with<K: Kind, R>(ud: &AnyUserData, f: impl FnOnce(&mut Op<K>) -> LuaResult<R>) -> LuaResult<R> {
    let mut op = ud.borrow_mut::<Op<K>>()?;
    f(&mut op)
}

fn check_reserved<'a>(
    ctx: &str,
    prefix: &str,
    keys: impl Iterator<Item = &'a String>,
) -> LuaResult<()> {
    for k in keys {
        if k.starts_with(prefix) {
            return Err(err_in(
                ctx,
                format!(
                    "'{k}' is reserved for generated placeholders (don't start one with '{prefix}')"
                ),
            ));
        }
    }
    Ok(())
}

fn merge_names(ctx: &str, st: &mut State, t: &Table) -> LuaResult<()> {
    let n = expr::names(ctx, t)?;
    check_reserved(ctx, RESERVED_NAME, n.keys())?;
    st.names.extend(n);
    Ok(())
}

fn merge_values(lua: &Lua, ctx: &str, st: &mut State, t: &Table) -> LuaResult<()> {
    let v = expr::values(lua, ctx, t)?;
    check_reserved(ctx, RESERVED_VALUE, v.keys())?;
    st.values.extend(v);
    Ok(())
}

fn name_alias(st: &mut State, name: &str) -> String {
    if let Some((k, _)) = st
        .names
        .iter()
        .find(|(k, v)| k.starts_with(RESERVED_NAME) && v.as_str() == name)
    {
        return k.clone();
    }
    let n = st
        .names
        .keys()
        .filter(|k| k.starts_with(RESERVED_NAME))
        .count();
    let alias = format!("{RESERVED_NAME}{n}");
    st.names.insert(alias.clone(), name.to_string());
    alias
}

fn value_alias(st: &mut State, v: AttributeValue) -> String {
    let n = st
        .values
        .keys()
        .filter(|k| k.starts_with(RESERVED_VALUE))
        .count();
    let alias = format!("{RESERVED_VALUE}{n}");
    st.values.insert(alias.clone(), v);
    alias
}

fn path_expr(ctx: &str, st: &mut State, path: &str) -> LuaResult<String> {
    let bad = |why: &str| {
        err_in(
            ctx,
            format!("'{path}' is not a valid attribute path ({why})"),
        )
    };
    if path.is_empty() {
        return Err(bad("empty"));
    }
    let mut out = Vec::new();
    for seg in path.split('.') {
        let (name, mut idx) = match seg.find('[') {
            Some(i) => (&seg[..i], &seg[i..]),
            None => (seg, ""),
        };
        if name.is_empty() || name.contains([']', ':']) {
            return Err(bad("empty or malformed name segment"));
        }
        let mut s = if name.starts_with('#') {
            name.to_string()
        } else {
            name_alias(st, name)
        };
        while !idx.is_empty() {
            let close = idx.find(']').ok_or_else(|| bad("unclosed '['"))?;
            let digits = &idx[1..close];
            if digits.is_empty()
                || !digits.bytes().all(|b| b.is_ascii_digit())
                || !idx.starts_with('[')
            {
                return Err(bad("list index must be a number like [2]"));
            }
            s.push_str(&idx[..=close]);
            idx = &idx[close + 1..];
        }
        out.push(s);
    }
    Ok(out.join("."))
}

fn update_expression(st: &State) -> Option<String> {
    let mut parts = Vec::new();
    for (kw, clauses) in [
        ("SET", &st.set),
        ("REMOVE", &st.remove),
        ("ADD", &st.add),
        ("DELETE", &st.delete),
    ] {
        if !clauses.is_empty() {
            parts.push(format!("{kw} {}", clauses.join(", ")));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

type UpdateSpec = (
    String,
    HashMap<String, String>,
    HashMap<String, AttributeValue>,
);

pub(super) fn update_spec(lua: &Lua, ctx: &str, spec: &Table) -> LuaResult<UpdateSpec> {
    let mut st = State::default();
    for pair in spec.pairs::<String, Value>() {
        let (kw, v) =
            pair.map_err(|_| err_in(ctx, "an update spec is keyed by set/remove/add/delete"))?;
        match kw.as_str() {
            "remove" => {
                let Value::Table(paths) = v else {
                    return Err(err_in(ctx, "'remove' must be a list of attribute paths"));
                };
                for p in paths.sequence_values::<String>() {
                    let e = path_expr(ctx, &mut st, &p?)?;
                    st.remove.push(e);
                }
            }
            "set" | "add" | "delete" => {
                let Value::Table(entries) = v else {
                    return Err(err_in(
                        ctx,
                        format!("'{kw}' must be a table of path = value"),
                    ));
                };
                let mut all = Vec::new();
                for e in entries.pairs::<String, Value>() {
                    all.push(e.map_err(|_| {
                        err_in(ctx, format!("'{kw}' must be keyed by attribute path"))
                    })?);
                }
                all.sort_by(|a, b| a.0.cmp(&b.0));
                for (path, value) in all {
                    let attr = to_attr(lua, &value, &path).map_err(|e| err_in(ctx, e))?;
                    let kind_ok = matches!(
                        (&attr, kw.as_str()),
                        (_, "set")
                            | (AttributeValue::N(_), "add")
                            | (
                                AttributeValue::Ss(_)
                                    | AttributeValue::Ns(_)
                                    | AttributeValue::Bs(_),
                                _,
                            )
                    );
                    if !kind_ok {
                        return Err(err_in(
                            ctx,
                            format!(
                                "'{kw}' {path}: the value must be {}",
                                if kw == "add" {
                                    "a number or a dynamodb.set{…}"
                                } else {
                                    "a dynamodb.set{…}"
                                }
                            ),
                        ));
                    }
                    let p = path_expr(ctx, &mut st, &path)?;
                    let alias = value_alias(&mut st, attr);
                    match kw.as_str() {
                        "set" => st.set.push(format!("{p} = {alias}")),
                        "add" => st.add.push(format!("{p} {alias}")),
                        _ => st.delete.push(format!("{p} {alias}")),
                    }
                }
            }
            other => {
                return Err(err_in(
                    ctx,
                    format!(
                        "unknown update clause '{other}' (expected set, remove, add or delete)"
                    ),
                ));
            }
        }
    }
    let text =
        update_expression(&st).ok_or_else(|| err_in(ctx, "the update spec has no clauses"))?;
    Ok((text, st.names, st.values))
}

pub(super) fn reserved_check_names<'a>(
    ctx: &str,
    keys: impl Iterator<Item = &'a String>,
) -> LuaResult<()> {
    check_reserved(ctx, RESERVED_NAME, keys)
}

pub(super) fn reserved_check_values<'a>(
    ctx: &str,
    keys: impl Iterator<Item = &'a String>,
) -> LuaResult<()> {
    check_reserved(ctx, RESERVED_VALUE, keys)
}

fn parse_return_values(ctx: &str, s: &str, allowed: &[&str]) -> LuaResult<ReturnValue> {
    if !allowed.contains(&s) {
        return Err(err_in(
            ctx,
            format!("'{s}' is not valid (one of {})", allowed.join(", ")),
        ));
    }
    Ok(ReturnValue::from(s))
}

fn parse_capacity(ctx: &str, s: &str) -> LuaResult<ReturnConsumedCapacity> {
    match s {
        "TOTAL" | "INDEXES" | "NONE" => Ok(ReturnConsumedCapacity::from(s)),
        _ => Err(err_in(
            ctx,
            format!("'{s}' is not valid (one of TOTAL, INDEXES, NONE)"),
        )),
    }
}

fn projection_text(ctx: &str, v: Value) -> LuaResult<String> {
    match v {
        Value::String(s) => non_empty(ctx, s.to_str()?.to_string()),
        Value::Table(t) => {
            let mut parts = Vec::new();
            for p in t.sequence_values::<Value>() {
                match p? {
                    Value::String(s) if !s.as_bytes().is_empty() => {
                        parts.push(s.to_str()?.to_string())
                    }
                    _ => return Err(err_in(ctx, "expected a list of non-empty strings")),
                }
            }
            if parts.is_empty() {
                return Err(err_in(ctx, "expected at least one attribute"));
            }
            Ok(parts.join(", "))
        }
        other => Err(err_in(
            ctx,
            format!(
                "expected a string or list of strings, got {}",
                other.type_name()
            ),
        )),
    }
}

impl<K: Sender> UserData for Op<K> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb");
        methods.add_function("big_numbers", |_, (ud, mode): (AnyUserData, String)| {
            let m = BigNumbers::parse(&mctx::<K>("big_numbers"), &mode)?;
            with::<K, _>(&ud, |op| {
                op.st.big_numbers = m;
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("names", |_, (ud, t): (AnyUserData, Table)| {
            with::<K, _>(&ud, |op| merge_names(&mctx::<K>("names"), &mut op.st, &t))?;
            Ok(ud)
        });

        methods.add_function(
            "return_capacity",
            |_, (ud, level): (AnyUserData, Option<String>)| {
                let c = parse_capacity(
                    &mctx::<K>("return_capacity"),
                    level.as_deref().unwrap_or("TOTAL"),
                )?;
                with::<K, _>(&ud, |op| {
                    op.st.capacity = Some(c);
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        if K::READS {
            methods.add_function("consistent", |_, (ud, on): (AnyUserData, Option<bool>)| {
                with::<K, _>(&ud, |op| {
                    op.st.consistent = on.unwrap_or(true);
                    Ok(())
                })?;
                Ok(ud)
            });
            methods.add_function("projection", |_, (ud, v): (AnyUserData, Value)| {
                let text = projection_text(&mctx::<K>("projection"), v)?;
                with::<K, _>(&ud, |op| {
                    op.st.projection = Some(text);
                    Ok(())
                })?;
                Ok(ud)
            });
        }

        if K::WRITES {
            methods.add_function(
                "condition",
                |lua, (ud, text, vals): (AnyUserData, String, Option<Table>)| {
                    let c = mctx::<K>("condition");
                    let text = non_empty(&c, text)?;
                    with::<K, _>(&ud, |op| {
                        if let Some(v) = &vals {
                            merge_values(lua, &c, &mut op.st, v)?;
                        }
                        op.st.condition = Some(text);
                        Ok(())
                    })?;
                    Ok(ud)
                },
            );
            methods.add_function("values", |lua, (ud, t): (AnyUserData, Table)| {
                with::<K, _>(&ud, |op| {
                    merge_values(lua, &mctx::<K>("values"), &mut op.st, &t)
                })?;
                Ok(ud)
            });
        }

        if K::RETURN_OLD {
            methods.add_function("return_old", |_, (ud, on): (AnyUserData, Option<bool>)| {
                with::<K, _>(&ud, |op| {
                    op.st.return_values = on.unwrap_or(true).then_some(ReturnValue::AllOld);
                    Ok(())
                })?;
                Ok(ud)
            });
        }

        if K::UPDATES {
            methods.add_function("returning", |_, (ud, what): (AnyUserData, String)| {
                let rv = parse_return_values(
                    &mctx::<K>("returning"),
                    &what,
                    &["NONE", "ALL_OLD", "UPDATED_OLD", "ALL_NEW", "UPDATED_NEW"],
                )?;
                with::<K, _>(&ud, |op| {
                    op.st.return_values = Some(rv);
                    Ok(())
                })?;
                Ok(ud)
            });

            methods.add_function(
                "set",
                |lua, (ud, args): (AnyUserData, mlua::Variadic<Value>)| {
                    let c = mctx::<K>("set");
                    with::<K, _>(&ud, |op| match args.as_slice() {
                        [Value::String(raw)] => {
                            let raw = non_empty(&c, raw.to_str()?.to_string())?;
                            op.st.set.push(raw);
                            Ok(())
                        }
                        [Value::String(path), v] => {
                            let path = path.to_str()?.to_string();
                            let attr = to_attr(lua, v, &path).map_err(|e| err_in(&c, e))?;
                            let mut st = op.st.clone();
                            let p = path_expr(&c, &mut st, &path)?;
                            let alias = value_alias(&mut st, attr);
                            st.set.push(format!("{p} = {alias}"));
                            op.st = st;
                            Ok(())
                        }
                        _ => Err(err_in(
                            &c,
                            "expected (path, value) or one raw clause string like \"n = n + :inc\"",
                        )),
                    })?;
                    Ok(ud)
                },
            );

            methods.add_function(
                "remove",
                |_, (ud, paths): (AnyUserData, mlua::Variadic<String>)| {
                    let c = mctx::<K>("remove");
                    if paths.is_empty() {
                        return Err(err_in(&c, "expected at least one attribute path"));
                    }
                    with::<K, _>(&ud, |op| {
                        let mut st = op.st.clone();
                        for p in paths.iter() {
                            let e = path_expr(&c, &mut st, p)?;
                            st.remove.push(e);
                        }
                        op.st = st;
                        Ok(())
                    })?;
                    Ok(ud)
                },
            );

            for (name, accepts_number) in [("add", true), ("delete", false)] {
                methods.add_function(
                    name,
                    move |lua, (ud, path, v): (AnyUserData, String, Value)| {
                        let c = mctx::<K>(name);
                        let attr = to_attr(lua, &v, &path).map_err(|e| err_in(&c, e))?;
                        let ok = match &attr {
                            AttributeValue::N(_) => accepts_number,
                            AttributeValue::Ss(_)
                            | AttributeValue::Ns(_)
                            | AttributeValue::Bs(_) => true,
                            _ => false,
                        };
                        if !ok {
                            return Err(err_in(
                                &c,
                                if accepts_number {
                                    "the value must be a number or a dynamodb.set{…}"
                                } else {
                                    "the value must be a dynamodb.set{…}"
                                },
                            ));
                        }
                        with::<K, _>(&ud, |op| {
                            let mut st = op.st.clone();
                            let p = path_expr(&c, &mut st, &path)?;
                            let alias = value_alias(&mut st, attr);
                            let clause = format!("{p} {alias}");
                            if accepts_number {
                                st.add.push(clause);
                            } else {
                                st.delete.push(clause);
                            }
                            op.st = st;
                            Ok(())
                        })?;
                        Ok(ud)
                    },
                );
            }
        }

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, table, payload, st) = {
                let op = ud.borrow::<Op<K>>()?;
                (
                    op.client.clone(),
                    op.table.clone(),
                    op.payload.clone(),
                    op.st.clone(),
                )
            };
            K::send(&lua, &client, table, payload, st).await
        });
    }
}

fn opt<T>(m: HashMap<String, T>) -> Option<HashMap<String, T>> {
    (!m.is_empty()).then_some(m)
}

fn get_request(
    client: &Client,
    table: String,
    key: HashMap<String, AttributeValue>,
    st: State,
) -> GetItemFluentBuilder {
    client
        .get_item()
        .table_name(table)
        .set_key(Some(key))
        .set_consistent_read(st.consistent.then_some(true))
        .set_projection_expression(st.projection)
        .set_expression_attribute_names(opt(st.names))
        .set_return_consumed_capacity(st.capacity)
}

fn put_request(
    client: &Client,
    table: String,
    item: HashMap<String, AttributeValue>,
    st: State,
) -> PutItemFluentBuilder {
    client
        .put_item()
        .table_name(table)
        .set_item(Some(item))
        .set_condition_expression(st.condition)
        .set_expression_attribute_names(opt(st.names))
        .set_expression_attribute_values(opt(st.values))
        .set_return_values(st.return_values)
        .set_return_consumed_capacity(st.capacity)
}

fn delete_request(
    client: &Client,
    table: String,
    key: HashMap<String, AttributeValue>,
    st: State,
) -> DeleteItemFluentBuilder {
    client
        .delete_item()
        .table_name(table)
        .set_key(Some(key))
        .set_condition_expression(st.condition)
        .set_expression_attribute_names(opt(st.names))
        .set_expression_attribute_values(opt(st.values))
        .set_return_values(st.return_values)
        .set_return_consumed_capacity(st.capacity)
}

fn update_request(
    client: &Client,
    table: String,
    key: HashMap<String, AttributeValue>,
    st: State,
) -> LuaResult<UpdateItemFluentBuilder> {
    let Some(update) = update_expression(&st) else {
        return Err(err_in(
            "dynamodb.update_item",
            "nothing to update (add at least one :set, :remove, :add or :delete)",
        ));
    };
    Ok(client
        .update_item()
        .table_name(table)
        .set_key(Some(key))
        .update_expression(update)
        .set_condition_expression(st.condition)
        .set_expression_attribute_names(opt(st.names))
        .set_expression_attribute_values(opt(st.values))
        .set_return_values(st.return_values)
        .set_return_consumed_capacity(st.capacity))
}

fn capacity_to_lua(lua: &Lua, c: &ConsumedCapacity) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if let Some(v) = c.capacity_units {
        t.raw_set("total", v)?;
    }
    if let Some(v) = c.read_capacity_units {
        t.raw_set("read", v)?;
    }
    if let Some(v) = c.write_capacity_units {
        t.raw_set("write", v)?;
    }
    Ok(t)
}

fn finish(lua: &Lua, data: Value, cap: Option<&ConsumedCapacity>) -> LuaResult<MultiValue> {
    let resp = respond(lua, true, data)?;
    if let (Some(c), Some(Value::Table(env))) = (cap, resp.iter().next()) {
        env.raw_set("consumed_capacity", capacity_to_lua(lua, c)?)?;
    }
    Ok(resp)
}

fn attrs_or_nil(
    lua: &Lua,
    a: Option<&HashMap<String, AttributeValue>>,
    big: BigNumbers,
) -> LuaResult<Value> {
    match a {
        Some(m) if !m.is_empty() => Ok(Value::Table(with_big_numbers(big, || {
            item_from_map(lua, m)
        })?)),
        _ => Ok(Value::Nil),
    }
}

fn raise<E: std::error::Error + Send + Sync + 'static>(fn_name: &str, e: E) -> mlua::Error {
    err_in(
        &format!("dynamodb.{fn_name}"),
        format_error_chain(&BoxError::from(e)),
    )
}

trait Sender: Kind {
    async fn send(
        lua: &Lua,
        client: &Client,
        table: String,
        payload: HashMap<String, AttributeValue>,
        st: State,
    ) -> LuaResult<MultiValue>;
}

impl Sender for Get {
    async fn send(
        lua: &Lua,
        client: &Client,
        table: String,
        payload: HashMap<String, AttributeValue>,
        st: State,
    ) -> LuaResult<MultiValue> {
        let big = st.big_numbers;
        match get_request(client, table, payload, st).send().await {
            Ok(out) => {
                let data = attrs_or_nil(lua, out.item.as_ref(), big)?;
                finish(lua, data, out.consumed_capacity.as_ref())
            }
            Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                answer(lua, "ResourceNotFound")
            }
            Err(e) => Err(raise("get_item", e)),
        }
    }
}

impl Sender for Put {
    async fn send(
        lua: &Lua,
        client: &Client,
        table: String,
        payload: HashMap<String, AttributeValue>,
        st: State,
    ) -> LuaResult<MultiValue> {
        let big = st.big_numbers;
        match put_request(client, table, payload, st).send().await {
            Ok(out) => {
                let data = attrs_or_nil(lua, out.attributes.as_ref(), big)?;
                finish(lua, data, out.consumed_capacity.as_ref())
            }
            Err(SdkError::ServiceError(e)) if e.err().is_conditional_check_failed_exception() => {
                answer(lua, "ConditionalCheckFailed")
            }
            Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                answer(lua, "ResourceNotFound")
            }
            Err(e) => Err(raise("put_item", e)),
        }
    }
}

impl Sender for Delete {
    async fn send(
        lua: &Lua,
        client: &Client,
        table: String,
        payload: HashMap<String, AttributeValue>,
        st: State,
    ) -> LuaResult<MultiValue> {
        let big = st.big_numbers;
        match delete_request(client, table, payload, st).send().await {
            Ok(out) => {
                let data = attrs_or_nil(lua, out.attributes.as_ref(), big)?;
                finish(lua, data, out.consumed_capacity.as_ref())
            }
            Err(SdkError::ServiceError(e)) if e.err().is_conditional_check_failed_exception() => {
                answer(lua, "ConditionalCheckFailed")
            }
            Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                answer(lua, "ResourceNotFound")
            }
            Err(e) => Err(raise("delete_item", e)),
        }
    }
}

impl Sender for Update {
    async fn send(
        lua: &Lua,
        client: &Client,
        table: String,
        payload: HashMap<String, AttributeValue>,
        st: State,
    ) -> LuaResult<MultiValue> {
        let big = st.big_numbers;
        match update_request(client, table, payload, st)?.send().await {
            Ok(out) => {
                let data = attrs_or_nil(lua, out.attributes.as_ref(), big)?;
                finish(lua, data, out.consumed_capacity.as_ref())
            }
            Err(SdkError::ServiceError(e)) if e.err().is_conditional_check_failed_exception() => {
                answer(lua, "ConditionalCheckFailed")
            }
            Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                answer(lua, "ResourceNotFound")
            }
            Err(e) => Err(raise("update_item", e)),
        }
    }
}

fn payload_of(
    lua: &Lua,
    fn_ctx: &str,
    v: &Value,
    what: &str,
    nonempty: bool,
) -> LuaResult<HashMap<String, AttributeValue>> {
    if !matches!(v, Value::Table(_)) {
        return Err(err_in(
            fn_ctx,
            format!("expected a table for the {what}, got {}", v.type_name()),
        ));
    }
    let map = item_to_map(lua, v).map_err(|e| err_in(fn_ctx, e))?;
    if nonempty && map.is_empty() {
        return Err(err_in(
            fn_ctx,
            format!("the {what} must have at least one attribute"),
        ));
    }
    Ok(map)
}

fn register_kind<K: Sender>(
    lua: &Lua,
    exports: &Table,
    source: &ClientSource,
    what: &'static str,
) -> LuaResult<()> {
    let c = source.clone();
    exports.raw_set(
        K::NAME,
        lua.async_function(ctx::<K>(), move |lua, (name, arg): (String, Value)| {
            let c = c.clone();
            async move {
                let fn_ctx = ctx::<K>();
                let table = table_name(&fn_ctx, name)?;
                let payload = payload_of(&lua, &fn_ctx, &arg, what, what == "key")?;
                Ok(Op::<K> {
                    client: c.dynamodb().await,
                    table,
                    payload,
                    st: State::default(),
                    _kind: PhantomData,
                })
            }
        })?,
    )
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    register_kind::<Get>(lua, exports, source, "key")?;
    register_kind::<Put>(lua, exports, source, "item")?;
    register_kind::<Update>(lua, exports, source, "key")?;
    register_kind::<Delete>(lua, exports, source, "key")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::value::from_attr;
    use super::*;
    use mlua::LuaSerdeExt;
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

    fn eval<T: mlua::FromLuaMulti + 'static>(src: &str) -> LuaResult<T> {
        let src = src.to_string();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async move {
            let lua = Lua::new();
            let ddb = lua.create_table()?;
            super::super::value::register(&lua, &ddb)?;
            register(&lua, &ddb, &explicit())?;
            lua.globals().set("ddb", ddb)?;
            lua.globals().set("null", lua.null())?;
            lua.load(&src).eval_async::<T>().await
        })
    }

    fn err(src: &str) -> String {
        eval::<Value>(src).unwrap_err().to_string()
    }

    fn client() -> Client {
        let config = aws_config::SdkConfig::builder()
            .behavior_version(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new("eu-west-1"))
            .build();
        Client::new(&config)
    }

    fn s(v: &str) -> AttributeValue {
        AttributeValue::S(v.into())
    }

    fn key() -> HashMap<String, AttributeValue> {
        HashMap::from([("id".to_string(), s("u1"))])
    }

    #[test]
    fn entry_calls_validate_table_and_payload() {
        for (src, want) in [
            ("return ddb.get_item('', {id='a'})", "dynamodb.get_item:"),
            ("return ddb.get_item('x', {id='a'})", "dynamodb.get_item:"),
            ("return ddb.get_item('users', {})", "at least one attribute"),
            (
                "return ddb.get_item('users', 'a')",
                "expected a table for the key",
            ),
            (
                "return ddb.delete_item('users', {})",
                "dynamodb.delete_item:",
            ),
            (
                "return ddb.update_item('users', {})",
                "dynamodb.update_item:",
            ),
            (
                "return ddb.put_item('users', 5)",
                "expected a table for the item",
            ),
            (
                "return ddb.put_item('users', {id = print})",
                "dynamodb.put_item:",
            ),
            ("return ddb.put_item('users', {a = {b = print}})", "a.b"),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }

        assert!(eval::<Value>("return ddb.put_item('users', {})").is_ok());
    }

    #[test]
    fn setters_chain_and_return_the_same_builder() {
        assert!(
            eval::<bool>(
                "local b = ddb.get_item('users', {id='a'})
             return b:consistent():projection('a, b'):names{['#a']='x'}:return_capacity() == b"
            )
            .unwrap()
        );
        assert!(
            eval::<bool>(
                "local b = ddb.put_item('users', {id='a'})
             return b:condition('attribute_not_exists(id)'):values{[':v']=1}:names{['#a']='x'}
                 :return_old():return_capacity('INDEXES') == b"
            )
            .unwrap()
        );
        assert!(eval::<bool>(
            "local b = ddb.update_item('users', {id='a'})
             return b:set('a', 1):set('x = x + :i'):remove('b', 'c.d[1]'):add('n', 2)
                 :delete('tags', ddb.set{'a'}):returning('ALL_NEW'):condition('a = :v', {[':v']=1}) == b"
        )
        .unwrap());
        assert!(eval::<bool>(
            "local b = ddb.delete_item('users', {id='a'}) return b:condition('x'):return_old(false) == b"
        )
        .unwrap());
    }

    #[test]
    fn each_builder_exposes_only_its_own_methods() {
        for (src, method) in [
            (
                "ddb.get_item('users', {id='a'}):condition('x')",
                "condition",
            ),
            ("ddb.get_item('users', {id='a'}):values{}", "values"),
            ("ddb.put_item('users', {id='a'}):consistent()", "consistent"),
            ("ddb.put_item('users', {id='a'}):set('a', 1)", "set"),
            (
                "ddb.delete_item('users', {id='a'}):returning('ALL_OLD')",
                "returning",
            ),
            (
                "ddb.update_item('users', {id='a'}):return_old()",
                "return_old",
            ),
            (
                "ddb.update_item('users', {id='a'}):projection('a')",
                "projection",
            ),
        ] {
            let e = err(&format!("return {src}"));
            assert!(e.contains(method), "{src}: {e}");
        }
    }

    #[test]
    fn setters_validate_immediately_with_prefixes() {
        for (src, want) in [
            (
                "ddb.get_item('users', {id='a'}):projection('')",
                "dynamodb.get_item:projection",
            ),
            (
                "ddb.get_item('users', {id='a'}):projection{}",
                "at least one attribute",
            ),
            (
                "ddb.get_item('users', {id='a'}):projection{1}",
                "list of non-empty strings",
            ),
            (
                "ddb.get_item('users', {id='a'}):projection(5)",
                "string or list",
            ),
            (
                "ddb.get_item('users', {id='a'}):names{a='x'}",
                "dynamodb.get_item:names",
            ),
            (
                "ddb.get_item('users', {id='a'}):names{['#ito_0']='x'}",
                "reserved",
            ),
            (
                "ddb.get_item('users', {id='a'}):return_capacity('ALL')",
                "dynamodb.get_item:return_capacity",
            ),
            (
                "ddb.put_item('users', {id='a'}):condition('')",
                "dynamodb.put_item:condition",
            ),
            (
                "ddb.put_item('users', {id='a'}):condition('x', {v=1})",
                "dynamodb.put_item:condition",
            ),
            (
                "ddb.put_item('users', {id='a'}):condition('x', {[':v']=print})",
                ":v",
            ),
            (
                "ddb.put_item('users', {id='a'}):values{[':ito_9']=1}",
                "reserved",
            ),
            (
                "ddb.delete_item('users', {id='a'}):names{['#a']=''}",
                "dynamodb.delete_item:names",
            ),
            (
                "ddb.update_item('users', {id='a'}):returning('SOME')",
                "dynamodb.update_item:returning",
            ),
            (
                "ddb.update_item('users', {id='a'}):set()",
                "dynamodb.update_item:set",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('a', 1, 2)",
                "dynamodb.update_item:set",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('', 1)",
                "not a valid attribute path",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('a..b', 1)",
                "not a valid attribute path",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('a[x]', 1)",
                "list index",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('a[1', 1)",
                "unclosed",
            ),
            (
                "ddb.update_item('users', {id='a'}):set('a', print)",
                "dynamodb.update_item:set",
            ),
            (
                "ddb.update_item('users', {id='a'}):remove()",
                "at least one attribute path",
            ),
            (
                "ddb.update_item('users', {id='a'}):add('n', 'x')",
                "number or a dynamodb.set",
            ),
            (
                "ddb.update_item('users', {id='a'}):delete('n', 1)",
                "must be a dynamodb.set",
            ),
        ] {
            let e = err(&format!("return {src}"));
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn an_empty_update_raises_at_send_not_before() {
        assert!(eval::<Value>("return ddb.update_item('users', {id='a'})").is_ok());
        let e = err("return ddb.update_item('users', {id='a'}):send()");
        assert!(
            e.contains("dynamodb.update_item:") && e.contains("nothing to update"),
            "{e}"
        );
    }

    #[test]
    fn update_sugar_aliases_names_and_values() {
        let c = "t";
        let mut st = State::default();
        let p = path_expr(c, &mut st, "a.b[2].c").unwrap();
        assert_eq!(p, "#ito_0.#ito_1[2].#ito_2");

        assert_eq!(path_expr(c, &mut st, "b").unwrap(), "#ito_1");

        assert_eq!(
            path_expr(c, &mut st, "#mine.x[0][1]").unwrap(),
            "#mine.#ito_3[0][1]"
        );
        assert_eq!(st.names["#ito_0"], "a");
        assert!(!st.names.contains_key("#mine"));
        assert_eq!(value_alias(&mut st, s("x")), ":ito_0");
        assert_eq!(value_alias(&mut st, s("y")), ":ito_1");
    }

    #[test]
    fn update_expression_orders_clauses() {
        let mut st = State::default();
        assert_eq!(update_expression(&st), None);
        st.delete.push("t :v3".into());
        st.add.push("n :v2".into());
        st.remove.push("x".into());
        st.remove.push("y".into());
        st.set.push("a = :v0".into());
        st.set.push("b = :v1".into());
        assert_eq!(
            update_expression(&st).unwrap(),
            "SET a = :v0, b = :v1 REMOVE x, y ADD n :v2 DELETE t :v3"
        );
    }

    #[test]
    fn get_request_carries_the_options() {
        let st = State {
            consistent: true,
            projection: Some("#a, b".into()),
            names: HashMap::from([("#a".into(), "x".into())]),
            capacity: Some(ReturnConsumedCapacity::Total),
            ..State::default()
        };
        let input = get_request(&client(), "users".into(), key(), st)
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.table_name(), Some("users"));
        assert_eq!(input.key(), Some(&key()));
        assert_eq!(input.consistent_read(), Some(true));
        assert_eq!(input.projection_expression(), Some("#a, b"));
        assert_eq!(input.expression_attribute_names().unwrap()["#a"], "x");
        assert_eq!(
            input.return_consumed_capacity(),
            Some(&ReturnConsumedCapacity::Total)
        );
    }

    #[test]
    fn get_request_omits_unset_options() {
        let input = get_request(&client(), "users".into(), key(), State::default())
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.consistent_read(), None);
        assert_eq!(input.projection_expression(), None);
        assert!(input.expression_attribute_names().is_none());
        assert!(input.return_consumed_capacity().is_none());
    }

    #[test]
    fn put_request_carries_condition_and_old_values() {
        let st = State {
            condition: Some("attribute_not_exists(id)".into()),
            values: HashMap::from([(":v".into(), AttributeValue::N("1".into()))]),
            return_values: Some(ReturnValue::AllOld),
            ..State::default()
        };
        let input = put_request(&client(), "users".into(), key(), st)
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.item(), Some(&key()));
        assert_eq!(
            input.condition_expression(),
            Some("attribute_not_exists(id)")
        );
        assert_eq!(
            input.expression_attribute_values().unwrap()[":v"],
            AttributeValue::N("1".into())
        );
        assert!(input.expression_attribute_names().is_none());
        assert_eq!(input.return_values(), Some(&ReturnValue::AllOld));
    }

    #[test]
    fn delete_request_carries_key_and_condition() {
        let st = State {
            condition: Some("a = :v".into()),
            return_values: Some(ReturnValue::AllOld),
            ..State::default()
        };
        let input = delete_request(&client(), "users".into(), key(), st)
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.key(), Some(&key()));
        assert_eq!(input.condition_expression(), Some("a = :v"));
        assert_eq!(input.return_values(), Some(&ReturnValue::AllOld));
    }

    #[test]
    fn update_request_needs_a_clause_and_carries_everything() {
        let e = update_request(&client(), "users".into(), key(), State::default())
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("dynamodb.update_item: nothing to update"), "{e}");

        let st = State {
            set: vec!["a = :v".into()],
            condition: Some("attribute_exists(id)".into()),
            names: HashMap::from([("#n".into(), "name".into())]),
            values: HashMap::from([(":v".into(), s("x"))]),
            return_values: Some(ReturnValue::UpdatedNew),
            ..State::default()
        };
        let input = update_request(&client(), "users".into(), key(), st)
            .unwrap()
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.update_expression(), Some("SET a = :v"));
        assert_eq!(input.condition_expression(), Some("attribute_exists(id)"));
        assert_eq!(input.return_values(), Some(&ReturnValue::UpdatedNew));
        assert_eq!(input.expression_attribute_names().unwrap()["#n"], "name");
    }

    #[test]
    fn sugar_builds_the_expected_request() {
        let lua = Lua::new();
        let ddb = lua.create_table().unwrap();
        super::super::value::register(&lua, &ddb).unwrap();
        lua.globals().set("ddb", ddb).unwrap();
        let mut st = State::default();
        let c = "dynamodb.update_item:set";
        let v: Value = lua.load("return 'Ada'").eval().unwrap();
        let attr = to_attr(&lua, &v, "name").unwrap();
        let p = path_expr(c, &mut st, "name").unwrap();
        let a = value_alias(&mut st, attr);
        st.set.push(format!("{p} = {a}"));
        let p = path_expr(c, &mut st, "tags").unwrap();
        st.remove.push(p);
        assert_eq!(
            update_expression(&st).unwrap(),
            "SET #ito_0 = :ito_0 REMOVE #ito_1"
        );
        assert_eq!(st.values[":ito_0"], s("Ada"));
    }

    #[test]
    fn add_and_delete_accept_the_right_kinds() {
        assert!(
            eval::<Value>(
                "return ddb.update_item('t1x', {id='a'}):add('n', 1):add('s', ddb.set{1, 2})"
            )
            .is_ok()
        );
        assert!(
            eval::<Value>("return ddb.update_item('t1x', {id='a'}):delete('s', ddb.set{'a'})")
                .is_ok()
        );
        assert!(
            eval::<Value>("return ddb.update_item('t1x', {id='a'}):add('b', ddb.binary('x'))")
                .is_err()
        );
    }

    #[test]
    fn capacity_maps_to_a_table() {
        let lua = Lua::new();
        let c = ConsumedCapacity::builder()
            .capacity_units(2.0)
            .read_capacity_units(1.0)
            .build();
        let t = capacity_to_lua(&lua, &c).unwrap();
        assert_eq!(t.get::<f64>("total").unwrap(), 2.0);
        assert_eq!(t.get::<f64>("read").unwrap(), 1.0);
        assert!(t.get::<Value>("write").unwrap().is_nil());

        let resp = finish(&lua, Value::Nil, Some(&c)).unwrap();
        let Value::Table(env) = resp.iter().next().unwrap() else {
            panic!()
        };
        assert!(env.get::<bool>("ok").unwrap());
        assert!(env.get::<Table>("consumed_capacity").is_ok());
        let resp = finish(&lua, Value::Nil, None).unwrap();
        let Value::Table(env) = resp.iter().next().unwrap() else {
            panic!()
        };
        assert!(env.get::<Value>("consumed_capacity").unwrap().is_nil());
    }

    #[test]
    fn attributes_in_a_response_become_a_plain_table_or_nil() {
        let lua = Lua::new();
        assert!(
            attrs_or_nil(&lua, None, BigNumbers::Error)
                .unwrap()
                .is_nil()
        );
        assert!(
            attrs_or_nil(&lua, Some(&HashMap::new()), BigNumbers::Error)
                .unwrap()
                .is_nil()
        );
        let m = HashMap::from([("n".to_string(), AttributeValue::N("5".into()))]);
        let Value::Table(t) = attrs_or_nil(&lua, Some(&m), BigNumbers::Error).unwrap() else {
            panic!()
        };
        assert_eq!(t.get::<f64>("n").unwrap(), 5.0);
    }

    #[test]
    fn conditional_failure_is_an_answer_with_the_stable_code() {
        let lua = Lua::new();
        let v: Vec<Value> = answer(&lua, "ConditionalCheckFailed")
            .unwrap()
            .into_iter()
            .collect();
        let Value::Table(env) = &v[0] else { panic!() };
        assert!(!env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<String>("code").unwrap(), "ConditionalCheckFailed");
        assert!(v[1].is_nil());
    }

    #[test]
    fn from_attr_is_reachable_for_reads() {
        let lua = Lua::new();
        assert!(from_attr(&lua, &AttributeValue::N("12345678901234567890".into()), "n").is_err());
    }

    #[test]
    fn update_spec_builds_the_sugar_expression() {
        let lua = Lua::new();
        let dd = lua.create_table().unwrap();
        crate::scripting::aws::dynamodb::value::register(&lua, &dd).unwrap();
        lua.globals().set("dynamodb", dd).unwrap();
        let t: Table = lua
            .load("return { set = { ['a.b'] = 1 }, remove = { 'old' }, add = { n = 2 } }")
            .eval()
            .unwrap();
        let (text, names, values) = update_spec(&lua, "f", &t).unwrap();
        assert!(
            text.starts_with("SET ") && text.contains(" REMOVE ") && text.contains(" ADD "),
            "{text}"
        );
        assert_eq!(names.len(), 4, "a, b, old, n: {names:?}");
        assert_eq!(values.len(), 2);
        let bad: Table = lua.load("return { frob = {} }").eval().unwrap();
        assert!(
            update_spec(&lua, "f", &bad)
                .unwrap_err()
                .to_string()
                .contains("unknown update clause")
        );
        let empty: Table = lua.load("return {}").eval().unwrap();
        assert!(
            update_spec(&lua, "f", &empty)
                .unwrap_err()
                .to_string()
                .contains("no clauses")
        );
        let bad_add: Table = lua.load("return { add = { n = 'x' } }").eval().unwrap();
        assert!(update_spec(&lua, "f", &bad_add).is_err());
    }
}
