type Op<'a> = &'a dyn Fn(&mut crate::SyntaxTree) -> Result<(), edit::EditError>;

use crate::{Seg, Value, edit};

fn tree(s: &str) -> crate::SyntaxTree {
    crate::parse(s).unwrap()
}

#[test]
fn set_text_over_anchored_scalar() {
    let mut t = tree("a: &x 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "2",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: &x 2\n");
}

#[test]
fn set_text_over_tagged_scalar() {
    let mut t = tree("a: !foo 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "2",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: !foo 2\n");
}

#[test]
fn set_text_over_anchored_and_tagged_scalar() {
    let mut t = tree("a: &x !foo 1\nb: 0\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "'two'",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: &x !foo 'two'\nb: 0\n");
}

#[test]
fn set_text_with_own_properties_over_anchored_scalar() {
    let mut t = tree("a: &x 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "&y !bar 2",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: &y !bar 2\n");
}

#[test]
fn set_text_over_binary_tag() {
    let mut t = tree("a: !!binary |\n  R0lGOD\nb: 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "x",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: !!binary x\nb: 1\n");
}

#[test]
fn set_block_scalar_over_commented_value() {
    let mut t = tree("a: 10 # c\nb: 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "|\n  line one\n  line two\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: | # c\n  line one\n  line two\nb: 1\n");
}

#[test]
fn set_block_scalar_over_commented_sequence_item() {
    let mut t = tree("- 10 # c\n");
    edit::set(
        &mut t,
        &[Seg::Index(0)],
        "|\n  x\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "- | # c\n  x\n");
}

#[test]
fn set_block_scalar_over_nested_commented_value() {
    let mut t = tree("file:\n  logSize: 10 # Max\n");
    edit::set(
        &mut t,
        &[Seg::key("file"), Seg::key("logSize")],
        ">\n  a\n  b\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "file:\n  logSize: > # Max\n    a\n    b\n");
}

fn both_find(t: &crate::SyntaxTree, path: &[Seg<'_>]) -> (Result<bool, ()>, Result<bool, ()>) {
    let by_value = Value::from_tree(t)
        .unwrap()
        .get_path(path)
        .map(|v| v.is_some())
        .map_err(|_| ());
    let by_tree = crate::ast::get(t, path)
        .map(|n| n.is_some())
        .map_err(|_| ());
    (by_tree, by_value)
}

#[test]
fn tree_and_value_paths_agree_on_non_string_keys() {
    let t = tree("1: x\ntrue: y\n'1': z\n");
    for k in ["1", "true"] {
        let (tree_path, value_path) = both_find(&t, &[Seg::key(k)]);
        assert_eq!(tree_path, value_path, "key {k}");
    }

    let node = crate::ast::get(&t, &[Seg::key("1")]).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "z");
}

#[test]
fn insert_member_after_integer_key_is_addressable() {
    let mut t = tree("1: x\n");
    edit::insert_member(
        &mut t,
        &[],
        "1",
        "y",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "1: x\n'1': y\n");
    assert_eq!(both_find(&t, &[Seg::key("1")]), (Ok(true), Ok(true)));
    edit::set(
        &mut t,
        &[Seg::key("1")],
        "w",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "1: x\n'1': w\n");
    assert!(Value::from_tree(&t).is_ok());

    let err = edit::insert_member(
        &mut t,
        &[],
        "1",
        "q",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, crate::edit::EditError::KeyExists(_)),
        "{err:?}"
    );
}

#[test]
fn alias_key_is_the_string_it_names() {
    let mut t = tree("a: &x k\nb:\n  *x : v\n");
    let p = [Seg::key("b"), Seg::key("k")];
    assert_eq!(both_find(&t, &p), (Ok(true), Ok(true)));
    edit::set(&mut t, &p, "42", &crate::LayoutOptions::default()).unwrap();
    assert_eq!(t.emit(), "a: &x k\nb:\n  *x : 42\n");
    assert!(Value::from_tree(&t).is_ok());
}

#[test]
fn explicit_str_tag_key_is_found_and_not_duplicated() {
    let mut t = tree("- !!str : b\n  c: d\n");
    let p = [Seg::Index(0), Seg::key("")];
    assert_eq!(both_find(&t, &p), (Ok(true), Ok(true)));
    edit::set(&mut t, &p, "42", &crate::LayoutOptions::default()).unwrap();
    assert_eq!(t.emit(), "- !!str : 42\n  c: d\n");
    assert!(Value::from_tree(&t).is_ok());
}

#[test]
fn edit_unrelated_part_of_broken_document() {
    let (mut t, errors) = crate::parse_recover("a: 1\nb: \"\\q\"\nc: 2\n");
    assert!(!errors.is_empty());
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "5",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 5\nb: \"\\q\"\nc: 2\n");
    edit::remove(&mut t, &[Seg::key("c")]).unwrap();
    assert_eq!(t.emit(), "a: 5\nb: \"\\q\"\n");
}

#[test]
fn edit_may_not_add_errors_to_broken_document() {
    let (mut t, _) = crate::parse_recover("a: 1\nb: \"\\q\"\n");
    let err = edit::set(
        &mut t,
        &[Seg::key("a")],
        "[",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, edit::EditError::InvalidInput(_)),
        "the bad fragment is refused before it reaches the commit gate: {err:?}"
    );
    assert!(err.to_string().contains("expected ']'"), "{err}");
    assert_eq!(t.emit(), "a: 1\nb: \"\\q\"\n");
}

