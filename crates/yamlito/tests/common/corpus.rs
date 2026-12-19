use std::collections::BTreeSet;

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
    let root = super::tests_dir().join("corpus");
    let all = ito_testkit::files(&root);
    // 1533 vendored files (hidden dotfiles excluded), including LICENSE and
    // REVISION metadata; the harness itself walks the 1521 fixture files.
    let vendored = all
        .iter()
        .filter(|(_, path)| {
            !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .count();
    assert_eq!(
        vendored, 1533,
        "tests/corpus has the wrong number of vendored files; re-vendor or update this guard"
    );
    let mut out = Vec::new();
    for (id, path) in all {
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
    assert!(
        !out.is_empty(),
        "tests/corpus is empty (see vendor-corpus.sh)"
    );
    assert_eq!(
        out.len(),
        1521,
        "tests/corpus has the wrong number of fixtures; re-vendor or update this guard"
    );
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

/// Like `check_list`, but every entry carries ` -- <reviewed reason>`.
pub fn check_reasoned_list(name: &str, header: &str, actual: &BTreeSet<String>, total: usize) {
    let path = super::tests_dir().join(name);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if std::env::var_os("YAMLITO_BLESS").is_some_and(|v| v == "1") {
        let mut reasons: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for line in existing.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((entry, reason)) = line.split_once(" -- ") {
                reasons.insert(entry.trim().to_string(), reason.trim().to_string());
            }
        }
        let mut text = String::from(header);
        for entry in actual {
            let reason = reasons
                .get(entry)
                .cloned()
                .unwrap_or_else(|| "REVIEW: why this divergence is expected".to_string());
            text.push_str(&format!("{entry} -- {reason}\n"));
        }
        std::fs::write(&path, text).expect("write reasoned list");
        panic!(
            "rewrote {} from YAMLITO_BLESS=1; review the reasons and re-run without it",
            path.display()
        );
    }
    let mut expected = BTreeSet::new();
    for (n, line) in existing.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (entry, reason) = line.split_once(" -- ").unwrap_or_else(|| {
            panic!(
                "{}:{}: expected `<path> <kind> -- <reason>`: {line}",
                path.display(),
                n + 1
            )
        });
        assert!(
            !reason.trim().is_empty(),
            "{}:{}: empty reason for {}",
            path.display(),
            n + 1,
            entry.trim()
        );
        assert!(
            expected.insert(entry.trim().to_string()),
            "{}:{}: duplicate entry {}",
            path.display(),
            n + 1,
            entry.trim()
        );
    }
    let new: Vec<&String> = actual.difference(&expected).collect();
    let fixed: Vec<&String> = expected.difference(actual).collect();
    let mut msg = String::new();
    if !new.is_empty() {
        msg += &format!("{} new entr(ies) without a reviewed reason:\n", new.len());
        for entry in &new {
            msg += &format!("  {entry}\n");
        }
    }
    if !fixed.is_empty() {
        msg += &format!(
            "{} entr(ies) no longer apply; remove them from {} (or re-bless):\n",
            fixed.len(),
            name
        );
        for entry in &fixed {
            msg += &format!("  {entry}\n");
        }
    }
    assert!(
        msg.is_empty(),
        "{msg}({total} inputs, {} listed in {name}; YAMLITO_BLESS=1 rewrites it, review the diff)",
        expected.len()
    );
}
