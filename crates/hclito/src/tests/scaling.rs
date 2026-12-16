#[path = "../../benches/inputs/mod.rs"]
mod inputs;

use crate::ast::{ExprTree, Template};
use crate::{Document, ParseOptions, Seg, Value, diagnostics, parse, parse_recover};

const RUNS: usize = 3;

const BREADTH: usize = 6_000;

const DECODE_BREADTH: usize = 32_000;

const DEEP: usize = 8_000;

fn assert_linear<S, L>(what: &str, small: impl FnMut() -> S, large: impl FnMut() -> L) {
    ito_testkit::assert_linear(what, RUNS, small, large);
}

fn pair(n: usize, make: fn(usize) -> String) -> (String, String) {
    (make(n), make(4 * n))
}

#[test]
fn parse_is_linear_in_breadth() {
    for (what, make) in [
        ("flat body", inputs::flat_body as fn(usize) -> String),
        ("flat tuple", inputs::flat_tuple),
        ("flat object", inputs::flat_object),
        ("labelled blocks", inputs::labelled_blocks),
        ("repeated blocks", inputs::repeated_blocks),
        ("config", |n| inputs::config(n / 20)),
        ("commented", inputs::commented),
        ("long string", |n| inputs::long_string(n * 20)),
        ("heredoc", inputs::heredoc),
        ("many interpolations", inputs::many_interpolations),
        ("garbage", inputs::garbage),
        ("unclosed then body", inputs::unclosed_then_body),
    ] {
        let (small, large) = pair(BREADTH / 4, make);
        assert_linear(
            &format!("parse_recover of {what}"),
            || parse_recover(&small),
            || parse_recover(&large),
        );
    }
}

#[test]
fn parse_is_linear_in_depth_past_the_limit() {
    for (what, make) in [
        ("nested tuples", inputs::nested_tuple as fn(usize) -> String),
        ("nested blocks", inputs::nested_blocks),
        ("nested parens", inputs::nested_parens),
        ("binary chain", inputs::binary_chain),
        ("attribute chain", inputs::attr_chain),
        ("nested templates", inputs::nested_template),
    ] {
        let (small, large) = pair(DEEP / 4, make);
        assert_linear(
            &format!("parse_recover of {what}"),
            || parse_recover(&small),
            || parse_recover(&large),
        );
    }
}

#[test]
fn diagnostics_are_linear() {
    for (what, make) in [
        ("flat body", inputs::flat_body as fn(usize) -> String),
        ("config", |n| inputs::config(n / 20)),
        ("labelled blocks", inputs::labelled_blocks),
        ("many interpolations", inputs::many_interpolations),
        ("garbage", inputs::garbage),
        ("nested tuples", |n| inputs::nested_tuple(n / 4)),
        ("binary chain", |n| inputs::binary_chain(n / 4)),
        ("nested templates", |n| inputs::nested_template(n / 4)),
    ] {
        let (small, large) = pair(BREADTH / 4, make);
        let (small, large) = (parse_recover(&small).0, parse_recover(&large).0);
        assert_linear(
            &format!("diagnostics of {what}"),
            || diagnostics(&small),
            || diagnostics(&large),
        );
    }
}

#[test]
fn the_other_layers_are_linear() {
    let (small, large) = pair(BREADTH / 4, |n| inputs::flat_tuple(n).split_off(7));
    assert_linear(
        "layer 2 over a long tuple",
        || ExprTree::parse(&small),
        || ExprTree::parse(&large),
    );
    let (small, large) = pair(BREADTH / 4, |n| {
        inputs::long_string(n * 20)[4..].to_string()
    });
    assert_linear(
        "layer 3 over a long string",
        || Template::parse(small.trim_end(), crate::ast::TemplateKind::Quoted),
        || Template::parse(large.trim_end(), crate::ast::TemplateKind::Quoted),
    );
    let (small, large) = pair(BREADTH / 4, |n| format!("\"{}\"", "${a}".repeat(n)));
    assert_linear(
        "layer 3 over many interpolations",
        || Template::parse(&small, crate::ast::TemplateKind::Quoted),
        || Template::parse(&large, crate::ast::TemplateKind::Quoted),
    );
}

