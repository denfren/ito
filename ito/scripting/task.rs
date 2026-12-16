use crate::scripting::args::{LuaExt, Methods};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use mlua::{
    AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
    Variadic,
};

enum State {
    Pending,

    Done(MultiValue),

    Failed { error: mlua::Error, reported: bool },

    Cancelled,
}

struct Task {
    id: u64,

    pooled: bool,
    state: State,

    driver: Option<tokio::task::JoinHandle<()>>,

    waiters: Vec<std::task::Waker>,
}

impl Task {
    fn settle(&mut self, state: State) {
        self.state = state;
        self.driver = None;
        for waker in self.waiters.drain(..) {
            waker.wake();
        }
    }
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    tasks: BTreeMap<u64, Rc<RefCell<Task>>>,
}

#[derive(Clone)]
struct Handle(Rc<RefCell<Task>>);

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "h");
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
            let task = this.0.borrow();
            let state = match &task.state {
                State::Pending => "pending",
                State::Done(..) => "done",
                State::Failed { .. } => "failed",
                State::Cancelled => "cancelled",
            };
            Ok(format!("task#{} ({state})", task.id))
        });
    }
}

struct Settled(Rc<RefCell<Task>>);

impl std::future::Future for Settled {
    type Output = ();

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        let mut task = self.0.borrow_mut();
        if matches!(task.state, State::Pending) {
            let waker = cx.waker();
            if !task.waiters.iter().any(|w| w.will_wake(waker)) {
                task.waiters.push(waker.clone());
            }
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(())
    }
}

pub struct Tasks {
    registry: Rc<RefCell<Registry>>,
}

impl Tasks {
    pub async fn drain(&self) -> LuaResult<()> {
        let mut first_error = None;

        loop {
            let next = self.registry.borrow_mut().tasks.pop_first();
            let Some((_, task)) = next else { break };
            Settled(Rc::clone(&task)).await;
            let mut task = task.borrow_mut();
            let id = task.id;
            let what = if task.pooled { "pooled task" } else { "task" };
            if let State::Failed { error, reported } = &mut task.state
                && !*reported
            {
                *reported = true;
                tracing::error!("{what}#{id} failed: {error}");
                first_error.get_or_insert_with(|| error.clone());
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

fn take_settled(task: &Rc<RefCell<Task>>) -> LuaResult<MultiValue> {
    let mut task = task.borrow_mut();
    if let State::Failed { reported, .. } = &mut task.state {
        *reported = true;
    }
    match &task.state {
        State::Done(values) => Ok(values.clone()),
        State::Failed { error, .. } => Err(error.clone()),
        State::Cancelled => Err(mlua::Error::runtime("task was cancelled")),
        State::Pending => unreachable!("take_settled on a pending task"),
    }
}

fn handle_from(value: &Value, what: &str) -> LuaResult<Rc<RefCell<Task>>> {
    let ud: &AnyUserData = value.as_userdata().ok_or_else(|| {
        mlua::Error::runtime(format!(
            "{what} expects a task handle from task.spawn(), got {}",
            value.type_name()
        ))
    })?;
    let handle = ud.borrow::<Handle>().map_err(|_| {
        mlua::Error::runtime(format!(
            "{what} expects a task handle from task.spawn(), got another userdata"
        ))
    })?;
    Ok(handle.0.clone())
}

fn handles_from(args: &Variadic<Value>, what: &str) -> LuaResult<Vec<Rc<RefCell<Task>>>> {
    let handles: Vec<_> = if let [Value::Table(list)] = &args[..] {
        (1..=list.raw_len())
            .map(|i| handle_from(&list.raw_get::<Value>(i)?, what))
            .collect::<LuaResult<_>>()?
    } else {
        args.iter()
            .map(|v| handle_from(v, what))
            .collect::<LuaResult<_>>()?
    };
    if handles.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "{what} expects at least one task handle"
        )));
    }
    Ok(handles)
}

struct Timeout;

impl UserData for Timeout {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "timeout");
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, _, ()| {
            Ok("task.TIMEOUT".to_string())
        });
    }
}

fn duration_from(value: &Value, what: &str) -> LuaResult<Duration> {
    let seconds = super::time::parse_delta_value(value, what)?;
    if seconds < 0.0 {
        return Err(mlua::Error::runtime(format!(
            "{what} expects a non-negative duration, got {seconds}s"
        )));
    }
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| mlua::Error::runtime(format!("{what}: {seconds}s is too long a duration")))
}

