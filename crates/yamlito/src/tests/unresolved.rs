use crate::ast::{AstNode, BlockMappingEntry, Node, Stream};
use crate::edit::ValuePlacement;
use crate::edit::node::{insert_member, push_element, remove_member, rename_key, replace_value};
use crate::edit::node::{move_entry_to, set_value_placement};
use crate::value::document_shapes;
use crate::{
    DecodeOptions, SyntaxNode, SyntaxTree, UnknownTags, Value, ValueErrorKind, fixers, parse,
};

const UNRESOLVED: &[(&str, &str)] = &[
    ("a: *nope\nb: 1 \n", "alias *nope has no anchor &nope"),
    ("a: &x\n  k: *x\nb: 1 \n", "recursive alias"),
    ("a: *x\nb: &x 1 \n", "alias *x has no anchor &x"),
];

fn root_map(tree: &SyntaxTree) -> SyntaxNode {
    Stream::cast(tree.root().clone())
        .and_then(|s| s.documents().next())
        .and_then(|d| d.root_node())
        .expect("a root node")
        .syntax()
        .clone()
}

fn value_of(map: &SyntaxNode, key: &str) -> SyntaxNode {
    let node = Node::cast(map.clone()).expect("a node");
    let found = node
        .as_mapping()
        .expect("a mapping")
        .pairs()
        .find(|(k, _)| match k {
            Some(Node::Scalar(s)) => crate::quoting::decoded_text(s).as_deref() == Ok(key),
            _ => false,
        })
        .expect("the key is there");
    found.1.expect("a value").syntax().clone()
}

#[test]
fn every_kind_of_write_works_on_an_unresolved_document() {
    for (source, problem) in UNRESOLVED {
        let tree = || parse(source).expect("parses");
        let err = Value::from_tree(&tree()).unwrap_err();
        assert!(err.to_string().contains(problem), "{source:?}: {err}");
        document_shapes(&tree()).expect("has a shape");

        let mut t = tree();
        let map = root_map(&t);
        insert_member(
            &mut t,
            &map,
            0,
            "new",
            &Value::Integer(7),
            &crate::LayoutOptions::default(),
        )
        .expect("insert");
        assert_eq!(t.emit(), format!("new: 7\n{source}"));

        let mut t = tree();
        let map = root_map(&t);
        remove_member(&mut t, &map, 1).expect("remove");

        let mut t = tree();
        let b = value_of(&root_map(&t), "b");
        replace_value(
            &mut t,
            &b,
            &Value::Array(vec![Value::Integer(1)]),
            &crate::LayoutOptions::default(),
        )
        .expect("replace");

        let mut t = tree();
        let map = root_map(&t);
        rename_key(&mut t, &map, &"b".into(), "renamed").expect("rename");

        let mut t = tree();
        let entry = root_map(&t)
            .children()
            .find_map(BlockMappingEntry::cast)
            .expect("an entry");
        entry
            .set_leading_comment(&mut t, "about a")
            .expect("comment write");
        assert_eq!(t.emit(), format!("# about a\n{source}"));

        let mut t = tree();
        let b = value_of(&root_map(&t), "b").parent().expect("an entry");
        let b = set_value_placement(
            &mut t,
            &b,
            ValuePlacement::NextLine,
            &crate::LayoutOptions::default(),
        )
        .expect("placement");
        assert_eq!(t.emit(), source.replace("\nb: ", "\nb:\n  "));
        set_value_placement(
            &mut t,
            &b,
            ValuePlacement::SameLine,
            &crate::LayoutOptions::default(),
        )
        .expect("placement");
        assert_eq!(t.emit(), *source);

        let mut t = tree();
        let report = fixers::trim_trailing_whitespace(&mut t);
        assert_eq!(report.changed, 1, "{source:?}");
        assert_eq!(t.emit(), source.replace(" \n", "\n"));
    }
}