#[test]
fn emit_is_linear() {
    let (small, large) = pair(BREADTH / 4, inputs::config);
    let (small, large) = (parse(&small[..]).unwrap(), parse(&large[..]).unwrap());
    assert_linear("emit", || small.emit(), || large.emit());
}

#[test]
fn decoding_is_linear_in_breadth() {
    for (what, make, n) in [
        (
            "flat body",
            inputs::flat_body as fn(usize) -> String,
            DECODE_BREADTH,
        ),
        ("labelled blocks", inputs::labelled_blocks, DECODE_BREADTH),
        ("flat tuple", inputs::flat_tuple, BREADTH),
        ("flat object", inputs::flat_object, BREADTH),
        ("repeated blocks", inputs::repeated_blocks, BREADTH),
        ("commented", inputs::commented, BREADTH),
    ] {
        let (small, large) = pair(n / 4, make);
        let (small, large) = (parse(&small).unwrap(), parse(&large).unwrap());
        assert_linear(
            &format!("decode of {what}"),
            || Value::from_tree(&small).unwrap(),
            || Value::from_tree(&large).unwrap(),
        );
    }
}

#[test]
fn writing_values_is_linear() {
    let make = |n: usize| Value::parse(&inputs::flat_body(n)).unwrap();
    let (small, large) = (make(BREADTH / 4), make(BREADTH));
    assert_linear(
        "to_hcl_string",
        || small.to_hcl_string().unwrap(),
        || large.to_hcl_string().unwrap(),
    );
    let make = |n: usize| Value::Array((0..n as i64).map(Value::from).collect::<Vec<_>>());
    let (small, large) = (make(BREADTH / 4), make(BREADTH));
    assert_linear(
        "to_expr_string of a tuple",
        || small.to_expr_string().unwrap(),
        || large.to_expr_string().unwrap(),
    );
}

#[test]
fn an_edit_is_linear_in_the_size_of_the_document() {
    let (small, large) = pair(BREADTH / 4, inputs::flat_body);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    let n_small = BREADTH / 4;
    let n_large = BREADTH;
    type Edit = fn(&mut Document, usize);
    let edits: [(&str, Edit); 6] = [
        ("insert_member at the end", |d, _| {
            d.insert_member(&[], "new", "1", None, &crate::LayoutOptions::default())
                .unwrap()
        }),
        ("insert_member at the front", |d, _| {
            d.insert_member(&[], "new", "1", Some(0), &crate::LayoutOptions::default())
                .unwrap()
        }),
        ("set in the middle", |d, n| {
            d.set(
                &[Seg::key(&format!("key{}", n / 2))],
                "\"x\"",
                &crate::LayoutOptions::default(),
            )
            .unwrap()
        }),
        ("remove in the middle", |d, n| {
            d.remove(&[Seg::key(&format!("key{}", n / 2))]).unwrap()
        }),
        ("rename in the middle", |d, n| {
            d.rename_key(&[Seg::key(&format!("key{}", n / 2))], "renamed")
                .unwrap()
        }),
        ("set_leading_comment in the middle", |d, n| {
            d.set_leading_comment(&[Seg::key(&format!("key{}", n / 2))], "note")
                .unwrap()
        }),
    ];
    for (what, edit) in edits {
        assert_linear(
            what,
            || {
                let mut d = small.clone();
                edit(&mut d, n_small);
                d
            },
            || {
                let mut d = large.clone();
                edit(&mut d, n_large);
                d
            },
        );
    }
}

