#[path = "../../benches/inputs/mod.rs"]
mod inputs;

use crate::ast::{AstNode, Stream};
use crate::edit::{self, CollectionStyle};
use std::fmt::Write as _;

use crate::{DecodeOptions, DuplicateKeys, MergeKeys, ParseOptions, SyntaxNode, SyntaxTree, Value};

const RUNS: usize = 7;

const DEEP: usize = 10_000;

const BREADTH: usize = 32_000;

fn assert_linear<S, L>(what: &str, small: impl FnMut() -> S, large: impl FnMut() -> L) {
    ito_testkit::assert_linear(what, RUNS, small, large);
}

#[allow(clippy::field_reassign_with_default)]
fn unlimited() -> ParseOptions {
    let mut options = ParseOptions::default();
    options.max_depth = DEEP;
    options
}

fn parse_deep(source: &str) -> SyntaxTree {
    crate::parse_with(source, &unlimited()).expect("the input parses")
}

fn root(tree: &SyntaxTree) -> SyntaxNode {
    Stream::cast(tree.root().clone())
        .and_then(|stream| stream.documents().next())
        .and_then(|document| document.root_node())
        .expect("a document with a root")
        .syntax()
        .clone()
}

#[test]
fn parse_is_linear_in_flow_nesting_depth() {
    ito_testkit::with_deep_stack(|| {
        let (small, large) = (inputs::nested_flow(DEEP / 4), inputs::nested_flow(DEEP));
        assert_linear(
            "parse of nested flow sequences",
            || parse_deep(&small),
            || parse_deep(&large),
        );
    });
}

#[test]
fn parse_is_linear_in_block_nesting_depth() {
    ito_testkit::with_deep_stack(|| {
        let (small, large) = (
            inputs::nested_block_seq(DEEP / 4),
            inputs::nested_block_seq(DEEP),
        );
        assert_linear(
            "parse of nested block sequences",
            || parse_deep(&small),
            || parse_deep(&large),
        );
    });
}

#[test]
fn emit_and_decode_are_linear_in_nesting_depth() {
    ito_testkit::with_deep_stack(|| {
        let small = parse_deep(&inputs::nested_flow(DEEP / 4));
        let large = parse_deep(&inputs::nested_flow(DEEP));
        assert_linear(
            "emit of nested flow sequences",
            || small.emit(),
            || large.emit(),
        );
        assert_linear(
            "decode of nested flow sequences",
            || Value::from_tree(&small).unwrap(),
            || Value::from_tree(&large).unwrap(),
        );
    });
}

#[test]
fn parse_and_decode_are_linear_in_breadth() {
    let (small, large) = (inputs::flat_map(BREADTH / 4), inputs::flat_map(BREADTH));
    assert_linear(
        "parse of a flat mapping",
        || crate::parse(&small).unwrap(),
        || crate::parse(&large).unwrap(),
    );
    let (small, large) = (crate::parse(&small).unwrap(), crate::parse(&large).unwrap());
    assert_linear(
        "decode of a flat mapping",
        || Value::from_tree(&small).unwrap(),
        || Value::from_tree(&large).unwrap(),
    );
}

#[test]
fn an_edit_is_linear_in_the_size_of_its_mapping() {
    let small = crate::parse(&inputs::flat_map(BREADTH / 4)).unwrap();
    let large = crate::parse(&inputs::flat_map(BREADTH)).unwrap();
    let insert = |tree: &SyntaxTree, at: usize| {
        let mut tree = tree.clone();
        let map = root(&tree);
        edit::node::insert_member(
            &mut tree,
            &map,
            at,
            "new",
            &Value::from("value"),
            &crate::LayoutOptions::default(),
        )
        .unwrap();
        tree
    };
    assert_linear(
        "insert_member in the middle of a flat mapping",
        || insert(&small, BREADTH / 8),
        || insert(&large, BREADTH / 2),
    );
    let sort = |tree: &SyntaxTree| {
        let mut tree = tree.clone();
        let map = root(&tree);
        edit::node::sort_members(&mut tree, &map, edit::SortOrder::Descending).unwrap();
        tree
    };
    assert_linear(
        "sort_members of a flat mapping",
        || sort(&small),
        || sort(&large),
    );
    let place = |tree: &SyntaxTree, at: usize| {
        let mut tree = tree.clone();
        let entry = root(&tree).children().nth(at).unwrap();
        edit::node::set_value_placement(
            &mut tree,
            &entry,
            edit::ValuePlacement::NextLine,
            &crate::LayoutOptions::default(),
        )
        .unwrap();
        tree
    };
    assert_linear(
        "set_value_placement in the middle of a flat mapping",
        || place(&small, BREADTH / 8),
        || place(&large, BREADTH / 2),
    );
}

