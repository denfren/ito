#[path = "../../benches/inputs/mod.rs"]
mod inputs;

use crate::edit;
use crate::{CommentSlot, ParseOptions, Seg, Value, ast, parse, parse_recover, parse_with};

const RUNS: usize = 5;

fn assert_linear<I, T>(name: &str, n: usize, make: impl Fn(usize) -> I, work: impl Fn(&I) -> T) {
    let (small, large) = (make(n), make(4 * n));
    ito_testkit::assert_linear(name, RUNS, || work(&small), || work(&large));
}

fn deep() -> ParseOptions {
    ParseOptions::default().with_max_depth(1_000_000)
}

#[test]
fn parse_and_emit() {
    assert_linear("parse flat object", 4_000, inputs::flat_object, |s| {
        parse(s).unwrap()
    });
    assert_linear("parse flat array", 8_000, inputs::flat_array, |s| {
        parse(s).unwrap()
    });
    assert_linear("parse records", 1_000, inputs::records, |s| {
        parse(s).unwrap()
    });
    assert_linear("parse long string", 50_000, inputs::long_string, |s| {
        parse(s).unwrap()
    });
    assert_linear("parse long number", 50_000, inputs::long_number, |s| {
        parse(s).unwrap()
    });
    assert_linear("parse comments", 5_000, inputs::comment_block, |s| {
        parse(s).unwrap()
    });
    assert_linear(
        "emit",
        4_000,
        |n| parse(&inputs::flat_object(n)).unwrap(),
        |t| t.emit(),
    );
}

#[test]
fn parse_deep() {
    ito_testkit::with_stack(512 << 20, || {
        assert_linear("parse nested arrays", 1_000, inputs::nested_arrays, |s| {
            parse_with(s, &deep()).unwrap()
        });
        assert_linear("parse nested objects", 1_000, inputs::nested_objects, |s| {
            parse_with(s, &deep()).unwrap()
        });
    });
}

#[test]
fn multiple_documents() {
    let opts = ParseOptions::default().with_multiple_documents(true);
    assert_linear("parse documents", 2_000, inputs::json_lines, |s| {
        parse_with(s, &opts).unwrap()
    });
    assert_linear(
        "decode documents",
        2_000,
        |n| parse_with(&inputs::json_lines(n), &opts).unwrap(),
        |t| Value::from_stream(t).unwrap(),
    );
}

#[test]
fn recovery() {
    assert_linear("recover valid", 2_000, inputs::records, |s| {
        parse_recover(s)
    });
    assert_linear("recover junk", 5_000, inputs::junk_lines, |s| {
        parse_recover(s)
    });
    assert_linear(
        "recover missing commas",
        5_000,
        inputs::missing_commas,
        |s| parse_recover(s),
    );
    assert_linear(
        "recover unterminated strings",
        5_000,
        inputs::unterminated_strings,
        |s| parse_recover(s),
    );
    assert_linear(
        "recover unterminated comments",
        5_000,
        inputs::unterminated_comments,
        |s| parse_recover(s),
    );
    ito_testkit::with_stack(512 << 20, || {
        assert_linear("recover nested", 1_000, inputs::nested_arrays, |s| {
            crate::parse_recover_with(s, &deep())
        });
        assert_linear("recover too deep", 2_000, inputs::nested_arrays, |s| {
            parse_recover(s)
        });
    });
}

#[test]
fn values() {
    assert_linear(
        "decode",
        2_000,
        |n| parse(&inputs::records(n)).unwrap(),
        |t| Value::from_tree(t).unwrap(),
    );
    assert_linear(
        "write compact",
        2_000,
        |n| Value::parse(&inputs::records(n)).unwrap(),
        |v| v.to_json_string().unwrap(),
    );
    assert_linear(
        "write pretty",
        2_000,
        |n| Value::parse(&inputs::records(n)).unwrap(),
        |v| {
            v.to_json_string_with(&crate::LayoutOptions::default().with_indent(2))
                .unwrap()
        },
    );
    assert_linear(
        "build",
        2_000,
        |n| Value::parse(&inputs::records(n)).unwrap(),
        |v| v.build().unwrap(),
    );
}

