use crate::scripting::args::{LuaExt, Methods};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::types::{
    AttributeValue, ConsumedCapacity, DeleteRequest, KeysAndAttributes, PutRequest,
    ReturnConsumedCapacity, WriteRequest,
};
use mlua::{AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};

use super::value::{BigNumbers, item_from_map, item_to_map, with_big_numbers};
use super::{ClientSource, answer, expr, table_missing, table_name};
use crate::scripting::aws::{array, err_in, respond, sdk_err};

type Map = HashMap<String, AttributeValue>;

const GET_LIMIT: usize = 100;

const WRITE_LIMIT: usize = 25;

#[derive(Clone, Copy)]
pub(super) struct Backoff {
    base: Duration,
    cap: Duration,

    max_stalls: u32,
}

impl Backoff {
    pub(super) const DEFAULT: Backoff = Backoff {
        base: Duration::from_millis(50),
        cap: Duration::from_secs(2),
        max_stalls: 8,
    };

    fn delay(&self, stalls: u32) -> Duration {
        let full = self
            .base
            .saturating_mul(1u32 << stalls.min(20))
            .min(self.cap);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos()) as u64;
        let half = full / 2;
        half + Duration::from_nanos(nanos % (half.as_nanos().max(1) as u64))
    }
}

pub(super) async fn drain<T, F, Fut>(
    ctx: &str,
    items: Vec<T>,
    limit: usize,
    backoff: Backoff,
    mut call: F,
) -> LuaResult<()>
where
    T: Clone,
    F: FnMut(Vec<T>) -> Fut,
    Fut: Future<Output = LuaResult<Vec<T>>>,
{
    for chunk in items.chunks(limit) {
        let mut pending = chunk.to_vec();
        let mut stalls = 0u32;
        loop {
            let before = pending.len();
            let left = call(pending).await?;
            if left.is_empty() {
                break;
            }
            if left.len() < before {
                stalls = 0;
            } else {
                stalls += 1;
                if stalls > backoff.max_stalls {
                    return Err(err_in(
                        ctx,
                        format!(
                            "{} item(s) still unprocessed after {} attempts without progress \
                             (throttled?); earlier requests may already have been applied",
                            left.len(),
                            stalls
                        ),
                    ));
                }
            }
            tokio::time::sleep(backoff.delay(stalls)).await;
            pending = left;
        }
    }
    Ok(())
}

pub(super) fn capacity_units(cc: &[ConsumedCapacity]) -> f64 {
    cc.iter().map(|c| c.capacity_units.unwrap_or(0.0)).sum()
}

pub(super) fn projection_arg(ctx: &str, v: Value) -> LuaResult<String> {
    let parts = match v {
        Value::String(s) => vec![s.to_str()?.to_string()],
        Value::Table(t) => t
            .sequence_values::<Value>()
            .map(|e| match e? {
                Value::String(s) => Ok(s.to_str()?.to_string()),
                other => Err(err_in(
                    ctx,
                    format!("expected an array of strings, found {}", other.type_name()),
                )),
            })
            .collect::<LuaResult<Vec<_>>>()?,
        other => {
            return Err(err_in(
                ctx,
                format!(
                    "expected a projection string or array of strings, got {}",
                    other.type_name()
                ),
            ));
        }
    };
    if parts.is_empty() || parts.iter().any(|p| p.trim().is_empty()) {
        return Err(err_in(ctx, "the projection must not be empty"));
    }
    Ok(parts.join(", "))
}

pub(super) fn key_arg(lua: &Lua, ctx: &str, v: &Value) -> LuaResult<Map> {
    let m = item_to_map(lua, v).map_err(|e| err_in(ctx, e))?;
    if m.is_empty() {
        return Err(err_in(ctx, "a key must name at least one attribute"));
    }
    Ok(m)
}

pub(super) fn some_map<K, V>(m: HashMap<K, V>) -> Option<HashMap<K, V>> {
    if m.is_empty() { None } else { Some(m) }
}

fn capacity_mode(on: bool) -> Option<ReturnConsumedCapacity> {
    on.then_some(ReturnConsumedCapacity::Total)
}

#[derive(Default, Clone)]
struct GetState {
    consistent: bool,
    projection: Option<String>,
    names: HashMap<String, String>,
    capacity: bool,
    big_numbers: BigNumbers,
}

