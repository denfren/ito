use crate::scripting::args::{LuaExt, Methods};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::query::builders::QueryFluentBuilder;
use aws_sdk_dynamodb::operation::scan::builders::ScanFluentBuilder;
use aws_sdk_dynamodb::types::{AttributeValue, ConsumedCapacity, ReturnConsumedCapacity};
use mlua::{AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};

use super::value::{BigNumbers, item_from_map, item_to_map, with_big_numbers};
use super::{ClientSource, answer, expr, table_name};
use crate::scripting::aws::{BoxError, array, err_in, format_error_chain, non_empty, respond};

#[derive(Default, Clone)]
struct State {
    key_condition: Option<String>,
    filter: Option<String>,
    names: HashMap<String, String>,
    values: HashMap<String, AttributeValue>,
    index: Option<String>,
    projection: Option<String>,
    consistent: bool,
    descending: bool,
    return_capacity: bool,
    page_size: Option<i32>,
    max_items: Option<usize>,
    start_key: Option<HashMap<String, AttributeValue>>,
    segment: Option<(i32, i32)>,

    all: bool,
    big_numbers: BigNumbers,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Query,
    Scan,
}

impl Kind {
    fn ctx(self) -> &'static str {
        match self {
            Kind::Query => "dynamodb.query",
            Kind::Scan => "dynamodb.scan",
        }
    }
}

struct Builder {
    kind: Kind,
    client: Client,
    table: String,
    state: Arc<Mutex<State>>,
}

fn merge_names(ctx: &str, st: &mut State, new: HashMap<String, String>) -> LuaResult<()> {
    for (k, v) in new {
        if st.names.get(&k).is_some_and(|old| *old != v) {
            return Err(err_in(
                ctx,
                format!("name placeholder '{k}' is already bound to a different attribute"),
            ));
        }
        st.names.insert(k, v);
    }
    Ok(())
}

fn merge_values(ctx: &str, st: &mut State, new: HashMap<String, AttributeValue>) -> LuaResult<()> {
    for (k, v) in new {
        if st.values.get(&k).is_some_and(|old| *old != v) {
            return Err(err_in(
                ctx,
                format!("value placeholder '{k}' is already bound to a different value"),
            ));
        }
        st.values.insert(k, v);
    }
    Ok(())
}

struct QueryBuilder(Builder);
struct ScanBuilder(Builder);

trait Shared: UserData + 'static {
    fn builder(&self) -> &Builder;
}
impl Shared for QueryBuilder {
    fn builder(&self) -> &Builder {
        &self.0
    }
}
impl Shared for ScanBuilder {
    fn builder(&self) -> &Builder {
        &self.0
    }
}

fn with_state<T: Shared, R>(
    ud: &AnyUserData,
    f: impl FnOnce(&Builder, &mut State) -> LuaResult<R>,
) -> LuaResult<R> {
    let this = ud.borrow::<T>()?;
    let b = this.builder();
    let mut st = b.state.lock().unwrap();
    f(b, &mut st)
}

