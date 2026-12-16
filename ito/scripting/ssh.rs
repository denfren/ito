use crate::scripting::argcheck::error_chain as chain;
use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::proc::{self, Captured, IgnoreInterrupts, join_in_place};
use crate::scripting::redirect::{self, Reader, Redirect, Stdin};
use mlua::{
    AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value, Variadic,
};
use openssh::{KnownHosts, Session, Stdio};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

fn sh_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn utf8(s: std::ffi::OsString) -> LuaResult<String> {
    s.into_string()
        .map_err(|_| mlua::Error::runtime("ssh commands must be valid UTF-8"))
}

struct Connection {
    host: String,
    session: Mutex<Option<Arc<Session>>>,
}

#[derive(Clone)]
struct RemoteCommandState {
    program: String,
    args: Vec<String>,
    stdin: Option<Stdin>,
    stdout: Option<Redirect>,
    stderr: Option<Redirect>,
}

struct RemoteCommand {
    host: String,
    session: Arc<Session>,
    state: Arc<Mutex<RemoteCommandState>>,
}

fn to_stdio(redirect: &Redirect) -> LuaResult<Stdio> {
    proc::redirect_to_stdio(redirect, Stdio::null, Stdio::piped, |target| {
        Ok(match target.dup()? {
            Some(fd) => Stdio::from(std::fs::File::from(fd)),
            None => Stdio::inherit(),
        })
    })
}

impl Connection {
    async fn connect(host: String, tofu: bool) -> LuaResult<Self> {
        let check = if tofu {
            KnownHosts::Add
        } else {
            KnownHosts::Strict
        };
        let session = Session::connect(&host, check).await.map_err(|e| {
            mlua::Error::runtime(format!("failed to connect to '{host}': {}", chain(&e)))
        })?;

        Ok(Self {
            host,
            session: Mutex::new(Some(Arc::new(session))),
        })
    }

    fn session(&self) -> LuaResult<Arc<Session>> {
        self.session
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| mlua::Error::runtime("this ssh session has been closed"))
    }
}

impl UserData for Connection {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "conn");
        methods.add_method("host", |_, this, ()| Ok(this.host.clone()));

        methods.add_async_method("check", |_, this, ()| async move {
            let session = this.session()?;
            match session.check().await {
                Ok(()) => Ok((true, None)),
                Err(e) => Ok((false, Some(chain(&e)))),
            }
        });

        methods.add_async_method("close", |_, this, ()| async move {
            let taken = this.session.lock().unwrap().take();
            let Some(session) = taken else {
                return Ok(());
            };
            match Arc::try_unwrap(session) {
                Ok(session) => session.close().await.map_err(|e| {
                    mlua::Error::runtime(format!(
                        "failed to close the session to '{}': {}",
                        this.host,
                        chain(&e)
                    ))
                }),
                Err(session) => {
                    *this.session.lock().unwrap() = Some(session);
                    Err(mlua::Error::runtime(
                        "cannot close: a command or child on this session is still alive",
                    ))
                }
            }
        });

        methods.add_method("command", |_, this, spec: Value| {
            let (program, args) = proc::parse_command_spec(spec)?;
            Ok(RemoteCommand {
                host: this.host.clone(),
                session: this.session()?,
                state: Arc::new(Mutex::new(RemoteCommandState {
                    program: utf8(program)?,
                    args: args.into_iter().map(utf8).collect::<LuaResult<_>>()?,
                    stdin: None,
                    stdout: None,
                    stderr: None,
                })),
            })
        });
    }
}

type Exit = Result<ExitStatus, openssh::Error>;

