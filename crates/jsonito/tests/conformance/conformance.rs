use std::collections::BTreeSet;
use std::panic::catch_unwind;

use jsonito::{ParseOptions, Value, ast, parse, parse_recover, parse_with};

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Valid,
    Invalid,

    Open,

    Roundtrip,
}

fn verdict(id: &str) -> Verdict {
    let name = id.rsplit('/').next().unwrap();
    if id.starts_with("JSONTestSuite/") {
        match &name[..2] {
            "y_" => Verdict::Valid,
            "n_" => Verdict::Invalid,
            "i_" => Verdict::Open,
            _ => panic!("unclassified JSONTestSuite file {id}"),
        }
    } else if id.starts_with("nativejson-roundtrip/") {
        Verdict::Roundtrip
    } else if id.starts_with("JSON-Schema-Test-Suite/") {
        Verdict::Valid
    } else {
        panic!("fixture {id} belongs to no known suite; classify it in verdict()")
    }
}

fn check(bytes: &[u8], v: Verdict) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    let Ok(src) = std::str::from_utf8(bytes) else {
        if matches!(v, Verdict::Valid | Verdict::Roundtrip) {
            kinds.push("false-reject");
        }
        return kinds;
    };
    match parse(src) {
        Err(_) => {
            if matches!(v, Verdict::Valid | Verdict::Roundtrip) {
                kinds.push("false-reject");
            }
        }
        Ok(tree) => {
            if v == Verdict::Invalid {
                kinds.push("false-accept");
            }
            if tree.emit() != src {
                kinds.push("not-lossless");
            }

            let opts = ParseOptions::default().with_multiple_documents(true);
            match parse_with(src, &opts) {
                Ok(t) if ast::documents(&t).count() == 1 && t.emit() == src => {}
                _ => kinds.push("not-lossless"),
            }
            match Value::from_tree(&tree) {
                Err(_) => {
                    if matches!(v, Verdict::Valid | Verdict::Roundtrip) {
                        kinds.push("decode-error");
                    }
                }
                Ok(value) => {
                    if v == Verdict::Roundtrip && value.to_compact() != src {
                        kinds.push("roundtrip-mismatch");
                    }
                }
            }
        }
    }

    let (recovered, errors) = parse_recover(src);
    if recovered.emit() != src || errors.is_empty() != parse(src).is_ok() {
        kinds.push("recover-mismatch");
    }
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

#[test]
fn fixtures_conform() {
    let all = super::common::fixtures();
    assert!(all.len() > 400, "fixtures missing? found {}", all.len());
    let actual = super::common::with_big_stack(move || {
        let mut actual = BTreeSet::new();
        for (id, bytes) in all {
            let v = verdict(&id);
            match catch_unwind(|| check(&bytes, v)) {
                Ok(kinds) => {
                    for k in kinds {
                        actual.insert(format!("{id} {k}"));
                    }
                }
                Err(_) => {
                    actual.insert(format!("{id} panic"));
                }
            }
        }
        actual
    });
    super::common::check_expected(
        "conformance-expected-failures.txt",
        "# Fixtures that fail today, as `<fixture> <kind>`. Reviewed by hand.\n\
         # Generated: JSONITO_BLESS=1 cargo test --test conformance\n\
         # Kinds: false-reject, false-accept, not-lossless, decode-error,\n\
         # roundtrip-mismatch, recover-mismatch, panic.\n",
        actual,
    );
}
