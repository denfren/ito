use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::codec::Array;
use crate::scripting::finder;
use crate::scripting::fswalk::{WalkStep, build_matcher, walk, walk_tree};
use crate::scripting::vfs::{remove_now, stat_table, write_now};
use mlua::{Lua, Table, UserData, UserDataMethods};
use std::path::{Path, PathBuf};

type Result<T> = mlua::Result<T>;

fn absolutize(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[derive(Clone)]
struct OutStyle {
    prefix: Option<String>,

    root: PathBuf,
}

impl OutStyle {
    fn new(given: &str, root: PathBuf) -> Self {
        let prefix = if Path::new(given).is_absolute() {
            None
        } else {
            let trimmed = given.trim_end_matches('/');
            match trimmed {
                "" | "." => Some(String::new()),
                other => Some(other.to_string()),
            }
        };
        Self { prefix, root }
    }

    fn absolute() -> Self {
        Self {
            prefix: None,
            root: PathBuf::new(),
        }
    }

    fn render(&self, path: &Path) -> String {
        let Some(prefix) = self.prefix.as_deref() else {
            return path.to_string_lossy().into_owned();
        };
        let descent = path.strip_prefix(&self.root).unwrap_or(path);
        if descent.as_os_str().is_empty() {
            return if prefix.is_empty() {
                ".".to_string()
            } else {
                prefix.to_string()
            };
        }
        let descent = descent.to_string_lossy();
        if prefix.is_empty() {
            descent.into_owned()
        } else {
            format!("{prefix}/{descent}")
        }
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::result::Result<(), String> {
    fn inner(
        from: &Path,
        to: &Path,
        ancestors: &mut Vec<PathBuf>,
    ) -> std::result::Result<(), String> {
        std::fs::create_dir_all(to).map_err(|e| format!("mkdir {}: {e}", to.display()))?;
        let entries =
            std::fs::read_dir(from).map_err(|e| format!("list {}: {e}", from.display()))?;
        for entry in entries.flatten() {
            let src = entry.path();
            let Some(name) = src.file_name() else {
                continue;
            };
            let dst = to.join(name);

            let Ok(canonical) = src.canonicalize() else {
                continue;
            };
            let meta = std::fs::metadata(&canonical)
                .map_err(|e| format!("stat {}: {e}", canonical.display()))?;
            if meta.is_dir() {
                if ancestors.contains(&canonical) {
                    continue;
                }

                if to.canonicalize().is_ok_and(|t| canonical.starts_with(&t)) {
                    continue;
                }
                ancestors.push(canonical.clone());
                inner(&canonical, &dst, ancestors)?;
                ancestors.pop();
            } else {
                std::fs::copy(&canonical, &dst).map(|_| ()).map_err(|e| {
                    format!("copy {} -> {}: {e}", canonical.display(), dst.display())
                })?;
            }
        }
        Ok(())
    }

    let mut ancestors = vec![from.canonicalize().unwrap_or_else(|_| from.to_path_buf())];
    inner(from, to, &mut ancestors)
}

pub struct HostSource {
    start: PathBuf,
    out: OutStyle,
}

impl finder::Source for HostSource {
    fn start(&self) -> PathBuf {
        self.start.clone()
    }

    fn renderer(&self) -> finder::Renderer {
        let out = self.out.clone();
        std::sync::Arc::new(move |path| Some(out.render(path)))
    }
}

#[derive(Clone)]
pub struct Finder(finder::Finder<HostSource>);

impl UserData for Finder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "finder");
        finder::add_methods_with_follow(methods, |f: &Finder| &f.0);
    }
}