impl RemoteCommand {
    async fn spawn(&self) -> LuaResult<RemoteChild> {
        let state = self.state.lock().unwrap().clone();
        let stdout = state.stdout.clone().unwrap_or(Redirect::Null);
        let stderr = state.stderr.clone().unwrap_or(Redirect::Null);

        if let Some(path) = redirect::conflicting_files(&stdout, &stderr) {
            return Err(mlua::Error::runtime(format!(
                "stdout and stderr both target '{}' via separate handles, which \
                 would give each its own write offset and corrupt the file; reuse \
                 one proc.file() handle to merge them",
                path.display()
            )));
        }

        let captured = Captured::of(&stdout, &stderr);
        let merged = redirect::merged_capture(&stdout, &stderr).is_some();

        let mut cmd = Arc::clone(&self.session).arc_command(state.program.clone());
        cmd.args(&state.args);

        let mut input = None;
        match state.stdin.clone().unwrap_or(Stdin::Null) {
            Stdin::Null => cmd.stdin(Stdio::null()),
            Stdin::Inherit => cmd.stdin(Stdio::inherit()),
            file @ Stdin::File(_) => {
                cmd.stdin(Stdio::from(file.open_file()?.expect("a file source")))
            }
            Stdin::Bytes(bytes) => {
                input = Some(bytes);
                cmd.stdin(Stdio::piped())
            }
        };

        let mut merged_reader = None;
        if merged {
            let (out, err, reader) = redirect::merged_pipe()?;
            cmd.stdout(Stdio::from(out));
            cmd.stderr(Stdio::from(err));
            merged_reader = Some(reader);
        } else {
            cmd.stdout(to_stdio(&stdout)?);
            cmd.stderr(to_stdio(&stderr)?);
        }

        let mut child = cmd.spawn().await.map_err(|e| {
            mlua::Error::runtime(format!(
                "failed to run '{}' on '{}': {}",
                state.program,
                self.host,
                chain(&e)
            ))
        })?;
        drop(cmd);

        if let (Some(bytes), Some(pipe)) = (input, child.stdin().take()) {
            redirect::feed(pipe, bytes);
        }

        let readers = match merged_reader {
            Some(reader) => (Some(reader), None),
            None => (
                child.stdout().take().map(redirect::read_to_end),
                child.stderr().take().map(redirect::read_to_end),
            ),
        };

        let status = tokio::task::spawn_local(async move { child.wait().await });

        Ok(RemoteChild {
            host: self.host.clone(),
            program: state.program,
            status: Some(status),
            readers,
            captured,
        })
    }

    async fn interactive(&self, lua: &Lua) -> LuaResult<Table> {
        use std::io::Write;
        let state = self.state.lock().unwrap().clone();
        if state.stdin.is_some() || state.stdout.is_some() || state.stderr.is_some() {
            return Err(mlua::Error::runtime(
                ":interactive() attaches the remote pty to this terminal as-is; \
                 it does not support :stdin()/:stdout()/:stderr()",
            ));
        }
        let words: Vec<String> = std::iter::once(&state.program)
            .chain(&state.args)
            .map(|w| sh_quote(w))
            .collect();

        let _guard = IgnoreInterrupts::new();
        let _ = std::io::stdout().flush();
        let mut cmd = tokio::process::Command::new("ssh");
        cmd.arg("-S")
            .arg(self.session.control_socket())
            .arg("-tt")
            .arg(&self.host)
            .arg(words.join(" "))
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true);

        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| {
            mlua::Error::runtime(format!("failed to run ssh for '{}': {e}", self.host))
        })?;
        let status = child.wait().await.map_err(|e| {
            mlua::Error::runtime(format!("failed waiting for ssh to '{}': {e}", self.host))
        })?;
        let none = Captured::of(&Redirect::Null, &Redirect::Null);
        proc::result_table(lua, &none, status, &[], &[])
    }
}

fn unsupported<M: UserDataMethods<RemoteCommand>>(
    methods: &mut Methods<'_, M>,
    name: &'static str,
    why: &'static str,
) {
    methods.add_method(name, move |_, _, _: Variadic<Value>| {
        Err::<(), _>(mlua::Error::runtime(format!(
            "ssh commands have no {name}(): {why}"
        )))
    });
}

