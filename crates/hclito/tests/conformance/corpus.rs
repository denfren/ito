use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use hclito::ast::{Item, duplicates};
use hclito::{Document, ParseOptions, Seg};

fn roots() -> Vec<PathBuf> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut v = vec![here.join("corpus"), here.join("upstream")];
    if let Ok(s) = std::env::var("HCLITO_CORPUS") {
        v.extend(s.split(':').filter(|p| !p.is_empty()).map(PathBuf::from));
    }
    v.into_iter().filter(|p| p.is_dir()).collect()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(
                name.as_str(),
                ".git" | ".terraform" | "target" | "node_modules"
            ) {
                walk(&p, out);
            }
        } else if p.is_file()
            && (name.ends_with(".tf") || name.ends_with(".tfvars") || name.ends_with(".hcl"))
        {
            out.push(p);
        }
    }
}

fn unwrap_go_fuzz(src: &str) -> Option<String> {
    let rest = src.strip_prefix("go test fuzz v1\n")?;
    let lit = rest.trim().strip_prefix("[]byte(")?.strip_suffix(')')?;
    let lit = lit.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = Vec::new();
    let b = lit.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match *b.get(i)? {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'x' => {
                out.push(u8::from_str_radix(lit.get(i + 1..i + 3)?, 16).ok()?);
                i += 2;
            }
            _ => return None,
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn items(d: &Document) -> Vec<(Vec<usize>, Item)> {
    fn walk(body: &hclito::ast::Body, prefix: &[usize], out: &mut Vec<(Vec<usize>, Item)>) {
        for (i, item) in body.items().enumerate() {
            let mut p = prefix.to_vec();
            p.push(i);
            out.push((p.clone(), item.clone()));
            if let Item::Block(b) = &item
                && let Some(inner) = b.body()
            {
                walk(&inner, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&d.body(), &[], &mut out);
    out
}

fn segs(p: &[usize]) -> Vec<Seg<'static>> {
    p.iter().map(|&i| Seg::Index(i)).collect()
}

fn item_signature(item: &Item) -> String {
    match item {
        Item::Attribute(a) => format!("attribute {}", a.name()),
        Item::Block(b) => format!("block {}", b.ident()),
    }
}

fn content_hash(src: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in src.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

struct Case {
    hash: String,

    rel: String,
    path: PathBuf,
    src: String,
}

fn load_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut seen = HashSet::new();
    for r in roots() {
        let mut files = Vec::new();
        walk(&r, &mut files);
        files.sort();
        for path in files {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let src = unwrap_go_fuzz(&raw).unwrap_or(raw);
            let hash = content_hash(&src);
            if !seen.insert(hash.clone()) {
                continue;
            }
            let rel = path.strip_prefix(&r).unwrap_or(&path);
            let rel = rel.display().to_string();
            cases.push(Case {
                hash,
                rel,
                path,
                src,
            });
        }
    }
    cases
}

fn verdicts_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/corpus-verdicts.txt")
}

fn load_verdicts() -> HashMap<String, bool> {
    let text = std::fs::read_to_string(verdicts_path()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (id, v) = l.rsplit_once(' ')?;
            let (hash, _) = id.split_once(':')?;
            Some((hash.to_string(), v == "accept"))
        })
        .collect()
}

#[test]
#[ignore = "input for `just corpus-reference`"]
fn dump_corpus_cases() {
    let Ok(path) = std::env::var("HCLITO_DUMP_CASES") else {
        eprintln!("SKIPPED: set HCLITO_DUMP_CASES=<file> to write corpus cases");
        return;
    };
    let mut out = String::new();
    for c in load_cases() {
        let id = format!("{}:{}", c.hash, c.rel);
        out.push_str(&serde_json::json!({"id": id, "src": c.src}).to_string());
        out.push('\n');
    }
    std::fs::write(path, out).unwrap();
}

#[test]
fn real_world_corpora() {
    let cases = load_cases();
    assert!(
        !(cases.is_empty() && std::env::var_os("ITO_FULL").is_some()),
        "ITO_FULL is set but no corpus was found (HCLITO_CORPUS, `just corpus`)"
    );
    if cases.is_empty() {
        eprintln!(
            "SKIPPED: no real-world corpus found. It is opt-in and not vendored: run \
             `just corpus` (fetches ~1900 files into tests/upstream/) or set HCLITO_CORPUS. \
             Shown with `--nocapture`."
        );
        return;
    }
    let verdicts = load_verdicts();
    let opts = ParseOptions::default();
    let verbose = std::env::var("HCLITO_CORPUS_VERBOSE").is_ok();
    let (mut n, mut valid, mut no_verdict, mut known) = (0usize, 0usize, 0usize, 0usize);
    let (mut false_rejects, mut false_accepts, mut roundtrip, mut edit_fail) =
        (vec![], vec![], vec![], vec![]);
    let (mut hcl_rs_differs, mut false_dups) = (vec![], vec![]);

    for c in cases {
        let (path, src) = (&c.path, &c.src);
        n += 1;
        let d = Document::parse_recover_with(src, &opts);
        if d.tree().emit() != *src {
            roundtrip.push(path.display().to_string());
            continue;
        }
        let diags = d.diagnostics();
        let ours = diags.is_empty();
        let loc = |d: &hclito::ParseError| {
            let (l, c) = d.line_col(src);
            format!("{}:{l}:{c}: {}", path.display(), d.message)
        };
        let go = verdicts.get(&c.hash).copied();
        let dups = duplicates(d.tree());
        if go == Some(true) && !dups.is_empty() {
            false_dups.push(format!("{} ({:?})", path.display(), dups[0].path));
        }
        match go {
            Some(true) if !ours => false_rejects.push(loc(&diags[0])),

            Some(false) if ours && !dups.is_empty() => known += 1,
            Some(false) if ours => false_accepts.push(path.display().to_string()),
            Some(_) => valid += usize::from(ours),
            None => no_verdict += 1,
        }
        if let Some(go) = go
            && hcl::parse(src).is_ok() != go
        {
            hcl_rs_differs.push(format!(
                "{} (Go {}, hcl-rs {})",
                path.display(),
                if go { "accepts" } else { "rejects" },
                if go { "rejects" } else { "accepts" }
            ));
        }

        if ours && go != Some(false) && src.len() < 100_000 {
            let all = items(&d);
            let step = (all.len() / 12).max(1);
            for i in (0..all.len()).step_by(step) {
                let mut e = Document::parse_recover_with(src, &opts);
                let before_items = items(&e);
                let (ipath, item) = before_items[i].clone();
                let sig = item_signature(&item);
                let text = item.syntax().text().to_string();
                let (idx, parent) = ipath.split_last().unwrap();
                let top = ipath[0];
                let before_untouched: Vec<_> = before_items
                    .iter()
                    .filter(|(p, _)| p[0] != top)
                    .map(|(p, it)| (p.clone(), it.syntax().text().to_string()))
                    .collect();
                let step1 = e.remove(&segs(&ipath));
                let ok = step1.is_ok()
                    && e.insert_item(
                        &segs(parent),
                        &text,
                        Some(*idx),
                        &hclito::LayoutOptions::default(),
                    )
                    .is_ok();
                if !ok || !e.diagnostics().is_empty() {
                    edit_fail.push(format!("{} (item {i}: {step1:?})", path.display()));
                    break;
                }
                let after_items = items(&e);
                let after_untouched: Vec<_> = after_items
                    .iter()
                    .filter(|(p, _)| p[0] != top)
                    .map(|(p, it)| (p.clone(), it.syntax().text().to_string()))
                    .collect();
                let restored = after_items
                    .iter()
                    .find(|(p, _)| *p == ipath)
                    .map(|(_, it)| item_signature(it));
                if before_untouched != after_untouched
                    || restored.as_deref() != Some(sig.as_str())
                    || after_items.len() != before_items.len()
                {
                    edit_fail.push(format!(
                        "{} (item {i}: remove+insert changed items outside {:?} or lost the item)",
                        path.display(),
                        ipath
                    ));
                    break;
                }
            }
        }
    }

    eprintln!(
        "corpus: {n} distinct files, {valid} valid for hclito and Go; {} false rejects, {} false accepts, \
         {} round-trip failures, {} edit failures; {known} rejected by Go and hclito only through `ast::duplicates` (repeated attributes); {no_verdict} without a Go verdict{}; \
         hcl-rs disagrees with Go on {} (informational)",
        false_rejects.len(),
        false_accepts.len(),
        roundtrip.len(),
        edit_fail.len(),
        if no_verdict > 0 {
            " (not in corpus-verdicts.txt; `just corpus-reference` if the corpus changed)"
        } else {
            ""
        },
        hcl_rs_differs.len()
    );
    let show = |what: &str, v: &[String]| {
        for s in v.iter().take(if verbose { usize::MAX } else { 8 }) {
            eprintln!("  {what}: {s}");
        }
    };
    show("false reject", &false_rejects);
    show("false accept", &false_accepts);
    show("round-trip", &roundtrip);
    show("edit", &edit_fail);
    show("hcl-rs differs", &hcl_rs_differs);
    assert!(
        roundtrip.is_empty(),
        "byte round-trip must hold for every file"
    );
    assert!(
        false_rejects.is_empty(),
        "hclito rejects files that HashiCorp's parser accepts"
    );
    assert!(
        false_accepts.is_empty(),
        "hclito accepts files that HashiCorp's parser rejects"
    );
    assert!(
        false_dups.is_empty(),
        "ast::duplicates reports files that Go accepts: {false_dups:?}"
    );
    assert!(
        edit_fail.is_empty(),
        "remove/re-insert must keep valid files valid"
    );
}