#[test]
fn an_edit_may_leave_an_unresolved_document() {
    let mut tree = parse("base: &b\n  image: app\nweb: *b\n").unwrap();
    let base = value_of(&root_map(&tree), "base");
    replace_value(
        &mut tree,
        &base,
        &Value::from("none"),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "base: none\nweb: *b\n");
    let err = Value::from_tree(&tree).unwrap_err();
    assert_eq!(
        err.to_string(),
        "alias *b has no anchor &b before it in its document at byte 16"
    );

    let mut tree = parse("list: &l\n  - a\n").unwrap();
    let list = value_of(&root_map(&tree), "list");
    push_element(
        &mut tree,
        &list,
        &Value::Alias("l".into()),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let map = root_map(&tree);
    insert_member(
        &mut tree,
        &map,
        1,
        "other",
        &Value::Alias("nope".into()),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "list: &l\n  - a\n  - *l\nother: *nope\n");
    assert!(Value::from_tree(&tree).is_err());

    let reparsed = parse(&tree.emit()).unwrap();
    assert_eq!(
        document_shapes(&reparsed).unwrap(),
        document_shapes(&tree).unwrap()
    );

    let mut tree = parse("a: &x 1\nc: *x\n").unwrap();
    let map = root_map(&tree);
    let second = Value::Anchored("x".into(), Box::new(Value::Integer(2)));
    insert_member(
        &mut tree,
        &map,
        1,
        "b",
        &second,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a: &x 1\nb: &x 2\nc: *x\n");
    assert_eq!(
        Value::from_tree(&tree).unwrap().get("c"),
        Ok(Some(&Value::Integer(2)))
    );
}

#[test]
fn an_inserted_fragment_is_not_checked_for_tags_or_aliases() {
    let doc_map = |tree: &SyntaxTree, n: usize| -> SyntaxNode {
        Stream::cast(tree.root().clone())
            .and_then(|s| s.documents().nth(n))
            .and_then(|d| d.root_node())
            .expect("a root node")
            .syntax()
            .clone()
    };

    let source = "%TAG !e! tag:example.com,2000:\n---\na: &x 1\nb: !e!t v\nc: *x\n---\nz: 0\n";
    let mut tree = parse(source).unwrap();
    Value::from_stream(&tree).expect("the source resolves");
    let (from, to) = (doc_map(&tree, 0), doc_map(&tree, 1));
    move_entry_to(
        &mut tree,
        &from,
        1,
        &to,
        1,
        &crate::LayoutOptions::default(),
    )
    .expect("a tag is not checked");
    let (from, to) = (doc_map(&tree, 0), doc_map(&tree, 1));
    move_entry_to(
        &mut tree,
        &from,
        1,
        &to,
        2,
        &crate::LayoutOptions::default(),
    )
    .expect("an alias is not checked");
    assert_eq!(
        tree.emit(),
        "%TAG !e! tag:example.com,2000:\n---\na: &x 1\n---\nz: 0\nb: !e!t v\nc: *x\n"
    );
    let err = Value::from_stream(&tree).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::UndefinedTagHandle, "{err}");
    assert!(
        err.to_string()
            .contains("tag handle !e! is not defined by a %TAG directive"),
        "{err}"
    );

    let mut tree = parse("a: &x 1\nc: *x\n---\nz: 0\n").unwrap();
    let (from, to) = (doc_map(&tree, 0), doc_map(&tree, 1));
    move_entry_to(
        &mut tree,
        &from,
        1,
        &to,
        1,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a: &x 1\n---\nz: 0\nc: *x\n");
    let err = Value::from_stream(&tree).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::UndefinedAlias, "{err}");

    let mut tree = parse("%TAG ! tag:example.com,2000:\n---\na: 1\n").unwrap();
    let map = root_map(&tree);
    let tagged = Value::Tagged("!t".into(), Box::new(Value::String("v".into())));
    insert_member(
        &mut tree,
        &map,
        1,
        "b",
        &tagged,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        tree.emit(),
        "%TAG ! tag:example.com,2000:\n---\na: 1\nb: !t v\n"
    );
    let options = DecodeOptions {
        unknown_tags: UnknownTags::Keep,
        ..DecodeOptions::default()
    };
    let value = Value::from_tree_with(&tree, &options).unwrap();
    assert_eq!(
        value.get("b"),
        Ok(Some(&Value::Tagged(
            "tag:example.com,2000:t".into(),
            Box::new(Value::String("v".into()))
        )))
    );
}

#[test]
fn reordering_and_document_edits_do_not_look_at_references() {
    use crate::edit::node::{move_entry, sort_members};
    use crate::edit::{SortOrder, push_document, remove_document};

    for (source, _) in UNRESOLVED {
        let mut t = parse(source).expect("parses");
        let map = root_map(&t);
        move_entry(&mut t, &map, 0, 1).expect("move");
        let map = root_map(&t);
        sort_members(&mut t, &map, SortOrder::Descending).expect("sort");
        push_document(
            &mut t,
            &Value::Alias("x".into()),
            &crate::LayoutOptions::default(),
        )
        .expect("push");
        remove_document(&mut t, 0).expect("remove");
        assert_eq!(t.emit(), "---\n*x\n", "{source:?}");
    }

    let mut tree = parse("base: &b\n  x: 1\nuse: *b\n").unwrap();
    assert!(Value::from_tree(&tree).is_ok());
    let map = root_map(&tree);
    move_entry(&mut tree, &map, 1, 0).unwrap();
    assert_eq!(tree.emit(), "use: *b\nbase: &b\n  x: 1\n");
    let err = Value::from_tree(&tree).unwrap_err();
    assert!(
        err.to_string().contains("alias *b has no anchor &b"),
        "{err}"
    );

    let map = root_map(&tree);
    move_entry(&mut tree, &map, 1, 0).unwrap();
    assert!(Value::from_tree(&tree).is_ok());

    let mut tree = parse("z: &a 1\na: *a\n").unwrap();
    let map = root_map(&tree);
    sort_members(&mut tree, &map, SortOrder::Ascending).unwrap();
    assert_eq!(tree.emit(), "a: *a\nz: &a 1\n");
    assert!(Value::from_tree(&tree).is_err());

    use crate::edit::move_document;
    use crate::edit::node::move_entry_to;
    let nested = |tree: &SyntaxTree, key: &str| value_of(&root_map(tree), key);
    let mut tree = parse("defs:\n  b: &b 1\n  c: 2\nuse:\n  it: *b\n").unwrap();
    let (defs, uses) = (nested(&tree, "defs"), nested(&tree, "use"));
    move_entry_to(
        &mut tree,
        &defs,
        0,
        &uses,
        1,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "defs:\n  c: 2\nuse:\n  it: *b\n  b: &b 1\n");
    let err = Value::from_tree(&tree).unwrap_err();
    assert!(
        err.to_string().contains("alias *b has no anchor &b"),
        "{err}"
    );
    let mut tree = parse("a: &x 1\nb: *x\n---\nc: 0\n").unwrap();
    let first = root_map(&tree);
    let second = tree
        .root()
        .descendants()
        .filter(|n| n.kind() == crate::SyntaxKind::BLOCK_MAPPING)
        .nth(1)
        .unwrap();
    move_entry_to(
        &mut tree,
        &first,
        0,
        &second,
        1,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "b: *x\n---\nc: 0\na: &x 1\n");
    assert!(Value::from_stream(&tree).is_err());

    for (source, _) in UNRESOLVED {
        let mut t = parse(source).expect("parses");
        push_document(
            &mut t,
            &Value::Alias("x".into()),
            &crate::LayoutOptions::default(),
        )
        .expect("push");
        move_document(&mut t, 1, 0).expect("move a document");
        assert!(
            t.emit().starts_with("---\n*x\n"),
            "{source:?}: {:?}",
            t.emit()
        );
    }

    let mut tree = parse("a: &x 1\n---\nb: &x 2\nc: *x\n").unwrap();
    remove_document(&mut tree, 0).unwrap();
    assert_eq!(tree.emit(), "---\nb: &x 2\nc: *x\n");
    assert!(Value::from_stream(&tree).is_ok());
}
