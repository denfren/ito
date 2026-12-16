use crate::scripting::args::{LuaExt, Methods};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use mlua::{
    Lua, MetaMethod, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc, oneshot};

enum SendErr {
    Full,
    Closed,
}

enum RecvErr {
    Empty,
    Closed,
}

enum Tx {
    Mpsc(mpsc::Sender<Value>),
    One(oneshot::Sender<Value>),
}

struct Sender {
    tx: RefCell<Option<Tx>>,

    label: String,

    oneshot: bool,
}

impl Sender {
    fn checkout(&self) -> Result<Tx, SendErr> {
        let mut slot = self.tx.borrow_mut();
        match slot.take() {
            None => Err(SendErr::Closed),
            Some(Tx::Mpsc(t)) => {
                let copy = t.clone();
                *slot = Some(Tx::Mpsc(t));
                Ok(Tx::Mpsc(copy))
            }
            Some(one @ Tx::One(_)) => Ok(one),
        }
    }

    async fn send(&self, v: Value) -> Result<(), SendErr> {
        match self.checkout()? {
            Tx::Mpsc(t) => t.send(v).await.map_err(|_| SendErr::Closed),
            Tx::One(t) => t.send(v).map_err(|_| SendErr::Closed),
        }
    }

    fn try_send(&self, v: Value) -> Result<(), SendErr> {
        match self.checkout()? {
            Tx::Mpsc(t) => t.try_send(v).map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => SendErr::Full,
                mpsc::error::TrySendError::Closed(_) => SendErr::Closed,
            }),

            Tx::One(t) => t.send(v).map_err(|_| SendErr::Closed),
        }
    }

    fn is_closed(&self) -> bool {
        match self.tx.borrow().as_ref() {
            None => true,
            Some(Tx::Mpsc(t)) => t.is_closed(),
            Some(Tx::One(t)) => t.is_closed(),
        }
    }
}

enum Rx {
    Mpsc(Mutex<mpsc::Receiver<Value>>),

    One(Mutex<Option<oneshot::Receiver<Value>>>),
}

struct Receiver {
    rx: Rx,
    label: String,

    closed: Cell<bool>,

    wake: Notify,
}

impl Receiver {
    async fn recv(&self) -> Option<Value> {
        match &self.rx {
            Rx::Mpsc(m) => {
                let mut rx = m.lock().await;
                if self.closed.get() {
                    rx.close();
                }

                tokio::select! {
                    v = rx.recv() => v,
                    _ = self.wake.notified() => {

                        rx.close();
                        rx.recv().await
                    }
                }
            }
            Rx::One(o) => {
                let mut slot = o.lock().await;
                let rx = slot.as_mut()?;
                if self.closed.get() {
                    rx.close();
                }
                let got = tokio::select! {
                    r = &mut *rx => r.ok(),
                    _ = self.wake.notified() => {
                        rx.close();
                        (&mut *rx).await.ok()
                    }
                };

                *slot = None;
                got
            }
        }
    }

    fn try_recv(&self) -> Result<Value, RecvErr> {
        match &self.rx {
            Rx::Mpsc(m) => {
                let Ok(mut rx) = m.try_lock() else {
                    return Err(RecvErr::Empty);
                };
                rx.try_recv().map_err(|e| match e {
                    mpsc::error::TryRecvError::Empty => RecvErr::Empty,
                    mpsc::error::TryRecvError::Disconnected => RecvErr::Closed,
                })
            }
            Rx::One(o) => {
                let Ok(mut slot) = o.try_lock() else {
                    return Err(RecvErr::Empty);
                };
                let Some(rx) = slot.as_mut() else {
                    return Err(RecvErr::Closed);
                };
                match rx.try_recv() {
                    Ok(v) => {
                        *slot = None;
                        Ok(v)
                    }
                    Err(oneshot::error::TryRecvError::Empty) => Err(RecvErr::Empty),
                    Err(oneshot::error::TryRecvError::Closed) => {
                        *slot = None;
                        Err(RecvErr::Closed)
                    }
                }
            }
        }
    }

    fn close(&self) {
        self.closed.set(true);
        self.wake.notify_waiters();

        match &self.rx {
            Rx::Mpsc(m) => {
                if let Ok(mut rx) = m.try_lock() {
                    rx.close();
                }
            }
            Rx::One(o) => {
                if let Ok(mut slot) = o.try_lock()
                    && let Some(rx) = slot.as_mut()
                {
                    rx.close();
                }
            }
        }
    }
}

struct SenderHandle(Rc<Sender>);
struct ReceiverHandle(Rc<Receiver>);

fn str_value(lua: &Lua, s: &str) -> LuaResult<Value> {
    Ok(Value::String(lua.create_string(s)?))
}

fn check_sendable(v: &Value) -> LuaResult<()> {
    if v.is_nil() {
        return Err(mlua::Error::runtime(
            "chan: cannot send nil (a closed `recv` answers nil); send `null` or `false` instead",
        ));
    }
    Ok(())
}