#[test]
fn move_entry_to_is_linear_in_the_size_of_its_collections() {
    use crate::ast::BlockMapping;
    let inner = |tree: &SyntaxTree, len: usize| {
        let entry = BlockMapping::cast(root(tree))
            .unwrap()
            .entries()
            .nth(len)
            .unwrap();
        entry.value().unwrap().syntax().clone()
    };
    let transfer = |tree: &SyntaxTree, len: usize, out: bool| {
        let mut tree = tree.clone();
        let (map, inner) = (root(&tree), inner(&tree, len));
        match out {
            true => edit::node::move_entry_to(
                &mut tree,
                &map,
                len / 2,
                &inner,
                1,
                &crate::LayoutOptions::default(),
            )
            .unwrap(),
            false => edit::node::move_entry_to(
                &mut tree,
                &inner,
                0,
                &map,
                len / 2,
                &crate::LayoutOptions::default(),
            )
            .unwrap(),
        };
        tree
    };
    let small = crate::parse(&inputs::flat_map_with_inner(BREADTH / 4)).unwrap();
    let large = crate::parse(&inputs::flat_map_with_inner(BREADTH)).unwrap();
    for out in [true, false] {
        assert_linear(
            "move_entry_to between a flat mapping and a small one",
            || transfer(&small, BREADTH / 4, out),
            || transfer(&large, BREADTH, out),
        );
    }

    let flow = |len: usize| {
        let items: Vec<String> = (0..len).map(|i| format!("item{i}")).collect();
        crate::parse(&format!("a: [{}]\nb: [x, y]\n", items.join(", "))).unwrap()
    };
    let sequences = |tree: &SyntaxTree| {
        let pairs = BlockMapping::cast(root(tree)).unwrap();
        let mut values = pairs.entries().map(|e| e.value().unwrap().syntax().clone());
        (values.next().unwrap(), values.next().unwrap())
    };
    let transfer = |tree: &SyntaxTree, len: usize, out: bool| {
        let mut tree = tree.clone();
        let (a, b) = sequences(&tree);
        match out {
            true => edit::node::move_entry_to(
                &mut tree,
                &a,
                len / 2,
                &b,
                1,
                &crate::LayoutOptions::default(),
            )
            .unwrap(),
            false => edit::node::move_entry_to(
                &mut tree,
                &b,
                0,
                &a,
                len / 2,
                &crate::LayoutOptions::default(),
            )
            .unwrap(),
        };
        tree
    };
    let (small, large) = (flow(2_000), flow(8_000));
    for out in [true, false] {
        assert_linear(
            "move_entry_to between a flow sequence on one line and a small one",
            || transfer(&small, 2_000, out),
            || transfer(&large, 8_000, out),
        );
    }
}

#[test]
fn set_collection_style_is_linear_in_the_size_of_its_collection() {
    let convert = |tree: &SyntaxTree, style: CollectionStyle| {
        let mut tree = tree.clone();
        let map = root(&tree);
        edit::node::set_collection_style(&mut tree, &map, style, &crate::LayoutOptions::default())
            .unwrap();
        tree
    };
    let small = crate::parse(&inputs::flat_map(2_000)).unwrap();
    let large = crate::parse(&inputs::flat_map(8_000)).unwrap();
    assert_linear(
        "set_collection_style, block to flow",
        || convert(&small, CollectionStyle::Flow),
        || convert(&large, CollectionStyle::Flow),
    );
    let small = convert(&small, CollectionStyle::Flow);
    let large = convert(&large, CollectionStyle::Flow);
    assert_linear(
        "set_collection_style, flow to block",
        || convert(&small, CollectionStyle::Block),
        || convert(&large, CollectionStyle::Block),
    );
}