#[test]
fn broken_document_edit_may_not_drop_data() {
    let (mut t, _) = crate::parse_recover("a: 1\nb: [1, 2\nc: 2\n");
    let before = t.emit();
    let err = edit::set(
        &mut t,
        &[Seg::key("b")],
        "5",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, crate::edit::EditError::Unrepresentable(_)),
        "{err:?}"
    );
    assert_eq!(t.emit(), before);

    edit::set(
        &mut t,
        &[Seg::key("a")],
        "7",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 7\nb: [1, 2\nc: 2\n");
}

#[test]
fn broken_document_structural_edits() {
    let src = "a: 1\nb: \"\\q\"\nc: 2\n";
    let (mut t, errors) = crate::parse_recover(src);
    edit::insert_member(
        &mut t,
        &[],
        "d",
        "4",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::move_member(&mut t, &[Seg::key("c")], 0).unwrap();
    edit::remove(&mut t, &[Seg::key("a")]).unwrap();
    assert_eq!(t.emit(), "c: 2\nb: \"\\q\"\nd: 4\n");

    assert_eq!(crate::parse_recover(&t.emit()).1.len(), errors.len());

    edit::remove(&mut t, &[Seg::key("b")]).unwrap();
    assert!(crate::parse(&t.emit()).is_ok());
}

#[test]
fn from_node_and_from_node_with() {
    use crate::value::DecodeOptions;
    let t = tree("a: 0x10\n");
    let node = crate::ast::get(&t, &[Seg::key("a")]).unwrap().unwrap();
    assert_eq!(Value::from_node(&node).unwrap(), Value::Integer(16.into()));
    assert_eq!(
        Value::from_node_with(&node, &DecodeOptions::default()).unwrap(),
        Value::from_node(&node).unwrap()
    );
}

#[test]
fn edits_on_broken_corpus_prefixes_never_add_errors() {
    let errors = |text: &str| crate::parse_recover(text).1.len();
    let (mut tried, mut applied_on_broken) = (0, 0);
    for source in crate::tests::common::corpus().iter().take(60) {
        let step = (source.len() / 12).max(1);
        for end in (0..=source.len()).step_by(step) {
            if !source.is_char_boundary(end) {
                continue;
            }
            let text = &source[..end];
            let (tree, errs) = crate::parse_recover(text);
            let keys: Vec<String> = match Value::from_tree(&tree).ok().as_ref().map(|v| v.pairs()) {
                Some(pairs) => pairs
                    .iter()
                    .filter_map(|(k, _)| k.as_str().map(str::to_string))
                    .take(2)
                    .collect(),
                None => Vec::new(),
            };
            for key in &keys {
                let ops: [Op; 3] = [
                    &|t| edit::set(t, &[Seg::key(key)], "7", &crate::LayoutOptions::default()),
                    &|t| edit::remove(t, &[Seg::key(key)]),
                    &|t| {
                        edit::insert_member(
                            t,
                            &[],
                            "zz_new_key",
                            "1",
                            None,
                            &crate::LayoutOptions::default(),
                        )
                    },
                ];
                for op in ops {
                    tried += 1;
                    let mut t = tree.clone();
                    let before = t.emit();
                    match op(&mut t) {
                        Ok(()) => {
                            assert!(
                                errors(&t.emit()) <= errs.len(),
                                "{text:?} -> {:?}",
                                t.emit()
                            );
                            applied_on_broken += usize::from(!errs.is_empty());
                        }
                        Err(_) => assert_eq!(t.emit(), before),
                    }
                }
            }
        }
    }
    assert!(tried > 100, "{tried}");
    assert!(applied_on_broken > 10, "{applied_on_broken}");
}

#[test]
fn documents_of_a_tree() {
    assert_eq!(crate::ast::documents(&tree("a: 1\n---\nb: 2\n")).count(), 2);
    assert_eq!(
        crate::ast::documents(&tree("# only a comment\n")).count(),
        0
    );
}

#[test]
fn block_text_is_indented_by_the_document_not_twice() {
    let mut t = tree("a: 10\nb:\n  c: 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "|\n  x\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("b"), Seg::key("c")],
        "|\n    y\n    z\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: |\n  x\nb:\n  c: |\n    y\n    z\n");
}

#[test]
fn block_text_in_flow_context_is_refused_with_the_reason() {
    let mut t = tree("a: [1, 2]\n");
    let err = edit::set(
        &mut t,
        &[Seg::key("a"), Seg::Index(0)],
        "|\n  x\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("flow collection"), "{err}");
    assert_eq!(t.emit(), "a: [1, 2]\n");
}
