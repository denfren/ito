use crate::ast::{AstNode, BlockMappingEntry, BlockSequenceEntry};
use crate::edit::EditError;
use crate::edit::node::{
    insert_element, insert_member, push_element, push_member, remove_element,
    remove_element_if_present, remove_member, remove_member_if_present,
};
use crate::{SyntaxKind, SyntaxNode, SyntaxTree, Value};

fn value(text: &str) -> Vec<Value> {
    let tree = crate::parse(text).unwrap_or_else(|e| panic!("{text:?} does not parse: {e}"));
    Value::from_stream(&tree).unwrap_or_else(|e| panic!("{text:?} does not decode: {e}"))
}

#[track_caller]
fn assert_means(output: &str, expected: &str) {
    assert!(
        crate::tests::common::same_value(&value(output), &value(expected)),
        "{output:?}\n  decodes to {:?}\n  expected   {:?}",
        value(output),
        value(expected)
    );
}

fn nth_node(source: &str, kind: SyntaxKind, nth: usize) -> (SyntaxTree, SyntaxNode) {
    let tree = crate::parse(source).expect("source parses");
    let node = tree
        .root()
        .descendants()
        .filter(|n| n.kind() == kind)
        .nth(nth)
        .expect("node exists");
    (tree, node)
}

fn insert_entry(source: &str, nth_mapping: usize, index: usize) -> String {
    let (mut tree, map) = nth_node(source, SyntaxKind::BLOCK_MAPPING, nth_mapping);
    insert_member(
        &mut tree,
        &map,
        index,
        "new",
        &Value::Integer(7),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    tree.emit()
}

fn remove_entry(source: &str, nth_mapping: usize, index: usize) -> String {
    let (mut tree, map) = nth_node(source, SyntaxKind::BLOCK_MAPPING, nth_mapping);
    remove_member(&mut tree, &map, index).unwrap();
    tree.emit()
}

#[test]
fn e1_insert_first_into_compact_mapping() {
    let out = insert_entry("- a: 1\n  b: 2\n- c: 3\n", 0, 0);
    assert_means(&out, "- new: 7\n  a: 1\n  b: 2\n- c: 3\n");
    assert_eq!(out, "- new: 7\n  a: 1\n  b: 2\n- c: 3\n");
}

#[test]
fn e1_insert_first_into_compact_sequence() {
    let (mut tree, seq) = nth_node("- - a\n  - b\n", SyntaxKind::BLOCK_SEQUENCE, 1);
    insert_element(
        &mut tree,
        &seq,
        0,
        &Value::Integer(7),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let out = tree.emit();
    assert_means(&out, "- - 7\n  - a\n  - b\n");
    assert_eq!(out, "- - 7\n  - a\n  - b\n");
}

#[test]
fn e2_remove_only_entry_of_compact_mapping() {
    let out = remove_entry("- a: 1\n- c: 3\n", 1, 0);
    assert_means(&out, "- a: 1\n- {}\n");
    assert_eq!(out, "- a: 1\n- {}\n");
}

#[test]
fn e2_remove_only_entry_after_document_start() {
    let out = remove_entry("---\na: 1\n", 0, 0);
    assert_means(&out, "--- {}\n");
    assert_eq!(out, "--- {}\n");
}

#[test]
fn e3_append_before_document_marker() {
    let out = insert_entry("a: 1\n---\nb: 2\n", 0, 1);
    assert_means(&out, "a: 1\nnew: 7\n---\nb: 2\n");
    assert_eq!(out, "a: 1\nnew: 7\n---\nb: 2\n");
}

#[test]
fn e4_append_after_keep_chomped_block_scalar() {
    let out = insert_entry("a: |+\n  text\n\n", 0, 1);
    assert_means(&out, "a: \"text\\n\\n\"\nnew: 7\n");
    assert_eq!(out, "a: |+\n  text\n\nnew: 7\n");
}

#[test]
fn e4_append_after_block_scalar_keeps_final_newline() {
    let out = insert_entry("a: |\n  text\n", 0, 1);
    assert_means(&out, "a: |\n  text\nnew: 7\n");
    assert_eq!(out, "a: |\n  text\nnew: 7\n");
}

#[test]
fn e5_insert_after_block_scalar_entry_in_nested_mapping() {
    let out = insert_entry("- aaa: |\n    xxx\n  bbb: |\n    xxx\n", 0, 1);
    assert_means(&out, "- aaa: \"xxx\\n\"\n  new: 7\n  bbb: \"xxx\\n\"\n");
    assert_eq!(out, "- aaa: |\n    xxx\n  new: 7\n  bbb: |\n    xxx\n");
}

#[test]
fn e9_inserted_entry_owns_its_indent() {
    let (mut tree, map) = nth_node("k:\n  k: v\n", SyntaxKind::BLOCK_MAPPING, 1);
    let original = tree.clone();
    let live = insert_member(
        &mut tree,
        &map,
        0,
        "new",
        &Value::Integer(7),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "k:\n  new: 7\n  k: v\n");
    assert_eq!(live.kind(), SyntaxKind::BLOCK_MAPPING);
    let new_map = live;
    assert_eq!(
        new_map.parent().map(|parent| parent.kind()),
        Some(SyntaxKind::BLOCK_MAPPING_ENTRY),
        "the returned node is the inner mapping at its expected path"
    );
    crate::tests::common::check_locality(&original, &map, &tree, &new_map)
        .expect("the inserted entry stays inside the inner mapping");
    let first_entry = new_map
        .children()
        .find(|child| child.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY)
        .expect("the mapping has an entry");
    assert_eq!(first_entry.text().to_string(), "  new: 7");
}

#[test]
fn e10_insert_keeps_crlf_line_endings() {
    let out = insert_entry("a: 1\r\nb: 2\r\n", 0, 1);
    assert_eq!(out, "a: 1\r\nnew: 7\r\nb: 2\r\n");
}

#[test]
fn e12_wrong_node_kind_is_an_error() {
    let source = "m:\n  a: 1\ns:\n  - x\n";
    let (mut tree, map) = nth_node(source, SyntaxKind::BLOCK_MAPPING, 1);
    let seq = tree
        .root()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::BLOCK_SEQUENCE)
        .unwrap();
    let scalar = tree
        .root()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::SCALAR)
        .unwrap();

    let wrong_kind = |result: Result<SyntaxNode, EditError>| {
        assert!(
            matches!(result, Err(EditError::WrongKind(crate::WrongKind { .. }))),
            "{result:?}"
        );
    };
    wrong_kind(insert_member(
        &mut tree,
        &seq,
        0,
        "k",
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    ));
    wrong_kind(push_member(
        &mut tree,
        &seq,
        "k",
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    ));
    wrong_kind(remove_member(&mut tree, &seq, 0));
    wrong_kind(insert_element(
        &mut tree,
        &map,
        0,
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    ));
    wrong_kind(push_element(
        &mut tree,
        &map,
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    ));
    wrong_kind(remove_element(&mut tree, &map, 0));
    wrong_kind(insert_member(
        &mut tree,
        &scalar,
        0,
        "k",
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    ));
    assert!(matches!(
        remove_member_if_present(&mut tree, &seq, 0),
        Err(EditError::WrongKind(crate::WrongKind { .. }))
    ));
    assert!(matches!(
        remove_element_if_present(&mut tree, &map, 0),
        Err(EditError::WrongKind(crate::WrongKind { .. }))
    ));
    assert_eq!(tree.emit(), source);
}