impl UserData for RemoteCommand {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "cmd");
        proc::add_stream_methods(methods);

        methods.add_async_method("spawn", |_, this, ()| async move { this.spawn().await });

        methods.add_async_method("run", |lua, this, ()| async move {
            let mut child = this.spawn().await?;
            let (mut status, mut readers) = child.take_pieces()?;
            child.finish(&lua, &mut status, &mut readers).await
        });

        methods.add_async_method("interactive", |lua, this, ()| async move {
            this.interactive(&lua).await
        });

        const ENV_WHY: &str = "sshd controls the remote environment. Use an explicit remote \
             shell, e.g. :command({\"sh\", \"-c\", \"VAR=1 exec cmd\"})";
        for name in ["env", "envs", "env_remove", "env_clear"] {
            unsupported(methods, name, ENV_WHY);
        }
        unsupported(
            methods,
            "current_dir",
            "use an explicit remote shell, e.g. :command({\"sh\", \"-c\", \"cd /path && exec cmd\"})",
        );
        unsupported(
            methods,
            "exec",
            "there is no remote process image to replace; use :run() or :interactive()",
        );
    }
}

struct RemoteChild {
    host: String,
    program: String,

    status: Option<JoinHandle<Exit>>,
    readers: proc::Readers,
    captured: Captured,
}

impl RemoteChild {
    #[allow(clippy::type_complexity)]
    fn take_pieces(
        &mut self,
    ) -> LuaResult<(Option<JoinHandle<Exit>>, (Option<Reader>, Option<Reader>))> {
        let status = self
            .status
            .take()
            .ok_or_else(|| mlua::Error::runtime("this remote child has already been waited for"))?;
        Ok((Some(status), (self.readers.0.take(), self.readers.1.take())))
    }

    async fn finish(
        &self,
        lua: &Lua,
        status: &mut Option<JoinHandle<Exit>>,
        readers: &mut (Option<Reader>, Option<Reader>),
    ) -> LuaResult<Table> {
        let out = join_in_place(&mut readers.0, "stdout").await?;
        let err = join_in_place(&mut readers.1, "stderr").await?;

        let exit = status
            .as_mut()
            .expect("armed guard holds a status")
            .await
            .map_err(|e| mlua::Error::runtime(format!("wait task failed: {e}")))?;
        *status = None;
        let exit = match exit {
            Ok(st) => st,

            Err(openssh::Error::RemoteProcessTerminated) => ExitStatus::from_raw(255 << 8),
            Err(openssh::Error::Remote(_)) => ExitStatus::from_raw(127 << 8),
            Err(e) => {
                return Err(mlua::Error::runtime(format!(
                    "failed waiting for '{}' on '{}': {}",
                    self.program,
                    self.host,
                    chain(&e)
                )));
            }
        };
        proc::result_table(lua, &self.captured, exit, &out, &err)
    }
}

impl proc::Restore for RemoteChild {
    type Piece = JoinHandle<Exit>;
    fn restore(&mut self, piece: Self::Piece, readers: proc::Readers) {
        self.status = Some(piece);
        self.readers = readers;
    }
}

impl proc::StreamState for RemoteCommandState {
    fn add_args(&mut self, args: Vec<std::ffi::OsString>) -> LuaResult<()> {
        let args: Vec<String> = args.into_iter().map(utf8).collect::<LuaResult<_>>()?;
        self.args.extend(args);
        Ok(())
    }
    fn streams(&mut self) -> proc::Streams<'_> {
        proc::Streams {
            stdin: &mut self.stdin,
            stdout: &mut self.stdout,
            stderr: &mut self.stderr,
        }
    }
}

impl proc::StreamBuilder for RemoteCommand {
    type State = RemoteCommandState;
    fn state(&self) -> &Mutex<RemoteCommandState> {
        &self.state
    }
}

