use crate::{Document, EditError, Seg, Value, ValueErrorKind};

#[allow(non_snake_case)]
fn K(s: &str) -> crate::Seg<'_> {
    crate::Seg::key(s)
}

fn ok(src: &str) -> bool {
    Document::parse_recover(src).diagnostics().is_empty()
}

fn all_ok(cases: &[&str]) {
    for c in cases {
        assert!(ok(c), "should be accepted: {c:?}");
    }
}

fn all_rejected(cases: &[&str]) {
    for c in cases {
        assert!(!ok(c), "should be rejected: {c:?}");
    }
}

#[test]
fn a_bracket_or_brace_followed_by_for_is_a_for_expression() {
    all_rejected(&[
        "a = { for = 1 }\n",
        "a = [for]\n",
        "a = [for, 1]\n",
        "a = { for\n = 1 }\n",
    ]);
    all_ok(&[
        "a = { \"for\" = 1 }\n",
        "a = { (for) = 1 }\n",
        "a = { x = 1, for_each = 2 }\n",
        "a = [for x in y: x]\n",
        "for = 1\nb { for = 2 }\n",
    ]);
}

#[test]
fn the_writer_and_edits_quote_for_as_an_object_key() {
    let v = Value::Object(vec![(
        "a".into(),
        Value::Object(vec![("for".into(), Value::from(1_i64))]),
    )]);
    let text = v.to_hcl_string().unwrap();
    assert!(ok(&text), "{text:?}");
    assert_eq!(Value::parse(&text).unwrap(), v);

    let mut d = Document::parse_recover("a = { x = 1 }\n");
    d.insert_member(
        &[K("a")],
        "for",
        "0",
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert!(d.diagnostics().is_empty(), "{:?}", d.text());
    assert_eq!(d.text(), "a = { \"for\" = 0, x = 1 }\n");

    let mut d = Document::parse_recover("a = { x = 1 }\n");
    d.rename_key(&[K("a"), K("x")], "for").unwrap();
    assert!(d.diagnostics().is_empty(), "{:?}", d.text());
    assert_eq!(
        Value::parse(d.text())
            .unwrap()
            .get_path(&[K("a"), K("for")])
            .unwrap()
            .unwrap(),
        &Value::from(1_i64)
    );
}

#[test]
fn a_byte_order_mark_is_trivia_only_at_the_very_start() {
    all_ok(&[
        "\u{feff}a = 1\n",
        "\u{feff}",
        "\u{feff}# c\na = 1\n",
        "a = \"\u{feff}\"\n",
        "a = 1 # \u{feff}\n",
    ]);
    all_rejected(&[
        "a = 1\n\u{feff}b = 2\n",
        "a\u{feff}= 1\n",
        "b \"x\" \u{feff}{\n}\n",
        "\u{feff}\u{feff}a = 1\n",
        "a = [\u{feff}1]\n",
        "a = \u{feff}1\n",
    ]);
}

#[test]
fn identifiers_are_unicode_id_start_and_id_continue() {
    all_ok(&[
        "a\u{301} = 1\n",
        "a\u{b7}b = 1\n",
        "a\u{200c} = 1\n",
        "a\u{2160} = 1\n",
        "\u{2160} = 1\n",
        "a\u{660} = 1\n",
        "caf\u{e9}-\u{4e2d} = 1\n",
        "_a-b = 1\n",
    ]);
    all_rejected(&[
        "a\u{b2} = 1\n",
        "a\u{bd} = 1\n",
        "\u{b7}a = 1\n",
        "\u{660}a = 1\n",
        "-a = 1\n",
    ]);
}

#[test]
fn legacy_index_cannot_chain_two_indexes() {
    all_rejected(&[
        "a = a.0.1\n",
        "a = a[0].1.2\n",
        "a = a.1.2.3\n",
        "a = a.0.1e5\n",
        "a = a.1.\n",
    ]);
    all_ok(&[
        "a = a.0[1]\n",
        "a = a.1.b\n",
        "a = a.0.b.1\n",
        "a = a[0].1\n",
        "a = a.0e1.b\n",
        "a = a.1e3\n",
    ]);
}

#[test]
fn a_parenthesized_object_key_is_not_a_literal() {
    for src in ["a = { (k) = 1 }\n", "a = { ((k)) = 1 }\n"] {
        let Err(crate::Error::Value(e)) = Value::parse(src) else {
            panic!("{src:?} should be a value error")
        };
        assert_eq!(e.kind, ValueErrorKind::NeedsEvaluation);
    }

    let v = Value::parse("a = { (\"k\") = 1, (2) = 3 }\n").unwrap();
    assert_eq!(
        v.get_path(&[K("a"), K("k")]).unwrap().unwrap(),
        &Value::from(1_i64)
    );
    assert!(v.get_path(&[K("a"), K("2")]).unwrap().is_some());
}

#[test]
fn paths_do_not_match_a_parenthesized_key() {
    let mut d = Document::parse_recover("a = { (k) = 1 }\n");
    let e = d.set(&[K("a"), K("k")], "2", &crate::LayoutOptions::default());

    assert!(e.is_ok(), "{e:?}");
    assert_eq!(d.text(), "a = { (k) = 1, k = 2 }\n");
    let _ = EditError::RemoveRoot;
}

#[test]
fn a_number_key_is_the_number_as_a_string() {
    let v = Value::parse("a = { 1.0 = 2, 1e3 = 3, 0.50 = 4, 01 = 5 }\n").unwrap();
    let a = v.get_path(&[K("a")]).unwrap().unwrap();
    let keys: Vec<&str> = a.pairs().iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["1", "1000", "0.5", "1"]);
}