#[test]
fn editing_inside_a_big_value_and_among_many_blocks_is_linear() {
    let (small, large) = pair(BREADTH / 4, inputs::flat_tuple);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    assert_linear(
        "insert_element at the end of a long tuple",
        || {
            let mut d = small.clone();
            d.insert_element(
                &[Seg::key("list")],
                "1",
                None,
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
        || {
            let mut d = large.clone();
            d.insert_element(
                &[Seg::key("list")],
                "1",
                None,
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
    );
    let (small, large) = pair(BREADTH / 4, inputs::flat_object);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    assert_linear(
        "insert_member at the end of a long object",
        || {
            let mut d = small.clone();
            d.insert_member(
                &[Seg::key("obj")],
                "new",
                "1",
                None,
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
        || {
            let mut d = large.clone();
            d.insert_member(
                &[Seg::key("obj")],
                "new",
                "1",
                None,
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
    );
    let (small, large) = pair(BREADTH / 4, inputs::labelled_blocks);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    assert_linear(
        "set inside a labelled block among many",
        || {
            let mut d = small.clone();
            d.set(
                &[Seg::key("item"), Seg::key("7"), Seg::key("x")],
                "0",
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
        || {
            let mut d = large.clone();
            d.set(
                &[Seg::key("item"), Seg::key("7"), Seg::key("x")],
                "0",
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            d
        },
    );
}

#[test]
fn a_broken_document_is_not_slower_to_edit_than_a_good_one() {
    let (small, large) = pair(BREADTH / 4, inputs::garbage);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    let edit = |d: &Document| {
        let mut d = d.clone();
        let _ = d.insert_member(&[], "new", "1", None, &crate::LayoutOptions::default());
        d
    };
    assert_linear(
        "edit of a document full of errors",
        || edit(&small),
        || edit(&large),
    );
    let _ = ParseOptions::default();
}

#[test]
fn unclosed_interpolations_are_linear() {
    for (what, make) in [
        (
            "unclosed `${` per line",
            (|n| "a = \"${\n".repeat(n)) as fn(usize) -> String,
        ),
        ("unclosed `${\"` per line", |n| "a = \"${\"\n".repeat(n)),
        ("unclosed `${` in a heredoc", |n| {
            format!("a = <<EOT\n{}EOT\n", "${\n".repeat(n))
        }),
        ("unclosed `${` in brackets", |n| {
            format!("a = [\n{}]\n", "\"${\",\n".repeat(n))
        }),
        ("many unclosed `${` on one line", |n| {
            format!("a = \"{}\"\n", "${".repeat(n))
        }),
    ] {
        let (small, large) = pair(BREADTH / 4, make);
        assert_linear(
            &format!("parse_recover of {what}"),
            || parse_recover(&small),
            || parse_recover(&large),
        );
        let (small, large) = (parse_recover(&small).0, parse_recover(&large).0);
        assert_linear(
            &format!("diagnostics of {what}"),
            || diagnostics(&small),
            || diagnostics(&large),
        );
    }
}

#[test]
fn sorting_and_moving_entries_of_a_big_object_is_linear() {
    let reversed = |n: usize| {
        let mut out = String::from("obj = {\n");
        for i in (0..n).rev() {
            out.push_str(&format!("  # about k{i:06}\n  k{i:06} = {i}\n"));
        }
        out.push_str("}\n");
        out
    };
    let plain = crate::LayoutOptions::default();
    let (small, large) = pair(BREADTH / 4, reversed);
    let (small, large) = (
        Document::parse_recover(&small),
        Document::parse_recover(&large),
    );
    let sort = |d: &Document| {
        let mut d = d.clone();
        d.sort_members(
            &[Seg::key("obj")],
            crate::edit::SortOrder::Ascending,
            &plain,
        )
        .unwrap();
        d
    };
    assert_linear(
        "sort_members of an object",
        || sort(&small),
        || sort(&large),
    );
    let mv = |d: &Document| {
        let mut d = d.clone();
        d.move_member(&[Seg::key("obj"), Seg::Index(0)], 3, &plain)
            .unwrap();
        d
    };
    assert_linear("move_member in an object", || mv(&small), || mv(&large));
}
