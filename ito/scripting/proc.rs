use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::redirect::{
    self, CaptureKind, InheritTarget, Reader, Redirect, Slot, Stdin, bind_alias, capture_to_value,
    conflicting_files, join_reader, merged_capture, read_to_end, redirect_from_value,
    stdin_from_value,
};
use mlua::{AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};
use std::ffi::{OsStr, OsString};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::process::Command;

fn named_signals() -> impl Iterator<Item = (&'static str, i32)> {
    [
        ("HUP", libc::SIGHUP),
        ("INT", libc::SIGINT),
        ("QUIT", libc::SIGQUIT),
        ("KILL", libc::SIGKILL),
        ("USR1", libc::SIGUSR1),
        ("USR2", libc::SIGUSR2),
        ("PIPE", libc::SIGPIPE),
        ("ALRM", libc::SIGALRM),
        ("TERM", libc::SIGTERM),
        ("CONT", libc::SIGCONT),
        ("STOP", libc::SIGSTOP),
        ("TSTP", libc::SIGTSTP),
        ("CHLD", libc::SIGCHLD),
        ("TTIN", libc::SIGTTIN),
        ("TTOU", libc::SIGTTOU),
        ("WINCH", libc::SIGWINCH),
    ]
    .into_iter()
}

fn signal_number(value: &Value) -> LuaResult<i32> {
    match value {
        Value::Integer(n) => signal_range(*n),

        Value::Number(n) if n.fract() == 0.0 => signal_range(*n as i64),
        Value::String(s) => {
            let raw = s.to_str()?.to_string();
            let bare = raw.to_ascii_uppercase();
            let bare = bare.strip_prefix("SIG").unwrap_or(&bare);
            named_signals()
                .find(|(name, _)| *name == bare)
                .map(|(_, n)| n)
                .ok_or_else(|| {
                    let mut names: Vec<String> =
                        named_signals().map(|(n, _)| format!("SIG{n}")).collect();
                    names.sort();
                    mlua::Error::runtime(format!(
                        "unknown signal '{raw}'; expected one of {}, or a number",
                        names.join(", ")
                    ))
                })
        }
        other => Err(mlua::Error::runtime(format!(
            "expected a signal name or number, got {}",
            other.type_name()
        ))),
    }
}

fn signal_range(n: i64) -> LuaResult<i32> {
    i32::try_from(n).map_err(|_| mlua::Error::runtime(format!("signal number {n} is out of range")))
}

fn signal_name(number: i32) -> Option<String> {
    named_signals()
        .find(|(_, n)| *n == number)
        .map(|(name, _)| format!("SIG{name}"))
}

pub(crate) fn set_signal_fields(result: &Table, signal: Option<i32>) -> LuaResult<()> {
    let Some(number) = signal else {
        return Ok(());
    };
    result.raw_set("signal", number)?;
    if let Some(name) = signal_name(number) {
        result.raw_set("signal_name", name)?;
    }
    Ok(())
}

fn install_signal_constants(exports: &Table) -> LuaResult<()> {
    for (name, number) in named_signals() {
        exports.raw_set(format!("SIG{name}"), number)?;
    }
    Ok(())
}

fn send_signal(pid: u32, signal: i32) -> std::io::Result<()> {
    let rc = unsafe { libc::kill(pid as libc::pid_t, signal) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn trappable(signal: i32) -> bool {
    signal != libc::SIGKILL && signal != libc::SIGSTOP
}

struct Trap {
    handler: mlua::Function,
}

#[derive(Default)]
struct Traps {
    handlers: std::collections::HashMap<i32, Trap>,
    workers: std::collections::HashSet<i32>,
}

fn spawn_trap_worker(
    traps: &std::rc::Rc<std::cell::RefCell<Traps>>,
    signal: i32,
    mut stream: tokio::signal::unix::Signal,
) {
    let traps = std::rc::Rc::clone(traps);
    tokio::task::spawn_local(async move {
        while stream.recv().await.is_some() {
            let handler = {
                let traps = traps.borrow();
                let Some(trap) = traps.handlers.get(&signal) else {
                    continue;
                };
                trap.handler.clone()
            };
            if let Err(e) = handler.call_async::<()>(signal).await {
                tracing::error!("proc.trap: handler for signal {signal} failed: {e}");
            }
        }
    });
}

#[derive(Clone)]
enum EnvOp {
    Set(OsString, OsString),
    Remove(OsString),
}

#[derive(Clone)]
struct CommandState {
    program: OsString,
    args: Vec<OsString>,
    env_ops: Vec<EnvOp>,
    env_clear: bool,
    current_dir: Option<PathBuf>,

    stdin: Option<Stdin>,
    stdout: Option<Redirect>,
    stderr: Option<Redirect>,
}

struct CommandBuilder {
    state: Arc<Mutex<CommandState>>,
}

impl CommandBuilder {
    fn new(program: OsString) -> Self {
        Self {
            state: Arc::new(Mutex::new(CommandState {
                program,
                args: Vec::new(),
                env_ops: Vec::new(),
                env_clear: false,
                current_dir: None,
                stdin: None,
                stdout: None,
                stderr: None,
            })),
        }
    }
}

fn to_stdio(redirect: &Redirect) -> LuaResult<Stdio> {
    redirect_to_stdio(redirect, Stdio::null, Stdio::piped, |target| {
        target.to_stdio()
    })
}

pub(crate) fn redirect_to_stdio<S: From<std::fs::File>>(
    redirect: &Redirect,
    null: fn() -> S,
    piped: fn() -> S,
    inherit: impl FnOnce(&InheritTarget) -> LuaResult<S>,
) -> LuaResult<S> {
    match redirect {
        Redirect::Null => Ok(null()),
        Redirect::Inherit(target) => inherit(target),
        Redirect::Capture { .. } => Ok(piped()),
        Redirect::File { path, file, append } => {
            Ok(S::from(redirect::open_shared_file(path, file, *append)?))
        }

        Redirect::AliasStdout | Redirect::AliasStderr => {
            Err(mlua::Error::runtime("internal: unresolved stream alias"))
        }
    }
}

pub(crate) fn parse_command_spec(spec: Value) -> LuaResult<(OsString, Vec<OsString>)> {
    match spec {
        Value::String(program) => Ok((redirect::os_string(&program), Vec::new())),
        Value::Table(list) => {
            let mut parts = Vec::new();
            for item in list.sequence_values::<mlua::LuaString>() {
                parts.push(redirect::os_string(&item?));
            }
            let mut parts = parts.into_iter();
            let program = parts.next().ok_or_else(|| {
                mlua::Error::runtime(
                    "command{} needs the program at index 1, but the list is empty",
                )
            })?;
            Ok((program, parts.collect()))
        }
        other => Err(mlua::Error::runtime(format!(
            "expected a program name or a list of {{program, args...}}, got {}",
            other.type_name()
        ))),
    }
}

pub(crate) struct Streams<'a> {
    pub stdin: &'a mut Option<Stdin>,
    pub stdout: &'a mut Option<Redirect>,
    pub stderr: &'a mut Option<Redirect>,
}

pub(crate) trait StreamState {
    fn add_args(&mut self, args: Vec<OsString>) -> LuaResult<()>;
    fn streams(&mut self) -> Streams<'_>;
}

pub(crate) trait StreamBuilder: UserData + 'static {
    type State: StreamState;
    fn state(&self) -> &Mutex<Self::State>;
}