fn spawn_task(
    lua: &Lua,
    registry: &Rc<RefCell<Registry>>,
    f: mlua::Function,
    args: MultiValue,
    pool: Option<Rc<RefCell<Pool>>>,
) -> LuaResult<Rc<RefCell<Task>>> {
    let thread = lua.create_thread(f)?.into_async::<MultiValue>(args)?;

    let id = {
        let mut reg = registry.borrow_mut();
        reg.next_id += 1;
        reg.next_id
    };
    let pooled = pool.is_some();
    let task = Rc::new(RefCell::new(Task {
        id,
        pooled,
        state: State::Pending,
        driver: None,
        waiters: Vec::new(),
    }));

    let tainted = pooled || IN_POOL.get() > 0;
    let reg = Rc::clone(registry);

    let driven = Rc::clone(&task);
    let gate = pool.clone();
    let driver = tokio::task::spawn_local(async move {
        let permits = gate.as_ref().map(|p| Rc::clone(&p.borrow().permits));
        let permit = match &permits {
            Some(permits) => match permits.acquire().await {
                Ok(permit) => Some(permit),

                Err(_) => return,
            },
            None => None,
        };

        let outcome = if tainted {
            InPool(thread).await
        } else {
            thread.await
        };
        drop(permit);

        let mut task = driven.borrow_mut();

        if !matches!(task.state, State::Pending) {
            return;
        }
        let done = outcome.is_ok();
        task.settle(match outcome {
            Ok(values) => State::Done(values),
            Err(error) => State::Failed {
                error,
                reported: false,
            },
        });
        drop(task);

        if done {
            reg.borrow_mut().tasks.remove(&id);
        }

        if let Some(pool) = &gate {
            pool.borrow_mut().deliver(driven);
        }
    });
    task.borrow_mut().driver = Some(driver);

    registry.borrow_mut().tasks.insert(id, Rc::clone(&task));
    Ok(task)
}

thread_local! {
    static IN_POOL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct PoolDepth;

impl PoolDepth {
    fn enter() -> Self {
        IN_POOL.set(IN_POOL.get() + 1);
        Self
    }
}

impl Drop for PoolDepth {
    fn drop(&mut self) {
        IN_POOL.set(IN_POOL.get() - 1);
    }
}

struct InPool<F>(F);

impl<F: std::future::Future> std::future::Future for InPool<F> {
    type Output = F::Output;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<F::Output> {
        let _depth = PoolDepth::enter();

        let inner = unsafe { self.map_unchecked_mut(|s| &mut s.0) };
        inner.poll(cx)
    }
}

fn reject_reentrant(what: &str) -> LuaResult<()> {
    if IN_POOL.get() > 0 {
        return Err(mlua::Error::runtime(format!(
            "{what} cannot be called from inside a pooled task: the caller holds \
             a permit while it waits, so the pool would deadlock. Collect results \
             from outside the pool, or use task.spawn/task.await for nested work."
        )));
    }
    Ok(())
}

struct Pool {
    permits: Rc<tokio::sync::Semaphore>,

    ready: std::collections::VecDeque<Rc<RefCell<Task>>>,

    outstanding: usize,

    live: Vec<Rc<RefCell<Task>>>,

    concurrency: usize,

    waiters: Vec<std::task::Waker>,
}

impl Pool {
    fn deliver(&mut self, task: Rc<RefCell<Task>>) {
        self.ready.push_back(task);
        for waker in self.waiters.drain(..) {
            waker.wake();
        }
    }
}

#[derive(Clone)]
struct PoolHandle(Rc<RefCell<Pool>>);

struct Ready(Rc<RefCell<Pool>>);

impl std::future::Future for Ready {
    type Output = ();

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        let mut pool = self.0.borrow_mut();

        if pool.ready.is_empty() && pool.outstanding > 0 {
            let waker = cx.waker();
            if !pool.waiters.iter().any(|w| w.will_wake(waker)) {
                pool.waiters.push(waker.clone());
            }
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(())
    }
}

fn collect(pool: &Rc<RefCell<Pool>>, what: &str) -> LuaResult<MultiValue> {
    let task = {
        let mut p = pool.borrow_mut();
        let Some(task) = p.ready.pop_front() else {
            return Err(mlua::Error::runtime(format!(
                "{what} on a drained pool: every task has been collected. \
                 Guard the loop with pool:done() or pool:count()."
            )));
        };
        p.outstanding -= 1;

        let id = task.borrow().id;
        p.live.retain(|t| t.borrow().id != id);
        task
    };
    take_settled(&task)
}

fn cancel_task(task: &Rc<RefCell<Task>>) -> bool {
    let mut task = task.borrow_mut();

    if !matches!(task.state, State::Pending) {
        return false;
    }
    if let Some(driver) = &task.driver {
        driver.abort();
    }
    task.settle(State::Cancelled);
    true
}

fn pool_methods<M: UserDataMethods<PoolHandle>>(
    methods: &mut Methods<'_, M>,
    registry: &Rc<RefCell<Registry>>,
) {
    let reg = Rc::clone(registry);
    methods.add_method("spawn", move |lua, this, args: Variadic<Value>| {
        let mut args = args.into_iter();
        let f = match args.next() {
            Some(Value::Function(f)) => f,
            other => {
                return Err(mlua::Error::runtime(format!(
                    "pool:spawn expects a function, got {}",
                    other.as_ref().map_or("no value", Value::type_name)
                )));
            }
        };
        let rest = MultiValue::from_iter(args);
        let task = spawn_task(lua, &reg, f, rest, Some(Rc::clone(&this.0)))?;
        {
            let mut pool = this.0.borrow_mut();
            pool.outstanding += 1;
            pool.live.push(task);
        }

        Ok(())
    });

    methods.add_async_method("await", |_, this, ()| async move {
        reject_reentrant("pool:await")?;

        if this.0.borrow().outstanding == 0 {
            return collect(&this.0, "pool:await");
        }
        Ready(Rc::clone(&this.0)).await;
        collect(&this.0, "pool:await")
    });

    methods.add_method("poll", |_, this, ()| {
        reject_reentrant("pool:poll")?;
        if this.0.borrow().outstanding == 0 {
            return Err(mlua::Error::runtime(
                "pool:poll on a drained pool: every task has been collected. \
                 Guard the loop with pool:done() or pool:count()."
                    .to_string(),
            ));
        }
        if this.0.borrow().ready.is_empty() {
            return Ok(MultiValue::from_iter([Value::Boolean(false)]));
        }
        let mut out = MultiValue::from_iter([Value::Boolean(true)]);
        for v in collect(&this.0, "pool:poll")? {
            out.push_back(v);
        }
        Ok(out)
    });

    methods.add_method("count", |_, this, ()| Ok(this.0.borrow().outstanding));
    methods.add_method("done", |_, this, ()| Ok(this.0.borrow().outstanding == 0));

    methods.add_method("concurrency", |_, this, ()| Ok(this.0.borrow().concurrency));

    methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
        let pool = this.0.borrow();
        Ok(format!(
            "task.pool({}) ({} outstanding)",
            pool.concurrency, pool.outstanding
        ))
    });

    methods.add_method("cancel", |_, this, ()| {
        let (live, ready, waiters) = {
            let mut pool = this.0.borrow_mut();
            pool.outstanding = 0;
            (
                std::mem::take(&mut pool.live),
                std::mem::take(&mut pool.ready),
                std::mem::take(&mut pool.waiters),
            )
        };
        let mut cancelled = 0usize;
        for task in &live {
            if cancel_task(task) {
                cancelled += 1;
            }
        }

        for task in live.iter().chain(ready.iter()) {
            if let State::Failed { reported, .. } = &mut task.borrow_mut().state {
                *reported = true;
            }
        }

        for waker in waiters {
            waker.wake();
        }

        Ok(cancelled)
    });
}