impl UserData for SenderHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "chan.sender");
        methods.add_async_method("send", |_, this, v: Value| {
            let tx = Rc::clone(&this.0);
            async move {
                check_sendable(&v)?;
                Ok(tx.send(v).await.is_ok())
            }
        });

        methods.add_method("try_send", |lua, this, v: Value| {
            check_sendable(&v)?;
            Ok(match this.0.try_send(v) {
                Ok(()) => MultiValue::from_iter([Value::Boolean(true)]),
                Err(SendErr::Full) => {
                    MultiValue::from_iter([Value::Boolean(false), str_value(lua, "full")?])
                }
                Err(SendErr::Closed) => {
                    MultiValue::from_iter([Value::Boolean(false), str_value(lua, "closed")?])
                }
            })
        });

        methods.add_method("clone", |_, this, ()| {
            if this.0.oneshot {
                return Err(mlua::Error::runtime(
                    "chan: a oneshot sender cannot be cloned (it carries exactly one value)",
                ));
            }
            let copy = match this.0.tx.borrow().as_ref() {
                Some(Tx::Mpsc(t)) => Some(Tx::Mpsc(t.clone())),
                _ => None,
            };

            Ok(SenderHandle(Rc::new(Sender {
                tx: RefCell::new(copy),
                label: this.0.label.clone(),
                oneshot: false,
            })))
        });

        methods.add_method("close", |_, this, ()| {
            drop(this.0.tx.borrow_mut().take());
            Ok(())
        });
        methods.add_method("is_closed", |_, this, ()| Ok(this.0.is_closed()));

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("chan.sender({})", this.0.label))
        });
    }
}

impl UserData for ReceiverHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "chan.receiver");
        methods.add_async_method("recv", |_, this, ()| {
            let rx = Rc::clone(&this.0);
            async move { Ok(rx.recv().await.unwrap_or(Value::Nil)) }
        });

        methods.add_method("try_recv", |lua, this, ()| {
            Ok(match this.0.try_recv() {
                Ok(v) => MultiValue::from_iter([v]),
                Err(RecvErr::Empty) => {
                    MultiValue::from_iter([Value::Nil, str_value(lua, "empty")?])
                }
                Err(RecvErr::Closed) => {
                    MultiValue::from_iter([Value::Nil, str_value(lua, "closed")?])
                }
            })
        });

        methods.add_method("close", |_, this, ()| {
            this.0.close();
            Ok(())
        });

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("chan.receiver({})", this.0.label))
        });
    }
}

fn ends(tx: Tx, rx: Rx, label: String, oneshot: bool) -> (SenderHandle, ReceiverHandle) {
    (
        SenderHandle(Rc::new(Sender {
            tx: RefCell::new(Some(tx)),
            label: label.clone(),
            oneshot,
        })),
        ReceiverHandle(Rc::new(Receiver {
            rx,
            label,
            closed: Cell::new(false),
            wake: Notify::new(),
        })),
    )
}

