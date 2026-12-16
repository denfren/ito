#[path = "../../benches/inputs.rs"]
mod inputs;

use crate::edit::{self, TableStyle};
use crate::{ParseOptions, Seg, SyntaxTree, Value, ast, parse};

const RUNS: usize = 5;

const N: usize = if cfg!(debug_assertions) {
    4_000
} else {
    16_000
};

const DEEP: usize = if cfg!(debug_assertions) { 2_000 } else { 8_000 };

fn assert_linear<S, L>(what: &str, small: impl FnMut() -> S, large: impl FnMut() -> L) {
    ito_testkit::assert_linear(what, RUNS, small, large);
}

fn linear_in(what: &str, gen_input: fn(usize) -> String, op: fn(&str)) {
    let (small, large) = (gen_input(N / 4), gen_input(N));
    assert_linear(what, || op(&small), || op(&large));
}

fn parsed(s: &str) -> SyntaxTree {
    parse(s).expect("the input parses")
}

#[test]
fn parse_is_linear() {
    linear_in("parse breadth", inputs::breadth, |s| {
        parsed(s);
    });
    linear_in("parse sections", inputs::sections, |s| {
        parsed(s);
    });
    linear_in("parse array of tables", inputs::array_of_tables, |s| {
        parsed(s);
    });
    linear_in("parse long array", inputs::long_array, |s| {
        parsed(s);
    });
    linear_in("parse dotted keys", inputs::dotted, |s| {
        parsed(s);
    });
    linear_in("parse inline table", inputs::inline_table, |s| {
        parsed(s);
    });
    linear_in("parse comments", inputs::comments, |s| {
        parsed(s);
    });
    linear_in("parse long string", inputs::long_string, |s| {
        parsed(s);
    });
    linear_in("parse multi-line string", inputs::multiline_string, |s| {
        parsed(s);
    });
}

#[test]
fn parse_recover_and_emit_are_linear() {
    fn broken(n: usize) -> String {
        format!("{}k = \nafter = 1\n", inputs::breadth(n))
    }
    linear_in("parse_recover with an error", broken, |s| {
        let (_, errors) = crate::parse_recover(s);
        assert_eq!(errors.len(), 1);
    });
    linear_in("emit", inputs::config, |s| {
        let t = parsed(s);
        t.emit();
    });
}

#[test]
fn decode_is_linear() {
    linear_in("decode breadth", inputs::breadth, |s| {
        let t = parsed(s);
        Value::from_tree(&t).unwrap();
    });
    linear_in("decode sections", inputs::sections, |s| {
        let t = parsed(s);
        Value::from_tree(&t).unwrap();
    });
    linear_in("decode array of tables", inputs::array_of_tables, |s| {
        let t = parsed(s);
        Value::from_tree(&t).unwrap();
    });
    linear_in("decode dotted keys", inputs::dotted, |s| {
        let t = parsed(s);
        Value::from_tree(&t).unwrap();
    });
    linear_in("decode inline table", inputs::inline_table, |s| {
        let t = parsed(s);
        Value::from_tree(&t).unwrap();
    });
    linear_in("duplicates", inputs::sections, |s| {
        let t = parsed(s);
        assert!(ast::duplicates(&t).is_empty());
    });
    linear_in("duplicates (breadth)", inputs::breadth, |s| {
        let t = parsed(s);
        assert!(ast::duplicates(&t).is_empty());
    });
}

#[test]
fn build_is_linear() {
    fn doc(n: usize) -> String {
        inputs::config(n / 8)
    }
    let (small, large) = (
        Value::parse(&doc(N / 4)).unwrap(),
        Value::parse(&doc(N)).unwrap(),
    );
    assert_linear(
        "to_toml_string",
        || small.to_toml_string().unwrap(),
        || large.to_toml_string().unwrap(),
    );
    assert_linear(
        "build",
        || small.build().unwrap(),
        || large.build().unwrap(),
    );
    let (small, large) = (
        Value::parse(&inputs::breadth(N / 4)).unwrap(),
        Value::parse(&inputs::breadth(N)).unwrap(),
    );
    assert_linear(
        "to_toml_string (breadth)",
        || small.to_toml_string().unwrap(),
        || large.to_toml_string().unwrap(),
    );

    assert_linear(
        "value equality",
        || small == small.clone(),
        || large == large.clone(),
    );
}