pub fn register(lua: &Lua) -> Result<()> {
    let module = lua.create_table()?;

    module.set(
        "cwd",
        lua.function("fs.cwd", |_, ()| -> Result<String> {
            let dir =
                std::env::current_dir().map_err(|e| mlua::Error::runtime(format!("cwd: {e}")))?;
            Ok(dir.to_string_lossy().into_owned())
        })?,
    )?;

    module.set(
        "canonicalize",
        lua.function("fs.canonicalize", |_, path: String| -> Result<String> {
            let resolved = std::fs::canonicalize(&path)
                .map_err(|e| mlua::Error::runtime(format!("canonicalize {path}: {e}")))?;
            Ok(resolved.to_string_lossy().into_owned())
        })?,
    )?;

    module.set(
        "readlink",
        lua.function("fs.readlink", |_, path: String| -> Result<String> {
            let target = std::fs::read_link(&path)
                .map_err(|e| mlua::Error::runtime(format!("readlink {path}: {e}")))?;
            Ok(target.to_string_lossy().into_owned())
        })?,
    )?;

    #[cfg(unix)]
    module.set(
        "symlink",
        lua.function(
            "fs.symlink",
            |_, (target, path): (String, String)| -> Result<()> {
                if let Some(parent) = Path::new(&path).parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        mlua::Error::runtime(format!("symlink {path}: {}: {e}", parent.display()))
                    })?;
                }
                std::os::unix::fs::symlink(&target, &path)
                    .map_err(|e| mlua::Error::runtime(format!("symlink {path} -> {target}: {e}")))
            },
        )?,
    )?;

    module.set(
        "list",
        lua.function(
            "fs.list",
            |_, dir: Option<String>| -> Result<Array<String>> {
                let dir = dir.unwrap_or_else(|| ".".into());
                let abs = absolutize(Path::new(&dir));
                let style = OutStyle::new(&dir, abs.clone());
                let entries = std::fs::read_dir(&abs)
                    .map_err(|e| mlua::Error::runtime(format!("list {dir}: {e}")))?;
                let mut out: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    out.push(style.render(&entry.path()));
                }
                out.sort();
                Ok(Array(out))
            },
        )?,
    )?;

    module.set(
        "walk",
        lua.function(
            "fs.walk",
            |lua, dir: Option<String>| -> Result<Array<Table>> {
                let given = dir.as_deref().unwrap_or(".");
                let start = absolutize(Path::new(given));
                if !start.is_dir() {
                    return Err(mlua::Error::runtime(format!(
                        "walk {given}: no such directory"
                    )));
                }
                let style = OutStyle::new(given, start.clone());
                let mut steps: Vec<WalkStep> = Vec::new();
                let mut ancestors: Vec<PathBuf> =
                    vec![start.canonicalize().unwrap_or_else(|_| start.clone())];
                walk_tree(None, &start, &mut ancestors, &mut steps);

                let mut out = Vec::with_capacity(steps.len());
                for step in steps {
                    let t = lua.create_table()?;
                    t.set("path", style.render(&step.dir))?;
                    t.set("dirs", Array(step.dirs))?;
                    t.set("files", Array(step.files))?;
                    out.push(t);
                }
                Ok(Array(out))
            },
        )?,
    )?;

    module.set(
        "glob",
        lua.function("fs.glob", |_, pattern: String| -> Result<Array<String>> {
            let comps: Vec<&str> = pattern.split('/').collect();
            let lit = comps[..comps.len() - 1]
                .iter()
                .take_while(|c| !c.contains(['*', '?', '[', ']', '{', '}', '\\']))
                .count();
            let prefix = comps[..lit].join("/");
            let rest = comps[lit..].join("/");
            let given = if prefix.is_empty() && !pattern.starts_with('/') {
                "."
            } else if prefix.is_empty() {
                "/"
            } else {
                &prefix
            };
            let start = absolutize(Path::new(given));
            let esc = globset::escape(&start.to_string_lossy());
            let matcher = build_matcher(&format!("{}/{rest}", esc.trim_end_matches('/')))?;
            let style = if Path::new(&pattern).is_absolute() {
                OutStyle::absolute()
            } else {
                OutStyle::new(given, start.clone())
            };
            let mut files: Vec<PathBuf> = Vec::new();
            let mut ancestors: Vec<PathBuf> =
                vec![start.canonicalize().unwrap_or_else(|_| start.clone())];
            walk(None, &start, &mut ancestors, &mut files);
            let mut out: Vec<String> = files
                .iter()
                .filter(|p| matcher.is_match(p))
                .map(|p| style.render(p))
                .collect();
            out.sort();
            Ok(Array(out))
        })?,
    )?;

    module.set(
        "finder",
        lua.function("fs.finder", |_, dir: Option<String>| -> Result<Finder> {
            let given = dir.as_deref().unwrap_or(".");
            let start = absolutize(Path::new(given));
            Ok(Finder(finder::Finder::new(HostSource {
                out: OutStyle::new(given, start.clone()),
                start,
            })))
        })?,
    )?;

    module.set(
        "read",
        lua.function("fs.read", |lua, path: String| -> Result<mlua::LuaString> {
            let bytes = std::fs::read(&path)
                .map_err(|e| mlua::Error::runtime(format!("read {path}: {e}")))?;
            lua.create_string(bytes)
        })?,
    )?;

    module.set(
        "write",
        lua.function(
            "fs.write",
            |_, (path, content): (String, mlua::LuaString)| -> Result<()> {
                write_now(Path::new(&path), &content.as_bytes(), &path)
                    .map_err(mlua::Error::runtime)
            },
        )?,
    )?;

    module.set(
        "append",
        lua.function(
            "fs.append",
            |_, (path, content): (String, mlua::LuaString)| -> Result<()> {
                use std::io::Write;
                if let Some(parent) = Path::new(&path).parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| mlua::Error::runtime(format!("append {path}: {e}")))?;
                }
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| f.write_all(&content.as_bytes()))
                    .map_err(|e| mlua::Error::runtime(format!("append {path}: {e}")))
            },
        )?,
    )?;

    module.set(
        "stat",
        lua.function("fs.stat", |lua, path: String| -> Result<Option<Table>> {
            stat_table(lua, Path::new(&path))
        })?,
    )?;

    #[cfg(unix)]
    module.set(
        "chmod",
        lua.function("fs.chmod", |_, (path, mode): (String, u32)| -> Result<()> {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .map_err(|e| mlua::Error::runtime(format!("chmod {path}: {e}")))
        })?,
    )?;

    for (name, is_dir) in [("temp_dir", true), ("temp_file", false)] {
        module.set(
            name,
            lua.function(
                format!("fs.{name}"),
                move |_, prefix: Option<String>| -> Result<String> {
                    let prefix = prefix.unwrap_or_else(|| "ito".into());
                    if prefix.contains(['/', '\\']) {
                        return Err(mlua::Error::runtime(format!(
                            "{name}: prefix must not contain a path separator"
                        )));
                    }
                    for _ in 0..100 {
                        let p = std::env::temp_dir()
                            .join(format!("{prefix}-{:016x}", rand::random::<u64>()));
                        let made = if is_dir {
                            std::fs::create_dir(&p)
                        } else {
                            std::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&p)
                                .map(|_| ())
                        };
                        match made {
                            Ok(()) => return Ok(p.to_string_lossy().into_owned()),
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                            Err(e) => return Err(mlua::Error::runtime(format!("{name}: {e}"))),
                        }
                    }
                    Err(mlua::Error::runtime(format!(
                        "{name}: no unused name found"
                    )))
                },
            )?,
        )?;
    }

    module.set(
        "write_new",
        lua.function(
            "fs.write_new",
            |_, (path, content): (String, Option<mlua::LuaString>)| -> Result<bool> {
                let p = Path::new(&path);
                if let Some(parent) = p.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        mlua::Error::runtime(format!("write_new {path}: {}: {e}", parent.display()))
                    })?;
                }
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(p)
                {
                    Ok(mut f) => {
                        use std::io::Write;
                        let bytes = content.as_ref().map(|c| c.as_bytes());
                        f.write_all(bytes.as_deref().unwrap_or_default())
                            .map_err(|e| mlua::Error::runtime(format!("write_new {path}: {e}")))?;
                        Ok(true)
                    }

                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        if p.symlink_metadata().map(|m| m.is_file()).unwrap_or(false) {
                            Ok(false)
                        } else {
                            Err(mlua::Error::runtime(format!(
                                "write_new {path}: exists and is not a regular file"
                            )))
                        }
                    }
                    Err(e) => Err(mlua::Error::runtime(format!("write_new {path}: {e}"))),
                }
            },
        )?,
    )?;

    module.set(
        "remove",
        lua.function("fs.remove", |_, path: String| -> Result<()> {
            remove_now(Path::new(&path), &path).map_err(mlua::Error::runtime)
        })?,
    )?;

    module.set(
        "mkdir",
        lua.function("fs.mkdir", |_, path: String| -> Result<()> {
            std::fs::create_dir_all(&path)
                .map_err(|e| mlua::Error::runtime(format!("mkdir {path}: {e}")))
        })?,
    )?;

    module.set(
        "remove_all",
        lua.function("fs.remove_all", |_, path: String| -> Result<()> {
            let p = Path::new(&path);
            let res = match p.symlink_metadata() {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
                Ok(_) => std::fs::remove_file(p),
                Err(e) => Err(e),
            };
            match res {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(mlua::Error::runtime(format!("remove_all {path}: {e}"))),
            }
        })?,
    )?;

    module.set(
        "rename",
        lua.function(
            "fs.rename",
            |_, (from, to): (String, String)| -> Result<()> {
                if let Some(parent) = Path::new(&to).parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| mlua::Error::runtime(format!("mkdir for {to}: {e}")))?;
                }
                match std::fs::rename(&from, &to) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                        let (f, t) = (Path::new(&from), Path::new(&to));
                        let res = if f.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                            copy_tree(f, t).and_then(|()| {
                                std::fs::remove_dir_all(f)
                                    .map_err(|e| format!("remove {from}: {e}"))
                            })
                        } else {
                            std::fs::copy(f, t)
                                .and_then(|_| std::fs::remove_file(f))
                                .map_err(|e| format!("{e}"))
                        };
                        res.map_err(|e| mlua::Error::runtime(format!("rename {from} -> {to}: {e}")))
                    }
                    Err(e) => Err(mlua::Error::runtime(format!("rename {from} -> {to}: {e}"))),
                }
            },
        )?,
    )?;

    module.set(
        "copy",
        lua.function("fs.copy", |_, (from, to): (String, String)| -> Result<()> {
            let (from_abs, to_abs) = (absolutize(Path::new(&from)), absolutize(Path::new(&to)));

            if matches!((from_abs.canonicalize(), to_abs.canonicalize()),
                (Ok(a), Ok(b)) if a == b)
            {
                return Err(mlua::Error::runtime(format!(
                    "copy {from} -> {to}: source and destination are the same"
                )));
            }
            if let Some(parent) = to_abs.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| mlua::Error::runtime(format!("mkdir for {to}: {e}")))?;
            }

            let is_dir = std::fs::metadata(&from_abs)
                .map(|m| m.is_dir())
                .unwrap_or(false);
            if is_dir {
                if to_abs.starts_with(&from_abs) {
                    return Err(mlua::Error::runtime(format!(
                        "copy {from} -> {to}: destination is inside the source"
                    )));
                }
                copy_tree(&from_abs, &to_abs).map_err(mlua::Error::runtime)
            } else {
                std::fs::copy(&from_abs, &to_abs)
                    .map(|_| ())
                    .map_err(|e| mlua::Error::runtime(format!("copy {from} -> {to}: {e}")))
            }
        })?,
    )?;

    module.set(
        "exists",
        lua.function("fs.exists", |_, path: String| -> Result<bool> {
            Ok(Path::new(&path).metadata().is_ok())
        })?,
    )?;

    module.set(
        "is_file",
        lua.function("fs.is_file", |_, path: String| -> Result<bool> {
            Ok(Path::new(&path)
                .metadata()
                .map(|m| m.is_file())
                .unwrap_or(false))
        })?,
    )?;

    module.set(
        "is_dir",
        lua.function("fs.is_dir", |_, path: String| -> Result<bool> {
            Ok(Path::new(&path)
                .metadata()
                .map(|m| m.is_dir())
                .unwrap_or(false))
        })?,
    )?;

    module.set(
        "is_symlink",
        lua.function("fs.is_symlink", |_, path: String| -> Result<bool> {
            Ok(Path::new(&path)
                .symlink_metadata()
                .map(|m| m.is_symlink())
                .unwrap_or(false))
        })?,
    )?;

    lua.globals().set("fs", module)?;
    Ok(())
}
