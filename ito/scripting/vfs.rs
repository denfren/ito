use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::codec::Array;
use crate::scripting::finder;
use crate::scripting::fswalk::{WalkStep, build_matcher, walk, walk_tree};
use crate::scripting::pathmap::PathMapper;
use mlua::{Lua, Table, UserData, UserDataMethods};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Result<T> = mlua::Result<T>;

enum Action {
    Write(Vec<u8>),

    Remove,
}

pub(crate) fn write_now(
    path: &Path,
    content: &[u8],
    shown: &str,
) -> std::result::Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir for {shown}: {e}"))?;
    }
    std::fs::write(path, content).map_err(|e| format!("write {shown}: {e}"))
}

pub(crate) fn remove_now(path: &Path, shown: &str) -> std::result::Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) if path.symlink_metadata().is_ok_and(|m| m.is_dir()) => {
            Err(format!("remove {shown}: is a directory"))
        }
        Err(e) => Err(format!("remove {shown}: {e}")),
    }
}

fn read_opt(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Default)]
struct Pending {
    actions: BTreeMap<PathBuf, Action>,
}

#[derive(Clone)]
pub struct Vfs {
    mapper: PathMapper,
    pending: Rc<RefCell<Pending>>,
}

impl Vfs {
    pub fn new(root: &Path) -> std::result::Result<Self, String> {
        Ok(Self {
            mapper: PathMapper::new(root).map_err(|e| e.to_string())?,
            pending: Rc::new(RefCell::new(Pending::default())),
        })
    }

    pub(crate) fn resolve(&self, virt: &str) -> Result<PathBuf> {
        Ok(self.mapper.to_real_abs(virt)?)
    }

    pub fn mapper(&self) -> PathMapper {
        self.mapper.clone()
    }

    pub fn flush(&self) -> std::result::Result<(), String> {
        let pending = self.pending.borrow();
        for (path, action) in &pending.actions {
            self.check_target(path, matches!(action, Action::Write(_)))?;
        }
        for (path, action) in &pending.actions {
            let shown = self.mapper.relativize(path);
            match action {
                Action::Write(content) => write_now(path, content, &shown)?,
                Action::Remove => remove_now(path, &shown)?,
            }
        }
        Ok(())
    }

    fn check_target(&self, path: &Path, write: bool) -> std::result::Result<(), String> {
        let shown = self.mapper.relativize(path);
        let verb = if write { "write" } else { "remove" };
        let is_dir = if write {
            path.metadata().is_ok_and(|m| m.is_dir())
        } else {
            path.symlink_metadata().is_ok_and(|m| m.is_dir())
        };
        if is_dir {
            return Err(format!("{verb} {shown}: is a directory"));
        }
        if write {
            let mut anc = path.parent();
            while let Some(a) = anc {
                match a.metadata() {
                    Ok(m) if m.is_dir() => break,
                    Ok(_) => return Err(format!("write {shown}: a parent is not a directory")),
                    Err(_) => anc = a.parent(),
                }
            }
        }
        Ok(())
    }

    fn slot(&self, real: PathBuf, follow_leaf: bool) -> PathBuf {
        if follow_leaf && let Ok(c) = real.canonicalize() {
            return c;
        }
        match (
            real.parent().and_then(|p| p.canonicalize().ok()),
            real.file_name(),
        ) {
            (Some(p), Some(n)) => p.join(n),
            _ => real,
        }
    }

    pub fn changed(&self) -> std::result::Result<Vec<String>, std::io::Error> {
        let pending = self.pending.borrow();
        let mut out: Vec<String> = pending
            .actions
            .iter()
            .filter_map(|(path, action)| match action {
                Action::Write(new) => match read_opt(path) {
                    Ok(Some(old)) => (old != *new).then(|| Ok(self.mapper.relativize(path))),
                    Ok(None) => Some(Ok(self.mapper.relativize(path))),
                    Err(e) => Some(Err(e)),
                },
                Action::Remove => path
                    .symlink_metadata()
                    .is_ok()
                    .then(|| Ok(self.mapper.relativize(path))),
            })
            .collect::<std::result::Result<_, _>>()?;
        out.sort();
        Ok(out)
    }