fn keys_and_attrs(keys: Vec<Map>, st: &GetState) -> LuaResult<KeysAndAttributes> {
    KeysAndAttributes::builder()
        .set_keys(Some(keys))
        .consistent_read(st.consistent)
        .set_projection_expression(st.projection.clone())
        .set_expression_attribute_names(some_map(st.names.clone()))
        .build()
        .map_err(|e| err_in("dynamodb.batch_get", e))
}

struct BatchGet {
    client: Client,
    table: String,
    keys: Vec<Map>,
    state: Arc<Mutex<GetState>>,
}

impl UserData for BatchGet {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.batch_get");
        methods.add_function("consistent", |_, ud: AnyUserData| {
            ud.borrow::<Self>()?.state.lock().unwrap().consistent = true;
            Ok(ud)
        });

        methods.add_function("projection", |_, (ud, p): (AnyUserData, Value)| {
            let p = projection_arg("dynamodb.batch_get:projection", p)?;
            ud.borrow::<Self>()?.state.lock().unwrap().projection = Some(p);
            Ok(ud)
        });

        methods.add_function("names", |_, (ud, t): (AnyUserData, Table)| {
            let n = expr::names("dynamodb.batch_get:names", &t)?;
            ud.borrow::<Self>()?.state.lock().unwrap().names.extend(n);
            Ok(ud)
        });

        methods.add_function("big_numbers", |_, (ud, mode): (AnyUserData, String)| {
            let m = BigNumbers::parse("dynamodb.batch_get:big_numbers", &mode)?;
            ud.borrow::<Self>()?.state.lock().unwrap().big_numbers = m;
            Ok(ud)
        });

        methods.add_function("return_capacity", |_, ud: AnyUserData| {
            ud.borrow::<Self>()?.state.lock().unwrap().capacity = true;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, table, keys, st) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.table.clone(),
                    this.keys.clone(),
                    this.state.lock().unwrap().clone(),
                )
            };

            keys_and_attrs(Vec::new(), &st)?;

            let found: Rc<RefCell<Vec<Map>>> = Rc::default();
            let units: Rc<Cell<f64>> = Rc::default();
            let missing: Rc<Cell<bool>> = Rc::default();
            let drained = drain(
                "dynamodb.batch_get",
                keys,
                GET_LIMIT,
                Backoff::DEFAULT,
                |chunk| {
                    let (client, table, st) = (client.clone(), table.clone(), st.clone());
                    let (found, units, missing) = (found.clone(), units.clone(), missing.clone());
                    async move {
                        let req = keys_and_attrs(chunk, &st)?;
                        let out = client
                            .batch_get_item()
                            .request_items(&table, req)
                            .set_return_consumed_capacity(capacity_mode(st.capacity))
                            .send()
                            .await
                            .map_err(|e| {
                                missing.set(table_missing(&e));
                                sdk_err("dynamodb.batch_get", e)
                            })?;
                        units.set(units.get() + capacity_units(out.consumed_capacity()));
                        if let Some(rows) = out.responses.and_then(|mut r| r.remove(&table)) {
                            found.borrow_mut().extend(rows);
                        }
                        Ok(out
                            .unprocessed_keys
                            .and_then(|mut u| u.remove(&table))
                            .map(|k| k.keys)
                            .unwrap_or_default())
                    }
                },
            )
            .await;
            if missing.get() {
                return answer(&lua, "ResourceNotFound");
            }
            drained?;

            let rows = found.take();
            let items = lua.create_table()?;
            with_big_numbers(st.big_numbers, || {
                for (i, row) in rows.iter().enumerate() {
                    items.raw_set(i + 1, item_from_map(&lua, row)?)?;
                }
                Ok::<_, mlua::Error>(())
            })?;
            finish(
                &lua,
                Value::Table(array(&lua, items)),
                rows.len(),
                st.capacity.then(|| units.get()),
            )
        });
    }
}

pub(super) fn finish(
    lua: &Lua,
    data: Value,
    count: usize,
    capacity: Option<f64>,
) -> LuaResult<mlua::MultiValue> {
    let resp = respond(lua, true, data)?;
    if let Some(Value::Table(env)) = resp.iter().next() {
        env.raw_set("count", count)?;
        if let Some(c) = capacity {
            env.raw_set("consumed_capacity", c)?;
        }
    }
    Ok(resp)
}

#[derive(Default, Clone)]
struct WriteState {
    requests: Vec<WriteRequest>,
    capacity: bool,
}

