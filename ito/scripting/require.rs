use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Result as IoResult;
use std::path::{Component, Path, PathBuf};
use std::result::Result as StdResult;

use mlua::luau::{NavigateError, Require};
use mlua::{Function, Lua, Result};

const CHUNK_PREFIX: &str = "@";

const FILE_EXTENSIONS: &[&str] = &["luau", "lua"];

const CONFIG_FILENAME: &str = ".luaurc";

type Resolution = StdResult<Option<PathBuf>, String>;

#[derive(Debug)]
pub struct ItoRequirer {
    root: PathBuf,

    abs_path: PathBuf,

    resolved: Option<Resolution>,
}

impl ItoRequirer {
    pub fn new(root: PathBuf) -> Self {
        let root = root
            .canonicalize()
            .unwrap_or_else(|_| normalize_path(&root));
        Self {
            root,
            abs_path: PathBuf::new(),
            resolved: None,
        }
    }

    fn within_root(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    fn config_path(&self) -> Option<PathBuf> {
        (self.within_root(&self.abs_path) && self.abs_path.is_dir())
            .then(|| self.abs_path.join(CONFIG_FILENAME))
    }

    fn jump_to(&mut self, path: PathBuf, what: &str) -> StdResult<(), NavigateError> {
        let path = normalize_path(&path);
        if !self.within_root(&path) {
            return Err(NavigateError::Other(mlua::Error::runtime(format!(
                "{what} escapes the script root '{}': '{}'",
                self.root.display(),
                path.display()
            ))));
        }
        self.resolved = Some(self.resolve_module(&path));
        self.abs_path = path;
        Ok(())
    }

    fn resolve_module(&self, path: &Path) -> Resolution {
        let mut checked: Vec<PathBuf> = Vec::new();
        let mut matches: Vec<PathBuf> = Vec::new();

        let has_lua_ext = matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("lua") | Some("luau")
        );

        if has_lua_ext {
            checked.push(path.to_path_buf());
            if path.is_file() {
                matches.push(path.to_path_buf());
            }
        } else {
            if path != self.root {
                for ext in FILE_EXTENSIONS {
                    let mut name = OsString::from(path.as_os_str());
                    name.push(format!(".{ext}"));
                    let candidate = PathBuf::from(name);
                    checked.push(candidate.clone());
                    if candidate.is_file() {
                        matches.push(candidate);
                    }
                }
            }

            if path.is_dir() {
                for ext in FILE_EXTENSIONS {
                    let candidate = path.join(format!("init.{ext}"));
                    checked.push(candidate.clone());
                    if candidate.is_file() {
                        matches.push(candidate);
                    }
                }
            }
        }

        match matches.len() {
            1 => {
                let file = matches.pop().unwrap();
                let real = file
                    .canonicalize()
                    .map_err(|e| format!("could not resolve module '{}': {e}", file.display()))?;
                if !self.within_root(&real) {
                    return Err(format!(
                        "module '{}' resolves outside the script root '{}': '{}'",
                        file.display(),
                        self.root.display(),
                        real.display()
                    ));
                }
                Ok(Some(real))
            }
            0 => {
                if !has_lua_ext && path.is_dir() {
                    return Ok(None);
                }
                let listed = checked
                    .iter()
                    .map(|p| format!("  {}", p.display()))
                    .collect::<Vec<_>>()
                    .join("\n");
                Err(format!(
                    "no module found for '{}'; checked:\n{listed}",
                    path.display()
                ))
            }
            _ => {
                let listed = matches
                    .iter()
                    .map(|p| format!("  {}", p.display()))
                    .collect::<Vec<_>>()
                    .join("\n");
                Err(format!(
                    "ambiguous module for '{}'; multiple files match:\n{listed}",
                    path.display()
                ))
            }
        }
    }
}

impl Require for ItoRequirer {
    fn is_require_allowed(&self, chunk_name: &str) -> bool {
        chunk_name.starts_with(CHUNK_PREFIX)
    }

    fn reset(&mut self, chunk_name: &str) -> StdResult<(), NavigateError> {
        let stripped = chunk_name
            .strip_prefix(CHUNK_PREFIX)
            .ok_or(NavigateError::NotFound)?;
        let mut abs = normalize_path(Path::new(normalize_chunk_name(stripped)));

        if matches!(
            abs.extension().and_then(|s| s.to_str()),
            Some("lua" | "luau")
        ) {
            abs.set_extension("");
        }

        if abs.file_stem().is_some_and(|s| s == "init") && abs.parent() != Some(&self.root) {
            abs.pop();
        }
        self.abs_path = abs;

        self.resolved = None;
        Ok(())
    }

    fn jump_to_alias(&mut self, path: &str) -> StdResult<(), NavigateError> {
        self.jump_to(PathBuf::from(path), "alias")
    }

    fn to_parent(&mut self) -> StdResult<(), NavigateError> {
        let mut abs_path = self.abs_path.clone();
        if !abs_path.pop() {
            return Err(NavigateError::NotFound);
        }

        if !self.within_root(&abs_path) {
            return Err(NavigateError::NotFound);
        }
        self.resolved = Some(self.resolve_module(&abs_path));
        self.abs_path = abs_path;
        Ok(())
    }

    fn to_child(&mut self, name: &str) -> StdResult<(), NavigateError> {
        let abs_path = self.abs_path.join(name);
        if !self.within_root(&abs_path) {
            return Err(NavigateError::Other(mlua::Error::runtime(format!(
                "require escapes the script root '{}': '{}'",
                self.root.display(),
                abs_path.display()
            ))));
        }
        self.resolved = Some(self.resolve_module(&abs_path));
        self.abs_path = abs_path;
        Ok(())
    }

    fn has_module(&self) -> bool {
        match &self.resolved {
            Some(Ok(Some(file))) => file.is_file(),

            Some(Err(_)) => true,
            _ => false,
        }
    }

    fn cache_key(&self) -> String {
        match &self.resolved {
            Some(Ok(Some(file))) => file.display().to_string(),
            _ => self.abs_path.display().to_string(),
        }
    }

    fn has_config(&self) -> bool {
        self.config_path().is_some_and(|p| p.is_file())
    }

    fn config(&self) -> IoResult<Vec<u8>> {
        let path = self.config_path().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no config in this context")
        })?;
        std::fs::read(path)
    }

    fn loader(&self, lua: &Lua) -> Result<Function> {
        match &self.resolved {
            Some(Ok(Some(file))) => lua
                .load(file.as_path())
                .set_name(format!("{CHUNK_PREFIX}{}", file.display()))
                .into_function(),
            Some(Err(msg)) => Err(mlua::Error::runtime(msg.clone())),
            _ => Err(mlua::Error::runtime(format!(
                "no module found for '{}'",
                self.abs_path.display()
            ))),
        }
    }
}

fn normalize_chunk_name(chunk_name: &str) -> &str {
    if let Some((path, line)) = chunk_name.rsplit_once(':')
        && line.parse::<u32>().is_ok()
    {
        return path;
    }
    chunk_name
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut components = VecDeque::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(..) | Component::RootDir => components.push_back(comp),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(components.back(), None | Some(Component::ParentDir)) {
                    components.push_back(Component::ParentDir);
                } else if matches!(components.back(), Some(Component::Normal(..))) {
                    components.pop_back();
                }
            }
            Component::Normal(..) => components.push_back(comp),
        }
    }
    components.into_iter().collect()
}

pub fn register(lua: &Lua, root: PathBuf) -> Result<()> {
    let require = lua.create_require_function(ItoRequirer::new(root))?;
    lua.globals().raw_set("require", require)?;
    Ok(())
}