#[test]
fn e12_out_of_range_index_is_an_error() {
    for source in ["a: 1\nb: 2\n", "{a: 1, b: 2}\n"] {
        let tree = crate::parse(source).unwrap();
        let map = tree.root().descendants().nth(2).unwrap();
        let mut edited = tree.clone();

        let err = remove_member(&mut edited, &map, 2).unwrap_err();
        assert_eq!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange::new(vec![], 2, 2))
        );
        let err = insert_member(
            &mut edited,
            &map,
            3,
            "c",
            &Value::Integer(3),
            &crate::LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange {
                index: 3,
                len: 2,
                ..
            })
        ));

        assert_eq!(edited.emit(), source);

        insert_member(
            &mut edited,
            &map,
            2,
            "c",
            &Value::Integer(3),
            &crate::LayoutOptions::default(),
        )
        .unwrap();
        assert_means(&edited.emit(), "a: 1\nb: 2\nc: 3\n");
    }
    for source in ["- a\n- b\n", "[a, b]\n"] {
        let tree = crate::parse(source).unwrap();
        let seq = tree.root().descendants().nth(2).unwrap();
        let mut edited = tree.clone();

        let err = remove_element(&mut edited, &seq, 2).unwrap_err();
        assert!(matches!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange {
                index: 2,
                len: 2,
                ..
            })
        ));
        let err = insert_element(
            &mut edited,
            &seq,
            3,
            &Value::Integer(3),
            &crate::LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange {
                index: 3,
                len: 2,
                ..
            })
        ));
        assert_eq!(edited.emit(), source);

        insert_element(
            &mut edited,
            &seq,
            2,
            &Value::Integer(3),
            &crate::LayoutOptions::default(),
        )
        .unwrap();
        assert_means(&edited.emit(), "- a\n- b\n- 3\n");
    }
}

#[test]
fn e12_push_appends() {
    let (mut tree, map) = nth_node("a: 1\n", SyntaxKind::BLOCK_MAPPING, 0);
    let live = push_member(
        &mut tree,
        &map,
        "b",
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    push_member(
        &mut tree,
        &live,
        "c",
        &Value::Integer(3),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a: 1\nb: 2\nc: 3\n");

    let (mut tree, seq) = nth_node("- a\n", SyntaxKind::BLOCK_SEQUENCE, 0);
    let live = push_element(
        &mut tree,
        &seq,
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    push_element(
        &mut tree,
        &live,
        &Value::Integer(3),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "- a\n- 2\n- 3\n");
}

#[test]
fn e12_remove_if_present_is_the_named_no_op() {
    let (mut tree, map) = nth_node("a: 1\nb: 2\n", SyntaxKind::BLOCK_MAPPING, 0);
    assert!(
        remove_member_if_present(&mut tree, &map, 2)
            .unwrap()
            .is_none()
    );
    assert_eq!(tree.emit(), "a: 1\nb: 2\n");
    let live = remove_member_if_present(&mut tree, &map, 1)
        .unwrap()
        .expect("entry 1 exists");
    assert_eq!(live.kind(), SyntaxKind::BLOCK_MAPPING);
    assert_eq!(tree.emit(), "a: 1\n");

    let (mut tree, seq) = nth_node("[a, b]\n", SyntaxKind::FLOW_SEQUENCE, 0);
    assert!(
        remove_element_if_present(&mut tree, &seq, 9)
            .unwrap()
            .is_none()
    );
    assert_eq!(tree.emit(), "[a, b]\n");
    remove_element_if_present(&mut tree, &seq, 0)
        .unwrap()
        .expect("item 0 exists");
    assert_eq!(tree.emit(), "[b]\n");
}

#[test]
fn e12_refused_edit_leaves_the_tree_untouched() {
    let (mut tree, errors) = crate::parse_recover("a: 1\nb: [\n");
    assert_eq!(errors.len(), 1);
    let map = tree
        .root()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
        .unwrap();
    let before = crate::debug::cst_string(&tree);
    let err = push_member(
        &mut tree,
        &map,
        "b",
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::Internal(_)), "{err:?}");
    assert_eq!(crate::debug::cst_string(&tree), before);
}

fn nth_map_entry(source: &str, nth: usize) -> (SyntaxTree, BlockMappingEntry) {
    let tree = crate::parse(source).expect("source parses");
    let entry = tree
        .root()
        .descendants()
        .filter_map(BlockMappingEntry::cast)
        .nth(nth)
        .expect("entry exists");
    (tree, entry)
}

#[test]
fn c1_clear_existing_leading_comment() {
    let (mut tree, entry) = nth_map_entry("first: 1\n# between\nsecond: 2\n", 1);
    entry.remove_leading_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "first: 1\nsecond: 2\n");
}

#[test]
fn c1_replace_existing_leading_comment() {
    let (mut tree, entry) = nth_map_entry("first: 1\n# between\nsecond: 2\n", 1);
    entry.set_leading_comment(&mut tree, "x").unwrap();
    assert_eq!(tree.emit(), "first: 1\n# x\nsecond: 2\n");
}

#[test]
fn c1_clear_existing_leading_comment_nested() {
    let (mut tree, entry) = nth_map_entry("a:\n  # c\n  b: 1\n", 1);
    entry.remove_leading_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "a:\n  b: 1\n");
}

