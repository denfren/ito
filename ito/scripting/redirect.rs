use crate::scripting::args::LuaExt;
use mlua::{Lua, Result as LuaResult, Table, UserData, Value};
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;

pub(crate) fn os_string(s: &mlua::LuaString) -> OsString {
    OsString::from_vec(s.as_bytes().to_vec())
}

#[derive(Clone)]
pub(crate) enum Redirect {
    Null,

    Inherit(InheritTarget),

    File {
        path: PathBuf,
        file: Arc<Mutex<Option<File>>>,
        append: bool,
    },

    Capture {
        kind: CaptureKind,
        id: usize,
    },

    AliasStdout,

    AliasStderr,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Slot {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InheritTarget {
    Same,

    Stdout,

    Stderr,
}

impl InheritTarget {
    pub(crate) fn dup(self) -> LuaResult<Option<std::os::fd::OwnedFd>> {
        use std::io::Write;
        use std::os::fd::AsFd;

        let _ = std::io::stdout().flush();
        let borrowed = match self {
            Self::Same => return Ok(None),
            Self::Stdout => std::io::stdout().as_fd().try_clone_to_owned(),
            Self::Stderr => std::io::stderr().as_fd().try_clone_to_owned(),
        };
        borrowed.map(Some).map_err(|e| {
            mlua::Error::runtime(format!("failed to duplicate this process's stream: {e}"))
        })
    }

    pub(crate) fn to_stdio(self) -> LuaResult<std::process::Stdio> {
        Ok(match self.dup()? {
            Some(fd) => std::process::Stdio::from(fd),
            None => {
                use std::io::Write;
                let _ = std::io::stdout().flush();
                std::process::Stdio::inherit()
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum CaptureKind {
    Buffer,

    String,
}

impl UserData for Redirect {}

static NEXT_CAPTURE_ID: Mutex<usize> = Mutex::new(0);

fn next_capture_id() -> usize {
    let mut guard = NEXT_CAPTURE_ID.lock().unwrap();
    *guard += 1;
    *guard
}

pub(crate) fn redirect_from_value(value: &Value) -> LuaResult<Redirect> {
    match value {
        Value::UserData(ud) => match ud.borrow::<Redirect>() {
            Ok(r) => Ok(r.clone()),
            Err(_) => Err(not_a_redirect("a userdata of another kind")),
        },
        other => Err(not_a_redirect(other.type_name())),
    }
}

fn not_a_redirect(got: &str) -> mlua::Error {
    mlua::Error::runtime(format!(
        "expected a redirect target (proc.INHERIT, proc.OUT, proc.ERR, proc.NULL, \
         proc.STDOUT, proc.STDERR, proc.file(path), proc.buffer() or proc.string()), got {got}"
    ))
}

pub(crate) fn body_target_from_value(value: &Value) -> LuaResult<Option<Redirect>> {
    const EXPECTED: &str =
        "expected a body target (proc.string(), proc.buffer(), proc.file(path) or proc.NULL)";
    let redirect = match value {
        Value::Nil => return Ok(None),
        Value::UserData(ud) => match ud.borrow::<Redirect>() {
            Ok(r) => r.clone(),
            Err(_) => {
                return Err(mlua::Error::runtime(format!(
                    "{EXPECTED}, got a userdata of another kind"
                )));
            }
        },
        other => {
            return Err(mlua::Error::runtime(format!(
                "{EXPECTED}, got {}",
                other.type_name()
            )));
        }
    };
    match redirect {
        Redirect::Inherit(_) | Redirect::AliasStdout | Redirect::AliasStderr => {
            Err(mlua::Error::runtime(EXPECTED))
        }
        concrete => Ok(Some(concrete)),
    }
}

pub(crate) async fn write_all_blocking(
    mut file: File,
    bytes: Vec<u8>,
    path: &Path,
) -> LuaResult<File> {
    let display = path.display().to_string();
    let (file, res) = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let res = file.write_all(&bytes);
        (file, res)
    })
    .await
    .map_err(|e| mlua::Error::runtime(format!("write task failed: {e}")))?;
    res.map_err(|e| mlua::Error::runtime(format!("failed to write '{display}': {e}")))?;
    Ok(file)
}

#[derive(Clone)]
pub(crate) enum Stdin {
    Null,
    Inherit,

    File(PathBuf),

    Bytes(Arc<[u8]>),
}

pub(crate) fn stdin_from_value(value: &Value) -> LuaResult<Stdin> {
    match value {
        Value::String(s) => Ok(Stdin::Bytes(s.as_bytes().to_vec().into())),
        Value::Buffer(b) => Ok(Stdin::Bytes(b.to_vec().into())),
        Value::UserData(ud) => match ud.borrow::<Redirect>().as_deref() {
            Ok(Redirect::Null) => Ok(Stdin::Null),
            Ok(Redirect::Inherit(InheritTarget::Same)) => Ok(Stdin::Inherit),
            Ok(Redirect::File { path, .. }) => Ok(Stdin::File(path.clone())),
            _ => Err(bad_stdin()),
        },
        _ => Err(bad_stdin()),
    }
}

fn bad_stdin() -> mlua::Error {
    mlua::Error::runtime(
        "expected a stdin source (proc.NULL, proc.INHERIT, proc.file(path), a string or a buffer)",
    )
}

impl Stdin {
    pub(crate) fn open_file(&self) -> LuaResult<Option<File>> {
        let Self::File(path) = self else {
            return Ok(None);
        };
        File::open(path).map(Some).map_err(|e| {
            mlua::Error::runtime(format!(
                "failed to open '{}' for stdin: {e}",
                path.display()
            ))
        })
    }
}

pub(crate) fn feed<W>(mut stdin: W, bytes: Arc<[u8]>)
where
    W: tokio::io::AsyncWrite + Unpin + 'static,
{
    tokio::task::spawn_local(async move {
        let _ = stdin.write_all(&bytes).await;
        let _ = stdin.shutdown().await;
    });
}

pub(crate) type Reader = JoinHandle<Vec<u8>>;

pub(crate) fn read_to_end<R>(mut stream: R) -> Reader
where
    R: AsyncReadExt + Unpin + 'static,
{
    tokio::task::spawn_local(async move {
        let mut buf = Vec::new();

        let _ = stream.read_to_end(&mut buf).await;
        buf
    })
}

pub(crate) async fn join_reader(reader: Option<Reader>, which: &str) -> LuaResult<Vec<u8>> {
    let Some(handle) = reader else {
        return Ok(Vec::new());
    };
    handle
        .await
        .map_err(|e| mlua::Error::runtime(format!("{which} reader task failed: {e}")))
}

pub(crate) fn merged_pipe() -> LuaResult<(File, File, Reader)> {
    use std::os::fd::OwnedFd;
    let (reader, writer) =
        std::io::pipe().map_err(|e| mlua::Error::runtime(format!("failed to create pipe: {e}")))?;
    let writer2 = writer
        .try_clone()
        .map_err(|e| mlua::Error::runtime(format!("failed to duplicate pipe: {e}")))?;

    let rx = tokio::net::unix::pipe::Receiver::from_owned_fd(OwnedFd::from(reader))
        .map_err(|e| mlua::Error::runtime(format!("failed to watch the merged pipe: {e}")))?;
    Ok((
        File::from(OwnedFd::from(writer)),
        File::from(OwnedFd::from(writer2)),
        read_to_end(rx),
    ))
}

pub(crate) fn open_shared_file(
    path: &Path,
    file: &Arc<Mutex<Option<File>>>,
    append: bool,
) -> LuaResult<File> {
    let mut slot = file.lock().unwrap();
    if slot.is_none() {
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .open(path)
            .map_err(|e| {
                mlua::Error::runtime(format!("failed to open '{}': {e}", path.display()))
            })?;
        *slot = Some(opened);
    }
    slot.as_ref()
        .expect("just opened")
        .try_clone()
        .map_err(|e| {
            mlua::Error::runtime(format!(
                "failed to duplicate handle for '{}': {e}",
                path.display()
            ))
        })
}

fn same_file(p1: &Path, p2: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if p1 == p2 {
        return true;
    }
    match (std::fs::metadata(p1), std::fs::metadata(p2)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

pub(crate) fn conflicting_files(stdout: &Redirect, stderr: &Redirect) -> Option<PathBuf> {
    if let (
        Redirect::File {
            path: p1, file: f1, ..
        },
        Redirect::File {
            path: p2, file: f2, ..
        },
    ) = (stdout, stderr)
        && same_file(p1, p2)
        && !Arc::ptr_eq(f1, f2)
    {
        return Some(p1.clone());
    }
    None
}

pub(crate) fn merged_capture(stdout: &Redirect, stderr: &Redirect) -> Option<CaptureKind> {
    match (stdout, stderr) {
        (Redirect::Capture { kind, id: id1 }, Redirect::Capture { id: id2, .. }) if id1 == id2 => {
            Some(*kind)
        }
        _ => None,
    }
}

pub(crate) fn capture_to_value(lua: &Lua, kind: CaptureKind, bytes: &[u8]) -> LuaResult<Value> {
    match kind {
        CaptureKind::Buffer => Ok(Value::Buffer(lua.create_buffer(bytes)?)),
        CaptureKind::String => Ok(Value::String(lua.create_string(bytes)?)),
    }
}

pub(crate) fn bind_alias(
    assigned: Redirect,
    other: Option<&Redirect>,
    slot: Slot,
) -> LuaResult<Redirect> {
    match (&assigned, slot) {
        (Redirect::AliasStdout, Slot::Stdout) => Err(mlua::Error::runtime(
            "proc.STDOUT on :stdout() aliases a stream onto itself; it belongs on :stderr()",
        )),
        (Redirect::AliasStderr, Slot::Stderr) => Err(mlua::Error::runtime(
            "proc.STDERR on :stderr() aliases a stream onto itself; it belongs on :stdout()",
        )),
        (Redirect::AliasStdout | Redirect::AliasStderr, _) => {
            Ok(match other.cloned().unwrap_or(Redirect::Null) {
                Redirect::Inherit(InheritTarget::Same) => Redirect::Inherit(match slot {
                    Slot::Stdout => InheritTarget::Stderr,
                    Slot::Stderr => InheritTarget::Stdout,
                }),
                r => r,
            })
        }
        _ => Ok(assigned),
    }
}

pub fn install(lua: &Lua, exports: &Table) -> LuaResult<()> {
    exports.raw_set("NULL", Redirect::Null)?;
    exports.raw_set("INHERIT", Redirect::Inherit(InheritTarget::Same))?;

    exports.raw_set("OUT", Redirect::Inherit(InheritTarget::Stdout))?;
    exports.raw_set("ERR", Redirect::Inherit(InheritTarget::Stderr))?;

    exports.raw_set("STDOUT", Redirect::AliasStdout)?;
    exports.raw_set("STDERR", Redirect::AliasStderr)?;

    exports.raw_set(
        "file",
        lua.function(
            "proc.file",
            |_, (path, opts): (mlua::LuaString, Option<Table>)| {
                let opts = crate::scripting::opts::Opts::read(
                    "proc.file",
                    opts.map(mlua::Value::Table),
                    &[("append", crate::scripting::opts::Kind::Bool)],
                )?;
                let append = opts.bool("append").unwrap_or(false);
                Ok(Redirect::File {
                    path: PathBuf::from(os_string(&path)),
                    file: Arc::new(Mutex::new(None)),
                    append,
                })
            },
        )?,
    )?;

    exports.raw_set(
        "buffer",
        lua.function("proc.buffer", |_, ()| {
            Ok(Redirect::Capture {
                kind: CaptureKind::Buffer,
                id: next_capture_id(),
            })
        })?,
    )?;

    exports.raw_set(
        "string",
        lua.function("proc.string", |_, ()| {
            Ok(Redirect::Capture {
                kind: CaptureKind::String,
                id: next_capture_id(),
            })
        })?,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_file_rejects_unknown_keys_and_non_booleans() {
        let lua = Lua::new();
        let proc = lua.create_table().unwrap();
        install(&lua, &proc).unwrap();
        lua.globals().set("proc", proc).unwrap();
        let path = std::env::temp_dir().join(format!("ito-opts-{}", std::process::id()));
        lua.globals()
            .set("path", path.to_string_lossy().into_owned())
            .unwrap();
        for opts in [
            "{apend = true}",
            r#"{append = "yes"}"#,
            "{append = true, x = 1}",
        ] {
            let err = lua
                .load(format!(r#"return proc.file(path, {opts})"#))
                .eval::<mlua::Value>()
                .unwrap_err()
                .to_string();
            assert!(err.contains("proc.file: bad option"), "{opts}: {err}");
        }
        lua.load(r#"return proc.file(path, {append = true})"#)
            .eval::<mlua::Value>()
            .unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn alias_of_plain_inherit_names_the_concrete_stream() {
        let inherit = Redirect::Inherit(InheritTarget::Same);
        let r = bind_alias(Redirect::AliasStdout, Some(&inherit), Slot::Stderr).unwrap();
        assert!(matches!(r, Redirect::Inherit(InheritTarget::Stdout)));
        let r = bind_alias(Redirect::AliasStderr, Some(&inherit), Slot::Stdout).unwrap();
        assert!(matches!(r, Redirect::Inherit(InheritTarget::Stderr)));
    }

    #[test]
    fn alias_of_an_unconfigured_stream_is_null() {
        let r = bind_alias(Redirect::AliasStdout, None, Slot::Stderr).unwrap();
        assert!(matches!(r, Redirect::Null));
    }

    #[test]
    fn self_alias_is_rejected() {
        assert!(bind_alias(Redirect::AliasStdout, None, Slot::Stdout).is_err());
        assert!(bind_alias(Redirect::AliasStderr, None, Slot::Stderr).is_err());
    }
}