fn put_request(item: Map) -> LuaResult<WriteRequest> {
    let p = PutRequest::builder()
        .set_item(Some(item))
        .build()
        .map_err(|e| err_in("dynamodb.batch_write", e))?;
    Ok(WriteRequest::builder().put_request(p).build())
}

fn delete_request(key: Map) -> LuaResult<WriteRequest> {
    let d = DeleteRequest::builder()
        .set_key(Some(key))
        .build()
        .map_err(|e| err_in("dynamodb.batch_write", e))?;
    Ok(WriteRequest::builder().delete_request(d).build())
}

fn each(
    ctx: &str,
    list: &Table,
    mut f: impl FnMut(&Value) -> LuaResult<WriteRequest>,
) -> LuaResult<Vec<WriteRequest>> {
    let out = list
        .sequence_values::<Value>()
        .map(|v| f(&v?))
        .collect::<LuaResult<Vec<_>>>()?;
    if out.is_empty() {
        return Err(err_in(
            ctx,
            "expected at least one entry, got an empty list",
        ));
    }
    Ok(out)
}

struct BatchWrite {
    client: Client,
    table: String,
    state: Arc<Mutex<WriteState>>,
}

impl BatchWrite {
    fn add(ud: &AnyUserData, reqs: Vec<WriteRequest>) -> LuaResult<()> {
        ud.borrow::<Self>()?
            .state
            .lock()
            .unwrap()
            .requests
            .extend(reqs);
        Ok(())
    }
}

impl UserData for BatchWrite {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.batch_write");
        methods.add_function("put", |lua, (ud, item): (AnyUserData, Value)| {
            let m = item_to_map(lua, &item).map_err(|e| err_in("dynamodb.batch_write:put", e))?;
            Self::add(&ud, vec![put_request(m)?])?;
            Ok(ud)
        });

        methods.add_function("delete", |lua, (ud, key): (AnyUserData, Value)| {
            let m = key_arg(lua, "dynamodb.batch_write:delete", &key)?;
            Self::add(&ud, vec![delete_request(m)?])?;
            Ok(ud)
        });

        methods.add_function("put_all", |lua, (ud, items): (AnyUserData, Table)| {
            let ctx = "dynamodb.batch_write:put_all";
            let reqs = each(ctx, &items, |v| {
                put_request(item_to_map(lua, v).map_err(|e| err_in(ctx, e))?)
            })?;
            Self::add(&ud, reqs)?;
            Ok(ud)
        });

        methods.add_function("delete_all", |lua, (ud, keys): (AnyUserData, Table)| {
            let ctx = "dynamodb.batch_write:delete_all";
            let reqs = each(ctx, &keys, |v| delete_request(key_arg(lua, ctx, v)?))?;
            Self::add(&ud, reqs)?;
            Ok(ud)
        });