#[test]
fn c2_leading_comment_on_first_entry_of_compact_mapping() {
    let (mut tree, entry) = nth_map_entry("- a: b\n", 0);
    let err = entry
        .set_leading_comment(&mut tree, "x")
        .expect_err("a compact collection's first entry has no leading slot");
    assert!(
        matches!(
            err.kind,
            crate::ast::CommentErrorKind::NoSlot { instead: None }
        ),
        "{err:?}"
    );
    assert!(err.message.contains("does not start its line"), "{err}");
    assert_eq!(tree.emit(), "- a: b\n");
}

#[test]
fn c2_leading_comment_on_first_item_of_compact_sequence() {
    let tree = crate::parse("- - foo\n").unwrap();
    let entry = tree
        .root()
        .descendants()
        .filter_map(BlockSequenceEntry::cast)
        .nth(1)
        .unwrap();
    let mut edited = tree.clone();
    let err = entry
        .set_leading_comment(&mut edited, "x")
        .expect_err("a compact collection's first item has no leading slot");
    assert!(
        matches!(
            err.kind,
            crate::ast::CommentErrorKind::NoSlot { instead: None }
        ),
        "{err:?}"
    );
    assert!(err.message.contains("does not start its line"), "{err}");
    assert_eq!(edited.emit(), "- - foo\n");
}

#[test]
fn c3_trailing_comment_reads_back_on_entry_with_nested_value() {
    let tree = crate::parse("- - a\n  - b\n- c\n").unwrap();
    let outer = |tree: &SyntaxTree| {
        tree.root()
            .descendants()
            .find_map(BlockSequenceEntry::cast)
            .unwrap()
    };
    let mut edited = tree.clone();
    outer(&tree)
        .set_trailing_comment(&mut edited, "note")
        .expect("the outer item accepts a trailing comment");
    let output = edited.emit();
    assert_means(&output, "- - a\n  - b\n- c\n");
    assert_eq!(output, "- - a # note\n  - b\n- c\n");
    let reparsed = crate::parse(&output).unwrap();
    assert_eq!(outer(&reparsed).trailing_comment().as_deref(), Some("note"));
}

#[test]
fn c3_clear_key_comment_that_reads() {
    let source = "key:    # Comment\n  nested: value\n";
    let (mut tree, entry) = nth_map_entry(source, 0);
    assert_eq!(entry.trailing_comment(), None);
    entry.remove_trailing_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), source);
    assert_eq!(entry.key_comment().as_deref(), Some("Comment"));
    entry.remove_key_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "key:\n  nested: value\n");
    let reparsed = crate::parse(&tree.emit()).unwrap();
    let entry = reparsed
        .root()
        .descendants()
        .find_map(BlockMappingEntry::cast)
        .unwrap();
    assert_eq!(entry.key_comment(), None);
}

#[test]
fn c3_trailing_comment_after_a_multi_line_value() {
    let first = |tree: &SyntaxTree| {
        tree.root()
            .descendants()
            .find_map(BlockMappingEntry::cast)
            .unwrap()
    };
    for (with, without) in [
        ("a: \"x\n  y\" # c\nb: 1\n", "a: \"x\n  y\"\nb: 1\n"),
        ("a: foo\n  bar # c\nb: 1\n", "a: foo\n  bar\nb: 1\n"),
        ("k: [\n 1\n] # c\nb: 1\n", "k: [\n 1\n]\nb: 1\n"),
        ("key:\n  value # c\n", "key:\n  value\n"),
    ] {
        let mut tree = crate::parse(with).unwrap();
        assert_eq!(
            first(&tree).trailing_comment().as_deref(),
            Some("c"),
            "{with:?}"
        );
        first(&tree)
            .set_trailing_comment(&mut tree, "other")
            .unwrap();
        assert_eq!(tree.emit(), with.replace("# c", "# other"));
        assert_eq!(first(&tree).trailing_comment().as_deref(), Some("other"));
        first(&tree).remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), without);
        assert_eq!(first(&tree).trailing_comment(), None);
        first(&tree).set_trailing_comment(&mut tree, "c").unwrap();
        assert_eq!(tree.emit(), with);
    }
}

#[test]
fn c3_trailing_comment_is_one_position_per_entry() {
    for (source, key_comment) in [
        ("k: [ # one\n 1\n] # two\n", None),
        ("key:    # one\n  value # two\n", Some("one")),
    ] {
        let (mut tree, entry) = nth_map_entry(source, 0);
        assert_eq!(entry.trailing_comment().as_deref(), Some("two"));
        assert_eq!(entry.key_comment().as_deref(), key_comment);
        entry.remove_trailing_comment(&mut tree).unwrap();
        let cleared = source.replace(" # two", "");
        assert_eq!(tree.emit(), cleared);
        let (mut tree, entry) = nth_map_entry(&cleared, 0);
        assert_eq!(entry.trailing_comment(), None);
        entry.remove_trailing_comment(&mut tree).unwrap();
        assert_eq!(tree.emit(), cleared);
        entry.set_trailing_comment(&mut tree, "two").unwrap();
        assert_eq!(tree.emit(), source);
    }
}

#[test]
fn c3_block_values_have_no_trailing_comment() {
    let (mut tree, entry) = nth_map_entry("a: |\n  text\nb: 1\n", 0);
    assert_eq!(entry.trailing_comment(), None);
    assert!(entry.set_trailing_comment(&mut tree, "c").is_err());
    assert_eq!(tree.emit(), "a: |\n  text\nb: 1\n");

    let (mut tree, entry) = nth_map_entry("a:\n  - x\n  - y\n", 0);
    assert_eq!(entry.trailing_comment(), None);
    let refusal = entry.set_trailing_comment(&mut tree, "c").unwrap_err();
    assert!(refusal.message.contains("set the key comment"), "{refusal}");
    assert_eq!(tree.emit(), "a:\n  - x\n  - y\n");
    entry.set_key_comment(&mut tree, "c").unwrap();
    assert_eq!(tree.emit(), "a: # c\n  - x\n  - y\n");
}

#[test]
fn c4_key_comment_and_trailing_comment_are_separate_positions() {
    let source = "k: # one\n  v # two\n";
    let (mut tree, entry) = nth_map_entry(source, 0);
    assert_eq!(entry.key_comment().as_deref(), Some("one"));
    assert_eq!(entry.trailing_comment().as_deref(), Some("two"));
    entry.remove_key_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "k:\n  v # two\n");

    let (mut tree, entry) = nth_map_entry("k: v\n", 0);
    assert_eq!(entry.key_comment(), None);
    let refusal = entry.set_key_comment(&mut tree, "c").unwrap_err();
    assert!(
        refusal.message.contains("set the trailing comment instead"),
        "{refusal}"
    );
    entry.remove_key_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "k: v\n");

    let (_, entry) = nth_map_entry("k: # c\n", 0);
    assert_eq!(entry.key_comment(), None);
    assert_eq!(entry.trailing_comment().as_deref(), Some("c"));
}

