use crate::scripting::args::LuaExt;
#[cfg(not(test))]
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use mlua::{Lua, Value};

pub const SIGPIPE_EXIT: i32 = 141;

static PIPE_BROKEN: AtomicBool = AtomicBool::new(false);

pub fn pipe_broken() -> bool {
    PIPE_BROKEN.load(Ordering::Relaxed)
}

pub fn reset() {
    PIPE_BROKEN.store(false, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Out {
    Stdout,
    Stderr,
}

pub(crate) fn emit(stream: Out, bytes: &[u8]) -> mlua::Result<()> {
    let r = super::ui::progress::suspended(is_terminal(stream), || write(stream, bytes));
    match r {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            PIPE_BROKEN.store(true, Ordering::Relaxed);
            Err(super::cli::exit_error(SIGPIPE_EXIT))
        }
        r => r.map_err(mlua::Error::external),
    }
}

fn is_terminal(stream: Out) -> bool {
    use std::io::IsTerminal;
    match stream {
        Out::Stdout => std::io::stdout().is_terminal(),
        Out::Stderr => std::io::stderr().is_terminal(),
    }
}

pub(crate) fn write(stream: Out, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    {
        test_sink::write(stream, bytes);
        Ok(())
    }

    #[cfg(not(test))]
    {
        match stream {
            Out::Stdout => {
                let mut o = std::io::stdout().lock();
                o.write_all(bytes).and_then(|_| o.flush())
            }
            Out::Stderr => {
                let mut o = std::io::stderr().lock();
                o.write_all(bytes).and_then(|_| o.flush())
            }
        }
    }
}

#[cfg(test)]
pub(crate) struct Captured {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[cfg(test)]
pub(crate) fn capture<R>(f: impl FnOnce() -> R) -> (R, Captured) {
    test_sink::start();
    let guard = test_sink::Active;
    let result = f();
    let captured = test_sink::finish();
    drop(guard);
    (result, captured)
}

#[cfg(test)]
mod test_sink {
    use super::{Captured, Out};
    use std::cell::RefCell;

    thread_local! {
        static SINK: RefCell<Option<Captured>> = const { RefCell::new(None) };
    }

    pub(super) struct Active;

    impl Drop for Active {
        fn drop(&mut self) {
            SINK.with(|s| *s.borrow_mut() = None);
        }
    }

    pub(super) fn start() {
        SINK.with(|s| {
            assert!(s.borrow().is_none(), "output capture is not re-entrant");
            *s.borrow_mut() = Some(Captured {
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        });
    }

    pub(super) fn finish() -> Captured {
        SINK.with(|s| s.borrow_mut().take()).unwrap_or(Captured {
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    pub(super) fn write(stream: Out, bytes: &[u8]) {
        SINK.with(|s| {
            if let Some(captured) = s.borrow_mut().as_mut() {
                match stream {
                    Out::Stdout => captured.stdout.extend_from_slice(bytes),
                    Out::Stderr => captured.stderr.extend_from_slice(bytes),
                }
            }
        });
    }
}

pub(crate) fn tostring_bytes(tostring: &mlua::Function, v: Value) -> mlua::Result<Vec<u8>> {
    let s: mlua::LuaString = tostring.call(v)?;
    Ok(s.as_bytes().to_vec())
}

pub fn register(lua: &Lua, enabled: bool) -> mlua::Result<()> {
    let tostring: mlua::Function = lua.globals().get("tostring")?;
    let print = lua.function("print", move |_, args: mlua::Variadic<Value>| {
        if !enabled {
            return Ok(());
        }
        let mut out = Vec::new();
        for (i, v) in args.into_iter().enumerate() {
            if i > 0 {
                out.push(b'\t');
            }
            out.extend(tostring_bytes(&tostring, v)?);
        }
        out.push(b'\n');
        emit(Out::Stdout, &out)
    })?;
    lua.globals().set("print", print)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_is_callable_and_honours_tostring() {
        let lua = Lua::new();
        register(&lua, true).unwrap();
        let ((), out) = capture(|| {
            lua.load(
                r#"print("a", 1, true, nil)
                   print(setmetatable({}, {__tostring = function() return "x" end}))"#,
            )
            .exec()
            .unwrap();
        });
        assert_eq!(out.stdout, b"a\t1\ttrue\tnil\nx\n");
        assert!(out.stderr.is_empty());
    }

    #[test]
    fn disabled_print_is_a_silent_no_op() {
        let lua = Lua::new();
        register(&lua, false).unwrap();

        lua.load("print(setmetatable({}, {__tostring = function() error('boom') end}))")
            .exec()
            .unwrap();
    }

    #[test]
    fn a_failing_tostring_raises() {
        let lua = Lua::new();
        register(&lua, true).unwrap();
        let r = lua
            .load("print(setmetatable({}, {__tostring = function() error('boom') end}))")
            .exec();
        assert!(r.is_err());
    }
}
