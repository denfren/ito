use crate::{Value, parse, parse_recover};
use ito_testkit::StarRng;

const SNIPPETS: &[&str] = &[
    "[",
    "]",
    "[[",
    "]]",
    "{",
    "}",
    "=",
    ",",
    ".",
    "\"",
    "'",
    "\"\"\"",
    "'''",
    "#",
    "\n",
    "\r\n",
    "\r",
    "\0",
    "\u{feff}",
    "\u{7f}",
    "é",
    "😀",
    "\\",
    "\\u",
    "1e",
    "0x",
    "+",
    "-",
    "inf",
    "nan",
    "1979-05-27T07:32:00Z",
    " = ",
    "a.b.c",
];

fn mutate(rng: &mut StarRng, src: &str) -> String {
    let mut s = src.to_string();
    for _ in 0..1 + rng.below(4) {
        let bounds: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        let at = bounds[rng.below(bounds.len())];
        match rng.below(4) {
            0 => s.insert_str(at, SNIPPETS[rng.below(SNIPPETS.len())]),
            1 => {
                if let Some(c) = s[at..].chars().next() {
                    s.replace_range(at..at + c.len_utf8(), "");
                }
            }
            2 => {
                let end = bounds[bounds.len() - 1].min(at + rng.below(20));
                let end = bounds
                    .iter()
                    .copied()
                    .find(|b| *b >= end)
                    .unwrap_or(s.len());
                s.truncate(end);
            }
            _ => {
                let end = bounds
                    .iter()
                    .copied()
                    .find(|b| *b >= at + rng.below(30))
                    .unwrap_or(s.len());
                let chunk = s[at..end].to_string();
                s.insert_str(at, &chunk);
            }
        }
    }
    s
}

fn check(src: &str, ctx: &str) {
    let (tree, errors) = parse_recover(src);
    assert_eq!(
        tree.emit(),
        src,
        "recover round-trip broke ({ctx}): {src:?}"
    );
    match parse(src) {
        Ok(t) => {
            assert!(
                errors.is_empty(),
                "parse ok but recover errors ({ctx}): {src:?}"
            );
            assert_eq!(t.emit(), src, "round-trip broke ({ctx}): {src:?}");
            let _ = Value::from_tree(&t);
        }
        Err(_) => assert!(
            !errors.is_empty(),
            "parse err but no recover error ({ctx}): {src:?}"
        ),
    }

    let mut last = 0;
    for e in &errors {
        let o = u32::from(e.offset) as usize;
        assert!(
            o <= src.len() && o >= last,
            "bad error offsets ({ctx}): {src:?}"
        );
        last = o;
    }
}

#[test]
fn mutated_corpus_never_panics_and_round_trips() {
    let iters: usize = std::env::var("TOMLITO_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let seed: u64 = std::env::var("TOMLITO_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x70_6D_6C);
    let mut rng = StarRng(seed | 1);
    for case in crate::tests::common::cases() {
        let Ok(src) = String::from_utf8(case.toml.clone()) else {
            continue;
        };
        for i in 0..iters {
            let m = mutate(&mut rng, &src);
            check(&m, &format!("{} #{i} seed {seed} iters {iters}", case.id));
        }
    }
}

#[test]
fn random_snippet_soup() {
    let mut rng = StarRng(0xC0FFEE);
    for i in 0..5_000 {
        let n = 1 + rng.below(12);
        let s: String = (0..n)
            .map(|_| SNIPPETS[rng.below(SNIPPETS.len())])
            .collect();
        check(&s, &format!("soup #{i}"));
    }
}
