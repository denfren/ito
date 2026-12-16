use crate::{CommentSlot, ParseOptions, Seg, Value, parse, parse_recover, parse_with};
use ito_testkit::StarRng;

const TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "\\",
    "//",
    "/*",
    "*/",
    "\n",
    "\r\n",
    " ",
    "0",
    "-",
    "1e",
    ".",
    "true",
    "nul",
    "\"\\u",
    "\\ud800",
    "@",
    "\u{feff}",
    "é",
    "\u{1F600}",
];

fn mutate(src: &str, rng: &mut StarRng) -> String {
    let mut chars: Vec<char> = src.chars().collect();
    for _ in 0..1 + rng.below(4) {
        if chars.is_empty() {
            break;
        }
        let i = rng.below(chars.len());
        match rng.below(6) {
            0 => {
                chars.remove(i);
            }
            1 => {
                let j = (i + rng.below(40)).min(chars.len());
                chars.drain(i..j);
            }
            2 => {
                let t: Vec<char> = TOKENS[rng.below(TOKENS.len())].chars().collect();
                for (k, c) in t.into_iter().enumerate() {
                    chars.insert(i + k, c);
                }
            }
            3 => {
                let j = rng.below(chars.len());
                chars.swap(i, j);
            }
            4 => {
                let j = (i + rng.below(30)).min(chars.len());
                let piece: Vec<char> = chars[i..j].to_vec();
                for (k, c) in piece.into_iter().enumerate() {
                    chars.insert(j + k, c);
                }
            }
            _ => chars.truncate(i),
        }
    }
    chars.into_iter().collect()
}

fn check(src: &str) {
    let strict = parse(src);
    let (tree, errors) = parse_recover(src);
    assert_eq!(tree.emit(), src, "recovery lost bytes");
    assert_eq!(
        errors.is_empty(),
        strict.is_ok(),
        "{errors:?} vs {:?}",
        strict.as_ref().err()
    );
    if let Err(e) = &strict {
        assert_eq!(
            &errors[0], e,
            "first recovered error differs from the strict one"
        );
    }
    let multi = ParseOptions::default().with_multiple_documents(true);
    let many = parse_with(src, &multi);
    let (mtree, merrors) = crate::parse_recover_with(src, &multi);
    assert_eq!(mtree.emit(), src);
    assert_eq!(merrors.is_empty(), many.is_ok());
    if strict.is_ok() {
        assert!(many.is_ok(), "multi-document must accept what single does");
    }
    let _ = Value::from_tree(&tree);
    let _ = Value::from_stream(&mtree);

    let Ok(tree) = strict else { return };

    if let Ok(v) = Value::from_tree(&tree) {
        let text = v.to_compact();
        assert_eq!(Value::parse(&text).unwrap(), v, "{src:?}");
        assert_eq!(Value::from_tree(&v.build().unwrap()).unwrap(), v);
    }
    let mut t = tree.clone();
    let before = t.emit();
    for edit in 0..6 {
        let r = match edit {
            0 => crate::edit::set(&mut t, &[], "{\"k\": [1, 2]}", &Default::default()),
            1 => crate::edit::insert_member(&mut t, &[], "fuzz", "1", None, &Default::default()),
            2 => crate::edit::insert_element(&mut t, &[], "1", Some(0), &Default::default()),
            3 => crate::edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending),
            4 => crate::tests::common::set_comment(&mut t, &[], CommentSlot::Leading, "fuzz"),
            _ => crate::edit::remove(&mut t, &[Seg::Index(0)]),
        };
        let now = t.emit();
        assert!(
            parse(&now).is_ok(),
            "edit {edit} on {src:?} produced invalid JSON {now:?}"
        );
        if r.is_err() {
            assert_eq!(now, before, "a refused edit changed the tree");
            t = tree.clone();
        } else {
            t = tree.clone();
        }
    }
}

#[test]
fn mutated_corpus_files_hold() {
    let rounds: usize = std::env::var("FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let all = crate::tests::common::fixtures();
    crate::tests::common::with_big_stack(move || {
        let mut rng = StarRng(0x9E37_79B9_7F4A_7C15);
        let mut count = 0;
        for (id, bytes) in &all {
            let Ok(src) = std::str::from_utf8(bytes) else {
                continue;
            };

            let base: String = if src.len() > 4000 {
                let start = (0..=src.len().min(2000))
                    .rev()
                    .find(|&i| src.is_char_boundary(i))
                    .unwrap_or(0);
                let mut end = (start + 4000).min(src.len());
                while !src.is_char_boundary(end) {
                    end -= 1;
                }
                src[start..end].to_string()
            } else {
                src.to_string()
            };
            check(&base);
            for _ in 0..rounds {
                let m = mutate(&base, &mut rng);
                let shown = id.clone();
                let r = std::panic::catch_unwind(|| check(&m));
                if r.is_err() {
                    panic!("{shown}: mutation {m:?} broke a contract");
                }
                count += 1;
            }
        }
        assert!(count > 1000, "too few mutations ran: {count}");
    });
}