#[test]
fn a_lone_carriage_return_is_not_white_space() {
    all_rejected(&["a = 1\r", "a = 1\rb = 2\n", "a\r= 1\n", "a = [1,\r2]\n"]);
    all_ok(&[
        "a = 1\r\nb = 2\r\n",
        "a = [1,\r\n2]\r\n",
        "# c\r\na = 1\r\n",
    ]);
}

#[test]
fn a_heredoc_marker_that_ends_the_input_is_unterminated() {
    all_rejected(&[
        "a = <<EOT\nhi\nEOT",
        "a = <<EOT\nhi\nEOT  ",
        "a = <<-EOT\r\n  hi\r\n  EOT",
        "b { a = 1 }\nc = <<EOT\nx\nEOT",
    ]);
    all_ok(&[
        "a = <<EOT\nhi\nEOT\n",
        "a = <<EOT\nhi\nEOT   \n",
        "a = <<EOT\r\nhi\r\nEOT\r\n",
        "a = [<<EOT\nhi\nEOT\n]",
        "a = 1",
    ]);
}

use crate::ast::{self, KeyError, Node};
use Seg::Index as I;

#[test]
fn ast_get_reports_ambiguity_and_unparsable_values_instead_of_none() {
    let tree = crate::parse_recover("a = 1\na = 2\n").0;
    assert!(matches!(
        ast::get(&tree, &[K("a")]),
        Err(KeyError::Ambiguous { .. })
    ));
    assert!(ast::get(&tree, &[K("zz")]).unwrap().is_none());
    assert!(matches!(
        ast::get(&tree, &[I(1)]).unwrap(),
        Some(Node::Attribute(_))
    ));

    let tree = crate::parse_recover("a = [1, +]\n").0;
    assert!(matches!(
        ast::get(&tree, &[K("a"), I(0)]),
        Err(KeyError::UnparsableValue { .. })
    ));

    assert!(ast::get(&tree, &[K("a")]).unwrap().is_some());

    let d = Document::parse_recover("a = 1\na = 2\n");
    assert!(d.get(&[K("a")]).is_err());
    let Err(KeyError::Ambiguous(e)) = d.get(&[K("a")]) else {
        panic!()
    };
    assert!(
        e.to_string()
            .contains("entry 0 (byte 0) and entry 1 (byte 6)"),
        "{e}"
    );
}

const TWO_BLOCKS: &str = "b \"x\" {\n  v = 1\n}\nb \"y\" {\n  v = 2\n}\n";