pub(crate) fn add_stream_methods<T: StreamBuilder, M: UserDataMethods<T>>(
    methods: &mut Methods<'_, M>,
) {
    methods.add_function("arg", |_, (ud, arg): (AnyUserData, mlua::LuaString)| {
        let arg = redirect::os_string(&arg);
        ud.borrow::<T>()?
            .state()
            .lock()
            .unwrap()
            .add_args(vec![arg])?;
        Ok(ud)
    });

    methods.add_function(
        "args",
        |_, (ud, args): (AnyUserData, Vec<mlua::LuaString>)| {
            let args = args.iter().map(redirect::os_string).collect();
            ud.borrow::<T>()?.state().lock().unwrap().add_args(args)?;
            Ok(ud)
        },
    );

    methods.add_function("stdin", |_, (ud, source): (AnyUserData, Value)| {
        let source = stdin_from_value(&source)?;
        *ud.borrow::<T>()?.state().lock().unwrap().streams().stdin = Some(source);
        Ok(ud)
    });

    methods.add_function("stdout", |_, (ud, target): (AnyUserData, Value)| {
        let redirect = redirect_from_value(&target)?;
        {
            let this = ud.borrow::<T>()?;
            let mut state = this.state().lock().unwrap();
            let s = state.streams();

            *s.stdout = Some(bind_alias(redirect, s.stderr.as_ref(), Slot::Stdout)?);
        }
        Ok(ud)
    });

    methods.add_function("stderr", |_, (ud, target): (AnyUserData, Value)| {
        let redirect = redirect_from_value(&target)?;
        {
            let this = ud.borrow::<T>()?;
            let mut state = this.state().lock().unwrap();
            let s = state.streams();

            *s.stderr = Some(bind_alias(redirect, s.stdout.as_ref(), Slot::Stderr)?);
        }
        Ok(ud)
    });
}

impl StreamState for CommandState {
    fn add_args(&mut self, args: Vec<OsString>) -> LuaResult<()> {
        self.args.extend(args);
        Ok(())
    }
    fn streams(&mut self) -> Streams<'_> {
        Streams {
            stdin: &mut self.stdin,
            stdout: &mut self.stdout,
            stderr: &mut self.stderr,
        }
    }
}

impl StreamBuilder for CommandBuilder {
    type State = CommandState;
    fn state(&self) -> &Mutex<CommandState> {
        &self.state
    }
}

impl UserData for CommandBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "cmd");
        add_stream_methods(methods);

        methods.add_function(
            "env",
            |_, (ud, key, value): (AnyUserData, mlua::LuaString, mlua::LuaString)| {
                let op = EnvOp::Set(redirect::os_string(&key), redirect::os_string(&value));
                ud.borrow::<Self>()?.state.lock().unwrap().env_ops.push(op);
                Ok(ud)
            },
        );

        methods.add_function("envs", |_, (ud, vars): (AnyUserData, Table)| {
            let mut ops = Vec::new();
            for pair in vars.pairs::<mlua::LuaString, mlua::LuaString>() {
                let (k, v) = pair?;
                ops.push(EnvOp::Set(redirect::os_string(&k), redirect::os_string(&v)));
            }
            ud.borrow::<Self>()?
                .state
                .lock()
                .unwrap()
                .env_ops
                .extend(ops);
            Ok(ud)
        });

        methods.add_function(
            "env_remove",
            |_, (ud, key): (AnyUserData, mlua::LuaString)| {
                let op = EnvOp::Remove(redirect::os_string(&key));
                ud.borrow::<Self>()?.state.lock().unwrap().env_ops.push(op);
                Ok(ud)
            },
        );

        methods.add_function("env_clear", |_, ud: AnyUserData| {
            {
                let this = ud.borrow::<Self>()?;
                let mut state = this.state.lock().unwrap();
                state.env_clear = true;
                state.env_ops.clear();
            }
            Ok(ud)
        });

        methods.add_function(
            "current_dir",
            |_, (ud, dir): (AnyUserData, mlua::LuaString)| {
                let dir = PathBuf::from(redirect::os_string(&dir));
                ud.borrow::<Self>()?.state.lock().unwrap().current_dir = Some(dir);
                Ok(ud)
            },
        );

        methods.add_function("spawn", |_, ud: AnyUserData| {
            let state = ud.borrow::<Self>()?.state.lock().unwrap().clone();
            Child::spawn(state, false, false)
        });

        methods.add_async_function("run", |lua, ud: AnyUserData| async move {
            let state = ud.borrow::<Self>()?.state.lock().unwrap().clone();
            run_to_end(&lua, state, false).await
        });

        methods.add_function("exec", |_, ud: AnyUserData| {
            let state = ud.borrow::<Self>()?.state.lock().unwrap().clone();
            do_exec(state)
        });

        methods.add_async_function("interactive", |lua, ud: AnyUserData| async move {
            let state = ud.borrow::<Self>()?.state.lock().unwrap().clone();
            run_to_end(&lua, state, true).await
        });
    }
}