    pub fn diff(&self) -> std::result::Result<String, std::io::Error> {
        let pending = self.pending.borrow();
        let mut out = String::new();
        for (path, action) in &pending.actions {
            let old = read_opt(path)?;
            let rel = self.mapper.relativize(path);
            let new = match action {
                Action::Write(content) => content.as_slice(),
                Action::Remove => {
                    let Some(old) = old else { continue };
                    match std::str::from_utf8(&old) {
                        Ok(text) if !text.is_empty() => {
                            let diff = similar::TextDiff::from_lines(text, "");
                            out.push_str(
                                &diff
                                    .unified_diff()
                                    .context_radius(3)
                                    .header(&format!("a/{rel}"), "/dev/null")
                                    .to_string(),
                            );
                        }
                        Ok(_) => out.push_str(&format!("--- a/{rel}\n+++ /dev/null\n")),
                        Err(_) => out.push_str(&format!("Binary file a/{rel} deleted\n")),
                    }
                    continue;
                }
            };
            if old.as_deref() == Some(new) {
                continue;
            }
            let is_new_file = old.is_none();
            let old = old.unwrap_or_default();

            if is_new_file && new.is_empty() {
                out.push_str(&format!("--- /dev/null\n+++ b/{rel}\n"));
                continue;
            }
            let (Ok(old), Ok(new)) = (std::str::from_utf8(&old), std::str::from_utf8(new)) else {
                out.push_str(&format!("Binary files a/{rel} and b/{rel} differ\n"));
                continue;
            };
            let diff = similar::TextDiff::from_lines(old, new);
            out.push_str(
                &diff
                    .unified_diff()
                    .context_radius(3)
                    .header(&format!("a/{rel}"), &format!("b/{rel}"))
                    .to_string(),
            );
        }
        Ok(out)
    }
}

pub(crate) fn stat_table(lua: &Lua, path: &Path) -> Result<Option<Table>> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(mlua::Error::runtime(format!("stat: {e}"))),
    };
    let t = lua.create_table()?;
    let kind = if meta.is_file() {
        "file"
    } else if meta.is_dir() {
        "dir"
    } else {
        "other"
    };
    t.set("kind", kind)?;
    t.set("size", meta.len())?;
    if let Some(secs) = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
    {
        t.set("mtime", secs.as_secs())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        t.set("mode", meta.permissions().mode() & 0o7777)?;
    }
    Ok(Some(t))
}

pub struct RootedSource {
    mapper: PathMapper,

    start: PathBuf,
}

impl finder::Source for RootedSource {
    fn start(&self) -> PathBuf {
        self.start.clone()
    }

    fn renderer(&self) -> finder::Renderer {
        let mapper = self.mapper.clone();
        std::sync::Arc::new(move |path| mapper.contained(path).then(|| mapper.to_virtual(path)))
    }

    fn always_follow(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct Finder(finder::Finder<RootedSource>);

impl UserData for Finder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "finder");
        finder::add_methods(methods, |f: &Finder| &f.0);
    }
}