#[test]
fn index_after_a_block_type_picks_the_nth_label_in_values_ast_and_edits_alike() {
    let path = [K("b"), I(1), K("v")];
    let v = Value::parse(TWO_BLOCKS).unwrap();
    assert_eq!(v.get_path(&path).unwrap().unwrap(), &Value::from(2_i64));

    let tree = crate::parse(TWO_BLOCKS).unwrap();
    let Some(Node::Attribute(a)) = ast::get(&tree, &path).unwrap() else {
        panic!("not an attribute")
    };
    assert_eq!(a.value().unwrap().text(), "2");

    let mut d = Document::parse_recover(TWO_BLOCKS);
    d.set(&path, "20", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), TWO_BLOCKS.replace("v = 2", "v = 20"));

    let Some(Node::Block(b)) = ast::get(&tree, &[K("b"), I(0)]).unwrap() else {
        panic!("not a block")
    };
    assert_eq!(
        crate::value::label_text(&b.labels().next().unwrap())
            .unwrap()
            .unwrap(),
        "x"
    );
    assert!(ast::get(&tree, &[K("b"), I(2)]).unwrap().is_none());
}

#[test]
fn index_after_a_partial_label_prefix_picks_the_nth_next_label() {
    let src =
        "b \"x\" \"p\" {\n  v = 1\n}\nb \"x\" \"q\" {\n  v = 2\n}\nb \"y\" \"r\" {\n  v = 3\n}\n";
    let v = Value::parse(src).unwrap();
    let path = [K("b"), K("x"), I(1), K("v")];
    assert_eq!(v.get_path(&path).unwrap().unwrap(), &Value::from(2_i64));
    let tree = crate::parse(src).unwrap();
    let Some(Node::Attribute(a)) = ast::get(&tree, &path).unwrap() else {
        panic!()
    };
    assert_eq!(a.value().unwrap().text(), "2");

    let path = [K("b"), I(1), K("r"), K("v")];
    assert_eq!(v.get_path(&path).unwrap().unwrap(), &Value::from(3_i64));
    let Some(Node::Attribute(a)) = ast::get(&tree, &path).unwrap() else {
        panic!()
    };
    assert_eq!(a.value().unwrap().text(), "3");
}

#[test]
fn index_among_blocks_with_the_same_labels_is_unchanged() {
    let src = "b {\n  v = 1\n}\nb {\n  v = 2\n}\n";
    let v = Value::parse(src).unwrap();
    let path = [K("b"), I(1), K("v")];
    assert_eq!(v.get_path(&path).unwrap().unwrap(), &Value::from(2_i64));
    let tree = crate::parse(src).unwrap();
    assert!(matches!(
        ast::get(&tree, &path).unwrap(),
        Some(Node::Attribute(_))
    ));
}

use crate::edit::SortOrder;

fn doc_edit(src: &str, f: impl FnOnce(&mut Document) -> Result<(), EditError>) -> String {
    let mut d = Document::parse_recover(src);
    f(&mut d).unwrap_or_else(|e| panic!("{src:?}: {e}"));
    assert!(
        d.diagnostics().is_empty(),
        "{:?}: {:?}",
        d.text(),
        d.diagnostics()
    );
    d.text().to_string()
}

#[test]
fn move_keeps_a_missing_final_line_break_missing() {
    assert_eq!(
        doc_edit("a = 1\nb = 2\nc = 3", |d| d.move_member(
            &[K("c")],
            0,
            &crate::LayoutOptions::default()
        )),
        "c = 3\na = 1\nb = 2"
    );
    assert_eq!(
        doc_edit("a = 1\nb = 2 # t", |d| d.move_member(
            &[K("b")],
            0,
            &crate::LayoutOptions::default()
        )),
        "b = 2 # t\na = 1"
    );
    assert_eq!(
        doc_edit("a = 1\r\nb = 2\r\nc = 3", |d| d.move_member(
            &[K("c")],
            1,
            &crate::LayoutOptions::default()
        )),
        "a = 1\r\nc = 3\r\nb = 2"
    );

    assert_eq!(
        doc_edit("a = 1\nb = 2\nc = 3", |d| d.move_member(
            &[K("a")],
            2,
            &crate::LayoutOptions::default()
        )),
        "b = 2\nc = 3\na = 1"
    );

    assert_eq!(
        doc_edit("a = [1, 2, 3]", |d| d.move_element(
            &[K("a"), I(2)],
            0,
            &crate::LayoutOptions::default()
        )),
        "a = [3, 1, 2]"
    );
}

