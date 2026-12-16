use globset::{Glob, GlobBuilder, GlobMatcher};
use std::path::{Path, PathBuf};

type Result<T> = mlua::Result<T>;

pub(super) fn build_matcher(pattern: &str) -> Result<GlobMatcher> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g: Glob| g.compile_matcher())
        .map_err(|e| mlua::Error::runtime(format!("invalid glob pattern: {e}")))
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

pub(super) fn walk(
    boundary: Option<&Path>,
    dir: &Path,
    ancestors: &mut Vec<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if path.file_name().is_some_and(is_hidden) {
            continue;
        }

        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if boundary.is_some_and(|root| !canonical.starts_with(root)) {
            continue;
        }
        let kind = if ft.is_symlink() {
            let Ok(meta) = std::fs::metadata(&canonical) else {
                continue;
            };
            meta.file_type()
        } else {
            ft
        };
        if kind.is_dir() {
            if !ancestors.contains(&canonical) {
                ancestors.push(canonical);
                walk(boundary, &path, ancestors, out);
                ancestors.pop();
            }
        } else if kind.is_file() {
            out.push(path);
        }
    }
}

pub(super) struct WalkStep {
    pub(super) dir: PathBuf,

    pub(super) dirs: Vec<String>,

    pub(super) files: Vec<String>,
}

pub(super) fn walk_tree(
    boundary: Option<&Path>,
    dir: &Path,
    ancestors: &mut Vec<PathBuf>,
    out: &mut Vec<WalkStep>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    let mut dirs: Vec<(String, PathBuf, PathBuf)> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if boundary.is_some_and(|root| !canonical.starts_with(root)) {
            continue;
        }
        let kind = if ft.is_symlink() {
            let Ok(meta) = std::fs::metadata(&canonical) else {
                continue;
            };
            meta.file_type()
        } else {
            ft
        };
        if kind.is_dir() {
            dirs.push((name, path, canonical));
        } else if kind.is_file() {
            files.push(name);
        }
    }

    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    files.sort();

    out.push(WalkStep {
        dir: dir.to_path_buf(),
        dirs: dirs.iter().map(|(n, _, _)| n.clone()).collect(),
        files,
    });

    for (_, path, canonical) in dirs {
        if ancestors.contains(&canonical) {
            continue;
        }
        ancestors.push(canonical);
        walk_tree(boundary, &path, ancestors, out);
        ancestors.pop();
    }
}
