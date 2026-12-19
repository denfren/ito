use std::collections::BTreeSet;
use std::panic::catch_unwind;

use jsonito::{ParseErrorKind, ParseOptions, Value, ast, parse, parse_recover, parse_with};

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

fn error_kind_name(kind: ParseErrorKind) -> &'static str {
    match kind {
        ParseErrorKind::Syntax => "syntax",
        ParseErrorKind::DepthLimit { .. } => "depth-limit",
        ParseErrorKind::TooManyErrors => "too-many-errors",
        _ => "unknown",
    }
}

fn expected_error(id: &str, bytes: &[u8]) -> Option<String> {
    let Ok(src) = std::str::from_utf8(bytes) else {
        return Some(format!("{id} 0:0 non-utf8"));
    };
    parse(src).err().map(|e| {
        let (line, col) = e.line_col(src);
        format!("{id} {line}:{col} {}", error_kind_name(e.kind))
    })
}

fn i_verdict(id: &str, bytes: &[u8]) -> String {
    let accepted = std::str::from_utf8(bytes)
        .ok()
        .is_some_and(|src| parse(src).is_ok());
    format!("{id} {}", if accepted { "accept" } else { "reject" })
}

#[test]
fn invalid_fixtures_report_golden_errors() {
    let all = super::common::fixtures();
    let actual = super::common::with_big_stack(move || {
        let mut actual = BTreeSet::new();
        for (id, bytes) in all {
            if verdict(&id) != Verdict::Invalid {
                continue;
            }
            if let Some(line) = expected_error(&id, &bytes) {
                actual.insert(line);
            }
        }
        actual
    });
    super::common::check_expected(
        "conformance-expected-errors.txt",
        "# Expected first error for every invalid fixture that is rejected, as\n\
         # `<fixture> <line>:<col> <kind>`. Non-UTF-8 fixtures have no position and\n\
         # use `0:0 non-utf8`. Fixtures missing here are the reviewed false accepts\n\
         # in conformance-expected-failures.txt.\n\
         # Generated: JSONITO_BLESS=1 cargo test -p jsonito --test conformance\n",
        actual,
    );
}

#[test]
fn i_fixture_verdicts_are_pinned() {
    let all = super::common::fixtures();
    let actual = super::common::with_big_stack(move || {
        let mut actual = BTreeSet::new();
        for (id, bytes) in all {
            if verdict(&id) == Verdict::Open {
                actual.insert(i_verdict(&id, &bytes));
            }
        }
        actual
    });
    super::common::check_expected(
        "conformance-i-verdicts.txt",
        "# jsonito's accept/reject choice for every JSONTestSuite i_ fixture,\n\
         # as `<fixture> accept|reject`.\n\
         # Generated: JSONITO_BLESS=1 cargo test -p jsonito --test conformance\n",
        actual,
    );
}

#[test]
fn fixtures_conform() {
    let all = super::common::fixtures();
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