async fn run_to_end(lua: &Lua, state: CommandState, interactive: bool) -> LuaResult<Table> {
    let _guard = interactive.then(IgnoreInterrupts::new);
    let mut child = Child::spawn(state, interactive, true)?;
    let (mut inner, mut readers) = child.take_for_wait()?;
    Child::wait_on(
        lua,
        &child.program,
        &child.captured,
        &mut inner,
        &mut readers,
    )
    .await
}

pub(crate) struct IgnoreInterrupts {
    saved: [(i32, libc::sigaction); 2],
}

impl IgnoreInterrupts {
    pub(crate) fn new() -> Self {
        let swap = |sig: i32| unsafe {
            let mut ignore: libc::sigaction = std::mem::zeroed();
            ignore.sa_sigaction = libc::SIG_IGN;
            libc::sigemptyset(&mut ignore.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(sig, &ignore, &mut old);
            (sig, old)
        };
        Self {
            saved: [swap(libc::SIGINT), swap(libc::SIGQUIT)],
        }
    }
}

impl Drop for IgnoreInterrupts {
    fn drop(&mut self) {
        for (sig, old) in &self.saved {
            unsafe { libc::sigaction(*sig, old, std::ptr::null_mut()) };
        }
    }
}

fn build_env(state: &CommandState) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = if state.env_clear {
        Vec::new()
    } else {
        std::env::vars_os().collect()
    };
    for op in &state.env_ops {
        match op {
            EnvOp::Set(k, v) => match env.iter_mut().find(|(ek, _)| ek == k) {
                Some(entry) => entry.1 = v.clone(),
                None => env.push((k.clone(), v.clone())),
            },
            EnvOp::Remove(k) => env.retain(|(ek, _)| ek != k),
        }
    }
    env
}

fn do_exec(state: CommandState) -> LuaResult<()> {
    let inherit =
        |r: &Option<Redirect>| matches!(r, None | Some(Redirect::Inherit(InheritTarget::Same)));
    if !inherit(&state.stdout)
        || !inherit(&state.stderr)
        || !matches!(state.stdin, None | Some(Stdin::Inherit))
    {
        return Err(mlua::Error::runtime(
            ":exec() replaces this process and inherits its stdin/stdout/stderr as-is; \
             it does not support :stdin()/:stdout()/:stderr() other than proc.INHERIT",
        ));
    }

    use std::ffi::CString;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;

    let to_cstring = |s: &OsStr| {
        CString::new(s.as_bytes())
            .map_err(|_| mlua::Error::runtime(format!("argument contains a NUL byte: {:?}", s)))
    };

    let env = build_env(&state);

    let path = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str());
    let candidates = resolve_program(&state.program, path);

    let mut argv: Vec<CString> = Vec::with_capacity(state.args.len() + 1);
    argv.push(to_cstring(&state.program)?);
    for arg in &state.args {
        argv.push(to_cstring(arg)?);
    }

    let envp: Vec<CString> = env
        .iter()
        .map(|(k, v)| {
            let mut bytes = k.as_bytes().to_vec();
            bytes.push(b'=');
            bytes.extend_from_slice(v.as_bytes());
            CString::new(bytes)
                .map_err(|_| mlua::Error::runtime("environment variable contains a NUL byte"))
        })
        .collect::<LuaResult<_>>()?;

    let mut argv_ptrs: Vec<*const libc::c_char> = argv
        .iter()
        .map(|s| s.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect();
    let mut envp_ptrs: Vec<*const libc::c_char> = envp
        .iter()
        .map(|s| s.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect();

    let _ = std::io::stdout().flush();

    let previous_dir = match &state.current_dir {
        Some(dir) => {
            let previous = std::env::current_dir().ok();
            std::env::set_current_dir(dir).map_err(|e| {
                mlua::Error::runtime(format!("failed to chdir to '{}': {e}", dir.display()))
            })?;
            previous
        }
        None => None,
    };

    let mut denied = false;
    let mut failure = None;
    for candidate in candidates {
        unsafe {
            libc::execve(
                candidate.as_ptr(),
                argv_ptrs.as_mut_ptr(),
                envp_ptrs.as_mut_ptr(),
            );
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTDIR) => {}
            Some(libc::EACCES) => denied = true,
            _ => {
                failure = Some(err);
                break;
            }
        }
    }
    if let Some(previous) = previous_dir {
        let _ = std::env::set_current_dir(previous);
    }
    let failure = failure.unwrap_or_else(|| {
        std::io::Error::from_raw_os_error(if denied { libc::EACCES } else { libc::ENOENT })
    });
    Err(mlua::Error::runtime(format!(
        "failed to exec '{}': {failure}",
        state.program.to_string_lossy()
    )))
}

fn resolve_program(program: &OsStr, path: Option<&OsStr>) -> Vec<std::ffi::CString> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    if program.as_bytes().contains(&b'/') {
        return CString::new(program.as_bytes()).into_iter().collect();
    }

    let path = path.unwrap_or_else(|| OsStr::new("/usr/bin:/bin"));
    std::env::split_paths(path)
        .map(|dir| {
            if dir.as_os_str().is_empty() {
                PathBuf::from(program)
            } else {
                dir.join(program)
            }
        })
        .filter_map(|p| CString::new(p.into_os_string().into_encoded_bytes()).ok())
        .collect()
}

#[derive(Clone)]
pub(crate) struct Captured {
    stdout: Option<CaptureKind>,
    stderr: Option<CaptureKind>,

    merged: Option<CaptureKind>,
}

impl Captured {
    pub(crate) fn of(stdout: &Redirect, stderr: &Redirect) -> Self {
        let kind = |r: &Redirect| match r {
            Redirect::Capture { kind, .. } => Some(*kind),
            _ => None,
        };
        Self {
            stdout: kind(stdout),
            stderr: kind(stderr),
            merged: merged_capture(stdout, stderr),
        }
    }
}