        methods.add_function("return_capacity", |_, ud: AnyUserData| {
            ud.borrow::<Self>()?.state.lock().unwrap().capacity = true;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, table, st) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.table.clone(),
                    this.state.lock().unwrap().clone(),
                )
            };
            if st.requests.is_empty() {
                return Err(err_in(
                    "dynamodb.batch_write",
                    "no requests; add some with :put/:delete/:put_all/:delete_all",
                ));
            }
            let total = st.requests.len();
            let units: Rc<Cell<f64>> = Rc::default();
            let missing: Rc<Cell<bool>> = Rc::default();
            let drained = drain(
                "dynamodb.batch_write",
                st.requests,
                WRITE_LIMIT,
                Backoff::DEFAULT,
                |chunk| {
                    let (client, table, units) = (client.clone(), table.clone(), units.clone());
                    let missing = missing.clone();
                    let capacity = st.capacity;
                    async move {
                        let out = client
                            .batch_write_item()
                            .request_items(&table, chunk)
                            .set_return_consumed_capacity(capacity_mode(capacity))
                            .send()
                            .await
                            .map_err(|e| {
                                missing.set(table_missing(&e));
                                sdk_err("dynamodb.batch_write", e)
                            })?;
                        units.set(units.get() + capacity_units(out.consumed_capacity()));
                        Ok(out
                            .unprocessed_items
                            .and_then(|mut u| u.remove(&table))
                            .unwrap_or_default())
                    }
                },
            )
            .await;
            if missing.get() {
                return answer(&lua, "ResourceNotFound");
            }
            drained?;
            finish(&lua, Value::Nil, total, st.capacity.then(|| units.get()))
        });
    }
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    let c = source.clone();
    exports.raw_set(
        "batch_get",
        lua.async_function(
            "dynamodb.batch_get",
            move |lua, (name, keys): (String, Table)| {
                let c = c.clone();
                async move {
                    let ctx = "dynamodb.batch_get";
                    let name = table_name(ctx, name)?;
                    let keys = keys
                        .sequence_values::<Value>()
                        .map(|k| key_arg(&lua, ctx, &k?))
                        .collect::<LuaResult<Vec<_>>>()?;
                    if keys.is_empty() {
                        return Err(err_in(ctx, "expected at least one key, got an empty list"));
                    }
                    Ok(BatchGet {
                        client: c.dynamodb().await,
                        table: name,
                        keys,
                        state: Arc::new(Mutex::new(GetState::default())),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "batch_write",
        lua.async_function("dynamodb.batch_write", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.batch_write", name)?;
                Ok(BatchWrite {
                    client: c.dynamodb().await,
                    table: name,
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

    const TINY: Backoff = Backoff {
        base: Duration::from_micros(10),
        cap: Duration::from_micros(50),
        max_stalls: 3,
    };

    #[test]
    fn entry_calls_validate_early() {
        for (src, want) in [
            (
                "return ddb.batch_get('ab', {{id = 'a'}})",
                "dynamodb.batch_get:",
            ),
            ("return ddb.batch_get('users', {})", "at least one key"),
            (
                "return ddb.batch_get('users', {{}})",
                "at least one attribute",
            ),
            (
                "return ddb.batch_get('users', {'a'})",
                "dynamodb.batch_get:",
            ),
            (
                "return ddb.batch_write('has space')",
                "dynamodb.batch_write:",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn batch_get_chains_and_validates_at_the_setter() {
        assert!(
            eval::<bool>(
                "local b = ddb.batch_get('users', {{id = 'a'}}) \
                 return b:consistent():projection({'a', 'b.c'}):names{['#n'] = 'x'}\
                 :return_capacity() == b"
            )
            .unwrap()
        );
        for (src, want) in [
            (
                "return ddb.batch_get('users', {{id = 'a'}}):projection('')",
                "dynamodb.batch_get:projection",
            ),
            (
                "return ddb.batch_get('users', {{id = 'a'}}):projection({})",
                "must not be empty",
            ),
            (
                "return ddb.batch_get('users', {{id = 'a'}}):projection(5)",
                "dynamodb.batch_get:projection",
            ),
            (
                "return ddb.batch_get('users', {{id = 'a'}}):names{n = 'x'}",
                "dynamodb.batch_get:names",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn batch_write_chains_accumulates_and_validates() {
        assert!(
            eval::<bool>(
                "local b = ddb.batch_write('users') \
                 return b:put({id = 'a'}):delete({id = 'b'}):put_all({{id = 'c'}, {id = 'd'}})\
                 :delete_all({{id = 'e'}}):return_capacity() == b"
            )
            .unwrap()
        );
        for (src, want) in [
            (
                "return ddb.batch_write('users'):put('x')",
                "dynamodb.batch_write:put",
            ),
            (
                "return ddb.batch_write('users'):put({f = print})",
                "dynamodb.batch_write:put",
            ),
            (
                "return ddb.batch_write('users'):delete({})",
                "at least one attribute",
            ),
            (
                "return ddb.batch_write('users'):put_all({})",
                "dynamodb.batch_write:put_all",
            ),
            (
                "return ddb.batch_write('users'):delete_all({{}})",
                "dynamodb.batch_write:delete_all",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn sending_nothing_raises_before_the_network() {
        let e = err("return ddb.batch_write('users'):send()");
        assert!(e.contains("dynamodb.batch_write: no requests"), "{e}");
    }

    #[test]
    fn requests_are_built_from_converted_values() {
        let lua = Lua::new();
        let v: Value = lua.load("return {id = 'a', n = 5}").eval().unwrap();
        let put = put_request(item_to_map(&lua, &v).unwrap()).unwrap();
        let item = put.put_request().unwrap().item();
        assert_eq!(item["id"], AttributeValue::S("a".into()));
        assert_eq!(item["n"], AttributeValue::N("5".into()));
        let del = delete_request(key_arg(&lua, "f", &v).unwrap()).unwrap();
        assert_eq!(del.delete_request().unwrap().key().len(), 2);
    }

    #[test]
    fn keys_and_attributes_carry_the_shared_settings() {
        let key: Map = [("id".to_string(), AttributeValue::S("a".into()))].into();
        let plain = keys_and_attrs(vec![key.clone()], &GetState::default()).unwrap();
        assert_eq!(plain.keys().len(), 1);
        assert_eq!(plain.consistent_read(), Some(false));
        assert!(plain.projection_expression().is_none());
        assert!(plain.expression_attribute_names().is_none());

        let st = GetState {
            consistent: true,
            projection: Some("#n".into()),
            names: [("#n".to_string(), "name".to_string())].into(),
            capacity: false,
            big_numbers: BigNumbers::Error,
        };
        let k = keys_and_attrs(vec![key], &st).unwrap();
        assert_eq!(k.consistent_read(), Some(true));
        assert_eq!(k.projection_expression(), Some("#n"));
        assert_eq!(k.expression_attribute_names().unwrap()["#n"], "name");
    }

    #[test]
    fn projection_arrays_are_joined() {
        let lua = Lua::new();
        let v: Value = lua.load("return {'a', 'b.c'}").eval().unwrap();
        assert_eq!(projection_arg("f", v).unwrap(), "a, b.c");
    }

    #[test]
    fn capacity_is_summed_across_tables() {
        let a = ConsumedCapacity::builder().capacity_units(1.5).build();
        let b = ConsumedCapacity::builder().capacity_units(2.0).build();
        assert_eq!(capacity_units(&[a, b]), 3.5);
        assert_eq!(capacity_units(&[]), 0.0);
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let b = Backoff::DEFAULT;
        for s in 0..40 {
            let d = b.delay(s);
            assert!(d <= b.cap && d >= b.base / 2 || d <= b.cap, "{s}: {d:?}");
        }
        assert!(b.delay(10) >= b.cap / 2);
    }

    #[tokio::test]
    async fn drain_chunks_and_retries_leftovers() {
        let calls: Rc<RefCell<Vec<usize>>> = Rc::default();
        let seen: Rc<RefCell<Vec<u32>>> = Rc::default();
        let (c, s) = (calls.clone(), seen.clone());

        drain(
            "t",
            (0..250).collect::<Vec<u32>>(),
            100,
            TINY,
            move |chunk| {
                let (c, s) = (c.clone(), s.clone());
                async move {
                    c.borrow_mut().push(chunk.len());
                    let done = chunk.len().div_ceil(2);
                    s.borrow_mut().extend_from_slice(&chunk[..done]);
                    Ok(chunk[done..].to_vec())
                }
            },
        )
        .await
        .unwrap();
        assert!(calls.borrow().iter().all(|&n| n <= 100));
        assert_eq!(calls.borrow()[0], 100);
        let mut all = seen.borrow().clone();
        all.sort();
        assert_eq!(all, (0..250).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn drain_raises_after_rounds_without_progress() {
        let n: Rc<Cell<u32>> = Rc::default();
        let n2 = n.clone();
        let e = drain(
            "dynamodb.batch_write",
            vec![1, 2, 3],
            25,
            TINY,
            move |chunk| {
                n2.set(n2.get() + 1);
                async move { Ok(chunk) }
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("dynamodb.batch_write: 3 item(s) still unprocessed"),
            "{e}"
        );
        assert_eq!(n.get(), TINY.max_stalls + 1);
    }

    #[tokio::test]
    async fn progress_resets_the_stall_budget() {
        let round: Rc<Cell<u32>> = Rc::default();
        let r = round.clone();
        drain("t", vec![1, 2], 25, TINY, move |chunk| {
            r.set(r.get() + 1);
            let step = r.get();
            async move {
                Ok(match step {
                    1 | 2 | 4 | 5 => chunk,
                    3 => chunk[1..].to_vec(),
                    _ => Vec::new(),
                })
            }
        })
        .await
        .unwrap();
        assert_eq!(round.get(), 6);
    }

    #[tokio::test]
    async fn drain_propagates_call_errors_unretried() {
        let e = drain("t", vec![1], 25, TINY, |_chunk: Vec<i32>| async {
            Err::<Vec<i32>, _>(err_in("dynamodb.batch_get", "boom"))
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(e.contains("dynamodb.batch_get: boom"), "{e}");
    }
}