fn alias_document(n: usize) -> String {
    let mut out = String::from("base: &b {x: 1, y: 2, z: 3}\nlist: [");
    for i in 0..n {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str("*b");
    }
    out.push_str("]\n");
    out
}

#[test]
fn alias_expansion_is_linear() {
    let small = crate::parse(&alias_document(2_000)).unwrap();
    let large = crate::parse(&alias_document(8_000)).unwrap();
    assert_linear(
        "decode of aliased mappings",
        || Value::from_tree(&small).unwrap(),
        || Value::from_tree(&large).unwrap(),
    );
}

fn merge_document(mappings: usize) -> String {
    let mut out = String::from("base: &b\n  k0: 0\n  k1: 1\n  k2: 2\n");
    for i in 0..mappings {
        writeln!(out, "m{i}: {{<<: *b, x: {i}}}").unwrap();
    }
    out
}

#[test]
fn merge_expansion_is_linear() {
    let options = DecodeOptions::default().with_merge_keys(MergeKeys::On);
    let small = crate::parse(&merge_document(2_000)).unwrap();
    let large = crate::parse(&merge_document(8_000)).unwrap();
    assert_linear(
        "decode of mappings merged from an alias",
        || Value::from_tree_with(&small, &options).unwrap(),
        || Value::from_tree_with(&large, &options).unwrap(),
    );
}

fn explicit_complex_key_document(n: usize) -> String {
    let mut out = String::with_capacity(n * 20);
    for i in 0..n {
        writeln!(out, "? [k{i}, {i}]\n: v").unwrap();
    }
    out
}

#[test]
fn duplicate_key_error_is_linear() {
    let options = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
    let small = crate::parse(&inputs::flat_map(2_000)).unwrap();
    let large = crate::parse(&inputs::flat_map(8_000)).unwrap();
    assert_linear(
        "DuplicateKeys::Error over unique scalar keys",
        || Value::from_tree_with(&small, &options).unwrap(),
        || Value::from_tree_with(&large, &options).unwrap(),
    );

    let small = crate::parse(&explicit_complex_key_document(500)).unwrap();
    let large = crate::parse(&explicit_complex_key_document(2_000)).unwrap();
    assert_linear(
        "DuplicateKeys::Error over unique collection keys",
        || Value::from_tree_with(&small, &options).unwrap(),
        || Value::from_tree_with(&large, &options).unwrap(),
    );
}

fn writable_value(n: usize) -> Value {
    Value::Object(
        (0..n)
            .map(|i| {
                (
                    Value::String(format!("key{i}")),
                    Value::Object(vec![
                        (Value::String("n".into()), Value::Integer(i as i64)),
                        (
                            Value::String("tags".into()),
                            Value::Array(vec![
                                Value::String("a".into()),
                                Value::String("b".into()),
                            ]),
                        ),
                    ]),
                )
            })
            .collect(),
    )
}

#[test]
fn to_yaml_string_is_linear() {
    let small = writable_value(2_000);
    let large = writable_value(8_000);
    assert_linear(
        "to_yaml_string of a mapping",
        || small.to_yaml_string().unwrap(),
        || large.to_yaml_string().unwrap(),
    );
}

fn folded_document(lines: usize) -> String {
    let mut out = String::from("k: >-\n");
    for i in 0..lines {
        writeln!(out, "  line {i}").unwrap();
    }
    out
}

#[test]
fn long_folded_scalars_are_linear() {
    let (small_source, large_source) = (folded_document(2_000), folded_document(8_000));
    let small = crate::parse(&small_source).unwrap();
    let large = crate::parse(&large_source).unwrap();
    assert_linear(
        "decode of a long folded scalar",
        || Value::from_tree(&small).unwrap(),
        || Value::from_tree(&large).unwrap(),
    );
    assert_linear(
        "parse of a long folded scalar",
        || crate::parse(&small_source).unwrap(),
        || crate::parse(&large_source).unwrap(),
    );
}