#[test]
fn one_edit_is_linear() {
    let edit_on = |what: &str, gen_input: fn(usize) -> String, op: fn(&mut SyntaxTree)| {
        let (small, large) = (parsed(&gen_input(N / 4)), parsed(&gen_input(N)));
        assert_linear(
            what,
            || {
                let mut t = small.clone();
                op(&mut t);
                t
            },
            || {
                let mut t = large.clone();
                op(&mut t);
                t
            },
        );
    };
    edit_on("set (new key)", inputs::breadth, |t| {
        edit::set(t, &[Seg::key("zz")], "1", &Default::default()).unwrap()
    });
    edit_on("set (existing key)", inputs::breadth, |t| {
        edit::set(t, &[Seg::key("key00007")], "2", &Default::default()).unwrap()
    });
    edit_on("set (new section key)", inputs::sections, |t| {
        edit::set(
            t,
            &[Seg::key("section00007"), Seg::key("extra")],
            "1",
            &Default::default(),
        )
        .unwrap()
    });
    edit_on("insert_member at 0", inputs::breadth, |t| {
        edit::insert_member(t, &[], "zz", "1", Some(0), &Default::default()).unwrap()
    });
    edit_on("remove", inputs::breadth, |t| {
        edit::remove(t, &[Seg::key("key00007")]).unwrap()
    });
    edit_on("remove section", inputs::sections, |t| {
        edit::remove(t, &[Seg::key("section00007")]).unwrap()
    });
    edit_on("rename_key", inputs::breadth, |t| {
        edit::rename_key(t, &[Seg::key("key00007")], "renamed").unwrap()
    });
    edit_on("move_member", inputs::breadth, |t| {
        edit::move_member(t, &[Seg::key("key00007")], 3).unwrap()
    });
    edit_on("sort_members", inputs::sections, |t| {
        edit::sort_members(t, &[], edit::SortOrder::Ascending).unwrap()
    });
    edit_on("insert_element", inputs::long_array, |t| {
        edit::insert_element(t, &[Seg::key("values")], "9", Some(3), &Default::default()).unwrap()
    });
    edit_on("move_element", inputs::long_array, |t| {
        edit::move_element(t, &[Seg::key("values"), crate::Seg::Index(3)], 5).unwrap()
    });
    edit_on("insert in inline table", inputs::inline_table, |t| {
        edit::set(
            t,
            &[Seg::key("t"), Seg::key("zz")],
            "1",
            &Default::default(),
        )
        .unwrap()
    });
    edit_on("restyle", inputs::sections, |t| {
        edit::restyle(
            t,
            &[Seg::key("section00007")],
            TableStyle::Inline,
            &Default::default(),
        )
        .unwrap()
    });
    edit_on("set_leading_comment", inputs::breadth, |t| {
        edit::set_leading_comment(t, &[Seg::key("key00007")], "note").unwrap()
    });
    edit_on("set_trailing_comment", inputs::breadth, |t| {
        edit::set_trailing_comment(t, &[Seg::key("key00007")], "note").unwrap()
    });
    edit_on("read a comment", inputs::comments, |t| {
        assert_eq!(
            ast::trailing_comment(t, &[Seg::key("a")])
                .unwrap()
                .as_deref(),
            Some("trailing")
        );
    });
}

#[test]
fn a_run_of_edits_is_linear_in_the_number_of_edits() {
    let base = parsed(&inputs::breadth(2_000));
    let run = |k: usize| {
        let mut t = base.clone();
        for i in 0..k {
            edit::set(
                &mut t,
                &[Seg::key(&format!("n{i}"))],
                "1",
                &Default::default(),
            )
            .unwrap();
        }
        t
    };
    assert_linear("edits in a row", || run(25), || run(100));
}

#[test]
fn deep_nesting_is_linear() {
    ito_testkit::with_deep_stack(|| {
        let options = ParseOptions::default().with_max_depth(DEEP);
        let deep = |gen_input: fn(usize) -> String| {
            let (small, large) = (gen_input(DEEP / 4), gen_input(DEEP));
            let p = |s: &str| crate::parse_with(s, &options).expect("the input parses");
            assert_linear("parse deep nesting", || p(&small), || p(&large));
            let (ts, tl) = (p(&small), p(&large));
            assert_linear(
                "decode deep nesting",
                || Value::from_tree(&ts).unwrap(),
                || Value::from_tree(&tl).unwrap(),
            );
        };
        deep(inputs::deep_arrays);
        deep(inputs::deep_inline);
    });
}

#[test]
fn deep_keys_are_linear() {
    ito_testkit::with_deep_stack(|| {
        let options = ParseOptions::default().with_max_depth(usize::MAX);
        let deep = |gen_input: fn(usize) -> String| {
            let (small, large) = (gen_input(DEEP / 4), gen_input(DEEP));
            let p = |s: &str| crate::parse_with(s, &options).expect("the input parses");
            let (ts, tl) = (p(&small), p(&large));
            assert_linear(
                "duplicates (deep key)",
                || assert!(ast::duplicates(&ts).is_empty()),
                || assert!(ast::duplicates(&tl).is_empty()),
            );
            assert_linear(
                "decode (deep key)",
                || Value::from_tree(&ts).unwrap(),
                || Value::from_tree(&tl).unwrap(),
            );
            let (vs, vl) = (
                Value::from_tree(&ts).unwrap(),
                Value::from_tree(&tl).unwrap(),
            );
            assert_linear(
                "to_toml_string (deep key)",
                || vs.to_toml_string().unwrap(),
                || vl.to_toml_string().unwrap(),
            );
        };
        deep(inputs::deep_dotted_key);
        deep(inputs::deep_header);
    });
}