#[test]
fn sort_members_of_a_body_keeps_comments_blank_lines_and_a_missing_final_line_break() {
    let src = "# about c\nc = 3\n\nb = 2 # two\n\n# about a\na = 1";
    assert_eq!(
        doc_edit(src, |d| d.sort_members(
            &[],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )),
        "# about a\na = 1\n\nb = 2 # two\n\n# about c\nc = 3"
    );
    assert_eq!(
        doc_edit(src, |d| d.sort_members(
            &[],
            SortOrder::Descending,
            &crate::LayoutOptions::default()
        )),
        src
    );

    let src = "z {\n  x = 1\n}\ny \"b\" {\n}\ny \"a\" {\n}\nw = 1\n";
    assert_eq!(
        doc_edit(src, |d| d.sort_members(
            &[],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )),
        "w = 1\ny \"b\" {\n}\ny \"a\" {\n}\nz {\n  x = 1\n}\n"
    );

    assert_eq!(
        doc_edit("b {\n  y = 1\n  x = 2\n}\n", |d| d.sort_members(
            &[K("b")],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )),
        "b {\n  x = 2\n  y = 1\n}\n"
    );
}

#[test]
fn sort_members_of_an_object_and_by() {
    assert_eq!(
        doc_edit("a = { b = 1, a = 2, c = 3 }\n", |d| d.sort_members(
            &[K("a")],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )),
        "a = { a = 2, b = 1, c = 3 }\n"
    );
    assert_eq!(
        doc_edit("a = {\n  b = 1\n  # about a\n  a = 2,\n  c = 3\n}\n", |d| d
            .sort_members(
                &[K("a")],
                SortOrder::Descending,
                &crate::LayoutOptions::default()
            )),
        "a = {\n  c = 3\n  b = 1\n  # about a\n  a = 2,\n}\n"
    );
    assert_eq!(
        doc_edit("b = 1\na = 2\nC = 3\n", |d| d.sort_members_by(
            &[],
            |x, y| { x.to_lowercase().cmp(&y.to_lowercase()) },
            &crate::LayoutOptions::default()
        )),
        "a = 2\nb = 1\nC = 3\n"
    );

    assert_eq!(
        doc_edit("a = 1\nb = 2\n", |d| d.sort_members(
            &[],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )),
        "a = 1\nb = 2\n"
    );

    let mut d = Document::parse_recover("a = [2, 1]\n");
    assert!(matches!(
        d.sort_members(
            &[K("a")],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        ),
        Err(EditError::WrongKind { .. })
    ));

    let mut d = Document::parse_recover("b { y = 1 }\nx = 1\n");
    assert!(
        d.sort_members(
            &[K("b")],
            SortOrder::Ascending,
            &crate::LayoutOptions::default()
        )
        .is_ok()
    );
    let mut d = Document::parse_recover("b = 1\na = 2 /* x\ny */\n");
    let r = d.sort_members(&[], SortOrder::Ascending, &crate::LayoutOptions::default());
    assert!(!matches!(r, Err(EditError::Internal(_))), "{r:?}");
}

fn nested() -> Value {
    Value::parse("k = [1]\nm = { x = 1 }\n").unwrap()
}

#[test]
fn value_edits_use_the_documents_tab_indentation() {
    let mut d = Document::parse_recover("b {\n\ta = 1\n}\n");
    d.set(
        &[K("b"), K("a")],
        &nested(),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "b {\n\ta = {\n\t\tk = [1]\n\t\tm = {\n\t\t\tx = 1\n\t\t}\n\t}\n}\n"
    );
    let mut d = Document::parse_recover("b {\n\ta = 1\n}\n");
    d.insert_member(
        &[K("b")],
        "n",
        &nested(),
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "b {\n\ta = 1\n\tn = {\n\t\tk = [1]\n\t\tm = {\n\t\t\tx = 1\n\t\t}\n\t}\n}\n"
    );
}

