use std::path::{Component, Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PathError {
    #[error("canonicalize {path}: {source}")]
    Canonicalize {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("not a directory: {0}")]
    NotADirectory(PathBuf),

    #[error("path is absolute or escapes the root: {0}")]
    Escape(String),
}

impl From<PathError> for mlua::Error {
    fn from(e: PathError) -> Self {
        mlua::Error::runtime(e.to_string())
    }
}

type Result<T> = std::result::Result<T, PathError>;

#[derive(Clone)]
pub struct PathMapper {
    root: PathBuf,
}

impl PathMapper {
    pub fn new(root: &Path) -> Result<Self> {
        let canonical = root
            .canonicalize()
            .map_err(|source| PathError::Canonicalize {
                path: root.to_path_buf(),
                source,
            })?;
        if !canonical.is_dir() {
            return Err(PathError::NotADirectory(canonical));
        }
        Ok(Self { root: canonical })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lexical(virt: &str) -> Option<PathBuf> {
        let mut rel = PathBuf::new();
        for comp in Path::new(virt).components() {
            match comp {
                Component::RootDir | Component::Prefix(_) => return None,
                Component::CurDir => {}
                Component::ParentDir => {
                    if !rel.pop() {
                        return None;
                    }
                }
                Component::Normal(seg) => rel.push(seg),
            }
        }
        Some(rel)
    }

    pub fn to_real_abs(&self, virt: &str) -> Result<PathBuf> {
        let rel = Self::lexical(virt).ok_or_else(|| PathError::Escape(virt.to_string()))?;
        let real = self.root.join(rel);
        if !self.contained(&real) {
            return Err(PathError::Escape(virt.to_string()));
        }
        Ok(real)
    }

    pub fn glob_pattern(&self, virt: &str) -> Result<String> {
        let rel = Self::lexical(virt).ok_or_else(|| PathError::Escape(virt.to_string()))?;
        let root = globset::escape(&self.root.to_string_lossy());
        Ok(format!("{root}/{}", rel.to_string_lossy()))
    }

    pub fn to_real_relative(&self, virt: &str) -> Result<PathBuf> {
        let abs = self.to_real_abs(virt)?;
        Ok(abs
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .unwrap_or(abs))
    }

    pub fn relativize(&self, real: &Path) -> String {
        real.strip_prefix(&self.root)
            .map(|rel| rel.to_string_lossy().into_owned())
            .unwrap_or_else(|_| real.to_string_lossy().into_owned())
    }

    pub fn to_virtual(&self, real: &Path) -> String {
        match real.strip_prefix(&self.root) {
            Ok(rest) => rest.to_string_lossy().into_owned(),
            Err(_) => real.to_string_lossy().into_owned(),
        }
    }

    pub fn contained(&self, real: &Path) -> bool {
        let mut probe = real;
        loop {
            if let Ok(canonical) = probe.canonicalize() {
                return canonical.starts_with(&self.root);
            }
            match probe.parent() {
                Some(parent) => probe = parent,

                None => return false,
            }
        }
    }
}