pub(crate) fn result_table(
    lua: &Lua,
    captured: &Captured,
    status: std::process::ExitStatus,
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
) -> LuaResult<Table> {
    Child::result(lua, captured, status, stdout_bytes, stderr_bytes)
}

struct Child {
    program: String,
    child: Option<tokio::process::Child>,
    captured: Captured,

    readers: (Option<Reader>, Option<Reader>),
}

impl Child {
    fn spawn(state: CommandState, interactive: bool, kill_on_drop: bool) -> LuaResult<Self> {
        let default_out = if interactive {
            Redirect::Inherit(InheritTarget::Same)
        } else {
            Redirect::Null
        };
        let stdout_target = state.stdout.clone().unwrap_or_else(|| default_out.clone());
        let stderr_target = state.stderr.clone().unwrap_or(default_out);

        if let Some(path) = conflicting_files(&stdout_target, &stderr_target) {
            return Err(mlua::Error::runtime(format!(
                "stdout and stderr both target '{}' via separate handles, \
                 which would give each its own write offset and corrupt the \
                 file; reuse one proc.file() handle to merge them",
                path.display()
            )));
        }

        let mut cmd = Command::new(&state.program);
        cmd.args(&state.args);
        if state.env_clear {
            cmd.env_clear();
        }
        for op in &state.env_ops {
            match op {
                EnvOp::Set(k, v) => cmd.env(k, v),
                EnvOp::Remove(k) => cmd.env_remove(k),
            };
        }
        if let Some(dir) = &state.current_dir {
            cmd.current_dir(dir);
        }
        cmd.kill_on_drop(kill_on_drop);
        if interactive {
            unsafe {
                cmd.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                    Ok(())
                });
            }
        }

        let mut input = None;
        let stdin = state.stdin.clone().unwrap_or(if interactive {
            Stdin::Inherit
        } else {
            Stdin::Null
        });
        match &stdin {
            Stdin::Null => cmd.stdin(Stdio::null()),
            Stdin::Inherit => cmd.stdin(Stdio::inherit()),
            Stdin::File(_) => cmd.stdin(Stdio::from(stdin.open_file()?.expect("a file source"))),
            Stdin::Bytes(bytes) => {
                input = Some(bytes.clone());
                cmd.stdin(Stdio::piped())
            }
        };

        let merged = merged_capture(&stdout_target, &stderr_target);

        let mut merged_reader = None;
        if merged.is_some() {
            let (out, err, reader) = redirect::merged_pipe()?;
            cmd.stdout(Stdio::from(out));
            cmd.stderr(Stdio::from(err));
            merged_reader = Some(reader);
        } else {
            cmd.stdout(to_stdio(&stdout_target)?);
            cmd.stderr(to_stdio(&stderr_target)?);
        }

        let mut child = cmd.spawn().map_err(|e| {
            mlua::Error::runtime(format!(
                "failed to run '{}': {e}",
                state.program.to_string_lossy()
            ))
        })?;

        drop(cmd);

        if let (Some(bytes), Some(pipe)) = (input, child.stdin.take()) {
            redirect::feed(pipe, bytes);
        }

        let readers = if let Some(reader) = merged_reader {
            (Some(reader), None)
        } else {
            (
                child.stdout.take().map(read_to_end),
                child.stderr.take().map(read_to_end),
            )
        };

        Ok(Self {
            program: state.program.to_string_lossy().into_owned(),
            child: Some(child),
            captured: Captured::of(&stdout_target, &stderr_target),
            readers,
        })
    }

    #[allow(clippy::type_complexity)]
    fn take_for_wait(
        &mut self,
    ) -> LuaResult<(tokio::process::Child, (Option<Reader>, Option<Reader>))> {
        let child = self.child.take().ok_or_else(consumed)?;
        Ok((child, (self.readers.0.take(), self.readers.1.take())))
    }

    async fn wait_on(
        lua: &Lua,
        program: &str,
        captured: &Captured,
        child: &mut tokio::process::Child,
        readers: &mut (Option<Reader>, Option<Reader>),
    ) -> LuaResult<Table> {
        let stdout_bytes = join_in_place(&mut readers.0, "stdout").await?;
        let stderr_bytes = join_in_place(&mut readers.1, "stderr").await?;

        let status = child
            .wait()
            .await
            .map_err(|e| mlua::Error::runtime(format!("failed waiting for '{program}': {e}")))?;
        Self::result(lua, captured, status, &stdout_bytes, &stderr_bytes)
    }

    fn result(
        lua: &Lua,
        captured: &Captured,
        status: std::process::ExitStatus,
        stdout_bytes: &[u8],
        stderr_bytes: &[u8],
    ) -> LuaResult<Table> {
        let result = lua.create_table()?;
        result.raw_set("success", status.success())?;
        match status.code() {
            Some(code) => result.raw_set("status", code)?,

            None => result.raw_set("status", Value::Nil)?,
        }
        set_signal_fields(&result, status.signal())?;

        if let Some(kind) = captured.merged {
            let value = capture_to_value(lua, kind, stdout_bytes)?;
            result.raw_set("stdout", value.clone())?;
            result.raw_set("stderr", value)?;
        } else {
            if let Some(kind) = captured.stdout {
                result.raw_set("stdout", capture_to_value(lua, kind, stdout_bytes)?)?;
            }
            if let Some(kind) = captured.stderr {
                result.raw_set("stderr", capture_to_value(lua, kind, stderr_bytes)?)?;
            }
        }

        Ok(result)
    }
}

fn consumed() -> mlua::Error {
    mlua::Error::runtime(
        "this child has already been waited for (:wait() and :kill() both consume it)",
    )
}

pub(crate) trait Restore: UserData + 'static {
    type Piece;
    fn restore(&mut self, piece: Self::Piece, readers: Readers);
}

pub(crate) type Readers = (Option<Reader>, Option<Reader>);

pub(crate) async fn join_in_place(reader: &mut Option<Reader>, which: &str) -> LuaResult<Vec<u8>> {
    let Some(handle) = reader.as_mut() else {
        return Ok(Vec::new());
    };
    let bytes = handle
        .await
        .map_err(|e| mlua::Error::runtime(format!("{which} reader task failed: {e}")))?;
    *reader = None;
    Ok(bytes)
}