impl RemoteChild {
    async fn wait_via(lua: &Lua, ud: &AnyUserData) -> LuaResult<Table> {
        let (mut guard, child) = {
            let mut this = ud.borrow_mut::<Self>()?;
            let (status, readers) = this.take_pieces()?;
            let child = RemoteChild {
                host: this.host.clone(),
                program: this.program.clone(),
                status: None,
                readers: (None, None),
                captured: this.captured.clone(),
            };
            (
                proc::WaitGuard::<Self> {
                    ud,
                    piece: status,
                    readers,
                },
                child,
            )
        };
        child
            .finish(lua, &mut guard.piece, &mut guard.readers)
            .await
    }
}

impl UserData for RemoteChild {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "child");

        methods.add_async_function("wait", |lua, ud: AnyUserData| async move {
            Self::wait_via(&lua, &ud).await
        });

        methods.add_async_function("try_wait", |lua, ud: AnyUserData| async move {
            let running = {
                let this = ud.borrow::<Self>()?;
                this.status.as_ref().is_some_and(|h| !h.is_finished())
            };
            if running {
                return Ok(Value::Nil);
            }
            Ok(Value::Table(Self::wait_via(&lua, &ud).await?))
        });

        methods.add_method("kill", |_, _, ()| {
            Err::<(), _>(mlua::Error::runtime(
                "SSH cannot signal a remote process. Stop it from a second command \
                 (e.g. :command({\"pkill\", \"-f\", pattern})) or ask it to exit \
                 itself; abandoning a remote child leaves it running",
            ))
        });
        methods.add_method("signal", |_, _, _: Variadic<Value>| {
            Err::<(), _>(mlua::Error::runtime(
                "ssh children have no signal(): SSH cannot signal a remote process",
            ))
        });
        methods.add_method("id", |_, _, ()| {
            Err::<(), _>(mlua::Error::runtime(
                "ssh children have no id(): the process is remote, there is no local pid",
            ))
        });
    }
}

pub fn module(lua: &Lua) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    exports.raw_set(
        "connect",
        lua.async_function(
            "ssh.connect",
            |_, (host, opts): (String, Option<Table>)| async move {
                let opts = crate::scripting::opts::Opts::read(
                    "ssh.connect",
                    opts.map(mlua::Value::Table),
                    &[("tofu", crate::scripting::opts::Kind::Bool)],
                )?;
                let tofu = opts.bool("tofu").unwrap_or(false);
                Connection::connect(host, tofu).await
            },
        )?,
    )?;

    Ok(exports)
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    lua.globals().raw_set("ssh", module(lua)?)?;
    Ok(())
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
            lua.globals().set("proc", proc::module(&lua)?)?;
            register(&lua)?;
            lua.load(script).exec_async().await
        })
    }

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(sh_quote("ls"), "ls");
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("$(rm -rf /)"), "'$(rm -rf /)'");
    }

    #[test]
    fn error_chain_includes_sources() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "failed to connect")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let e = Outer(std::io::Error::other("host key verification failed"));
        assert_eq!(chain(&e), "failed to connect: host key verification failed");
    }

    #[test]
    fn non_utf8_commands_are_rejected() {
        use std::os::unix::ffi::OsStringExt;
        assert!(utf8(std::ffi::OsString::from_vec(vec![0xff])).is_err());
    }

    #[test]
    fn unreachable_host_raises_with_a_reason() {
        let err = eval(r#"ssh.connect("nonexistent.invalid")"#).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("failed to connect to 'nonexistent.invalid'"),
            "got: {msg}"
        );

        assert!(
            msg.len() > "failed to connect to 'nonexistent.invalid': ".len(),
            "got: {msg}"
        );
    }

    #[test]
    fn connect_options_must_be_a_table_of_the_right_shape() {
        assert!(eval(r#"ssh.connect("h", { tofu = "yes" })"#).is_err());
        assert!(eval(r#"ssh.connect("h", 5)"#).is_err());
    }
}