#[test]
fn c4_key_comment_on_a_block_scalar_header() {
    let source = "a: |2- # c\n   text\n  more\nb: 1\n";
    let value = |tree: &crate::SyntaxTree| format!("{:?}", Value::from_tree(tree).unwrap());
    let (mut tree, entry) = nth_map_entry(source, 0);
    let expected = value(&tree);
    assert_eq!(entry.key_comment().as_deref(), Some("c"));
    assert_eq!(entry.trailing_comment(), None);
    entry.set_key_comment(&mut tree, "other").unwrap();
    assert_eq!(tree.emit(), "a: |2- # other\n   text\n  more\nb: 1\n");
    assert_eq!(value(&tree), expected);

    let (mut tree, entry) = nth_map_entry(source, 0);
    entry.remove_key_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "a: |2-\n   text\n  more\nb: 1\n");
    assert_eq!(value(&tree), expected);

    let (mut tree, entry) = nth_map_entry("a: |2-\n   text\n  more\nb: 1\n", 0);
    assert_eq!(entry.key_comment(), None);
    let refusal = entry.set_trailing_comment(&mut tree, "c").unwrap_err();
    assert!(
        refusal.message.contains("set the key comment instead"),
        "{refusal}"
    );
    entry.set_key_comment(&mut tree, "c").unwrap();
    assert_eq!(tree.emit(), source);
    assert_eq!(value(&tree), expected);
}

#[track_caller]
fn assert_round_trips(value: Value) {
    let text = value.to_yaml_string().unwrap();
    let tree = crate::parse(&text).unwrap_or_else(|e| panic!("{text:?} does not parse: {e}"));
    let back = Value::from_tree(&tree).unwrap_or_else(|e| panic!("{text:?} does not decode: {e}"));
    assert!(
        crate::tests::common::same_value(std::slice::from_ref(&back), std::slice::from_ref(&value)),
        "{value:?} was written as {text:?} and read back as {back:?}"
    );
}

#[test]
fn b1_root_string_that_looks_like_a_document_marker() {
    for s in ["---", "...", "--- x", "... x", "--- |0", "---\tx"] {
        assert_round_trips(Value::String(s.to_string()));
    }
}

#[test]
fn b2_string_containing_a_byte_order_mark() {
    assert_round_trips(Value::String("\u{FEFF}a".to_string()));
    assert_round_trips(Value::Array(vec![Value::String("\u{FEFF}bar".to_string())]));
    assert_round_trips(Value::Object(vec![(
        "\u{FEFF}k".into(),
        Value::String("a\u{FEFF}b".to_string()),
    )]));
}

#[test]
fn b3_i64_min() {
    assert_eq!(
        value("-9223372036854775808\n"),
        vec![Value::Integer(i64::MIN)]
    );
    assert_round_trips(Value::Integer(i64::MIN));
}

#[test]
fn b4_non_printable_characters_are_escaped() {
    for c in [
        '\u{80}', '\u{9F}', '\u{2028}', '\u{2029}', '\u{FFFE}', '\u{FFFF}',
    ] {
        let text = Value::String(format!("a{c}b")).to_yaml_string().unwrap();
        assert!(
            !text.contains(c),
            "U+{:04X} written raw: {text:?}",
            c as u32
        );
        assert_round_trips(Value::String(format!("a{c}b")));
    }
}

#[test]
fn b5_yaml_1_1_hazards_are_quoted() {
    for s in [
        "y",
        "Y",
        "n",
        "N",
        "yes",
        "No",
        "ON",
        "off",
        "1_000",
        "+1_000",
        "0b11",
        "-0b1_1",
        "0B11",
        "0x_1",
        "0x1_F",
        "-0x1F",
        "0X1f",
        "010",
        "-010",
        "0_7",
        "1:30",
        "190:20:30",
        "1_000.5",
        "1:30.5",
        "-.5_5",
        "2001-01-01",
        "2001-1-1",
        "2001-12-14t21:59:43.10-05:00",
        "2001-12-14T21:59:43Z",
        "2001-12-14 21:59:43.10 -5",
        "2001-12-15 2:59:43.10",
        "<<",
        "=",
    ] {
        assert!(crate::quoting::is_yaml_1_1_hazard(s), "{s:?} is a hazard");
        let text = Value::String(s.to_string()).to_yaml_string().unwrap();
        assert_eq!(text, format!("'{s}'\n"), "{s:?} must be quoted");
        assert_round_trips(Value::String(s.to_string()));

        let map = Value::Object(vec![(s.into(), Value::String(s.to_string()))]);
        assert_eq!(map.to_yaml_string().unwrap(), format!("'{s}': '{s}'\n"));
        assert_round_trips(map);
    }

    for s in [
        "yy",
        "1.2.3",
        "v1_000",
        "0b12",
        "0xG",
        "1:60",
        "2001-01",
        "2001-01-01x",
        "<",
        "==",
        "<<<",
        "1_000a",
        "_1",
        "2001-12-14 21:59",
        "a=b",
        "e3",
        ".e3",
        "0b",
        "0x",
    ] {
        assert!(!crate::quoting::is_yaml_1_1_hazard(s), "{s:?} is no hazard");
        assert_eq!(
            Value::String(s.to_string()).to_yaml_string().unwrap(),
            format!("{s}\n")
        );
    }
}