pub(crate) struct WaitGuard<'a, T: Restore> {
    pub ud: &'a AnyUserData,
    pub piece: Option<T::Piece>,
    pub readers: Readers,
}

impl WaitGuard<'_, Child> {
    async fn run(&mut self, lua: &Lua, program: &str, captured: &Captured) -> LuaResult<Table> {
        let child = self.piece.as_mut().expect("armed guard holds a child");
        Child::wait_on(lua, program, captured, child, &mut self.readers).await
    }

    fn disarm(&mut self) {
        self.piece = None;
    }
}

impl<T: Restore> Drop for WaitGuard<'_, T> {
    fn drop(&mut self) {
        let Some(piece) = self.piece.take() else {
            return;
        };

        if let Ok(mut this) = self.ud.borrow_mut::<T>() {
            this.restore(piece, (self.readers.0.take(), self.readers.1.take()));
        }
    }
}

impl Restore for Child {
    type Piece = tokio::process::Child;
    fn restore(&mut self, piece: Self::Piece, readers: Readers) {
        self.child = Some(piece);
        self.readers = readers;
    }
}

impl UserData for Child {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "child");

        methods.add_async_function("wait", |lua, ud: AnyUserData| async move {
            let (program, captured, mut guard) = {
                let mut this = ud.borrow_mut::<Self>()?;
                let (child, readers) = this.take_for_wait()?;
                let guard = WaitGuard {
                    ud: &ud,
                    piece: Some(child),
                    readers,
                };
                (this.program.clone(), this.captured.clone(), guard)
            };
            let result = guard.run(&lua, &program, &captured).await?;
            guard.disarm();
            Ok(result)
        });

        methods.add_async_function("try_wait", |lua, ud: AnyUserData| async move {
            let (captured, status, mut readers) = {
                let mut this = ud.borrow_mut::<Self>()?;
                let program = this.program.clone();
                let child = this.child.as_mut().ok_or_else(consumed)?;
                let status = child.try_wait().map_err(|e| {
                    mlua::Error::runtime(format!("failed waiting for '{program}': {e}"))
                })?;
                let Some(status) = status else {
                    return Ok(Value::Nil);
                };
                this.child = None;
                let readers = (this.readers.0.take(), this.readers.1.take());
                (this.captured.clone(), status, readers)
            };
            let out = join_reader(readers.0.take(), "stdout").await?;
            let err = join_reader(readers.1.take(), "stderr").await?;
            Ok(Value::Table(Self::result(
                &lua, &captured, status, &out, &err,
            )?))
        });

        methods.add_method("id", |_, this, ()| {
            match this.child.as_ref().and_then(tokio::process::Child::id) {
                Some(id) => Ok(id),
                None => Err(mlua::Error::runtime(
                    "this child has already been waited for (:wait() and :kill() both consume it)",
                )),
            }
        });

        methods.add_method("signal", |_, this, sig: Value| {
            let number = signal_number(&sig)?;
            let Some(pid) = this.child.as_ref().and_then(tokio::process::Child::id) else {
                return Err(mlua::Error::runtime(
                    "this child has already been waited for (:wait() and :kill() both consume it)",
                ));
            };
            send_signal(pid, number).map_err(|e| {
                mlua::Error::runtime(format!("failed to signal '{}': {e}", this.program))
            })
        });

        methods.add_async_function("kill", |lua, ud: AnyUserData| async move {
            let (program, captured, mut guard) = {
                let mut this = ud.borrow_mut::<Self>()?;
                let program = this.program.clone();
                match this.child.as_mut() {

                    Some(child) => child.start_kill().map_err(|e| {
                        mlua::Error::runtime(format!("failed to kill '{program}': {e}"))
                    })?,
                    None => {
                        return Err(mlua::Error::runtime(
                            "this child has already been waited for (:wait() and :kill() both consume it)",
                        ));
                    }
                }
                let (child, readers) = this.take_for_wait()?;
                let guard = WaitGuard {
                    ud: &ud,
                    piece: Some(child),
                    readers,
                };
                (program, this.captured.clone(), guard)
            };
            let result = guard.run(&lua, &program, &captured).await?;
            guard.disarm();
            Ok(result)
        });
    }
}

