use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct CorpusFile {
    pub id: String,

    pub bytes: Vec<u8>,

    pub valid: bool,
}

impl CorpusFile {
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok()
    }
}

fn is_fixture(source: &str, name: &str) -> bool {
    match name {
        "LICENSE" | "REVISION" => false,
        _ => !source.is_empty() && !name.starts_with('.'),
    }
}

pub fn corpus_files() -> Vec<CorpusFile> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<CorpusFile>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path: PathBuf = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
                continue;
            }
            let id = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let (source, rest) = id.split_once('/').unwrap_or(("", &id));
            let name = rest.rsplit('/').next().unwrap();
            if !is_fixture(source, name) {
                continue;
            }
            out.push(CorpusFile {
                valid: !(name.ends_with(".loader-error") || name.ends_with(".single-loader-error")),
                bytes: std::fs::read(&path).expect("readable fixture"),
                id,
            });
        }
    }
    let root = super::tests_dir().join("corpus");
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    assert!(
        !out.is_empty(),
        "tests/corpus is empty (see vendor-corpus.sh)"
    );
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn check_list(name: &str, header: &str, actual: &BTreeSet<String>, total: usize) {
    ito_testkit::check_list_with(
        "YAMLITO_BLESS",
        &super::tests_dir().join(name),
        header,
        actual,
        |e| e.to_string(),
        &format!("{total} inputs"),
    );
}