#[test]
fn b6_floats_are_short_and_exact() {
    for (f, text) in [
        (1e300, "1.0e+300"),
        (5e-324, "5.0e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
        (f64::MIN_POSITIVE, "2.2250738585072014e-308"),
        (-1.5e-7, "-1.5e-7"),
        (1e16, "1.0e+16"),
        (1e15, "1000000000000000.0"),
        (123456789.125, "123456789.125"),
        (1e-5, "0.00001"),
        (9.9e-6, "9.9e-6"),
        (0.1, "0.1"),
        (3.0, "3.0"),
        (0.0, "0.0"),
        (-0.0, "-0.0"),
        (f64::INFINITY, ".inf"),
        (f64::NEG_INFINITY, "-.inf"),
    ] {
        let out = Value::Float(f).to_yaml_string().unwrap();
        assert_eq!(out, format!("{text}\n"), "{f:e}");
        let [Value::Float(back)] = value(&out)[..] else {
            panic!("{out:?} does not read back as a float");
        };
        assert_eq!(back.to_bits(), f.to_bits(), "{out:?} read back as {back:e}");
    }
    assert_eq!(Value::Float(f64::NAN).to_yaml_string().unwrap(), ".nan\n");
    assert!(matches!(value(".nan\n")[..], [Value::Float(f)] if f.is_nan()));
}

#[test]
fn block_scalar_output_for_multi_line_strings() {
    let s = |t: &str| Value::String(t.to_string());
    let text = |t: &str| s(t).to_yaml_string().unwrap();

    assert_eq!(text("a\nb"), "|-\n  a\n  b\n");
    assert_eq!(text("a\nb\n"), "|\n  a\n  b\n");
    assert_eq!(text("a\nb\n\n\n"), "|+\n  a\n  b\n\n\n");
    assert_eq!(text("a\n"), "|\n  a\n");

    assert_eq!(text("\na\n\nb\tc: d # e\n"), "|\n\n  a\n\n  b\tc: d # e\n");
    assert_eq!(text("---\n...\n"), "|\n  ---\n  ...\n");

    assert_eq!(text("a \nb"), "\"a \\nb\"\n");
    assert_eq!(text("a\t\nb"), "\"a\\t\\nb\"\n");
    assert_eq!(text("\ta\nb"), "\"\\ta\\nb\"\n");
    assert_eq!(text("a\r\nb"), "\"a\\r\\nb\"\n");
    assert_eq!(text("a\n\u{1}b"), "\"a\\n\\x01b\"\n");
    assert_eq!(text("a\n\u{FEFF}b"), "\"a\\n\\uFEFFb\"\n");
    assert_eq!(text("a\n \nb"), "\"a\\n \\nb\"\n");
    assert_eq!(text("\n"), "\"\\n\"\n");
    assert_eq!(text("\n\n"), "\"\\n\\n\"\n");

    assert_eq!(text(" a\nb"), "\" a\\nb\"\n");
    assert_eq!(
        Value::Object(vec![("k".into(), s(" a\nb\n"))])
            .to_yaml_string()
            .unwrap(),
        "k: |2\n   a\n  b\n"
    );
    assert_eq!(
        Value::Array(vec![s("\n  a\nb")]).to_yaml_string().unwrap(),
        "- |2-\n\n    a\n  b\n"
    );

    let nested = Value::Object(vec![
        ("script".into(), s("set -e\nmake\n")),
        (
            "steps".into(),
            Value::Array(vec![
                s("one\ntwo"),
                Value::Object(vec![
                    ("run".into(), s("x\n\n  y\n\n")),
                    ("name".into(), s("build")),
                ]),
            ]),
        ),
        ("multi\nkey".into(), s("v")),
    ]);
    assert_eq!(
        nested.to_yaml_string().unwrap(),
        "script: |\n  set -e\n  make\nsteps:\n  - |-\n    one\n    two\n  \
         - run: |+\n      x\n\n        y\n\n    name: build\n\"multi\\nkey\": v\n"
    );
    assert_round_trips(nested);

    let samples = [
        "a\nb",
        "a\nb\n",
        "a\nb\n\n",
        "a\n\n\n\n",
        "\na",
        "\n\na\n",
        " a\nb",
        "a\n b\n",
        "  a\n b\nc\n\n",
        "\n  a\n",
        "a\n\n\nb",
        "# a\n- b\nc: d\n",
        "---\n",
        "a\n...\n",
        "a\tb\nc",
        "'\n\"",
        "a \nb",
        "a\n\tb",
        "\n",
        "\n\n",
        " \n",
        "\n ",
        "a\r\nb",
        "a\n\u{85}b",
        "|\n>",
        "a:\n  - b\n",
    ];
    for t in samples {
        assert_round_trips(s(t));
        assert_round_trips(Value::Object(vec![("k".into(), s(t)), ("z".into(), s(t))]));
        assert_round_trips(Value::Array(vec![s(t), s(t)]));
        assert_round_trips(Value::Array(vec![
            Value::Object(vec![
                ("k".into(), s(t)),
                ("l".into(), Value::Array(vec![s(t)])),
            ]),
            Value::Integer(1),
        ]));
        assert_round_trips(Value::Object(vec![(
            "o".into(),
            Value::Object(vec![(
                "i".into(),
                Value::Array(vec![Value::Array(vec![s(t)])]),
            )]),
        )]));
    }
}

#[test]
fn block_scalar_indentation_indicator_in_a_nested_collection() {
    let x_y = Value::String(" x\ny\n".to_string());
    let map = |k: &str, v: Value| Value::Object(vec![(k.into(), v)]);
    assert_eq!(
        value("k:\n  j: |2\n     x\n    y\n"),
        vec![map("k", map("j", x_y.clone()))]
    );
    assert_eq!(
        value("k:\n  - |2\n     x\n    y\n"),
        vec![map("k", Value::Array(vec![x_y.clone()]))]
    );
    assert_eq!(
        value("-\n  - |2\n     x\n    y\n"),
        vec![Value::Array(vec![Value::Array(vec![x_y.clone()])])]
    );

    assert_eq!(
        value("- - - |2\n       x\n      y\n"),
        vec![Value::Array(vec![Value::Array(vec![Value::Array(vec![
            x_y.clone()
        ])])])]
    );

    assert_eq!(
        value("- |\n  a\n- k: |2\n     x\n    y\n"),
        vec![Value::Array(vec![
            Value::String("a\n".to_string()),
            map("k", x_y)
        ])]
    );
}

#[test]
fn inserted_multi_line_strings_keep_their_value() {
    for text in ["a\nb", "a\nb\n", "a\nb\n\n", " a\n\nb\n"] {
        let new = Value::String(text.to_string());
        for src in [
            "k:\n  a: 1\n  b: 2\nz: 3\n",
            "- a: 1\n  b: 2\n- c\n",
            "a: 1\n",
        ] {
            let mut tree = crate::parse(src).unwrap();
            let map = tree
                .root()
                .descendants()
                .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
                .last()
                .unwrap();
            insert_member(
                &mut tree,
                &map,
                1,
                "new",
                &new,
                &crate::LayoutOptions::default(),
            )
            .unwrap();
            let out = tree.emit();
            let found = find_value(&value(&out), "new");
            assert_eq!(found, Some(new.clone()), "{src:?} became {out:?}");
        }
        for src in ["k:\n  - a\n  - b\nz: 3\n", "- - a\n  - b\n- c\n", "- a\n"] {
            let mut tree = crate::parse(src).unwrap();
            let seq = tree
                .root()
                .descendants()
                .filter(|n| n.kind() == SyntaxKind::BLOCK_SEQUENCE)
                .last()
                .unwrap();
            insert_element(&mut tree, &seq, 1, &new, &crate::LayoutOptions::default()).unwrap();
            let out = tree.emit();
            assert!(contains_value(&value(&out), &new), "{src:?} became {out:?}");
        }
    }
}

fn find_value(docs: &[Value], key: &str) -> Option<Value> {
    docs.iter().find_map(|doc| match doc {
        Value::Object(pairs) => pairs
            .iter()
            .find(|(k, _)| *k == Value::from(key))
            .map(|(_, v)| v.clone())
            .or_else(|| {
                pairs
                    .iter()
                    .find_map(|(_, v)| find_value(std::slice::from_ref(v), key))
            }),
        Value::Array(items) => find_value(items, key),
        _ => None,
    })
}

fn contains_value(docs: &[Value], needle: &Value) -> bool {
    docs.iter().any(|doc| {
        doc == needle
            || match doc {
                Value::Object(pairs) => pairs
                    .iter()
                    .any(|(_, v)| contains_value(std::slice::from_ref(v), needle)),
                Value::Array(items) => contains_value(items, needle),
                _ => false,
            }
    })
}

#[test]
fn p1_empty_key_after_the_first_entry() {
    assert_means("key: value\n: empty key\n", "key: value\n~: empty key\n");
    assert_means("- :\n", "- {~: null}\n");
    assert_means("[ : empty key ]\n", "[{~: empty key}]\n");
}

#[test]
fn p2_explicit_key_in_compact_position() {
    assert_means("- ? earth\n  : blue\n", "- earth: blue\n");
    crate::parse("? - a\n: b\n").expect("block sequence as explicit key");
    crate::parse("?\n- a\n:\n- c\n").expect("zero-indented sequence as explicit key");
}

#[test]
fn p5_properties_on_first_key_of_compact_mapping() {
    assert_means("- &a k: v\n  b: 1\n", "- k: v\n  b: 1\n");

    assert_means("- !t k: v\n  b: 1\n", "- ? !t k\n  : v\n  b: 1\n");
    assert_means("- !!str k: v\n  b: 1\n", "- k: v\n  b: 1\n");
}

#[test]
fn p11_invalid_escape_is_a_parse_error() {
    for source in [
        "\"\\.\"\n",
        "a: \"quoted \\' scalar\"\n",
        "a: \"\\x\"\n",
        "a: \"\\q\"\n",
    ] {
        assert!(
            crate::parse(source).is_err(),
            "{source:?} must be rejected by the parser"
        );
    }
}

#[test]
fn p13_duplicate_node_properties() {
    assert!(crate::parse("&a &b x\n").is_err());
    assert!(crate::parse("!t !u x\n").is_err());
}

#[test]
fn v1_keep_chomped_whitespace_only_body_at_eof() {
    assert_eq!(
        value("- |+\n   "),
        vec![Value::Array(vec![Value::String("\n".to_string())])]
    );
}

const R1_CHILD: &str = "YAMLITO_R1_CHILD";

#[test]
fn r1_child() {
    let Some(shape) = std::env::var_os(R1_CHILD) else {
        return;
    };
    let depth = 100_000;
    let source = match shape.to_str().unwrap() {
        "flow" => format!("{}{}\n", "[".repeat(depth), "]".repeat(depth)),
        "sequence" => format!("{}a\n", "- ".repeat(depth)),
        other => panic!("unknown shape {other}"),
    };

    let _ = crate::parse(&source);
}

#[test]
fn r1_deep_nesting_is_an_error_not_an_abort() {
    for shape in ["flow", "sequence"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::regressions::r1_child",
                "--test-threads=1",
            ])
            .env(R1_CHILD, shape)
            .output()
            .expect("spawn test binary");
        let status = output.status;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            status.success(),
            "parsing 100,000 nested {shape} levels killed the process ({status})\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            stdout.contains("1 passed"),
            "the r1_child test did not run for {shape}: expected \"1 passed\" in stdout, got:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}

#[test]
fn v5_explicit_key_of_properties_alone_is_the_empty_key() {
    let null_key = |v: Value| vec![Value::Object(vec![(Value::Null, v)])];
    assert_eq!(value("? &a\n"), null_key(Value::Null));
    assert_eq!(value("? &a\n: 1\n"), null_key(Value::Integer(1)));

    assert_eq!(
        value("? !t\n: [x]\n"),
        vec![Value::Object(vec![(
            Value::Tagged("!t".into(), Box::new(Value::Null)),
            Value::Array(vec!["x".into()])
        )])]
    );
    assert_eq!(
        value("? !!str\n: 1\n"),
        vec![Value::Object(vec![("".into(), Value::Integer(1))])]
    );
    assert_eq!(value("? !!null\n: 1\n"), null_key(Value::Integer(1)));
    assert_eq!(
        value("a: 1\n? &b\n"),
        vec![Value::Object(vec![
            ("a".into(), Value::Integer(1)),
            (Value::Null, Value::Null)
        ])]
    );

    let tree = crate::parse("? &a\n? &b\n").unwrap();
    let options = crate::DecodeOptions {
        duplicate_keys: crate::DuplicateKeys::Error,
        ..crate::DecodeOptions::default()
    };
    let err = Value::from_stream_with(&tree, &options).unwrap_err();
    assert_eq!(
        err.to_string(),
        "duplicate key null (first at byte 4) at byte 9"
    );
}

#[test]
fn v5_len_pairs_and_keys_agree() {
    use crate::ast::Node;

    let mut report = crate::tests::common::Report::default();
    let mut check = |tree: &SyntaxTree, what: &str, source: &str| {
        for node in tree.root().descendants() {
            let Some(node) = Node::cast(node) else {
                continue;
            };
            let Some(map) = node.as_mapping() else {
                continue;
            };
            report.checked();
            let entries = node
                .syntax()
                .children()
                .filter(|n| {
                    matches!(
                        n.kind(),
                        SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY
                    )
                })
                .count();
            let (len, pairs) = (map.len(), map.pairs().count());
            if (len, pairs) != (entries, entries) {
                report.fail(
                    format!("{what}: len and pairs disagree"),
                    format!("{source:?}: {entries} entries, len {len}, {pairs} pairs"),
                );
            }
        }
    };
    for source in crate::tests::common::corpus() {
        if let Ok(tree) = crate::parse(&source) {
            check(&tree, "valid", &source);
        }
        for (end, _) in source.char_indices().skip(1) {
            let cut = &source[..end];
            let (tree, errors) = crate::parse_recover(cut);
            if !errors.is_empty() {
                check(&tree, "recovered", cut);
            }
        }
    }
    report.finish();
}

#[test]
fn v3_tags_are_applied_at_decode() {
    assert_eq!(value("!!int \"3\"\n"), [Value::Integer(3)]);
    assert_eq!(value("!!float 3\n"), [Value::Float(3.0)]);
    assert_eq!(value("!!str 3\n"), [Value::String("3".into())]);
    assert_eq!(value("!!null ''\n"), [Value::Null]);
    assert_eq!(
        value("!Ref x\n"),
        [Value::Tagged("!Ref".into(), Box::new("x".into()))]
    );
    let tree = crate::parse("n: !!int abc\n").unwrap();
    let err = Value::from_tree(&tree).unwrap_err();
    assert_eq!(err.line_col("n: !!int abc\n"), (1, 3));
}

#[test]
fn v3_a_tag_that_does_not_fit_parses_is_readable_and_survives_edits() {
    use crate::ast::{Node, Stream, Tag};

    let source =
        "a: !!map\n  - 1\n  - 2\nb: !!int abc\nc: !e!undefined x\nd: &x\n  !!seq\n  k: v\n";
    let mut tree = crate::parse(source).expect("a tag is not judged by the parser");
    assert_eq!(tree.emit(), source);
    assert!(Value::from_stream(&tree).is_err());

    fn root(tree: &SyntaxTree) -> Node {
        let stream = Stream::cast(tree.root().clone()).unwrap();
        stream.documents().next().unwrap().root_node().unwrap()
    }
    fn value_of(tree: &SyntaxTree, key: &str) -> Node {
        let root = root(tree);
        let (_, value) = root
            .as_mapping()
            .unwrap()
            .pairs()
            .find(|(k, _)| match k {
                Some(Node::Scalar(s)) => crate::quoting::decoded_text(s).as_deref() == Ok(key),
                _ => false,
            })
            .unwrap();
        value.unwrap()
    }
    let tags = |tree: &SyntaxTree| -> Vec<String> {
        ["a", "b", "c", "d"]
            .iter()
            .map(|key| value_of(tree, key).tag().unwrap().text().to_string())
            .collect()
    };
    assert_eq!(tags(&tree), ["!!map", "!!int", "!e!undefined", "!!seq"]);

    let a = value_of(&tree, "a");
    assert!(matches!(a, Node::BlockSequence(_)));
    let properties = a.properties().unwrap();
    assert_eq!(properties.tag().unwrap().text(), "!!map");
    assert_eq!(properties.tag_value(), Some(Tag::Secondary("map".into())));
    assert_eq!(
        value_of(&tree, "c").tag_value(),
        Some(Tag::Handle {
            handle: "e".into(),
            suffix: "undefined".into()
        })
    );

    let d = value_of(&tree, "d");
    assert!(d.properties().unwrap().anchor().is_none());
    assert_eq!(d.anchor().unwrap().name(), "x");
    assert_eq!(d.tag_value(), Some(Tag::Secondary("seq".into())));

    push_element(
        &mut tree,
        a.syntax(),
        &Value::Integer(3),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let live = root(&tree);
    push_member(
        &mut tree,
        live.syntax(),
        "e",
        &Value::Null,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let live = root(&tree);
    insert_member(
        &mut tree,
        live.syntax(),
        0,
        "first",
        &Value::Integer(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let d = value_of(&tree, "d");
    remove_member(&mut tree, d.syntax(), 0).unwrap();
    assert_eq!(
        tree.emit(),
        "first: 0\na: !!map\n  - 1\n  - 2\n  - 3\nb: !!int abc\nc: !e!undefined x\nd: &x\n  !!seq {}\ne: null\n"
    );
    assert_eq!(tags(&tree), ["!!map", "!!int", "!e!undefined", "!!seq"]);

    let live = root(&tree);
    remove_member(&mut tree, live.syntax(), 2).unwrap();
    assert_eq!(tags_of(&tree), ["!!map", "!e!undefined", "!!seq"]);
    let live = root(&tree);
    let mistagged = Value::Tagged(
        "tag:yaml.org,2002:int".into(),
        Box::new(Value::String("abc".into())),
    );
    push_member(
        &mut tree,
        live.syntax(),
        "f",
        &mistagged,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let live = root(&tree);
    let custom = Value::Tagged("!Ref".into(), Box::new(Value::Array(vec!["x".into()])));
    push_member(
        &mut tree,
        live.syntax(),
        custom.clone(),
        &custom,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert!(
        tree.emit()
            .ends_with("e: null\nf: !!int abc\n? !Ref [x]\n: !Ref\n  - x\n"),
        "{}",
        tree.emit()
    );

    fn tags_of(tree: &SyntaxTree) -> Vec<String> {
        tree.root()
            .descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::TAG)
            .map(|t| t.text().to_string())
            .collect()
    }
}

#[test]
fn indented_root_collection_after_a_marker() {
    assert_means("---\n - a\n - b\n", "[a, b]\n");
    assert_means("---\n  a: 1\n  b: 2\n", "{a: 1, b: 2}\n");
    assert_means("x\n---\n  a: 1\n  b: 2\n", "--- x\n--- {a: 1, b: 2}\n");
}

#[track_caller]
fn rejected(source: &str, at: &str, from: usize, needle: &str) {
    let offset = from
        + source[from..]
            .find(at)
            .expect("the fragment is in the source");
    let err = match crate::parse(source) {
        Err(err) => err,
        Ok(_) => panic!("{source:?} must be rejected"),
    };
    assert_eq!(
        usize::from(err.offset),
        offset,
        "{source:?}: {}",
        err.message
    );
    assert!(
        err.message.contains(needle),
        "{source:?}: the message must mention {needle:?}: {}",
        err.message
    );
    let (tree, errors) = crate::parse_recover(source);
    assert_eq!(errors.first(), Some(&err), "{source:?}");
    assert_eq!(tree.emit(), source);
}

#[test]
fn o8_document_markers() {
    rejected("key: value\n... invalid\n", "invalid", 0, "after the '...'");
    rejected("---\n\"\n---\n\"\n", "---", 4, "quoted scalar");
    rejected("---\n'\n...\n'\n", "...", 0, "quoted scalar");
    rejected("--- \"a\n... x\nb\"\n", "...", 0, "quoted scalar");
    rejected("[\n--- ,\n...\n]\n", "---", 0, "flow collection");
    rejected("{a:\n...\n}\n", "...", 0, "flow collection");
    rejected("--- &anchor a: b\n", "a:", 0, "'---' marker");
    rejected("--- - a\n", "- a", 0, "'---' marker");

    assert_means("a\n... # c\nb\n", "--- a\n--- b\n");
    assert_means("\"a\n---x\n ...\"\n", "'a ---x ...'\n");
    assert_means(
        "--- |\n  x\n--- [a]\n--- &a\nb: c\n",
        "--- \"x\\n\"\n--- [a]\n--- {b: c}\n",
    );
}

#[test]
fn o8_flow_collections() {
    rejected("[ , a, b ]\n", ",", 0, "empty entry");
    rejected("[a, b, , ]\n", ",", 6, "empty entry");
    rejected("{a: 1, , b: 2}\n", ",", 6, "empty entry");
    rejected("[ a, b,#c\n]\n", "#c", 0, "white space before its '#'");
    rejected("flow: [a,\nb,\nc]\n", "b,", 0, "indented past column 0");
    rejected("k: {\nk\n:\nv\n}\n", "k\n:", 3, "indented past column 0");
    rejected("- a: [x,\n  y]\n", "y]", 0, "indented past column 2");
    rejected("- [\n\tfoo,\n foo\n ]\n", "\t", 0, "tab");
    rejected("[- a]\n", "- a", 0, "expected flow sequence entry");

    rejected("[-]\n", "-", 0, "expected flow sequence entry");
    rejected("- [-, -]\n", "-", 2, "expected flow sequence entry");
    assert_means("[-a, a-]\n", "['-a', 'a-']\n");
    assert_means("[a, b,]\n", "[a, b]\n");
    assert_means("flow: [a,\n b,\n c]\n", "{flow: [a, b, c]}\n");
    assert_means("k: [\n  a\n]\n", "{k: [a]}\n");
    assert_means("k: [a,\n# at column 0\n\n  b]\n", "{k: [a, b]}\n");
    assert_means("k: [ \ta,\n \tb]\n", "{k: [a, b]}\n");
    assert_means("[\n\tfoo]\n", "[foo]\n");
    rejected("  k: [\n    a\n]\n", "]", 0, "indented past column 2");
}

#[test]
fn o8_o9_multi_line_implicit_keys() {
    rejected("\"c\n d\": 1\n", "\"c", 0, "on one line");
    rejected("a: 1\n'c\n d': 1\n", "'c", 0, "on one line");
    rejected("- - \"bar\nbar\": x\n", "\"bar", 0, "on one line");
    rejected("[ key\n  : value ]\n", "key", 0, "on one line with its ':'");
    rejected(
        "[ \"key\"\n  :value ]\n",
        "\"key",
        0,
        "on one line with its ':'",
    );
    rejected("[a\nb: c]\n", "a", 0, "on one line with its ':'");

    assert_means("? \"c\n d\"\n: 1\n", "{c d: 1}\n");
    assert_means("[? a\n b : c]\n", "[{a b: c}]\n");
    assert_means("{a\nb: c}\n", "{a b: c}\n");
    assert_means("{ key\n  : value }\n", "{key: value}\n");
    assert_means("[a\nb]\n", "[a b]\n");
}

#[test]
fn o9_implicit_key_length() {
    let long = "k".repeat(1025);
    let fits = "k".repeat(1024);
    assert_eq!(value(&format!("{fits}: v\n")).len(), 1);
    rejected(&format!("{long}: v\n"), "k", 0, "at most 1024 characters");
    rejected(
        &format!("a: 1\n\"{fits}\": v\n"),
        "\"",
        0,
        "at most 1024 characters",
    );
    rejected(&format!("[{long}: v]\n"), "k", 0, "at most 1024 characters");

    assert_eq!(value(&format!("{}: v\n", "é".repeat(1024))).len(), 1);

    assert_eq!(value(&format!("{{{long}: v}}\n")).len(), 1);
    assert_eq!(value(&format!("? {long}\n: v\n")).len(), 1);
    let map = Value::Object(vec![(Value::String(long.clone()), "v".into())]);
    let text = map.to_yaml_string().unwrap();
    assert!(text.starts_with("? "), "{text:?}");
    assert_eq!(value(&text), [map]);
}

#[test]
fn o8_quoted_continuation_lines() {
    rejected("quoted: \"a\nb\nc\"\n", "b", 9, "indented past column 0");
    rejected("foo: \"bar\n\tbaz\"\n", "\t", 0, "tab");
    rejected("- 'a\nb'\n", "b", 0, "indented past column 0");
    assert_means("quoted: \"a\n b\n c\"\n", "{quoted: a b c}\n");
    assert_means("foo: \"bar\n \tbaz\"\n", "{foo: bar baz}\n");
    assert_means("foo: \"bar\n\n baz\"\n", "{foo: \"bar\\nbaz\"}\n");
    assert_means("\"a\nb\"\n", "a b\n");
}

#[test]
fn o8_block_scalars() {
    rejected(
        "block scalar: >\n \n  \n   \n invalid\n",
        "  \n",
        22,
        "more spaces",
    );
    rejected("k: |\n     \n  more\n", "   \n", 7, "more spaces");
    rejected(
        "block: ># comment\n  scalar\n",
        "#",
        0,
        "white space before its '#'",
    );
    rejected("k: |\n  a\n\t\nnext: 1\n", "\t", 0, "tab");

    assert_means("k: |2\n     \n  a\n", "{k: \"   \\na\\n\"}\n");
    assert_means("k: |\n  \n  a\n", "{k: \"\\na\\n\"}\n");
    assert_means("k: > # c\n  a\n", "{k: \"a\\n\"}\n");
    assert_means("k: |\n  a\n\t\n", "{k: \"a\\n\"}\n");
}

#[test]
fn o8_reserved_indicators_and_properties_before_a_question_mark() {
    rejected("a: @b\n", "@", 0, "cannot start with '@'");
    rejected("- `x\n", "`", 0, "cannot start with '`'");
    rejected("[@b]\n", "@", 0, "cannot start with '@'");
    rejected("@k: v\n", "@", 0, "mapping key cannot start with '@'");
    rejected("&a ? k\n: v\n", "?", 0, "after an anchor or tag");
    rejected("- &a ? k\n  : v\n", "?", 0, "after an anchor or tag");
    assert_means("a@b: c@d\n", "{\"a@b\": \"c@d\"}\n");
    assert_means("&a\n? k\n: v\n", "{k: v}\n");
}