#[test]
fn single_edits() {
    let key = |n: usize| format!("key{}", n / 2);
    let mid = |n: usize| (n / 2).to_string();
    let _ = &mid;
    assert_linear(
        "set",
        2_000,
        |n| (parse(&inputs::flat_object(n)).unwrap(), key(n)),
        |(t, k)| {
            let mut t = t.clone();
            edit::set(&mut t, &[Seg::key(k)], "1", &Default::default()).unwrap();
            t
        },
    );
    assert_linear(
        "insert at the front",
        2_000,
        |n| parse(&inputs::flat_object(n)).unwrap(),
        |t| {
            let mut t = t.clone();
            edit::insert_member(&mut t, &[], "new", "1", Some(0), &Default::default()).unwrap();
            t
        },
    );
    assert_linear(
        "remove from the middle",
        2_000,
        |n| (parse(&inputs::flat_object(n)).unwrap(), key(n)),
        |(t, k)| {
            let mut t = t.clone();
            edit::remove(&mut t, &[Seg::key(k)]).unwrap();
            t
        },
    );
    assert_linear(
        "rename",
        2_000,
        |n| (parse(&inputs::flat_object(n)).unwrap(), key(n)),
        |(t, k)| {
            let mut t = t.clone();
            edit::rename_key(&mut t, &[Seg::key(k)], "renamed").unwrap();
            t
        },
    );
    assert_linear(
        "move",
        2_000,
        |n| (parse(&inputs::flat_object(n)).unwrap(), n),
        |(t, n)| {
            let mut t = t.clone();
            edit::move_member(&mut t, &[Seg::Index(0)], n - 1).unwrap();
            t
        },
    );
    assert_linear(
        "sort",
        2_000,
        |n| parse(&inputs::flat_object(n)).unwrap(),
        |t| {
            let mut t = t.clone();
            edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending).unwrap();
            t
        },
    );
    assert_linear(
        "set a value",
        1_000,
        |n| (parse(&inputs::flat_object(n)).unwrap(), key(n)),
        |(t, k)| {
            let mut t = t.clone();
            edit::set(
                &mut t,
                &[Seg::key(k)],
                &Value::parse("[1, {\"a\": 2}]").unwrap(),
                &Default::default(),
            )
            .unwrap();
            t
        },
    );
}

#[test]
fn comments() {
    assert_linear(
        "set a comment",
        2_000,
        |n| {
            (
                parse(&inputs::flat_object(n)).unwrap(),
                format!("key{}", n / 2),
            )
        },
        |(t, k)| {
            let mut t = t.clone();
            crate::tests::common::set_comment(&mut t, &[Seg::key(k)], CommentSlot::Leading, "note")
                .unwrap();
            crate::tests::common::set_comment(
                &mut t,
                &[Seg::key(k)],
                CommentSlot::Trailing,
                "tail",
            )
            .unwrap();
            t
        },
    );
    assert_linear(
        "read comments",
        2_000,
        |n| parse(&inputs::records(n)).unwrap(),
        |t| {
            let n = ast::documents(t).filter_map(|d| d.value()).count();
            let c = crate::tests::common::comment(
                t,
                &[Seg::Index(0), Seg::key("name")],
                CommentSlot::Leading,
            );
            (n, c)
        },
    );
}

fn repeated_keys(n: usize) -> String {
    let mut s = String::from("{");
    for round in 0..2 {
        for i in 0..n {
            if round + i > 0 {
                s.push(',');
            }
            s.push_str(&format!("\"k{i}\": {i}"));
        }
    }
    s.push('}');
    s
}

#[test]
fn duplicate_key_policies_are_linear() {
    use crate::{DecodeOptions, DuplicateKeys};
    for policy in [
        DuplicateKeys::Keep,
        DuplicateKeys::First,
        DuplicateKeys::Last,
    ] {
        let opts = DecodeOptions::default().with_duplicate_keys(policy);
        assert_linear(
            &format!("decode {policy:?}"),
            2_000,
            |n| parse(&repeated_keys(n)).unwrap(),
            |t| Value::from_tree_with(t, &opts).unwrap(),
        );
    }

    let opts = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
    assert_linear(
        "decode Error",
        2_000,
        |n| {
            let mut s = crate::Value::Object(
                (0..n)
                    .map(|i| (format!("k{i}"), Value::from(i as i64)))
                    .collect(),
            )
            .to_compact();
            s.pop();
            s.push_str(",\"k0\":0}");
            parse(&s).unwrap()
        },
        |t| Value::from_tree_with(t, &opts).unwrap_err(),
    );
}