#[test]
fn value_edits_use_the_documents_space_indentation() {
    let src = "b {\n    a = 1\n}\n";
    let mut d = Document::parse_recover(src);
    d.set(
        &[K("b"), K("a")],
        &nested(),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "b {\n    a = {\n        k = [1]\n        m = {\n            x = 1\n        }\n    }\n}\n"
    );

    let mut d = Document::parse_recover("a {\n    x = 1\n}\nb = 1\n");
    d.set(&[K("b")], &nested(), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(
        d.text(),
        "a {\n    x = 1\n}\nb = {\n    k = [1]\n    m = {\n        x = 1\n    }\n}\n"
    );

    let l = crate::LayoutOptions::default().with_indent(3);
    let mut d = Document::parse_recover(src);
    d.set(&[K("b"), K("a")], &nested(), &l).unwrap();
    assert!(d.text().contains("\n       k = [1]\n"), "{:?}", d.text());
    let mut d = Document::parse_recover("a = 1\n");
    d.insert_member(&[], "n", &nested(), None, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(
        d.text(),
        "a = 1\nn = {\n  k = [1]\n  m = {\n    x = 1\n  }\n}\n"
    );
}

#[test]
fn apply_with_uses_the_given_parse_options() {
    use crate::edit::{self, TextEdit};
    use crate::{ParseOptions, SyntaxTree};
    let deep = format!("a = {}1{}\n", "(".repeat(200), ")".repeat(200));
    let opts = ParseOptions::default().with_max_depth(400);
    let doc = Document::parse_recover_with(&deep, &opts);
    assert!(doc.diagnostics().is_empty());
    let mut tree: SyntaxTree = doc.tree().clone();
    let at = deep.len();
    let ed = || {
        vec![TextEdit {
            start: at,
            end: at,
            text: "b = 1\n".to_string(),
        }]
    };
    assert!(!Document::parse_recover(&deep).diagnostics().is_empty());
    edit::apply(&mut tree, ed()).unwrap();
    assert!(tree.emit().ends_with("b = 1\n"));
}

#[test]
fn a_heredoc_item_that_ends_up_last_keeps_a_line_break() {
    let src = "raw = <<EOT\nnullline\nEOT\nafter = 1";
    let mut d = Document::parse_recover(src);
    d.sort_members(
        &[],
        crate::edit::SortOrder::Ascending,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "after = 1\nraw = <<EOT\nnullline\nEOT\n");
    let mut d = Document::parse_recover(src);
    d.move_member(&[K("after")], 0, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "after = 1\nraw = <<EOT\nnullline\nEOT\n");

    let mut d = Document::parse_recover(src);
    d.move_member(&[K("raw")], 1, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "after = 1\nraw = <<EOT\nnullline\nEOT\n");
}

#[test]
fn an_item_after_the_end_of_a_multi_line_comment_is_removed_alone() {
    let mut d = Document::parse_recover("a = 1\n/* before\n\n# x*/ d = 4\n\ne = 5\n");
    d.remove(&[K("d")]).unwrap();
    assert_eq!(d.text(), "a = 1\n/* before\n\n# x*/ \ne = 5\n");
    assert!(d.diagnostics().is_empty());
}

fn messages(src: &str) -> Vec<String> {
    crate::diagnostics(&crate::parse_recover(src).0)
        .into_iter()
        .map(|e| e.message)
        .collect()
}

#[test]
fn an_expanded_argument_must_be_the_last_one() {
    assert!(messages("a = f(x...)\n").is_empty());
    assert!(messages("a = f(x, y...)\n").is_empty());
    for bad in ["a = f(x... y)\n", "a = f(x..., y)\n", "a = f(x...,)\n"] {
        let m = messages(bad);
        assert_eq!(
            m,
            vec!["`...` must follow the last argument, directly before `)`".to_string()],
            "{bad:?}"
        );
    }
}

#[test]
fn the_template_layer_reads_strings_the_way_the_other_layers_do() {
    let m = messages("a = \"${\"x\n} y\"\n");
    assert!(m.iter().any(|m| m == "unterminated string"), "{m:?}");
    assert!(
        !m.iter().any(|m| m.contains("unclosed template sequence")),
        "{m:?}"
    );

    let ml = crate::ParseOptions::default().with_multiline_strings(true);
    let t = crate::parse_recover_with("a = \"${ \"x\ny\" }\"\n", &ml).0;
    assert!(
        crate::diagnostics(&t).is_empty(),
        "{:?}",
        crate::diagnostics(&t)
    );
}

#[test]
fn numbers_compare_exactly_and_transitively() {
    let n = |s| crate::Number::from_spelling(s).unwrap();
    let (a, b, c) = (
        n("9007199254740993"),
        n("9007199254740992.0"),
        n("9007199254740992"),
    );
    assert_ne!(a, b);
    assert_eq!(b, c);
    assert_ne!(a, c);
    assert_eq!(n("9007199254740993.0").as_i64(), Some(9007199254740993));
    assert_eq!(n("1.5").as_i64(), None);
    assert_eq!(n("1e3").as_u64(), Some(1000));
    assert_eq!(n("1e30").as_i64(), None);
    let mut set = std::collections::HashSet::new();
    assert!(set.insert(n("1e3")));
    assert!(!set.insert(n("1000.0")));

    let v = Value::parse("o = { 123456789012345678901 = 1, 1.50 = 2 }\n").unwrap();
    let keys: Vec<&str> = v
        .get("o")
        .unwrap()
        .unwrap()
        .pairs()
        .iter()
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(keys, ["123456789012345678901", "1.5"]);
}

#[test]
fn errors_point_at_what_is_wrong() {
    let src = "a \"x\" \"${y}\" {\n}\n";
    let Err(crate::Error::Value(e)) = Value::parse(src) else {
        panic!()
    };
    assert_eq!(usize::from(e.offset), src.find("\"${").unwrap());

    let o = crate::ParseOptions::default().with_max_depth(1);
    let src = "a = \"${\"${1}\"}\"\n";
    let t = crate::parse_recover_with(src, &o).0;
    let d = crate::diagnostics(&t);
    let deep = d
        .iter()
        .find(|e| matches!(e.kind, crate::ParseErrorKind::DepthLimit { .. }))
        .unwrap_or_else(|| panic!("{d:?}"));
    assert!(usize::from(deep.offset) > 0, "{deep:?}");

    let t = crate::parse_recover("a = \"%{ bogus }x%{ endif }\"\n").0;
    let tmpl = match ast::get(&t, &[K("a")]).unwrap().unwrap() {
        Node::Attribute(a) => a.value().unwrap().parse(),
        _ => panic!(),
    };
    let Some(crate::ast::Expr::String(s)) = tmpl.expr() else {
        panic!()
    };
    let Some(crate::ast::Part::Directive(seq)) = s.template().parts().next() else {
        panic!()
    };
    let info = seq.directive();
    assert_eq!(info.errors.len(), 1);
    assert_eq!(usize::from(info.errors[0].offset), 4 + 1 + 3);
}

#[test]
fn a_caller_edit_that_fixes_one_error_and_makes_another_is_refused() {
    let src = "a = (1\nb = 2\n";
    let mut d = Document::parse_recover(src);
    let edits = vec![
        crate::edit::TextEdit {
            start: 4,
            end: 6,
            text: "1".into(),
        },
        crate::edit::TextEdit {
            start: 11,
            end: 12,
            text: "(2".into(),
        },
    ];
    let e = d.apply(edits).unwrap_err();
    assert!(matches!(e, EditError::WouldBreak { .. }), "{e:?}");
    assert_eq!(d.text(), src);

    d.apply(vec![crate::edit::TextEdit {
        start: 4,
        end: 6,
        text: "1".into(),
    }])
    .unwrap();
    assert!(d.diagnostics().is_empty());
}

#[test]
fn an_object_key_spelled_as_a_number_is_found_by_its_string() {
    let mut d = Document::parse("o = { 200 = \"a\", \"x y\" = 1 }\n").unwrap();
    let plain = crate::LayoutOptions::default();
    assert!(d.get(&[K("o"), K("200")]).unwrap().is_some());
    d.set(&[K("o"), K("200")], "\"b\"", &plain).unwrap();
    assert_eq!(d.text(), "o = { 200 = \"b\", \"x y\" = 1 }\n");
    let typed = [K("o"), Seg::Key(crate::Key::Integer(200))];
    assert!(matches!(d.get(&typed), Err(KeyError::Unsupported(_))));
    assert!(matches!(
        d.set(&typed, "1", &plain),
        Err(EditError::UnsupportedKey(_))
    ));
    assert!(matches!(
        d.get(&[Seg::Document(0)]),
        Err(KeyError::InvalidPath(_))
    ));
}