fn module(lua: &Lua) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    exports.raw_set(
        "mpsc",
        lua.function("chan.mpsc", |_, capacity: Option<i64>| {
            let (cap, label) = match capacity {
                None => (Semaphore::MAX_PERMITS, "mpsc".to_string()),
                Some(n) if n >= 1 && (n as u128) <= Semaphore::MAX_PERMITS as u128 => {
                    (n as usize, format!("mpsc({n})"))
                }
                Some(n) => {
                    return Err(mlua::Error::runtime(format!(
                        "chan.mpsc: capacity must be a positive integer (or nil for unbounded), got {n}"
                    )));
                }
            };

            let (tx, rx) = mpsc::channel(cap);
            Ok(ends(Tx::Mpsc(tx), Rx::Mpsc(Mutex::new(rx)), label, false))
        })?,
    )?;

    exports.raw_set(
        "oneshot",
        lua.function("chan.oneshot", |_, ()| {
            let (tx, rx) = oneshot::channel();
            Ok(ends(
                Tx::One(tx),
                Rx::One(Mutex::new(Some(rx))),
                "oneshot".to_string(),
                true,
            ))
        })?,
    )?;

    Ok(exports)
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    lua.globals().raw_set("chan", module(lua)?)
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
            let tasks = crate::scripting::task::register(&lua)?;
            register(&lua)?;
            lua.load(script).exec_async().await?;
            tasks.drain().await
        })
    }

    #[test]
    fn producer_consumer_until_close() {
        eval(
            r#"
            local tx, rx = chan.mpsc(2)
            task.spawn(function()
                for i = 1, 5 do assert(tx:send(i)) end
                tx:close()
            end)
            local got = {}
            while true do
                local v = rx:recv()
                if v == nil then break end
                table.insert(got, v)
            end
            assert(table.concat(got, ",") == "1,2,3,4,5")
            "#,
        )
        .unwrap();
    }

    #[test]
    fn try_send_reports_full_and_try_recv_reports_empty() {
        eval(
            r#"
            local tx, rx = chan.mpsc(1)
            local v, why = rx:try_recv()
            assert(v == nil and why == "empty")
            assert(tx:try_send("a") == true)
            local ok, why2 = tx:try_send("b")
            assert(ok == false and why2 == "full")
            assert(rx:try_recv() == "a")
            tx:close()
            local v3, why3 = rx:try_recv()
            assert(v3 == nil and why3 == "closed")
            local ok4, why4 = tx:try_send("c")
            assert(ok4 == false and why4 == "closed")
            "#,
        )
        .unwrap();
    }

    #[test]
    fn closed_never_raises() {
        eval(
            r#"
            local tx, rx = chan.mpsc()
            rx:close()
            assert(tx:send(1) == false)
            assert(tx:is_closed())
            assert(select(2, tx:try_send(1)) == "closed")

            local tx2, rx2 = chan.mpsc()
            tx2:close()
            tx2:close() -- idempotent
            assert(tx2:send(1) == false)
            assert(rx2:recv() == nil)
            assert(select(2, rx2:try_recv()) == "closed")
            "#,
        )
        .unwrap();
    }

    #[test]
    fn stream_ends_when_the_last_clone_closes() {
        eval(
            r#"
            local tx, rx = chan.mpsc()
            local tx2 = tx:clone()
            tx:send("a"); tx2:send("b")
            tx:close()
            assert(not tx2:is_closed())
            assert(rx:recv() == "a" and rx:recv() == "b")
            local v, why = rx:try_recv()
            assert(v == nil and why == "empty") -- tx2 still open
            tx2:close()
            assert(rx:recv() == nil)
            assert(tx:clone():is_closed())
            "#,
        )
        .unwrap();
    }

    #[test]
    fn close_receiver_keeps_buffered_values_and_stops_senders() {
        eval(
            r#"
            local tx, rx = chan.mpsc(4)
            tx:send(1); tx:send(2)
            rx:close()
            assert(tx:send(3) == false)
            assert(rx:recv() == 1 and rx:recv() == 2)
            assert(rx:recv() == nil)
            "#,
        )
        .unwrap();
    }

    #[test]
    fn close_receiver_wakes_a_parked_receiver() {
        eval(
            r#"
            local tx, rx = chan.mpsc()
            local t = task.spawn(function() return rx:recv() end)
            task.wait(0.05)
            rx:close()
            assert(task.await(t) == nil)
            "#,
        )
        .unwrap();
    }

    #[test]
    fn close_receiver_wakes_a_blocked_sender() {
        eval(
            r#"
            local tx, rx = chan.mpsc(1)
            tx:send("fill")
            local t = task.spawn(function() return tx:send("blocked") end)
            task.wait(0.05)
            rx:close()
            assert(task.await(t) == false)
            "#,
        )
        .unwrap();
    }

    #[test]
    fn oneshot_delivers_once() {
        eval(
            r#"
            local tx, rx = chan.oneshot()
            local t = task.spawn(function() return rx:recv() end)
            task.wait(0.02)
            assert(tx:send({ answer = 42 }) == true)
            assert(task.await(t).answer == 42)
            assert(tx:send(2) == false)
            assert(rx:recv() == nil)
            assert(not pcall(function() return tx:clone() end))
            "#,
        )
        .unwrap();
    }

    #[test]
    fn oneshot_closing() {
        eval(
            r#"
            local tx, rx = chan.oneshot()
            tx:close()
            assert(rx:recv() == nil)

            local tx2, rx2 = chan.oneshot()
            rx2:close()
            assert(tx2:send(1) == false)

            local tx3, rx3 = chan.oneshot()
            local t = task.spawn(function() return rx3:recv() end)
            task.wait(0.02)
            rx3:close()
            assert(task.await(t) == nil)

            local tx4, rx4 = chan.oneshot()
            local v, why = rx4:try_recv()
            assert(v == nil and why == "empty")
            tx4:send("x")
            assert(rx4:try_recv() == "x")
            assert(select(2, rx4:try_recv()) == "closed")
            "#,
        )
        .unwrap();
    }

    #[test]
    fn rejects_nil_and_bad_capacity() {
        eval(
            r#"
            local tx, rx = chan.mpsc()
            assert(not pcall(function() tx:send(nil) end))
            assert(not pcall(function() tx:try_send() end))
            assert(tx:send(false) == true and rx:recv() == false)
            assert(not pcall(chan.mpsc, 0))
            assert(not pcall(chan.mpsc, -3))
            local a, b = chan.mpsc(8)
            assert(tostring(a) == "chan.sender(mpsc(8))")
            assert(tostring(b) == "chan.receiver(mpsc(8))")
            assert(tostring((chan.oneshot())) == "chan.sender(oneshot)")
            "#,
        )
        .unwrap();
    }

    #[test]
    fn several_receivers_share_one_queue() {
        eval(
            r#"
            local tx, rx = chan.mpsc()
            local workers = {}
            for _ = 1, 3 do
                table.insert(workers, task.spawn(function()
                    local n = 0
                    while rx:recv() ~= nil do n += 1 end
                    return n
                end))
            end
            for i = 1, 30 do tx:send(i) end
            tx:close()
            local total = 0
            for _, n in { task.await(workers) } do total += n end
            assert(total == 30, total)
            "#,
        )
        .unwrap();
    }
}