fn common<T: Shared, M: UserDataMethods<T>>(methods: &mut M) {
    let methods = &mut Methods::new(methods, "dynamodb");
    {
        methods.add_function("index", |_, (ud, name): (AnyUserData, String)| {
            with_state::<T, _>(&ud, |b, st| {
                st.index = Some(non_empty(&format!("{}:index", b.kind.ctx()), name)?);
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function(
            "filter",
            |lua, (ud, e, vals): (AnyUserData, String, Option<Table>)| {
                with_state::<T, _>(&ud, |b, st| {
                    let ctx = format!("{}:filter", b.kind.ctx());
                    let e = non_empty(&ctx, e)?;
                    if let Some(t) = vals {
                        merge_values(&ctx, st, expr::values(lua, &ctx, &t)?)?;
                    }
                    st.filter = Some(e);
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function("names", |_, (ud, t): (AnyUserData, Table)| {
            with_state::<T, _>(&ud, |b, st| {
                let ctx = format!("{}:names", b.kind.ctx());
                merge_names(&ctx, st, expr::names(&ctx, &t)?)
            })?;
            Ok(ud)
        });

        methods.add_function("values", |lua, (ud, t): (AnyUserData, Table)| {
            with_state::<T, _>(&ud, |b, st| {
                let ctx = format!("{}:values", b.kind.ctx());
                merge_values(&ctx, st, expr::values(lua, &ctx, &t)?)
            })?;
            Ok(ud)
        });

        methods.add_function(
            "projection",
            |_, (ud, args): (AnyUserData, mlua::Variadic<Value>)| {
                with_state::<T, _>(&ud, |b, st| {
                    let ctx = format!("{}:projection", b.kind.ctx());
                    let mut parts = Vec::new();
                    for a in args {
                        match a {
                            Value::String(s) => parts.push(s.to_str()?.to_string()),
                            Value::Table(t) => {
                                for v in t.sequence_values::<String>() {
                                    parts.push(v?);
                                }
                            }
                            other => {
                                return Err(err_in(
                                    &ctx,
                                    format!(
                                        "expected attribute names (strings), got {}",
                                        other.type_name()
                                    ),
                                ));
                            }
                        }
                    }
                    if parts.is_empty() || parts.iter().any(|p| p.trim().is_empty()) {
                        return Err(err_in(
                            &ctx,
                            "expected one or more non-empty attribute names",
                        ));
                    }
                    st.projection = Some(parts.join(", "));
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function("consistent", |_, ud: AnyUserData| {
            with_state::<T, _>(&ud, |_, st| {
                st.consistent = true;
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("return_capacity", |_, ud: AnyUserData| {
            with_state::<T, _>(&ud, |_, st| {
                st.return_capacity = true;
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("page_size", |_, (ud, n): (AnyUserData, i64)| {
            with_state::<T, _>(&ud, |b, st| {
                if !(1..=i32::MAX as i64).contains(&n) {
                    return Err(err_in(
                        &format!("{}:page_size", b.kind.ctx()),
                        format!("must be positive, got {n}"),
                    ));
                }
                st.page_size = Some(n as i32);
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("max_items", |_, (ud, n): (AnyUserData, i64)| {
            with_state::<T, _>(&ud, |b, st| {
                if n <= 0 {
                    return Err(err_in(
                        &format!("{}:max_items", b.kind.ctx()),
                        format!("must be positive, got {n}"),
                    ));
                }
                st.max_items = Some(n as usize);
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("start_key", |lua, (ud, key): (AnyUserData, Table)| {
            with_state::<T, _>(&ud, |b, st| {
                let ctx = format!("{}:start_key", b.kind.ctx());
                let map = item_to_map(lua, &Value::Table(key)).map_err(|e| err_in(&ctx, e))?;
                if map.is_empty() {
                    return Err(err_in(&ctx, "the key must not be empty"));
                }
                st.start_key = Some(map);
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("all", |_, ud: AnyUserData| {
            with_state::<T, _>(&ud, |_, st| {
                st.all = true;
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_function("big_numbers", |_, (ud, mode): (AnyUserData, String)| {
            with_state::<T, _>(&ud, |b, st| {
                st.big_numbers =
                    BigNumbers::parse(&format!("{}:big_numbers", b.kind.ctx()), &mode)?;
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (kind, client, table, st) = {
                let this = ud.borrow::<T>()?;
                let b = this.builder();
                (
                    b.kind,
                    b.client.clone(),
                    b.table.clone(),
                    b.state.lock().unwrap().clone(),
                )
            };
            let ctx = kind.ctx();
            if kind == Kind::Query && st.key_condition.is_none() {
                return Err(err_in(
                    ctx,
                    "a key condition is required (call :key_condition)",
                ));
            }
            if !st.all && st.max_items.is_none() {
                return Err(err_in(
                    ctx,
                    "this would read every matching item; call :max_items(n) to cap it or :all() to walk every page",
                ));
            }
            run(&lua, kind, &client, &table, st)
                .await
                .map_err(|e| match e {
                    Failure::Lua(e) => e,
                    Failure::Service(msg) => err_in(ctx, msg),
                    Failure::NotFound => err_in(ctx, "internal: unhandled not-found"),
                })
                .and_then(|r| r.into_response(&lua, ctx))
        });
    }
}

impl UserData for QueryBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        common::<Self, M>(methods);
        let methods = &mut Methods::new(methods, "dynamodb");

        methods.add_function(
            "key_condition",
            |lua, (ud, e, vals): (AnyUserData, String, Option<Table>)| {
                with_state::<Self, _>(&ud, |b, st| {
                    let ctx = format!("{}:key_condition", b.kind.ctx());
                    let e = non_empty(&ctx, e)?;
                    if let Some(t) = vals {
                        merge_values(&ctx, st, expr::values(lua, &ctx, &t)?)?;
                    }
                    st.key_condition = Some(e);
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function("descending", |_, ud: AnyUserData| {
            with_state::<Self, _>(&ud, |_, st| {
                st.descending = true;
                Ok(())
            })?;
            Ok(ud)
        });
    }
}

impl UserData for ScanBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        common::<Self, M>(methods);
        let methods = &mut Methods::new(methods, "dynamodb");

        methods.add_function("segment", |_, (ud, i, n): (AnyUserData, i64, i64)| {
            with_state::<Self, _>(&ud, |b, st| {
                let ctx = format!("{}:segment", b.kind.ctx());
                if !(1..=1_000_000).contains(&n) || !(0..n).contains(&i) {
                    return Err(err_in(
                        &ctx,
                        format!(
                            "segment {i} of {n} is out of range (0 <= i < n, 1 <= n <= 1000000)"
                        ),
                    ));
                }
                st.segment = Some((i as i32, n as i32));
                Ok(())
            })?;
            Ok(ud)
        });
    }
}

enum Failure {
    Lua(mlua::Error),
    Service(String),
    NotFound,
}

impl From<mlua::Error> for Failure {
    fn from(e: mlua::Error) -> Self {
        Failure::Lua(e)
    }
}

struct Page {
    items: Vec<HashMap<String, AttributeValue>>,
    last_key: Option<HashMap<String, AttributeValue>>,
    count: i64,
    scanned: i64,
    capacity: Option<f64>,
}

enum Outcome {
    Missing,
    Done {
        items: Vec<HashMap<String, AttributeValue>>,
        count: i64,
        scanned: i64,
        capacity: Option<f64>,
        last_key: Option<HashMap<String, AttributeValue>>,
        return_capacity: bool,
        big_numbers: BigNumbers,
    },
}

impl Outcome {
    fn into_response(self, lua: &Lua, ctx: &str) -> LuaResult<mlua::MultiValue> {
        let Outcome::Done {
            items,
            count,
            scanned,
            capacity,
            last_key,
            return_capacity,
            big_numbers,
        } = self
        else {
            return answer(lua, "ResourceNotFound");
        };
        let data = lua.create_table()?;
        with_big_numbers(big_numbers, || {
            for (i, it) in items.iter().enumerate() {
                data.raw_set(i + 1, item_from_map(lua, it).map_err(|e| err_in(ctx, e))?)?;
            }
            Ok::<_, mlua::Error>(())
        })?;
        let resp = respond(lua, true, Value::Table(array(lua, data)))?;
        if let Some(Value::Table(env)) = resp.iter().next() {
            env.raw_set("count", count)?;
            env.raw_set("scanned_count", scanned)?;
            if let Some(k) = last_key {
                env.raw_set(
                    "last_key",
                    item_from_map(lua, &k).map_err(|e| err_in(ctx, e))?,
                )?;
            }
            if return_capacity {
                env.raw_set("consumed_capacity", capacity.unwrap_or(0.0))?;
            }
        }
        Ok(resp)
    }
}

fn units(c: Option<&ConsumedCapacity>) -> Option<f64> {
    c.and_then(|c| c.capacity_units)
}

fn opt_map<K: std::hash::Hash + Eq, V>(m: &HashMap<K, V>) -> Option<&HashMap<K, V>> {
    (!m.is_empty()).then_some(m)
}

fn query_request(
    client: &Client,
    table: &str,
    st: &State,
    start: Option<HashMap<String, AttributeValue>>,
    limit: Option<i32>,
) -> QueryFluentBuilder {
    let mut q = client
        .query()
        .table_name(table)
        .set_key_condition_expression(st.key_condition.clone())
        .set_filter_expression(st.filter.clone())
        .set_expression_attribute_names(opt_map(&st.names).cloned())
        .set_expression_attribute_values(opt_map(&st.values).cloned())
        .set_index_name(st.index.clone())
        .set_projection_expression(st.projection.clone())
        .set_exclusive_start_key(start)
        .set_limit(limit);
    if st.consistent {
        q = q.consistent_read(true);
    }
    if st.descending {
        q = q.scan_index_forward(false);
    }
    if st.return_capacity {
        q = q.return_consumed_capacity(ReturnConsumedCapacity::Total);
    }
    q
}

fn scan_request(
    client: &Client,
    table: &str,
    st: &State,
    start: Option<HashMap<String, AttributeValue>>,
    limit: Option<i32>,
) -> ScanFluentBuilder {
    let mut s = client
        .scan()
        .table_name(table)
        .set_filter_expression(st.filter.clone())
        .set_expression_attribute_names(opt_map(&st.names).cloned())
        .set_expression_attribute_values(opt_map(&st.values).cloned())
        .set_index_name(st.index.clone())
        .set_projection_expression(st.projection.clone())
        .set_exclusive_start_key(start)
        .set_limit(limit);
    if st.consistent {
        s = s.consistent_read(true);
    }
    if let Some((i, n)) = st.segment {
        s = s.segment(i).total_segments(n);
    }
    if st.return_capacity {
        s = s.return_consumed_capacity(ReturnConsumedCapacity::Total);
    }
    s
}

fn failure<E, R>(e: SdkError<E, R>, not_found: impl Fn(&E) -> bool) -> Failure
where
    E: std::error::Error + Send + Sync + 'static,
    R: std::fmt::Debug + Send + Sync + 'static,
{
    match &e {
        SdkError::ServiceError(s) if not_found(s.err()) => Failure::NotFound,
        _ => Failure::Service(format_error_chain(&BoxError::from(e))),
    }
}

async fn fetch(
    kind: Kind,
    client: &Client,
    table: &str,
    st: &State,
    start: Option<HashMap<String, AttributeValue>>,
    limit: Option<i32>,
) -> Result<Page, Failure> {
    match kind {
        Kind::Query => {
            let out = query_request(client, table, st, start, limit)
                .send()
                .await
                .map_err(|e| failure(e, |e| e.is_resource_not_found_exception()))?;
            Ok(Page {
                capacity: units(out.consumed_capacity.as_ref()),
                count: out.count as i64,
                scanned: out.scanned_count as i64,
                last_key: out.last_evaluated_key,
                items: out.items.unwrap_or_default(),
            })
        }
        Kind::Scan => {
            let out = scan_request(client, table, st, start, limit)
                .send()
                .await
                .map_err(|e| failure(e, |e| e.is_resource_not_found_exception()))?;
            Ok(Page {
                capacity: units(out.consumed_capacity.as_ref()),
                count: out.count as i64,
                scanned: out.scanned_count as i64,
                last_key: out.last_evaluated_key,
                items: out.items.unwrap_or_default(),
            })
        }
    }
}

async fn run(
    _lua: &Lua,
    kind: Kind,
    client: &Client,
    table: &str,
    st: State,
) -> Result<Outcome, Failure> {
    let mut items = Vec::new();
    let (mut count, mut scanned) = (0i64, 0i64);
    let mut capacity: Option<f64> = None;
    let mut start = st.start_key.clone();
    let mut last_key = None;
    loop {
        let limit = next_limit(st.page_size, st.max_items, items.len());
        let page = match fetch(kind, client, table, &st, start.take(), limit).await {
            Ok(p) => p,
            Err(Failure::NotFound) => return Ok(Outcome::Missing),
            Err(e) => return Err(e),
        };
        count += page.count;
        scanned += page.scanned;
        if let Some(c) = page.capacity {
            *capacity.get_or_insert(0.0) += c;
        }
        items.extend(page.items);
        match page.last_key {
            None => break,
            Some(k) => {
                if st.max_items.is_some_and(|m| items.len() >= m) {
                    last_key = Some(k);
                    break;
                }
                start = Some(k);
            }
        }
    }
    Ok(Outcome::Done {
        items,
        count,
        scanned,
        capacity,
        last_key,
        return_capacity: st.return_capacity,
        big_numbers: st.big_numbers,
    })
}

fn next_limit(page_size: Option<i32>, max: Option<usize>, have: usize) -> Option<i32> {
    let remaining = max.map(|m| m.saturating_sub(have).min(i32::MAX as usize) as i32);
    match (page_size, remaining) {
        (Some(p), Some(r)) => Some(p.min(r)),
        (p, r) => p.or(r),
    }
}

enum Either {
    Query(QueryBuilder),
    Scan(ScanBuilder),
}

impl mlua::IntoLua for Either {
    fn into_lua(self, lua: &Lua) -> LuaResult<Value> {
        match self {
            Either::Query(b) => b.into_lua(lua),
            Either::Scan(b) => b.into_lua(lua),
        }
    }
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    for kind in [Kind::Query, Kind::Scan] {
        let c = source.clone();
        let name = match kind {
            Kind::Query => "query",
            Kind::Scan => "scan",
        };
        exports.raw_set(
            name,
            lua.async_function(kind.ctx(), move |_, table: String| {
                let c = c.clone();
                async move {
                    let table = table_name(kind.ctx(), table)?;
                    let b = Builder {
                        kind,
                        client: c.dynamodb().await,
                        table,
                        state: Arc::new(Mutex::new(State::default())),
                    };
                    Ok(match kind {
                        Kind::Query => Either::Query(QueryBuilder(b)),
                        Kind::Scan => Either::Scan(ScanBuilder(b)),
                    })
                }
            })?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn config() -> aws_config::SdkConfig {
        aws_config::SdkConfig::builder()
            .behavior_version(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new("eu-west-1"))
            .build()
    }

    fn explicit() -> ClientSource {
        ClientSource::Explicit {
            config: Rc::new(config()),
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

    fn err(src: &'static str) -> String {
        eval::<Value>(src).unwrap_err().to_string()
    }

    fn state_of(src: &'static str) -> State {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let lua = Lua::new();
            let ddb = lua.create_table().unwrap();
            register(&lua, &ddb, &explicit()).unwrap();
            lua.globals().set("ddb", ddb).unwrap();
            let ud: AnyUserData = lua.load(src).eval_async().await.unwrap();
            if let Ok(q) = ud.borrow::<QueryBuilder>() {
                return q.0.state.lock().unwrap().clone();
            }
            let s = ud.borrow::<ScanBuilder>().unwrap();
            s.0.state.lock().unwrap().clone()
        })
    }

    fn client() -> Client {
        Client::new(&config())
    }

    #[test]
    fn entry_calls_validate_the_table_name() {
        for (src, want) in [
            ("return ddb.query('')", "dynamodb.query:"),
            ("return ddb.query('a b')", "dynamodb.query:"),
            ("return ddb.scan('x')", "dynamodb.scan:"),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn setters_chain_and_return_the_same_builder() {
        assert!(
            eval::<bool>(
                "local b = ddb.query('users') return b:index('i'):consistent():descending()\
                 :page_size(5):max_items(9):projection('a','b'):return_capacity() == b"
            )
            .unwrap()
        );
        assert!(
            eval::<bool>(
                "local b = ddb.scan('users') return b:filter('a = :a', {[':a']=1}):segment(1, 4)\
                 :start_key({id='x'}):consistent() == b"
            )
            .unwrap()
        );
    }

    #[test]
    fn setters_validate_at_the_setter() {
        for (src, want) in [
            (
                "return ddb.query('users'):index('')",
                "dynamodb.query:index",
            ),
            (
                "return ddb.query('users'):page_size(0)",
                "dynamodb.query:page_size",
            ),
            (
                "return ddb.query('users'):max_items(-2)",
                "must be positive",
            ),
            (
                "return ddb.scan('users'):max_items(0)",
                "dynamodb.scan:max_items",
            ),
            (
                "return ddb.query('users'):key_condition('')",
                "dynamodb.query:key_condition",
            ),
            (
                "return ddb.query('users'):filter('')",
                "dynamodb.query:filter",
            ),
            (
                "return ddb.query('users'):projection()",
                "dynamodb.query:projection",
            ),
            (
                "return ddb.query('users'):projection(1)",
                "dynamodb.query:projection",
            ),
            (
                "return ddb.query('users'):projection('')",
                "dynamodb.query:projection",
            ),
            (
                "return ddb.query('users'):names({a='x'})",
                "dynamodb.query:names",
            ),
            (
                "return ddb.query('users'):values({a=1})",
                "dynamodb.query:values",
            ),
            (
                "return ddb.query('users'):values({[':f']=print})",
                "dynamodb.query:values",
            ),
            (
                "return ddb.query('users'):start_key({})",
                "dynamodb.query:start_key",
            ),
            (
                "return ddb.scan('users'):segment(4, 4)",
                "dynamodb.scan:segment",
            ),
            ("return ddb.scan('users'):segment(-1, 4)", "out of range"),
            ("return ddb.scan('users'):segment(0, 0)", "out of range"),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn kind_specific_setters_only_exist_on_their_builder() {
        for src in [
            "return ddb.scan('users'):key_condition('a = :a')",
            "return ddb.scan('users'):descending()",
            "return ddb.query('users'):segment(0, 2)",
        ] {
            let e = err(src);
            assert!(
                e.contains("key_condition") || e.contains("descending") || e.contains("segment"),
                "{src}: {e}"
            );
        }
    }

    #[test]
    fn a_walk_needs_a_cap_or_all() {
        let e = err("return ddb.scan('users'):send()");
        assert!(e.contains("max_items") && e.contains(":all()"), "{e}");
        let e = err("return ddb.query('users'):key_condition('a = :a', {[':a']=1}):send()");
        assert!(e.contains(":all()"), "{e}");
        let st = state_of("return ddb.scan('users'):all():big_numbers('string')");
        assert!(st.all);
        assert_eq!(st.big_numbers, BigNumbers::String);
        let e = err("return ddb.scan('users'):big_numbers('x')");
        assert!(e.contains("one of error, string, float"), "{e}");
    }

    #[test]
    fn a_query_needs_a_key_condition_at_send() {
        let e = err("return ddb.query('users'):all():send()");
        assert!(
            e.contains("dynamodb.query:") && e.contains("key condition"),
            "{e}"
        );
    }

    #[test]
    fn conflicting_placeholders_raise_but_repeats_are_fine() {
        let e =
            err("return ddb.query('users'):values({[':a']=1}):key_condition('p = :a', {[':a']=2})");
        assert!(e.contains("':a'") && e.contains("different value"), "{e}");
        let e = err("return ddb.scan('users'):names({['#a']='x'}):names({['#a']='y'})");
        assert!(
            e.contains("'#a'") && e.contains("different attribute"),
            "{e}"
        );
        let st = state_of(
            "return ddb.query('users'):names({['#a']='x'}):names({['#a']='x'})\
             :values({[':a']=1}):key_condition('#a = :a', {[':a']=1})",
        );
        assert_eq!(st.names.len(), 1);
        assert_eq!(st.values.len(), 1);
    }

    #[test]
    fn setters_collect_state() {
        let st = state_of(
            "return ddb.query('users'):key_condition('pk = :p', {[':p']='u1'})\
             :filter('#s = :s', {[':s']=true}):names({['#s']='status'}):index('by-x')\
             :projection('a', {'b', 'c'}):consistent():descending():page_size(10)\
             :max_items(25):start_key({pk='u1', n=3}):return_capacity()",
        );
        assert_eq!(st.key_condition.as_deref(), Some("pk = :p"));
        assert_eq!(st.filter.as_deref(), Some("#s = :s"));
        assert_eq!(st.names["#s"], "status");
        assert_eq!(st.values[":p"], AttributeValue::S("u1".into()));
        assert_eq!(st.values[":s"], AttributeValue::Bool(true));
        assert_eq!(st.index.as_deref(), Some("by-x"));
        assert_eq!(st.projection.as_deref(), Some("a, b, c"));
        assert!(st.consistent && st.descending && st.return_capacity);
        assert_eq!(st.page_size, Some(10));
        assert_eq!(st.max_items, Some(25));
        let k = st.start_key.unwrap();
        assert_eq!(k["pk"], AttributeValue::S("u1".into()));
        assert_eq!(k["n"], AttributeValue::N("3".into()));
        let st = state_of("return ddb.scan('users'):segment(2, 8)");
        assert_eq!(st.segment, Some((2, 8)));
    }

    #[test]
    fn a_query_request_carries_every_option() {
        let st = state_of(
            "return ddb.query('users'):key_condition('pk = :p', {[':p']='u1'})\
             :filter('#s = :s', {[':s']='x'}):names({['#s']='status'}):index('by-x')\
             :projection('a','b'):consistent():descending():return_capacity()",
        );
        let start = HashMap::from([("pk".to_string(), AttributeValue::S("u1".into()))]);
        let input = query_request(&client(), "users", &st, Some(start.clone()), Some(7))
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.table_name(), Some("users"));
        assert_eq!(input.key_condition_expression(), Some("pk = :p"));
        assert_eq!(input.filter_expression(), Some("#s = :s"));
        assert_eq!(input.index_name(), Some("by-x"));
        assert_eq!(input.projection_expression(), Some("a, b"));
        assert_eq!(input.consistent_read(), Some(true));
        assert_eq!(input.scan_index_forward(), Some(false));
        assert_eq!(input.limit(), Some(7));
        assert_eq!(input.exclusive_start_key(), Some(&start));
        assert_eq!(input.expression_attribute_names().unwrap()["#s"], "status");
        assert_eq!(
            input.expression_attribute_values().unwrap()[":p"],
            AttributeValue::S("u1".into())
        );
        assert_eq!(
            input.return_consumed_capacity(),
            Some(&ReturnConsumedCapacity::Total)
        );
    }

    #[test]
    fn a_minimal_request_sends_no_optional_fields() {
        let st = state_of("return ddb.query('users'):key_condition('pk = :p', {[':p']='u1'})");
        let input = query_request(&client(), "users", &st, None, None)
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.expression_attribute_names(), None);
        assert_eq!(input.consistent_read(), None);
        assert_eq!(input.scan_index_forward(), None);
        assert_eq!(input.limit(), None);
        assert_eq!(input.return_consumed_capacity(), None);

        let st = state_of("return ddb.scan('users')");
        let input = scan_request(&client(), "users", &st, None, None)
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.segment(), None);
        assert_eq!(input.total_segments(), None);
        assert_eq!(input.expression_attribute_values(), None);
    }

    #[test]
    fn a_scan_request_carries_segment_and_filter() {
        let st = state_of(
            "return ddb.scan('users'):filter('n > :n', {[':n']=3}):segment(1, 4):consistent()\
             :projection('id'):index('i')",
        );
        let input = scan_request(&client(), "users", &st, None, Some(50))
            .as_input()
            .clone()
            .build()
            .unwrap();
        assert_eq!(input.segment(), Some(1));
        assert_eq!(input.total_segments(), Some(4));
        assert_eq!(input.filter_expression(), Some("n > :n"));
        assert_eq!(input.projection_expression(), Some("id"));
        assert_eq!(input.index_name(), Some("i"));
        assert_eq!(input.consistent_read(), Some(true));
        assert_eq!(input.limit(), Some(50));
        assert_eq!(
            input.expression_attribute_values().unwrap()[":n"],
            AttributeValue::N("3".into())
        );
    }

    #[test]
    fn page_limit_never_exceeds_the_remaining_budget() {
        assert_eq!(next_limit(None, None, 0), None);
        assert_eq!(next_limit(Some(100), None, 40), Some(100));
        assert_eq!(next_limit(None, Some(10), 0), Some(10));
        assert_eq!(next_limit(None, Some(10), 7), Some(3));
        assert_eq!(next_limit(Some(5), Some(10), 0), Some(5));
        assert_eq!(next_limit(Some(5), Some(10), 8), Some(2));
    }

    #[test]
    fn the_response_shapes_data_and_envelope() {
        let lua = Lua::new();
        let item = HashMap::from([("id".to_string(), AttributeValue::S("a".into()))]);
        let key = HashMap::from([("id".to_string(), AttributeValue::S("a".into()))]);
        let resp = Outcome::Done {
            items: vec![item],
            count: 1,
            scanned: 4,
            capacity: Some(1.5),
            last_key: Some(key),
            return_capacity: true,
            big_numbers: BigNumbers::Error,
        }
        .into_response(&lua, "dynamodb.query")
        .unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let (Value::Table(env), Value::Table(data)) = (&v[0], &v[1]) else {
            panic!()
        };
        assert!(env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<i64>("count").unwrap(), 1);
        assert_eq!(env.get::<i64>("scanned_count").unwrap(), 4);
        assert_eq!(env.get::<f64>("consumed_capacity").unwrap(), 1.5);
        assert_eq!(
            env.get::<Table>("last_key")
                .unwrap()
                .get::<String>("id")
                .unwrap(),
            "a"
        );
        assert_eq!(
            data.get::<Table>(1).unwrap().get::<String>("id").unwrap(),
            "a"
        );

        let resp = Outcome::Done {
            items: vec![],
            count: 0,
            scanned: 0,
            capacity: None,
            last_key: None,
            return_capacity: false,
            big_numbers: BigNumbers::Error,
        }
        .into_response(&lua, "dynamodb.scan")
        .unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let (Value::Table(env), Value::Table(data)) = (&v[0], &v[1]) else {
            panic!()
        };
        assert_eq!(data.raw_len(), 0);
        assert!(data.metatable().is_some());
        assert!(env.get::<Value>("last_key").unwrap().is_nil());
        assert!(env.get::<Value>("consumed_capacity").unwrap().is_nil());
    }

    #[test]
    fn a_missing_table_is_an_answer() {
        let lua = Lua::new();
        let resp = Outcome::Missing
            .into_response(&lua, "dynamodb.query")
            .unwrap();
        let v: Vec<Value> = resp.into_iter().collect();
        let Value::Table(env) = &v[0] else { panic!() };
        assert!(!env.get::<bool>("ok").unwrap());
        assert_eq!(env.get::<String>("code").unwrap(), "ResourceNotFound");
        assert!(v[1].is_nil());
    }
}