pub fn module(lua: &Lua) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    exports.raw_set(
        "command",
        lua.function("proc.command", |_, spec: Value| {
            let (program, args) = parse_command_spec(spec)?;
            let builder = CommandBuilder::new(program);
            builder.state.lock().unwrap().args.extend(args);
            Ok(builder)
        })?,
    )?;

    crate::scripting::redirect::install(lua, &exports)?;

    install_signal_constants(&exports)?;

    let traps: std::rc::Rc<std::cell::RefCell<Traps>> = Default::default();

    exports.raw_set("trap", {
        let traps = std::rc::Rc::clone(&traps);
        lua.function(
            "proc.trap",
            move |_, (sig, handler): (Value, mlua::Function)| {
                let signal = signal_number(&sig)?;
                if !trappable(signal) {
                    return Err(mlua::Error::runtime(format!(
                        "signal {} cannot be trapped -- the kernel never delivers it to a handler",
                        signal_name(signal).unwrap_or_else(|| signal.to_string())
                    )));
                }

                let new_stream = if traps.borrow().workers.contains(&signal) {
                    None
                } else {
                    let kind = tokio::signal::unix::SignalKind::from_raw(signal);
                    Some(tokio::signal::unix::signal(kind).map_err(|e| {
                        mlua::Error::runtime(format!("cannot trap signal {signal}: {e}"))
                    })?)
                };
                traps.borrow_mut().handlers.insert(signal, Trap { handler });
                if let Some(stream) = new_stream {
                    traps.borrow_mut().workers.insert(signal);
                    spawn_trap_worker(&traps, signal, stream);
                }
                Ok(())
            },
        )?
    })?;

    exports.raw_set("untrap", {
        let traps = std::rc::Rc::clone(&traps);
        lua.function("proc.untrap", move |_, sig: Value| {
            let signal = signal_number(&sig)?;
            traps.borrow_mut().handlers.remove(&signal);
            Ok(())
        })?
    })?;

    exports.raw_set(
        "exit",
        lua.function("proc.exit", |_, code: Option<i32>| -> LuaResult<()> {
            std::process::exit(code.unwrap_or(0));
        })?,
    )?;

    Ok(exports)
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    lua.globals().raw_set("proc", module(lua)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::ObjectLike;

    fn eval(script: &str) -> LuaResult<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async {
            let lua = Lua::new();

            lua.globals().set("proc", module(&lua)?)?;
            lua.load(script).exec_async().await
        })
    }

    #[test]
    fn defaults_discard_both_streams() {
        eval(
            r#"
            local r = proc.command("sh"):arg("-c"):arg("echo o; echo e >&2"):run()
            assert(r.success, "expected success")
            assert(r.stdout == nil, "stdout should not be captured")
            assert(r.stderr == nil, "stderr should not be captured")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn captures_as_string_and_buffer() {
        eval(
            r#"
            local s = proc.command("printf"):arg("hi")
                :stdout(proc.string()):run()
            assert(s.stdout == "hi", "expected string capture")

            local b = proc.command("printf"):arg("hi")
                :stdout(proc.buffer()):run()
            assert(buffer.len(b.stdout) == 2, "expected buffer capture")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn preserves_non_utf8_bytes() {
        eval(
            r#"
            local r = proc.command("printf"):arg("\\377\\376")
                :stdout(proc.buffer()):run()
            assert(buffer.len(r.stdout) == 2, "expected 2 bytes")
            assert(buffer.readu8(r.stdout, 0) == 255, "expected 0xff")
            assert(buffer.readu8(r.stdout, 1) == 254, "expected 0xfe")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn shared_capture_handle_merges_streams() {
        eval(
            r#"
            local both = proc.string()
            local r = proc.command("sh"):arg("-c"):arg("echo o; echo e >&2")
                :stdout(both):stderr(both):run()
            assert(r.stdout == r.stderr, "both fields should hold the merged value")
            assert(r.stdout:find("o"), "missing stdout output")
            assert(r.stdout:find("e"), "missing stderr output")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn stream_alias_binds_eagerly() {
        eval(
            r#"
            local cap = proc.string()
            local r = proc.command("sh"):arg("-c"):arg("echo o; echo e >&2")
                :stdout(cap)
                :stderr(proc.STDOUT)
                :stdout(proc.NULL)
                :run()
            -- stderr still points at the capture; stdout was discarded.
            assert(r.stderr:find("e"), "stderr should still be captured")
            assert(not r.stderr:find("o"), "stdout should have been discarded")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn same_path_via_separate_handles_is_rejected() {
        let path = std::env::temp_dir().join(format!("ito-conflict-{}.log", std::process::id()));
        let err = eval(&format!(
            r#"
            local a = proc.file({path:?})
            local b = proc.file({path:?})
            proc.command("echo"):arg("x"):stdout(a):stderr(b):run()
        "#,
            path = path.to_string_lossy()
        ))
        .unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(
            err.to_string().contains("separate handles"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn nonzero_exit_reports_status_without_throwing() {
        eval(
            r#"
            local r = proc.command("sh"):arg("-c"):arg("exit 7"):run()
            assert(r.status == 7, "expected status 7")
            assert(r.success == false, "expected failure")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn missing_program_throws() {
        let err = eval(r#"proc.command("de-no-such-binary-xyz"):run()"#).unwrap_err();
        assert!(err.to_string().contains("failed to run"), "got: {err}");
    }

    #[test]
    fn command_accepts_program_and_args_as_list() {
        eval(
            r#"
            local r = proc.command({ "printf", "%s-%s", "a", "b" })
                :stdout(proc.string()):run()
            assert(r.stdout == "a-b", "got: " .. tostring(r.stdout))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn list_form_composes_with_arg() {
        eval(
            r#"
            local r = proc.command({ "printf", "%s-%s" })
                :arg("x"):arg("y")
                :stdout(proc.string()):run()
            assert(r.stdout == "x-y", "got: " .. tostring(r.stdout))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn empty_command_list_throws() {
        let err = eval(r#"proc.command({})"#).unwrap_err();
        assert!(err.to_string().contains("index 1"), "got: {err}");
    }

    #[test]
    fn spawn_and_wait_matches_run() {
        eval(
            r#"
            local child = proc.command({ "printf", "hi" })
                :stdout(proc.string()):spawn()
            assert(type(child:id()) == "number", "expected a pid")
            local waited = child:wait()

            local one_shot = proc.command({ "printf", "hi" })
                :stdout(proc.string()):run()

            assert(waited.stdout == "hi", "got: " .. tostring(waited.stdout))
            assert(waited.stdout == one_shot.stdout, "forms disagree")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn waiting_twice_throws() {
        let err = eval(
            r#"
            local child = proc.command({ "true" }):spawn()
            child:wait()
            child:wait()
        "#,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("already been waited"),
            "got: {err}"
        );
    }

    #[test]
    fn kill_reaps_and_reports_signal_death() {
        eval(
            r#"
            local child = proc.command({ "sleep", "30" }):spawn()
            local r = child:kill()
            assert(type(r) == "table", "kill should return the result")
            assert(r.success == false, "expected failure")
            assert(r.status == nil, "signal death should have no exit code")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn signal_by_name_prefix_and_number() {
        for spelling in [
            r#""TERM""#,
            r#""SIGTERM""#,
            r#""sigterm""#,
            "15",
            "proc.SIGTERM",
        ] {
            eval(&format!(
                r#"
                local child = proc.command({{ "sleep", "30" }}):spawn()
                child:signal({spelling})
                local r = child:wait()
                assert(r.success == false, "expected failure")
                assert(r.status == nil, "signal death has no exit code")
                assert(r.signal == 15, "expected signal 15, got " .. tostring(r.signal))
                assert(r.signal_name == "SIGTERM", "got " .. tostring(r.signal_name))
            "#
            ))
            .unwrap_or_else(|e| panic!("spelling {spelling}: {e}"));
        }
    }

    #[test]
    fn signal_does_not_consume_the_child() {
        eval(
            r#"
            -- SIGCONT rather than a trapped SIGTERM: a shell that ignores TERM
            -- is surprisingly hard to arrange (macOS `sh` execs the loop away,
            -- so the trap is gone by the time the signal lands), while CONT is
            -- ignored by an already-running process on every platform. What is
            -- under test is that signalling leaves the child waitable, not the
            -- child's disposition.
            local child = proc.command({ "sleep", "30" }):spawn()
            child:signal("CONT")
            -- Not consumed: still ours to signal again, unlike after :kill().
            assert(type(child:id()) == "number", "child should still be live")
            local r = child:kill()
            assert(r.signal == 9, "expected SIGKILL, got " .. tostring(r.signal))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn normal_exit_reports_no_signal() {
        eval(
            r#"
            local r = proc.command({ "sh", "-c", "exit 3" }):run()
            assert(r.status == 3, "expected status 3")
            assert(r.signal == nil, "a normal exit has no signal")
            assert(r.signal_name == nil, "a normal exit has no signal name")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn unknown_signal_name_throws() {
        let err = eval(
            r#"
            local child = proc.command({ "sleep", "30" }):spawn()
            child:signal("TREM")
        "#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown signal"), "got: {err}");
        assert!(
            err.to_string().contains("SIGTERM"),
            "should list names: {err}"
        );
    }

    #[test]
    fn signalling_a_reaped_child_throws() {
        let err = eval(
            r#"
            local child = proc.command({ "true" }):spawn()
            child:wait()
            child:signal("TERM")
        "#,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("already been waited"),
            "got: {err}"
        );
    }

    #[test]
    fn waiting_after_kill_throws() {
        let err = eval(
            r#"
            local child = proc.command({ "sleep", "30" }):spawn()
            child:kill()
            child:wait()
        "#,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("already been waited"),
            "got: {err}"
        );
    }

    #[test]
    fn spawned_child_does_not_block_on_full_pipe() {
        eval(
            r#"
            local child = proc.command({ "sh", "-c", "yes p | head -c 500000" })
                :stdout(proc.string()):spawn()
            -- Unrelated work happens while the child is still writing.
            local other = proc.command({ "printf", "ok" })
                :stdout(proc.string()):run()
            assert(other.stdout == "ok", "blocked before wait")
            local r = child:wait()
            assert(#r.stdout == 500000, "got " .. #r.stdout .. " bytes")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn named_inherit_targets_cross_the_streams() {
        use std::os::fd::{AsFd, AsRawFd};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stderr.log");
        let file = std::fs::File::create(&path).unwrap();

        let saved = std::io::stderr().as_fd().try_clone_to_owned().unwrap();

        unsafe {
            libc::dup2(file.as_fd().as_raw_fd(), 2);
        }
        let result = eval(r#"proc.command({ "echo", "crossed" }):stdout(proc.ERR):run()"#);

        unsafe {
            libc::dup2(saved.as_raw_fd(), 2);
        }
        result.unwrap();

        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            written.trim(),
            "crossed",
            "the child's stdout should have reached this process's stderr"
        );
    }

    #[test]
    fn dropped_wait_returns_the_child() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime");
        let local = tokio::task::LocalSet::new();
        local
            .block_on(&runtime, async {
                let lua = Lua::new();
                lua.globals().set("proc", module(&lua)?)?;
                let child: AnyUserData = lua
                    .load(r#"return proc.command({ "sleep", "30" }):spawn()"#)
                    .eval_async()
                    .await?;

                let wait: mlua::Function = child.get("wait")?;
                let pending = wait.call_async::<mlua::Value>(child.clone());
                assert!(
                    tokio::time::timeout(std::time::Duration::from_millis(100), pending)
                        .await
                        .is_err(),
                    "the wait should still have been pending"
                );

                let id: mlua::Function = child.get("id")?;
                let pid: u32 = id.call_async(child.clone()).await?;
                assert!(pid > 0, "expected a live pid, got {pid}");

                let kill: mlua::Function = child.get("kill")?;
                let result: Table = kill.call_async(child.clone()).await?;
                assert_eq!(
                    result.get::<Option<String>>("signal_name")?.as_deref(),
                    Some("SIGKILL"),
                    "the restored child should die of the kill"
                );
                Ok::<_, mlua::Error>(())
            })
            .expect("the dropped wait should have returned the child");
    }

    #[test]
    fn exec_rejects_configured_redirects() {
        let err = eval(r#"proc.command("true"):stdout(proc.string()):exec()"#).unwrap_err();
        assert!(err.to_string().contains("does not support"), "got: {err}");

        let err = eval(r#"proc.command("true"):stderr(proc.string()):exec()"#).unwrap_err();
        assert!(err.to_string().contains("does not support"), "got: {err}");
    }

    #[test]
    fn interactive_reports_success() {
        eval(
            r#"
            local result = proc.command("true"):interactive()
            assert(result.success == true)
            assert(result.status == 0)
            assert(result.stdout == nil)
            assert(result.stderr == nil)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn interactive_reports_nonzero_exit() {
        eval(
            r#"
            local result = proc.command({ "sh", "-c", "exit 7" }):interactive()
            assert(result.success == false)
            assert(result.status == 7)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn interactive_can_capture_stdout() {
        eval(
            r#"
            local r = proc.command({ "echo", "picked" }):stdout(proc.string()):interactive()
            assert(r.stdout == "picked\n", "got " .. tostring(r.stdout))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn exec_rejects_anything_but_inherit() {
        let err = eval(r#"proc.command("true"):stdin("x"):exec()"#).unwrap_err();
        assert!(err.to_string().contains("does not support"), "got: {err}");
        let err = eval(r#"proc.command("true"):stdout(proc.NULL):exec()"#).unwrap_err();
        assert!(err.to_string().contains("does not support"), "got: {err}");

        let err = eval(r#"proc.command("de-no-such-binary-xyz"):stdout(proc.INHERIT):exec()"#)
            .unwrap_err();
        assert!(err.to_string().contains("failed to exec"), "got: {err}");
    }

    #[test]
    fn failed_exec_restores_the_directory() {
        let _cwd = crate::scripting::CWD_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        eval(
            r#"
            local before = proc.command("pwd"):stdout(proc.string()):run().stdout
            local ok = pcall(function()
                proc.command("de-no-such-binary-xyz"):current_dir("/"):exec()
            end)
            assert(not ok)
            local after = proc.command("pwd"):stdout(proc.string()):run().stdout
            assert(before == after, "cwd changed")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn self_alias_raises() {
        let err = eval(r#"proc.command("true"):stdout(proc.STDOUT)"#).unwrap_err();
        assert!(err.to_string().contains("onto itself"), "got: {err}");
        let err = eval(r#"proc.command("true"):stderr(proc.STDERR)"#).unwrap_err();
        assert!(err.to_string().contains("onto itself"), "got: {err}");
    }

    #[test]
    fn stderr_alias_follows_stdout_capture() {
        eval(
            r#"
            local r = proc.command({ "sh", "-c", "echo o; echo e >&2" })
                :stdout(proc.string()):stderr(proc.STDOUT):run()
            assert(r.stdout:find("o") and r.stdout:find("e"), "got " .. tostring(r.stdout))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn stdin_from_string_buffer_null_and_file() {
        eval(
            r#"
            local r = proc.command("cat"):stdin("from string"):stdout(proc.string()):run()
            assert(r.stdout == "from string", "got " .. tostring(r.stdout))

            r = proc.command("cat"):stdin(buffer.fromstring("from buffer"))
                :stdout(proc.string()):run()
            assert(r.stdout == "from buffer")

            r = proc.command("cat"):stdin(proc.NULL):stdout(proc.string()):run()
            assert(r.stdout == "")
        "#,
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("in.txt");
        std::fs::write(&path, "from file").unwrap();
        eval(&format!(
            r#"
            local r = proc.command("cat"):stdin(proc.file("{}")):stdout(proc.string()):run()
            assert(r.stdout == "from file", "got " .. tostring(r.stdout))
        "#,
            path.display()
        ))
        .unwrap();
    }

    #[test]
    fn large_stdin_does_not_deadlock() {
        eval(
            r#"
            local input = string.rep("x", 500000)
            local r = proc.command("cat"):stdin(input):stdout(proc.string()):run()
            assert(#r.stdout == 500000, "got " .. #r.stdout)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn stdin_rejects_a_capture_handle() {
        let err = eval(r#"proc.command("cat"):stdin(proc.string())"#).unwrap_err();
        assert!(err.to_string().contains("stdin source"), "got: {err}");
    }

    #[test]
    fn file_append_mode_appends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.log");
        std::fs::write(&path, "first\n").unwrap();
        eval(&format!(
            r#"
            proc.command({{ "echo", "second" }}):stdout(proc.file("{0}", {{ append = true }})):run()
        "#,
            path.display()
        ))
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn same_file_via_symlink_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.log");
        let link = dir.path().join("link.log");
        std::fs::write(&real, "").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = eval(&format!(
            r#"proc.command("echo"):stdout(proc.file("{}")):stderr(proc.file("{}")):run()"#,
            real.display(),
            link.display()
        ))
        .unwrap_err();
        assert!(err.to_string().contains("separate handles"), "got: {err}");
    }

    #[test]
    fn envs_and_env_remove() {
        eval(
            r#"
            local r = proc.command({ "sh", "-c", "echo $A-$B-${C:-unset}" })
                :envs({ A = "1", B = "2" }):env("C", "3"):env_remove("C")
                :stdout(proc.string()):run()
            assert(r.stdout == "1-2-unset\n", "got " .. tostring(r.stdout))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn non_utf8_arguments_reach_the_child() {
        eval(
            r#"
            local r = proc.command("printf"):args({ "%s", "\255\254" })
                :stdout(proc.buffer()):run()
            assert(buffer.len(r.stdout) == 2 and buffer.readu8(r.stdout, 0) == 255)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn try_wait_is_nil_until_exit() {
        eval(
            r#"
            local child = proc.command({ "sleep", "30" }):spawn()
            assert(child:try_wait() == nil, "still running")
            child:signal("TERM")
            local r
            for _ = 1, 200 do
                r = child:try_wait()
                if r then break end
                proc.command({ "sleep", "0.05" }):run()
            end
            assert(r and r.signal_name == "SIGTERM", "never reaped")
            assert(not pcall(function() return child:id() end), "consumed")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn abandoned_run_kills_its_child() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async {
            let lua = Lua::new();
            lua.globals().set("proc", module(&lua).unwrap()).unwrap();
            let script = format!(
                r#"proc.command({{ "sh", "-c", "echo $$ > {}; exec sleep 30" }}):run()"#,
                pidfile.display()
            );
            let run = lua.load(script).exec_async();
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), run).await;

            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        });
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "the abandoned child should have been killed");
    }

    #[test]
    fn trap_rejects_signals_the_os_refuses() {
        for sig in ["11", "4", "999"] {
            let err = eval(&format!("proc.trap({sig}, function() end)")).unwrap_err();
            assert!(err.to_string().contains("cannot trap"), "{sig}: {err}");
        }
    }

    #[test]
    fn signal_numbers_out_of_range_are_rejected() {
        let err = eval(r#"proc.command("true"):spawn():signal(5000000000)"#).unwrap_err();
        assert!(err.to_string().contains("out of range"), "got: {err}");
    }

    #[test]
    fn rejects_non_redirect_target() {
        let err = eval(r#"proc.command("echo"):stdout("capture")"#).unwrap_err();
        assert!(
            err.to_string().contains("expected a redirect target"),
            "got: {err}"
        );
    }

    #[test]
    fn kill_and_stop_cannot_be_trapped() {
        let err = eval("proc.trap(proc.SIGKILL, function() end)").unwrap_err();
        assert!(err.to_string().contains("cannot be trapped"), "got: {err}");
        let err = eval("proc.trap(proc.SIGSTOP, function() end)").unwrap_err();
        assert!(err.to_string().contains("cannot be trapped"), "got: {err}");
    }

    #[test]
    fn untrap_of_an_untrapped_signal_is_a_no_op() {
        eval("proc.untrap(proc.SIGTERM)")
            .expect("untrapping a never-trapped signal must not raise");
    }
}
