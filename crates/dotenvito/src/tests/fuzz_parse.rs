use std::path::{Path, PathBuf};

use ito_testkit::{Rng, env_iters, run_mutations};

use crate::*;

const TOKENS: &[&str] = &[
    "\n", "\r\n", "\r", " ", "\t", "=", "#", " #", "'", "\"", "`", "\\", "\\\n", "$", "${", "}",
    ":-", ":?", "export ", "A=", "é", "\u{feff}", "\0",
];

fn mutate(rng: &mut Rng, source: &str) -> String {
    let mut chars: Vec<char> = source.chars().collect();
    for _ in 0..1 + rng.below(3) {
        match rng.below(7) {
            0 if !chars.is_empty() => {
                let at = rng.below(chars.len());
                chars.remove(at);
            }
            1 | 2 => {
                let at = rng.below(chars.len() + 1);
                let token: Vec<char> = TOKENS[rng.below(TOKENS.len())].chars().collect();
                chars.splice(at..at, token);
            }
            3 if !chars.is_empty() => {
                let from = rng.below(chars.len());
                let len = 1 + rng.below(8.min(chars.len() - from));
                chars.drain(from..from + len);
            }
            4 if !chars.is_empty() => {
                let from = rng.below(chars.len());
                let len = 1 + rng.below(12.min(chars.len() - from));
                let piece: Vec<char> = chars[from..from + len].to_vec();
                let at = rng.below(chars.len() + 1);
                chars.splice(at..at, piece);
            }
            5 if !chars.is_empty() => {
                let a = rng.below(chars.len());
                let b = rng.below(chars.len());
                chars.swap(a, b);
            }
            6 if !chars.is_empty() => {
                let at = rng.below(chars.len() + 1);
                chars.truncate(at);
            }
            _ => {}
        }
    }
    chars.into_iter().collect()
}

fn collect(dir: &Path, out: &mut Vec<(String, String)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, out);
            continue;
        }
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let Ok(src) = String::from_utf8(bytes) else {
            continue;
        };
        let id = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        out.push((id, src));
    }
}

fn fixtures() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ito/tests/fixtures/dotenv");
    let mut out = Vec::new();
    collect(&dir, &mut out);
    out
}

fn check(src: &str, d: &Dialect) -> Option<String> {
    let strict = parse(src, d);
    let (doc, errors) = parse_recover(src, d);
    if doc.to_string() != src {
        return Some("parse_recover changed the text".into());
    }
    match (&strict, errors.first()) {
        (Ok(_), None) => {}
        (Ok(_), Some(e)) => return Some(format!("parse ok but parse_recover reported {e}")),
        (Err(e), Some(first)) if e == first => {}
        (Err(e), Some(first)) => {
            return Some(format!(
                "first error differs: parse {e:?}, parse_recover {first:?}"
            ));
        }
        (Err(_), None) => return Some("parse failed but parse_recover reported no error".into()),
    }
    if let Ok(strict_doc) = &strict
        && strict_doc.to_string() != src
    {
        return Some("parse changed the text".into());
    }
    if errors
        .iter()
        .any(|e| e.location.line == 0 || e.location.column == 0)
    {
        return Some("an error has a zero line or column".into());
    }
    None
}

#[test]
fn mutated_fixtures_follow_the_recovery_contract_in_every_preset() {
    let fixtures = fixtures();
    assert!(
        fixtures.len() >= 25,
        "only {} fixtures found",
        fixtures.len()
    );
    let corpus: Vec<String> = fixtures.iter().map(|(_, s)| s.clone()).collect();
    let rounds = env_iters("DOTENVITO_FUZZ_ITERS", 8);
    let dialects = [
        ("strict", Dialect::strict()),
        ("compose", Dialect::compose()),
        ("node", Dialect::node()),
        ("systemd", Dialect::systemd()),
        ("posix", Dialect::posix()),
    ];
    for (name, d) in &dialects {
        for (id, src) in &fixtures {
            assert_eq!(
                check(src, d),
                None,
                "{name}: fixture {id} broke the contract"
            );
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let iters = rounds * corpus.len();
        run_mutations(&mut rng, &corpus, iters, mutate, |src| {
            check(src, d).map(|reason| format!("{name}: {reason}"))
        });
    }
}