pub fn module(lua: &Lua) -> LuaResult<(Table, Tasks)> {
    let exports = lua.create_table()?;
    let registry: Rc<RefCell<Registry>> = Rc::new(RefCell::new(Registry::default()));

    let reg = Rc::clone(&registry);
    exports.raw_set(
        "spawn",
        lua.function("task.spawn", move |lua, args: Variadic<Value>| {
            let mut args = args.into_iter();
            let f = match args.next() {
                Some(Value::Function(f)) => f,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "task.spawn expects a function, got {}",
                        other.as_ref().map_or("no value", Value::type_name)
                    )));
                }
            };
            let rest = MultiValue::from_iter(args);
            Ok(Handle(spawn_task(lua, &reg, f, rest, None)?))
        })?,
    )?;

    exports.raw_set(
        "await",
        lua.async_function("task.await", |_, args: Variadic<Value>| async move {
            let handles = handles_from(&args, "task.await")?;

            for task in &handles {
                Settled(Rc::clone(task)).await;
            }

            let mut out = MultiValue::new();
            let mut first_error = None;
            for (i, task) in handles.iter().enumerate() {
                let values = match take_settled(task) {
                    Ok(values) => values,
                    Err(e) => {
                        let e = if handles.len() > 1 {
                            mlua::Error::runtime(format!(
                                "task.await: handle {} (task#{}) failed: {e}",
                                i + 1,
                                task.borrow().id
                            ))
                        } else {
                            e
                        };
                        first_error.get_or_insert(e);
                        MultiValue::new()
                    }
                };

                if handles.len() == 1 && first_error.is_none() {
                    return Ok(values);
                }
                out.push_back(values.into_iter().next().unwrap_or(Value::Nil));
            }
            match first_error {
                Some(e) => Err(e),
                None => Ok(out),
            }
        })?,
    )?;

    exports.raw_set(
        "poll",
        lua.function("task.poll", |_, handle: Value| {
            let task = handle_from(&handle, "task.poll")?;
            if matches!(task.borrow().state, State::Pending) {
                return Ok(MultiValue::from_iter([Value::Boolean(false)]));
            }
            let mut out = MultiValue::from_iter([Value::Boolean(true)]);
            for v in take_settled(&task)? {
                out.push_back(v);
            }
            Ok(out)
        })?,
    )?;

    exports.raw_set(
        "status",
        lua.function("task.status", |_, handle: Value| {
            let task = handle_from(&handle, "task.status")?;
            let state = match task.borrow().state {
                State::Pending => "pending",
                State::Done(..) => "done",
                State::Failed { .. } => "failed",
                State::Cancelled => "cancelled",
            };
            Ok(state)
        })?,
    )?;

    exports.raw_set(
        "cancel",
        lua.function("task.cancel", |_, handle: Value| {
            Ok(cancel_task(&handle_from(&handle, "task.cancel")?))
        })?,
    )?;

    exports.raw_set(
        "wait",
        lua.async_function("task.wait", |_, duration: Value| async move {
            tokio::time::sleep(duration_from(&duration, "task.wait")?).await;
            Ok(())
        })?,
    )?;

    let sentinel = lua.create_userdata(Timeout)?;
    exports.raw_set("TIMEOUT", sentinel.clone())?;

    let reg = Rc::clone(&registry);
    exports.raw_set(
        "timeout",
        lua.async_function("task.timeout", move |lua, args: Variadic<Value>| {
            let reg = Rc::clone(&reg);
            let sentinel = sentinel.clone();
            async move {
                let mut args = args.into_iter();
                let duration = duration_from(&args.next().unwrap_or(Value::Nil), "task.timeout")?;
                let f = match args.next() {
                    Some(Value::Function(f)) => f,
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "task.timeout expects a function after the duration, got {}",
                            other.as_ref().map_or("no value", Value::type_name)
                        )));
                    }
                };
                let rest = MultiValue::from_iter(args);

                let task = spawn_task(&lua, &reg, f, rest, None)?;

                let settled = Settled(Rc::clone(&task));
                if tokio::time::timeout(duration, settled).await.is_err() {
                    cancel_task(&task);
                    return Ok(MultiValue::from_iter([Value::UserData(sentinel)]));
                }

                take_settled(&task)
            }
        })?,
    )?;

    let reg = Rc::clone(&registry);
    lua.register_userdata_type::<PoolHandle>(move |methods| {
        pool_methods(&mut Methods::new(methods, "pool"), &reg)
    })?;

    exports.raw_set(
        "pool",
        lua.function("task.pool", move |lua, concurrency: Value| {
            let max = tokio::sync::Semaphore::MAX_PERMITS;
            let bad = |shown: String| {
                mlua::Error::runtime(format!(
                    "task.pool expects a whole concurrency between 1 and {max}, got {shown}"
                ))
            };
            let n = match &concurrency {
                Value::Integer(n) => *n as f64,
                Value::Number(n) if n.fract() == 0.0 => *n,
                Value::Number(n) => return Err(bad(n.to_string())),
                other => return Err(bad(other.type_name().to_string())),
            };
            if !(n >= 1.0 && n <= max as f64) {
                return Err(bad(n.to_string()));
            }
            let permits = n as usize;
            let pool = Rc::new(RefCell::new(Pool {
                permits: Rc::new(tokio::sync::Semaphore::new(permits)),
                ready: std::collections::VecDeque::new(),
                outstanding: 0,
                live: Vec::new(),
                concurrency: permits,
                waiters: Vec::new(),
            }));
            lua.create_any_userdata(PoolHandle(pool))
        })?,
    )?;

    Ok((exports, Tasks { registry }))
}