pub fn register(lua: &Lua, vfs: &Vfs) -> Result<()> {
    let module = lua.create_table()?;

    let v = vfs.clone();
    module.set(
        "list",
        lua.function(
            "fs.list",
            move |_, dir: Option<String>| -> Result<Array<String>> {
                let dir = dir.unwrap_or_default();
                let real = v.resolve(&dir)?;
                let entries = std::fs::read_dir(&real)
                    .map_err(|e| mlua::Error::runtime(format!("list {dir:?}: {e}")))?;
                let mut out: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    let p = entry.path();
                    if v.mapper.contained(&p) {
                        out.push(v.mapper.to_virtual(&p));
                    }
                }
                out.sort();
                Ok(Array(out))
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "walk",
        lua.function(
            "fs.walk",
            move |lua, dir: Option<String>| -> Result<Array<Table>> {
                let given = dir.as_deref().unwrap_or("");
                let start = v.resolve(given)?;
                if !start.is_dir() {
                    return Err(mlua::Error::runtime(format!(
                        "walk {given:?}: no such directory"
                    )));
                }
                let root = v.mapper.root();
                let mut steps: Vec<WalkStep> = Vec::new();
                let mut ancestors: Vec<PathBuf> =
                    vec![start.canonicalize().unwrap_or_else(|_| start.clone())];
                walk_tree(Some(root), &start, &mut ancestors, &mut steps);

                let mut out = Vec::with_capacity(steps.len());
                for step in steps {
                    let t = lua.create_table()?;

                    let shown = v.mapper.to_virtual(&step.dir);
                    t.set("path", if shown.is_empty() { ".".into() } else { shown })?;
                    t.set("dirs", Array(step.dirs))?;
                    t.set("files", Array(step.files))?;
                    out.push(t);
                }
                Ok(Array(out))
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "glob",
        lua.function(
            "fs.glob",
            move |_, pattern: String| -> Result<Array<String>> {
                let matcher = build_matcher(&v.mapper.glob_pattern(&pattern)?)?;
                let mut files: Vec<PathBuf> = Vec::new();
                let root = v.mapper.root();
                let mut ancestors: Vec<PathBuf> = vec![root.to_path_buf()];
                walk(Some(root), root, &mut ancestors, &mut files);
                files.sort();
                let mut out: Vec<String> = files
                    .iter()
                    .filter(|p| matcher.is_match(p))
                    .map(|p| v.mapper.to_virtual(p))
                    .collect();
                out.sort();
                Ok(Array(out))
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "finder",
        lua.function(
            "fs.finder",
            move |_, dir: Option<String>| -> Result<Finder> {
                let start = v.resolve(dir.as_deref().unwrap_or(""))?;
                Ok(Finder(finder::Finder::new(RootedSource {
                    mapper: v.mapper.clone(),
                    start,
                })))
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "read",
        lua.function(
            "fs.read",
            move |lua, path: String| -> Result<mlua::LuaString> {
                let real = v.resolve(&path)?;
                let bytes = std::fs::read(&real)
                    .map_err(|e| mlua::Error::runtime(format!("read {path}: {e}")))?;
                lua.create_string(bytes)
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "stat",
        lua.function(
            "fs.stat",
            move |lua, path: String| -> Result<Option<Table>> {
                let real = v.resolve(&path)?;
                stat_table(lua, &real)
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "write",
        lua.function(
            "fs.write",
            move |_, (path, content): (String, mlua::LuaString)| -> Result<()> {
                let real = v.slot(v.resolve(&path)?, true);
                v.check_target(&real, true).map_err(mlua::Error::runtime)?;
                v.pending
                    .borrow_mut()
                    .actions
                    .insert(real, Action::Write(content.as_bytes().to_vec()));
                Ok(())
            },
        )?,
    )?;

    let v = vfs.clone();
    module.set(
        "remove",
        lua.function("fs.remove", move |_, path: String| -> Result<()> {
            let real = v.slot(v.resolve(&path)?, false);
            v.check_target(&real, false).map_err(mlua::Error::runtime)?;
            v.pending.borrow_mut().actions.insert(real, Action::Remove);
            Ok(())
        })?,
    )?;

    let v = vfs.clone();
    module.set(
        "exists",
        lua.function("fs.exists", move |_, path: String| -> Result<bool> {
            let real = v.resolve(&path)?;
            Ok(real.metadata().is_ok())
        })?,
    )?;

    let v = vfs.clone();
    module.set(
        "is_file",
        lua.function("fs.is_file", move |_, path: String| -> Result<bool> {
            let real = v.resolve(&path)?;
            Ok(real.metadata().map(|m| m.is_file()).unwrap_or(false))
        })?,
    )?;

    let v = vfs.clone();
    module.set(
        "is_dir",
        lua.function("fs.is_dir", move |_, path: String| -> Result<bool> {
            let real = v.resolve(&path)?;
            Ok(real.metadata().map(|m| m.is_dir()).unwrap_or(false))
        })?,
    )?;

    let v = vfs.clone();
    module.set(
        "is_symlink",
        lua.function("fs.is_symlink", move |_, path: String| -> Result<bool> {
            let real = v.resolve(&path)?;
            Ok(real
                .symlink_metadata()
                .map(|m| m.is_symlink())
                .unwrap_or(false))
        })?,
    )?;

    lua.globals().set("fs", module)?;
    Ok(())
}