pub fn register(lua: &Lua) -> LuaResult<Tasks> {
    let (module, tasks) = module(lua)?;
    lua.globals().raw_set("task", module)?;
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(script: &str) -> LuaResult<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async {
            let lua = Lua::new();
            let tasks = register(&lua)?;
            lua.load(script).exec_async().await?;
            tasks.drain().await
        })
    }

    fn timed(f: impl FnOnce()) -> Duration {
        let start = std::time::Instant::now();
        f();
        start.elapsed()
    }

    #[test]
    fn concurrent_waits_overlap() {
        let elapsed = timed(|| {
            eval(
                r#"
                local hs = {}
                for i = 1, 4 do
                    hs[i] = task.spawn(function() task.wait(0.5) return i end)
                end
                local a, b, c, d = task.await(hs)
                assert(a == 1 and b == 2 and c == 3 and d == 4, "results out of order")
            "#,
            )
            .unwrap();
        });
        assert!(
            elapsed < Duration::from_millis(1200),
            "expected overlap, took {elapsed:?}"
        );
    }

    #[test]
    fn await_accepts_handles_as_arguments() {
        eval(
            r#"
            local a = task.spawn(function() task.wait(0.05) return "a" end)
            local b = task.spawn(function() return "b" end)
            local ra, rb = task.await(a, b)
            assert(ra == "a" and rb == "b", "unexpected results")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn single_await_returns_all_values() {
        eval(
            r#"
            local h = task.spawn(function() return 1, 2, 3 end)
            local a, b, c = task.await(h)
            assert(a == 1 and b == 2 and c == 3, "expected all three values")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn spawn_passes_arguments_through() {
        eval(
            r#"
            local h = task.spawn(function(x, y) return x + y end, 2, 3)
            assert(task.await(h) == 5, "expected arguments to reach the body")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn poll_is_non_blocking_and_non_destructive() {
        eval(
            r#"
            local h = task.spawn(function() task.wait(0.2) return "v" end)
            assert(task.poll(h) == false, "a just-spawned task should be pending")

            task.wait(0.4)
            local ready, value = task.poll(h)
            assert(ready and value == "v", "expected the result after waiting")

            -- Polling does not consume, so both a second poll and a later
            -- await still see the value.
            local ready2, value2 = task.poll(h)
            assert(ready2 and value2 == "v", "poll should not consume the result")
            assert(task.await(h) == "v", "await after poll should still work")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn cancel_stops_a_pending_task() {
        eval(r#"
            local h = task.spawn(function() task.wait(30) return "never" end)
            assert(task.cancel(h) == true, "cancelling a pending task should report true")
            -- Already settled: cancelling again changes nothing.
            assert(task.cancel(h) == false, "cancelling twice should report false")
            local ok, err = pcall(function() return task.await(h) end)
            assert(not ok, "awaiting a cancelled task should fail")
            assert(string.find(tostring(err), "cancelled") ~= nil, "expected a cancellation error, got " .. tostring(err))
        "#)
        .unwrap();
    }

    #[test]
    fn cancel_does_not_stall_the_drain() {
        let elapsed = timed(|| {
            eval(
                r#"
                local h = task.spawn(function() task.wait(30) end)
                task.cancel(h)
            "#,
            )
            .unwrap();
        });
        assert!(
            elapsed < Duration::from_secs(1),
            "drain waited for a cancelled task, took {elapsed:?}"
        );
    }

    #[test]
    fn cancel_after_completion_keeps_the_result() {
        eval(
            r#"
            local h = task.spawn(function() return "done" end)
            task.wait(0.1)
            assert(task.cancel(h) == false, "a finished task cannot be cancelled")
            assert(task.await(h) == "done", "the result should survive a late cancel")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn error_surfaces_at_await() {
        eval(r#"
            local h = task.spawn(function() error("boom") end)
            local ok, err = pcall(function() return task.await(h) end)
            assert(not ok, "expected the await to fail")
            assert(string.find(tostring(err), "boom") ~= nil, "expected the task's message, got " .. tostring(err))
        "#)
        .unwrap();
    }

    #[test]
    fn await_settles_every_handle_before_raising() {
        eval(
            r#"
            local hs = {}
            for i = 1, 5 do
                hs[i] = task.spawn(function()
                    task.wait(0.01 * i)
                    if i >= 2 then error("boom " .. i) end
                    return i
                end)
            end
            local ok, err = pcall(function() return task.await(hs) end)
            assert(not ok, "expected the await to fail")
            -- The first failure in list order is the one raised.
            assert(string.find(tostring(err), "boom 2") ~= nil,
                "expected the first failure, got " .. tostring(err))
        "#,
        )
        .expect("the drain must have nothing left to report");
    }

    #[test]
    fn await_reports_a_later_failure_after_an_earlier_one() {
        eval(
            r#"
            local a = task.spawn(function() error("first") end)
            local b = task.spawn(function() task.wait(0.05) error("second") end)
            local ok = pcall(function() return task.await(a, b) end)
            assert(not ok, "expected the await to fail")
        "#,
        )
        .expect("the drain must have nothing left to report");
    }

    #[test]
    fn awaited_failure_does_not_fail_the_run() {
        eval(
            r#"
            local h = task.spawn(function() error("handled") end)
            pcall(function() return task.await(h) end)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn unawaited_failure_fails_the_run() {
        let err = eval(r#"task.spawn(function() error("unseen") end)"#)
            .expect_err("expected the drain to report the failure");
        assert!(
            err.to_string().contains("unseen"),
            "expected the task's message, got {err}"
        );
    }

    #[test]
    fn drain_waits_for_an_unawaited_task() {
        eval(
            r#"
            _G.ran = false
            task.spawn(function() task.wait(0.2) _G.ran = true end)
            assert(_G.ran == false, "the task should not have finished yet")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn a_task_can_spawn_and_await_another() {
        eval(
            r#"
            local outer = task.spawn(function()
                local inner = task.spawn(function() task.wait(0.05) return 7 end)
                return task.await(inner) + 1
            end)
            assert(task.await(outer) == 8, "expected nested tasks to compose")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn several_tasks_can_await_one_handle() {
        eval(
            r#"
            local shared = task.spawn(function() task.wait(0.2) return "s" end)
            local a = task.spawn(function() return task.await(shared) .. "1" end)
            local b = task.spawn(function() return task.await(shared) .. "2" end)
            local ra, rb = task.await(a, b)
            assert(ra == "s1" and rb == "s2", "expected both waiters to be woken")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn wait_rejects_nonsense_durations() {
        for bad in ["-1", "0/0", "1/0", "'soon'", "'5 fortnights'", "{}", "nil"] {
            let script = format!("task.wait({bad})");
            assert!(
                eval(&script).is_err(),
                "task.wait({bad}) should have been rejected"
            );
        }
    }

    #[test]
    fn wait_accepts_humantime_strings() {
        eval(r#"task.wait("10ms") task.wait(0.01) task.wait("1ms 500us")"#).unwrap();
    }

    #[test]
    fn timeout_returns_the_function_result() {
        eval(
            r#"
            local r = task.timeout("10s", function() return "value" end)
            assert(r == "value", "expected the function's own return, got " .. tostring(r))
            assert(r ~= task.TIMEOUT, "a fast function must not report a timeout")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn timeout_returns_all_values_unchanged() {
        eval(
            r#"
            local a, b, c = task.timeout("10s", function() return 1, 2, 3 end)
            assert(a == 1 and b == 2 and c == 3, "expected all three values")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn timeout_yields_the_sentinel_when_the_deadline_passes() {
        eval(
            r#"
            local r = task.timeout("50ms", function() task.wait(30) return "never" end)
            assert(r == task.TIMEOUT, "expected the sentinel, got " .. tostring(r))
            assert(tostring(task.TIMEOUT) == "task.TIMEOUT", "sentinel should name itself")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn timeout_does_not_stall_the_drain() {
        let elapsed = timed(|| {
            eval(r#"task.timeout("50ms", function() task.wait(30) end)"#).unwrap();
        });
        assert!(
            elapsed < Duration::from_secs(1),
            "drain waited for a timed-out task, took {elapsed:?}"
        );
    }

    #[test]
    fn timeout_passes_arguments_through() {
        eval(
            r#"
            local r = task.timeout("10s", function(x, y) return x + y end, 2, 3)
            assert(r == 5, "expected arguments to reach the body")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn timeout_propagates_an_error_rather_than_the_sentinel() {
        eval(
            r#"
            local ok, err = pcall(function()
                return task.timeout("10s", function() error("boom") end)
            end)
            assert(not ok, "expected the error to propagate")
            assert(string.find(tostring(err), "boom") ~= nil,
                "expected the function's message, got " .. tostring(err))
        "#,
        )
        .expect("a caught error leaves the drain nothing to report");
    }

    #[test]
    fn timeout_accepts_seconds_as_a_number_too() {
        eval(
            r#"
            assert(task.timeout(10, function() return "v" end) == "v")
            assert(task.timeout(0.05, function() task.wait(30) end) == task.TIMEOUT)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn timeout_rejects_bad_arguments() {
        assert!(eval(r#"task.timeout("10s", 42)"#).is_err());
        assert!(eval(r#"task.timeout("10s")"#).is_err());
        assert!(eval(r#"task.timeout("nonsense", function() end)"#).is_err());
        assert!(eval(r#"task.timeout(function() end)"#).is_err());
        assert!(eval("task.timeout()").is_err());
    }

    #[test]
    fn timeout_runs_concurrently_with_other_tasks() {
        let elapsed = timed(|| {
            eval(
                r#"
                local hs = {}
                for i = 1, 3 do
                    hs[i] = task.spawn(function()
                        return task.timeout("10s", function()
                            task.wait(0.3)
                            return i
                        end)
                    end)
                end
                local a, b, c = task.await(hs)
                assert(a == 1 and b == 2 and c == 3, "results out of order")
            "#,
            )
            .unwrap();
        });
        assert!(
            elapsed < Duration::from_millis(800),
            "expected overlap, took {elapsed:?}"
        );
    }

    #[test]
    fn a_timed_out_task_is_not_reported_by_the_drain() {
        eval(
            r#"
            local r = task.timeout("20ms", function()
                task.wait(5)
                error("should never be reached")
            end)
            assert(r == task.TIMEOUT, "expected the sentinel")
        "#,
        )
        .expect("a timed-out task must not fail the run");
    }

    #[test]
    fn pool_bounds_how_many_run_at_once() {
        let elapsed = timed(|| {
            eval(
                r#"
                local pool = task.pool(2)
                for i = 1, 6 do
                    pool:spawn(function() task.wait(0.2) return i end)
                end
                local n = 0
                while not pool:done() do
                    pool:await()
                    n = n + 1
                end
                assert(n == 6, "expected six results, got " .. n)
            "#,
            )
            .unwrap();
        });
        assert!(
            elapsed >= Duration::from_millis(550),
            "pool did not bound concurrency, took {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1100),
            "pool serialized instead of running two at a time, took {elapsed:?}"
        );
    }

    #[test]
    fn pool_yields_results_in_completion_order() {
        eval(
            r#"
            local pool = task.pool(4)
            for _, d in ipairs({ 0.3, 0.05, 0.2, 0.1 }) do
                pool:spawn(function() task.wait(d) return d end)
            end
            local got = {}
            while not pool:done() do
                table.insert(got, pool:await())
            end
            assert(#got == 4, "expected four results")
            assert(got[1] == 0.05 and got[2] == 0.1 and got[3] == 0.2 and got[4] == 0.3,
                "results not in completion order: " .. table.concat(got, ","))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_spawn_returns_nothing() {
        eval(
            r#"
            local pool = task.pool(1)
            local h = pool:spawn(function() return "v" end)
            assert(h == nil, "pool:spawn must not hand back a handle")
            assert(pool:await() == "v")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_await_returns_all_values() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function() return "host-a", 1, 2 end)
            local host, a, b = pool:await()
            assert(host == "host-a" and a == 1 and b == 2, "expected all three values")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_spawn_passes_arguments_through() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function(x, y) return x + y end, 2, 3)
            assert(pool:await() == 5, "expected arguments to reach the body")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_count_and_done_track_collection() {
        eval(
            r#"
            local pool = task.pool(2)
            assert(pool:done() == true, "an empty pool is done")
            assert(pool:count() == 0)
            for i = 1, 3 do pool:spawn(function() return i end) end
            assert(pool:count() == 3, "count is spawned-but-uncollected")
            assert(pool:done() == false)
            pool:await()
            assert(pool:count() == 2, "collecting decrements")
            pool:await() pool:await()
            assert(pool:count() == 0 and pool:done() == true, "drained")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_poll_is_non_blocking() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function() task.wait(0.2) return "v" end)
            assert(pool:poll() == false, "nothing should be ready yet")
            task.wait(0.4)
            local ready, value = pool:poll()
            assert(ready and value == "v", "expected the result after waiting")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_await_and_poll_raise_on_a_drained_pool() {
        eval(
            r#"
            local pool = task.pool(1)
            pool:spawn(function() return nil end)
            local first = pool:await()
            assert(first == nil, "a task returning nil is not a drained pool")
            assert(pool:done() == true)

            local ok, err = pcall(function() return pool:await() end)
            assert(not ok, "awaiting a drained pool should raise")
            assert(string.find(tostring(err), "drained") ~= nil,
                "expected a drained-pool error, got " .. tostring(err))

            local ok2 = pcall(function() return pool:poll() end)
            assert(not ok2, "polling a drained pool should raise")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_await_reraises_a_task_error() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function() error("boom") end)
            local ok, err = pcall(function() return pool:await() end)
            assert(not ok, "expected the await to fail")
            assert(string.find(tostring(err), "boom") ~= nil,
                "expected the task's message, got " .. tostring(err))
            assert(pool:done() == true, "a raised result is still collected")
        "#,
        )
        .expect("a collected error leaves the drain nothing to report");
    }

    #[test]
    fn pool_failure_survives_one_bad_task_in_a_sweep() {
        eval(
            r#"
            local pool = task.pool(3)
            for i = 1, 6 do
                pool:spawn(function()
                    if i % 2 == 0 then error("bad " .. i) end
                    return i
                end)
            end
            local good, bad = 0, 0
            while not pool:done() do
                local ok = pcall(function() return pool:await() end)
                if ok then good = good + 1 else bad = bad + 1 end
            end
            assert(good == 3 and bad == 3, "expected 3/3, got " .. good .. "/" .. bad)
        "#,
        )
        .expect("every failure was collected, so the drain stays quiet");
    }

    #[test]
    fn uncollected_pool_failure_fails_the_run() {
        let err = eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function() error("unseen") end)
        "#,
        )
        .expect_err("expected the drain to report the failure");
        assert!(
            err.to_string().contains("unseen"),
            "expected the task's message, got {err}"
        );
    }

    #[test]
    fn pool_drain_completes_uncollected_tasks() {
        eval(
            r#"
            _G.ran = 0
            local pool = task.pool(2)
            for i = 1, 4 do
                pool:spawn(function() task.wait(0.05) _G.ran = _G.ran + 1 end)
            end
            assert(_G.ran == 0, "nothing should have finished yet")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_cancel_abandons_the_sweep_without_failing_the_run() {
        let elapsed = timed(|| {
            eval(
                r#"
                local pool = task.pool(2)
                for i = 1, 6 do
                    pool:spawn(function() task.wait(30) error("never seen") end)
                end
                local n = pool:cancel()
                assert(n > 0, "expected cancel to report the tasks it stopped")
                assert(pool:done() == true, "a cancelled pool is drained")
            "#,
            )
            .expect("a cancelled pool must not fail the run");
        });
        assert!(
            elapsed < Duration::from_secs(1),
            "drain waited for cancelled pool tasks, took {elapsed:?}"
        );
    }

    #[test]
    fn pool_rejects_awaiting_from_inside_pooled_work() {
        eval(
            r#"
            local pool = task.pool(2)
            local inner = task.pool(2)
            inner:spawn(function() return "x" end)
            pool:spawn(function()
                local ok, err = pcall(function() return inner:await() end)
                assert(not ok, "awaiting any pool from pooled work should raise")
                assert(string.find(tostring(err), "pooled task") ~= nil,
                    "expected a reentrancy error, got " .. tostring(err))
                local ok2 = pcall(function() return inner:poll() end)
                assert(not ok2, "poll should refuse too")
                return true
            end)
            assert(pool:await() == true)
            inner:cancel()
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_permits_are_released_by_a_failing_task() {
        eval(
            r#"
            local pool = task.pool(1)
            for i = 1, 3 do
                pool:spawn(function() error("boom " .. i) end)
            end
            local seen = 0
            while not pool:done() do
                pcall(function() return pool:await() end)
                seen = seen + 1
            end
            assert(seen == 3, "expected all three to run, got " .. seen)
        "#,
        )
        .expect("every failure was collected");
    }

    #[test]
    fn pool_task_may_spawn_ordinary_tasks() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function()
                local h = task.spawn(function() task.wait(0.05) return 7 end)
                return task.await(h) + 1
            end)
            assert(pool:await() == 8, "expected nested task.spawn to compose")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_rejects_a_bad_concurrency() {
        for bad in ["0", "-1"] {
            assert!(
                eval(&format!("task.pool({bad})")).is_err(),
                "task.pool({bad}) should have been rejected"
            );
        }
    }

    #[test]
    fn pool_spawn_rejects_a_non_function() {
        assert!(eval("task.pool(1):spawn(42)").is_err());
        assert!(eval("task.pool(1):spawn()").is_err());
    }

    #[test]
    fn spawn_rejects_a_non_function() {
        assert!(eval("task.spawn(42)").is_err());
        assert!(eval("task.spawn()").is_err());
    }

    #[test]
    fn await_and_poll_reject_a_non_handle() {
        assert!(eval("task.await(42)").is_err());
        assert!(eval("task.poll('nope')").is_err());
        assert!(eval("task.cancel({})").is_err());
    }

    #[test]
    fn an_unawaited_failure_that_settled_early_still_fails_the_run() {
        let err = eval(
            r#"
            task.spawn(function() error("boom") end)
            task.wait(0.05)
        "#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("boom"), "{err}");
    }

    #[test]
    fn pool_cancel_wakes_a_parked_await() {
        eval(
            r#"
            local pool = task.pool(1)
            pool:spawn(function() task.wait(10) return 1 end)
            local waiter = task.spawn(function()
                local ok, err = pcall(function() return pool:await() end)
                return ok, tostring(err)
            end)
            task.wait(0.05)
            assert(pool:cancel() == 1)
            local ok, err = task.await(waiter)
            assert(ok == false and err:find("drained"), err)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn pool_cancel_claims_an_already_failed_task() {
        eval(
            r#"
            local pool = task.pool(2)
            pool:spawn(function() error("late") end)
            task.wait(0.05)
            pool:cancel()
        "#,
        )
        .unwrap();
    }

    #[test]
    fn durations_use_the_one_delta_grammar_and_never_panic() {
        for bad in ["1e20", "math.huge", "-1", "'-5s'", "'1month'", "'P1D'"] {
            assert!(
                eval(&format!("task.wait({bad})")).is_err(),
                "task.wait({bad})"
            );
        }
        eval("task.wait('10ms') task.wait(0)").unwrap();
    }

    #[test]
    fn pool_rejects_huge_and_fractional_concurrency() {
        for bad in ["1e19", "2.5", "'2'"] {
            assert!(eval(&format!("task.pool({bad})")).is_err(), "{bad}");
        }
        eval("task.pool(2.0)").unwrap();
    }

    #[test]
    fn status_reports_the_task_state() {
        eval(
            r#"
            local ok = task.spawn(function() return 1 end)
            local bad = task.spawn(function() error("x") end)
            local slow = task.spawn(function() task.wait(10) end)
            assert(task.status(slow) == "pending")
            pcall(task.await, bad)
            task.await(ok)
            assert(task.status(ok) == "done" and task.status(bad) == "failed")
            task.cancel(slow)
            assert(task.status(slow) == "cancelled")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn await_rejects_an_empty_list_and_a_hole() {
        assert!(eval("task.await({})").is_err());
        assert!(eval("task.await()").is_err());

        assert!(eval("local h = task.spawn(function() end) task.await({h, nil, h})").is_err());
    }

    #[test]
    fn a_batch_error_names_the_failing_handle() {
        let err = eval(
            r#"
            local a = task.spawn(function() return 1 end)
            local b = task.spawn(function() error("nope") end)
            task.await(a, b)
        "#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("handle 2") && err.contains("nope"), "{err}");
    }

    #[test]
    fn nested_spawn_inside_a_pooled_task_cannot_await_a_pool() {
        eval(
            r#"
            local pool = task.pool(1)
            pool:spawn(function()
                local inner = task.spawn(function() return pcall(function() return pool:poll() end) end)
                return (task.await(inner))
            end)
            assert(pool:await() == false)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn a_pool_has_a_readable_concurrency_and_tostring() {
        eval(
            r#"
            local p = task.pool(3)
            assert(p:concurrency() == 3)
            assert(tostring(p):find("task.pool%(3%)"))
        "#,
        )
        .unwrap();
    }
}
