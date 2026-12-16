use crate::edit::node::{
    insert_element, insert_member, move_entry_to, push_element, push_member, replace_value,
    set_collection_style, set_value_placement,
};
use crate::edit::{
    self, CollectionStyle, EditError, ValuePlacement, insert_document, push_document,
    set_document_root,
};
use crate::fixers::{reindent, reindent_with};
use crate::syntax::SyntaxKind;
use crate::{BuildError, LayoutError, LayoutOptions, SyntaxNode, SyntaxTree, Value};

fn widths(indent: usize) -> LayoutOptions {
    LayoutOptions::default().with_indent(indent)
}

fn both(indent: usize, seq_indent: usize) -> LayoutOptions {
    LayoutOptions::default()
        .with_indent(indent)
        .with_seq_indent(seq_indent)
}

fn seq_only(seq_indent: usize) -> LayoutOptions {
    LayoutOptions::default().with_seq_indent(seq_indent)
}

fn is_collection(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BLOCK_MAPPING
            | SyntaxKind::BLOCK_SEQUENCE
            | SyntaxKind::FLOW_MAPPING
            | SyntaxKind::FLOW_SEQUENCE
    )
}

fn collection(tree: &SyntaxTree, nth: usize) -> SyntaxNode {
    tree.root()
        .descendants()
        .filter(|n| is_collection(n.kind()))
        .nth(nth)
        .expect("collection exists")
}

fn is_entry(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BLOCK_MAPPING_ENTRY
            | SyntaxKind::FLOW_MAPPING_ENTRY
            | SyntaxKind::BLOCK_SEQUENCE_ENTRY
            | SyntaxKind::FLOW_SEQUENCE_ENTRY
    )
}

fn entry(tree: &SyntaxTree, nth: usize) -> SyntaxNode {
    tree.root()
        .descendants()
        .filter(|n| is_entry(n.kind()))
        .nth(nth)
        .expect("entry exists")
}

fn scalar(tree: &SyntaxTree, nth: usize) -> SyntaxNode {
    tree.root()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SCALAR)
        .nth(nth)
        .expect("scalar exists")
}

fn map(pairs: &[(&str, Value)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), v.clone()))
            .collect(),
    )
}

fn seq(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

fn nested() -> Value {
    map(&[
        ("x", map(&[("w", Value::Integer(1))])),
        (
            "l",
            seq(&[Value::Integer(1), map(&[("m", seq(&[Value::Integer(2)]))])]),
        ),
    ])
}

#[track_caller]
fn run<T>(source: &str, edit: impl FnOnce(&mut SyntaxTree) -> Result<T, EditError>) -> String {
    let mut tree = crate::parse(source).expect("source parses");
    edit(&mut tree).unwrap_or_else(|e| panic!("edit of {source:?} refused: {e}"));
    let out = tree.emit();
    let reparsed = crate::parse(&out).unwrap_or_else(|e| panic!("{out:?} does not parse: {e}"));
    assert_eq!(
        crate::debug::cst_string(&tree),
        crate::debug::cst_string(&reparsed),
        "edited tree has the parser's shape"
    );
    out
}

#[test]
fn an_inserted_entry_is_written_at_the_widths_given() {
    let push = |source: &str, at: usize, layout: &LayoutOptions| {
        run(source, |tree| {
            let node = collection(tree, at);
            push_member(tree, &node, "new", &nested(), layout)
        })
    };

    assert_eq!(
        push("a:\n  b: 1\n", 0, &widths(4)),
        "a:\n  b: 1\nnew:\n    x:\n        w: 1\n    l:\n        - 1\n        - m:\n              - 2\n"
    );

    assert_eq!(
        push("a:\n    b: 1\n", 0, &widths(2)),
        "a:\n    b: 1\nnew:\n  x:\n    w: 1\n  l:\n    - 1\n    - m:\n        - 2\n"
    );

    assert_eq!(
        push("a:\n  b: 1\n", 0, &both(4, 0)),
        "a:\n  b: 1\nnew:\n    x:\n        w: 1\n    l:\n    - 1\n    - m:\n      - 2\n"
    );

    assert_eq!(
        push("a:\n   b: 1\n", 0, &seq_only(0)),
        "a:\n   b: 1\nnew:\n   x:\n      w: 1\n   l:\n   - 1\n   - m:\n     - 2\n"
    );

    assert_eq!(
        push("a:\n- b\nc:\n  d: 1\n", 0, &widths(3)),
        "a:\n- b\nc:\n  d: 1\nnew:\n   x:\n      w: 1\n   l:\n      - 1\n      - m:\n           - 2\n"
    );

    assert_eq!(
        push("a:\n  b: 1\n", 1, &widths(1)),
        "a:\n  b: 1\n  new:\n   x:\n    w: 1\n   l:\n    - 1\n    - m:\n       - 2\n"
    );

    let inserted = run("a:\n  b: 1\nz: 2\n", |tree| {
        let node = collection(tree, 0);
        insert_member(
            tree,
            &node,
            1,
            "new",
            &map(&[("x", Value::Integer(1))]),
            &widths(4),
        )
    });
    assert_eq!(inserted, "a:\n  b: 1\nnew:\n    x: 1\nz: 2\n");
}

#[test]
fn an_inserted_item_is_written_at_the_widths_given() {
    let push = |source: &str, at: usize, layout: &LayoutOptions| {
        run(source, |tree| {
            let node = collection(tree, at);
            push_element(tree, &node, &nested(), layout)
        })
    };

    assert_eq!(
        push("- a\n", 0, &widths(4)),
        "- a\n- x:\n      w: 1\n  l:\n      - 1\n      - m:\n            - 2\n"
    );
    assert_eq!(
        push("k:\n    - a\n", 1, &both(3, 0)),
        "k:\n    - a\n    - x:\n         w: 1\n      l:\n      - 1\n      - m:\n        - 2\n"
    );
    let inserted = run("- a\n- b\n", |tree| {
        let node = collection(tree, 0);
        insert_element(
            tree,
            &node,
            1,
            &map(&[("k", seq(&[Value::Integer(1)]))]),
            &widths(4),
        )
    });
    assert_eq!(inserted, "- a\n- k:\n      - 1\n- b\n");
}

#[test]
fn a_block_scalar_follows_the_width_given() {
    let push = |value: &str, layout: &LayoutOptions| {
        run("a:\n  b: 1\n", |tree| {
            let node = collection(tree, 0);
            push_member(tree, &node, "new", &Value::String(value.into()), layout)
        })
    };
    assert_eq!(
        push("x\ny\n", &widths(4)),
        "a:\n  b: 1\nnew: |\n    x\n    y\n"
    );

    assert_eq!(
        push(" x\ny\n", &widths(3)),
        "a:\n  b: 1\nnew: |3\n    x\n   y\n"
    );
    assert_eq!(
        push(" x\ny\n", &widths(9)),
        "a:\n  b: 1\nnew: |9\n          x\n         y\n"
    );

    let item = run("- a\n", |tree| {
        let node = collection(tree, 0);
        push_element(tree, &node, &Value::String("x\ny\n".into()), &widths(4))
    });
    assert_eq!(item, "- a\n- |\n  x\n  y\n");
}

#[test]
fn a_flow_collection_has_no_indentation_to_give() {
    for layout in [widths(4), both(7, 0)] {
        let with = run("a: {b: 1}\n", |tree| {
            let node = collection(tree, 1);
            push_member(tree, &node, "new", &nested(), &layout)
        });
        assert_eq!(with, "a: {b: 1, new: {x: {w: 1}, l: [1, {m: [2]}]}}\n");
        let with = run("a: [b]\n", |tree| {
            let node = collection(tree, 1);
            push_element(tree, &node, &nested(), &layout)
        });
        assert_eq!(with, "a: [b, {x: {w: 1}, l: [1, {m: [2]}]}]\n");
    }
}

#[test]
fn a_replaced_value_is_written_at_the_widths_given() {
    let replace = |source: &str, nth: usize, value: Value, layout: &LayoutOptions| {
        run(source, |tree| {
            let node = scalar(tree, nth);
            replace_value(tree, &node, &value, layout)
        })
    };

    assert_eq!(
        replace("a:\n  b: 1\nd: x\n", 4, nested(), &widths(4)),
        "a:\n  b: 1\nd:\n    x:\n        w: 1\n    l:\n        - 1\n        - m:\n              - 2\n"
    );
    assert_eq!(
        replace("a:\n  b: 1\nd: x\n", 4, nested(), &both(2, 0)),
        "a:\n  b: 1\nd:\n  x:\n    w: 1\n  l:\n  - 1\n  - m:\n    - 2\n"
    );

    assert_eq!(
        replace("- a\n- b\n", 1, nested(), &widths(4)),
        "- a\n- x:\n      w: 1\n  l:\n      - 1\n      - m:\n            - 2\n"
    );

    let root = run("old\n", |tree| {
        let node = scalar(tree, 0);
        replace_value(tree, &node, &nested(), &both(4, 0))
    });
    assert_eq!(root, "x:\n    w: 1\nl:\n- 1\n- m:\n  - 2\n");

    let over = run("a:\n  b: 1\nc: 2\n", |tree| {
        let node = collection(tree, 1);
        replace_value(tree, &node, &seq(&[Value::Integer(1)]), &widths(6))
    });
    assert_eq!(over, "a:\n      - 1\nc: 2\n");
}

#[test]
fn a_string_over_a_block_scalar_takes_the_width_given() {
    let replace = |source: &str, nth: usize, layout: Option<&LayoutOptions>| {
        run(source, |tree| {
            let node = scalar(tree, nth);
            let value = Value::String("p\nq\n".into());
            match layout {
                Some(layout) => replace_value(tree, &node, &value, layout),
                None => {
                    edit::node::replace_value(tree, &node, &value, &crate::LayoutOptions::default())
                }
            }
        })
    };

    assert_eq!(
        replace("k: |\n      old\n", 1, None),
        "k: |\n      p\n      q\n"
    );
    assert_eq!(
        replace("k: |\n      old\n", 1, Some(&seq_only(0))),
        "k: |\n      p\n      q\n"
    );

    assert_eq!(
        replace("k: |\n      old\n", 1, Some(&widths(3))),
        "k: |\n   p\n   q\n"
    );
    assert_eq!(
        replace("k: |\n old\n", 1, Some(&widths(4))),
        "k: |\n    p\n    q\n"
    );

    assert_eq!(
        replace("- |\n     old\n", 0, Some(&widths(3))),
        "- |\n     p\n     q\n"
    );

    let spaced = run("k: |\n  old\n", |tree| {
        let node = scalar(tree, 1);
        replace_value(tree, &node, &Value::String(" p\nq\n".into()), &widths(5))
    });
    assert_eq!(spaced, "k: |5\n      p\n     q\n");
}

#[test]
fn a_scalar_over_a_scalar_writes_no_indentation() {
    let out = run("a:\n      b: x # c\n", |tree| {
        let node = scalar(tree, 2);
        replace_value(tree, &node, &Value::String("w".into()), &widths(3))
    });
    assert_eq!(out, "a:\n      b: w # c\n");
}

#[test]
fn a_collection_converted_to_block_goes_below_its_key_at_the_width_given() {
    let block = |source: &str, nth: usize, layout: &LayoutOptions| {
        run(source, |tree| {
            let node = collection(tree, nth);
            set_collection_style(tree, &node, CollectionStyle::Block, layout)
        })
    };
    assert_eq!(
        block("k: {a: 1, b: [x, y]}\n", 1, &widths(4)),
        "k:\n    a: 1\n    b: [x, y]\n"
    );
    assert_eq!(
        block("k: [a, b]\n", 1, &widths(4)),
        "k:\n    - a\n    - b\n"
    );
    assert_eq!(block("k: [a, b]\n", 1, &both(4, 0)), "k:\n- a\n- b\n");
    assert_eq!(block("k: [a, b]\n", 1, &seq_only(1)), "k:\n - a\n - b\n");

    assert_eq!(
        block("x:\n    y: 1\nk: {a: 1}\n", 2, &widths(1)),
        "x:\n    y: 1\nk:\n a: 1\n"
    );

    assert_eq!(block("- {a: 1, b: 2}\n", 1, &widths(7)), "- a: 1\n  b: 2\n");
    assert_eq!(block("{a: 1, b: 2}\n", 0, &widths(7)), "a: 1\nb: 2\n");

    assert_eq!(
        block("k: {a: [1,\n     2], b: 3}\n", 1, &widths(4)),
        "k:\n    a: [1,\n     2]\n    b: 3\n"
    );
    assert_eq!(
        block("k: {a: [1,\n     2], b: 3}\n", 1, &widths(7)),
        "k:\n       a: [1,\n        2]\n       b: 3\n"
    );
}

#[test]
fn a_collection_converted_to_flow_with_comments_is_indented_by_the_width_given() {
    let flow = |source: &str, nth: usize, layout: Option<&LayoutOptions>| {
        run(source, |tree| {
            let node = collection(tree, nth);
            match layout {
                Some(layout) => set_collection_style(tree, &node, CollectionStyle::Flow, layout),
                None => edit::node::set_collection_style(
                    tree,
                    &node,
                    CollectionStyle::Flow,
                    &crate::LayoutOptions::default(),
                ),
            }
        })
    };
    let source = "k:\n  a: 1 # c\n  b:\n    - x # d\n    - y\n";
    assert_eq!(
        flow(source, 1, None),
        "k: {\n  a: 1, # c\n  b: [\n    x, # d\n    y\n  ]\n  }\n"
    );
    assert_eq!(
        flow(source, 1, Some(&widths(4))),
        "k: {\n    a: 1, # c\n    b: [\n        x, # d\n        y\n    ]\n    }\n"
    );

    assert_eq!(
        flow("k:\n  a: 1\n  b: 2\n", 1, Some(&widths(4))),
        "k: {a: 1, b: 2}\n"
    );
}

#[test]
fn a_collection_in_the_style_asked_for_keeps_its_indentation() {
    let source = "k:\n  a: 1\n  b: 2\n";
    let out = run(source, |tree| {
        let node = collection(tree, 1);
        set_collection_style(tree, &node, CollectionStyle::Block, &widths(4))
    });
    assert_eq!(out, source);
}

#[test]
fn a_value_moved_below_its_key_stands_at_the_width_given() {
    let down = |source: &str, nth: usize, layout: &LayoutOptions| {
        run(source, |tree| {
            let node = entry(tree, nth);
            set_value_placement(tree, &node, ValuePlacement::NextLine, layout)
        })
    };
    assert_eq!(down("k: v # c\n", 0, &widths(4)), "k:\n    v # c\n");
    assert_eq!(down("a:\n  k: v\n", 1, &widths(4)), "a:\n  k:\n      v\n");

    assert_eq!(
        down("a:\n    b: 1\nk: [x, y]\n", 2, &widths(1)),
        "a:\n    b: 1\nk:\n [x, y]\n"
    );

    assert_eq!(down("k: [x,\n  y]\n", 0, &widths(4)), "k:\n    [x,\n  y]\n");

    assert_eq!(down("{a: 1}\n", 0, &widths(4)), "{a:\n     1}\n");

    assert_eq!(down("- v\n", 0, &widths(4)), "-\n  v\n");
    assert_eq!(
        down("- a: 1\n  b: 2\n", 0, &widths(4)),
        "-\n  a: 1\n  b: 2\n"
    );
    let document = run("--- v\n", |tree| {
        let node = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::DOCUMENT)
            .unwrap();
        set_value_placement(tree, &node, ValuePlacement::NextLine, &widths(4))
    });
    assert_eq!(document, "---\nv\n");

    assert_eq!(
        down("a:\n   b: 1\nk: v\n", 2, &seq_only(0)),
        "a:\n   b: 1\nk:\n   v\n"
    );
}

#[test]
fn a_value_placed_as_asked_stays_at_its_column() {
    let source = "k:\n  v\n";
    let out = run(source, |tree| {
        let node = entry(tree, 0);
        set_value_placement(tree, &node, ValuePlacement::NextLine, &widths(6))
    });
    assert_eq!(out, source);

    let out = run(source, |tree| {
        let node = entry(tree, 0);
        set_value_placement(tree, &node, ValuePlacement::SameLine, &widths(6))
    });
    assert_eq!(out, "k: v\n");
}

#[track_caller]
fn moved(text: &str, source: usize, from: usize, target: usize, layout: &LayoutOptions) -> String {
    run(text, |tree| {
        let (source, target) = (collection(tree, source), collection(tree, target));
        let len = target.children().filter(|c| is_entry(c.kind())).count();
        move_entry_to(tree, &source, from, &target, len, layout)
    })
}

#[test]
fn a_moved_entry_has_its_value_at_the_width_given() {
    let text = "a:\n  k:\n    x:\n      y: 1\n  o: 0\nb:\n    z: 2\n";

    assert_eq!(
        moved(text, 1, 0, 4, &LayoutOptions::default()),
        "a:\n  o: 0\nb:\n    z: 2\n    k:\n      x:\n        y: 1\n"
    );

    assert_eq!(
        moved(text, 1, 0, 4, &widths(4)),
        "a:\n  o: 0\nb:\n    z: 2\n    k:\n        x:\n          y: 1\n"
    );
    assert_eq!(
        moved(text, 1, 0, 4, &widths(1)),
        "a:\n  o: 0\nb:\n    z: 2\n    k:\n     x:\n       y: 1\n"
    );

    let text = "a:\n  k:\n    - 1\n    - m:\n        - 2\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 5, &seq_only(0)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n  - 1\n  - m:\n      - 2\n"
    );
    assert_eq!(
        moved(text, 1, 0, 5, &widths(3)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n     - 1\n     - m:\n         - 2\n"
    );

    let text = "a:\n  k:\n      x: 1\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 3, &seq_only(0)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n      x: 1\n"
    );

    let text = "a:\n  k:\n      &x one\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 2, &widths(3)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n     &x one\n"
    );

    let text = "a:\n  k:\n      one\n      two\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 2, &widths(2)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n    one\n    two\n"
    );
}

#[test]
fn a_moved_entry_keeps_what_no_width_applies_to() {
    let text = "a:\n  k: v\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 2, &widths(4)),
        "a:\n  o: 0\nb:\n  z: 2\n  k: v\n"
    );
    let text = "a:\n  k: |\n     text\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 2, &widths(4)),
        "a:\n  o: 0\nb:\n  z: 2\n  k: |\n     text\n"
    );
    let text = "a:\n  -\n      x: 1\n  - o\nb:\n  - z\n";
    assert_eq!(
        moved(text, 1, 0, 3, &widths(4)),
        "a:\n  - o\nb:\n  - z\n  -\n      x: 1\n"
    );
    let text = "a:\n  ? k\n  :\n      x: 1\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 3, &widths(4)),
        "a:\n  o: 0\nb:\n  z: 2\n  ? k\n  :\n      x: 1\n"
    );

    assert_eq!(
        moved("a: {k: 1, o: 0}\nb: {z: 2}\n", 1, 0, 2, &widths(4)),
        "a: {o: 0}\nb: {z: 2, k: 1}\n"
    );
}

#[test]
fn a_value_that_cannot_move_left_is_refused() {
    let text = "a:\n  k:\n        [1,\n    2]\n  o: 0\nb:\n  z: 2\n";
    let mut tree = crate::parse(text).unwrap();
    let (source, target) = (collection(&tree, 1), collection(&tree, 3));
    let refusal = move_entry_to(&mut tree, &source, 0, &target, 1, &widths(1)).unwrap_err();
    let message = refusal.to_string();
    assert!(
        matches!(refusal, EditError::Unrepresentable(_))
            && message.contains("cannot be placed 1 columns below its key"),
        "{message}"
    );
    assert_eq!(tree.emit(), text);

    let text = "a:\n  k:\n        x: |\n          t\n \n          u\n  o: 0\nb:\n  z: 2\n";
    assert_eq!(
        moved(text, 1, 0, 3, &widths(1)),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n   x: |\n     t\n\n     u\n"
    );

    edit::node::move_entry_to(
        &mut tree,
        &source,
        0,
        &target,
        1,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        tree.emit(),
        "a:\n  o: 0\nb:\n  z: 2\n  k:\n        [1,\n    2]\n"
    );
}

#[test]
fn an_entry_moved_between_block_and_flow_is_written_at_the_width_given() {
    assert_eq!(
        moved("a: {k: {x: 1}, o: 0}\nb:\n  z: 2\n", 1, 0, 3, &widths(4)),
        "a: {o: 0}\nb:\n  z: 2\n  k: {x: 1}\n"
    );

    let text = "a:\n  k:\n    x: 1 # c\n    y: 2\n  o: 0\nb: {\n  z: 2,\n  }\n";
    assert_eq!(
        moved(text, 1, 0, 3, &LayoutOptions::default()),
        "a:\n  o: 0\nb: {\n  z: 2,\n  k: {\n    x: 1, # c\n    y: 2\n  },\n  }\n"
    );
    assert_eq!(
        moved(text, 1, 0, 3, &widths(4)),
        "a:\n  o: 0\nb: {\n  z: 2,\n  k: {\n      x: 1, # c\n      y: 2\n  },\n  }\n"
    );
}

#[test]
fn a_new_document_is_written_at_the_widths_given() {
    let source = "a:\n  b: 1\n";
    let pushed = run(source, |tree| push_document(tree, &nested(), &both(4, 0)));
    assert_eq!(
        pushed,
        "a:\n  b: 1\n---\nx:\n    w: 1\nl:\n- 1\n- m:\n  - 2\n"
    );
    let inserted = run(source, |tree| {
        insert_document(
            tree,
            0,
            &map(&[("k", map(&[("z", Value::Integer(1))]))]),
            &widths(3),
        )
    });
    assert_eq!(inserted, "---\nk:\n   z: 1\n---\na:\n  b: 1\n");

    let first = run("", |tree| push_document(tree, &nested(), &widths(4)));
    assert_eq!(
        first,
        "x:\n    w: 1\nl:\n    - 1\n    - m:\n          - 2\n"
    );
}

#[test]
fn a_document_root_is_written_at_the_widths_given() {
    let over = run("a:\n  b: 1\n---\nold\n", |tree| {
        set_document_root(
            tree,
            1,
            &map(&[("k", map(&[("z", Value::Integer(1))]))]),
            &widths(4),
        )
    });
    assert_eq!(over, "a:\n  b: 1\n---\nk:\n    z: 1\n");

    let created = run("%YAML 1.2\n---\n", |tree| {
        set_document_root(
            tree,
            0,
            &map(&[("k", seq(&[Value::Integer(1)]))]),
            &both(4, 0),
        )
    });
    assert_eq!(created, "%YAML 1.2\n---\nk:\n- 1\n");
}

#[test]
fn the_builder_writes_the_widths_given() {
    let value = nested();
    assert_eq!(
        value
            .to_yaml_string_with(&LayoutOptions::default())
            .unwrap(),
        value.to_yaml_string().unwrap()
    );
    assert_eq!(
        value.to_yaml_string().unwrap(),
        "x:\n  w: 1\nl:\n  - 1\n  - m:\n      - 2\n"
    );
    assert_eq!(
        value.to_yaml_string_with(&widths(4)).unwrap(),
        "x:\n    w: 1\nl:\n    - 1\n    - m:\n          - 2\n"
    );
    assert_eq!(
        value.to_yaml_string_with(&both(4, 0)).unwrap(),
        "x:\n    w: 1\nl:\n- 1\n- m:\n  - 2\n"
    );
    assert_eq!(
        value.to_yaml_string_with(&both(1, 3)).unwrap(),
        "x:\n w: 1\nl:\n   - 1\n   - m:\n        - 2\n"
    );

    assert_eq!(
        value.to_yaml_string_with(&seq_only(0)).unwrap(),
        "x:\n  w: 1\nl:\n- 1\n- m:\n  - 2\n"
    );

    let text = map(&[("k", "a\nb\n".into()), ("l", seq(&["c\nd\n".into()]))]);
    assert_eq!(
        text.to_yaml_string_with(&widths(5)).unwrap(),
        "k: |\n     a\n     b\nl:\n     - |\n       c\n       d\n"
    );
    assert_eq!(
        Value::String("a\nb\n".into())
            .to_yaml_string_with(&widths(5))
            .unwrap(),
        "|\n  a\n  b\n"
    );

    let tree = value.build_with(&both(4, 0)).unwrap();
    assert_eq!(tree.emit(), value.to_yaml_string_with(&both(4, 0)).unwrap());
    assert_eq!(
        Value::to_multi_string_with(&[value.clone(), Value::Integer(1)], &both(4, 0)).unwrap(),
        "x:\n    w: 1\nl:\n- 1\n- m:\n  - 2\n---\n1\n"
    );
    assert_eq!(
        Value::to_multi_string_with(std::slice::from_ref(&value), &LayoutOptions::default())
            .unwrap(),
        Value::to_multi_string(std::slice::from_ref(&value)).unwrap()
    );
}

#[test]
fn reindent_normalizes_to_the_widths_given() {
    let fix = |source: &str, layout: &LayoutOptions| {
        let mut tree = crate::parse(source).unwrap();
        let report = reindent_with(&mut tree, layout).unwrap();
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        let out = tree.emit();
        crate::parse(&out).expect("the result parses");
        out
    };
    let source = "a:\n   b:\n      - 1\n      - k:\n           z: 2\n   c:\n   - 3\n";

    let mut plain = crate::parse(source).unwrap();
    reindent(&mut plain);
    assert_eq!(
        plain.emit(),
        "a:\n  b:\n    - 1\n    - k:\n        z: 2\n  c:\n  - 3\n"
    );
    assert_eq!(fix(source, &LayoutOptions::default()), plain.emit());

    assert_eq!(
        fix(source, &widths(4)),
        "a:\n    b:\n        - 1\n        - k:\n              z: 2\n    c:\n        - 3\n"
    );
    assert_eq!(
        fix(source, &both(4, 0)),
        "a:\n    b:\n    - 1\n    - k:\n          z: 2\n    c:\n    - 3\n"
    );
    assert_eq!(
        fix(source, &both(1, 2)),
        "a:\n b:\n   - 1\n   - k:\n      z: 2\n c:\n   - 3\n"
    );

    assert_eq!(
        fix(source, &seq_only(0)),
        "a:\n  b:\n  - 1\n  - k:\n      z: 2\n  c:\n  - 3\n"
    );

    assert_eq!(
        fix("-\n     a: 1\n     b:\n            c: 2\n", &widths(4)),
        "-\n  a: 1\n  b:\n      c: 2\n"
    );

    let wide = fix(source, &widths(8));
    assert_eq!(fix(&wide, &widths(4)), fix(source, &widths(4)));
    assert_eq!(
        fix(&fix(source, &widths(4)), &widths(4)),
        fix(source, &widths(4))
    );
}

fn bad() -> Vec<(LayoutOptions, LayoutError)> {
    vec![
        (widths(0), LayoutError::IndentZero),
        (
            widths(10),
            LayoutError::TooWide(crate::TooWide::check("indent", 10, 9).unwrap_err()),
        ),
        (
            seq_only(10),
            LayoutError::TooWide(crate::TooWide::check("seq_indent", 10, 9).unwrap_err()),
        ),
    ]
}

#[test]
fn every_edit_refuses_a_width_that_cannot_be_written() {
    type Edit = fn(&mut SyntaxTree, &LayoutOptions) -> Result<(), EditError>;
    let source = "a:\n  k: {x: 1}\n  l: [1]\nb:\n  z: 2\n";
    let edits: Vec<(&str, Edit)> = vec![
        ("insert_member", |tree, layout| {
            let node = collection(tree, 0);
            insert_member(tree, &node, 0, "n", &Value::Integer(1), layout).map(|_| ())
        }),
        ("push_member", |tree, layout| {
            let node = collection(tree, 0);
            push_member(tree, &node, "n", &Value::Integer(1), layout).map(|_| ())
        }),
        ("insert_element", |tree, layout| {
            let node = collection(tree, 3);
            insert_element(tree, &node, 0, &Value::Integer(1), layout).map(|_| ())
        }),
        ("push_element", |tree, layout| {
            let node = collection(tree, 3);
            push_element(tree, &node, &Value::Integer(1), layout).map(|_| ())
        }),
        ("replace_value", |tree, layout| {
            let node = collection(tree, 2);
            replace_value(tree, &node, &Value::Integer(1), layout).map(|_| ())
        }),
        ("set_collection_style", |tree, layout| {
            let node = collection(tree, 2);
            set_collection_style(tree, &node, CollectionStyle::Block, layout).map(|_| ())
        }),
        ("set_value_placement", |tree, layout| {
            let node = entry(tree, 1);
            set_value_placement(tree, &node, ValuePlacement::NextLine, layout).map(|_| ())
        }),
        ("move_entry_to", |tree, layout| {
            let (source, target) = (collection(tree, 1), collection(tree, 4));
            move_entry_to(tree, &source, 0, &target, 0, layout).map(|_| ())
        }),
        ("insert_document", |tree, layout| {
            insert_document(tree, 0, &Value::Integer(1), layout).map(|_| ())
        }),
        ("push_document", |tree, layout| {
            push_document(tree, &Value::Integer(1), layout).map(|_| ())
        }),
        ("set_document_root", |tree, layout| {
            set_document_root(tree, 0, &Value::Integer(1), layout).map(|_| ())
        }),
    ];
    for (name, edit) in &edits {
        let mut tree = crate::parse(source).unwrap();
        edit(&mut tree, &both(4, 0)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_ne!(tree.emit(), source, "{name} changes the document");
        for (layout, expected) in bad() {
            let mut tree = crate::parse(source).unwrap();
            assert_eq!(
                edit(&mut tree, &layout),
                Err(EditError::Layout(expected.clone())),
                "{name}"
            );
            assert_eq!(tree.emit(), source, "{name} leaves the tree alone");
        }
    }
}

#[test]
fn a_bad_width_is_reported_before_anything_else() {
    let mut tree = crate::parse("a: 1\n").unwrap();
    let wrong = scalar(&tree, 0);
    let layout = widths(0);
    let refused = EditError::Layout(LayoutError::IndentZero);
    assert_eq!(
        push_member(&mut tree, &wrong, "k", &Value::Null, &layout),
        Err(refused.clone())
    );
    let map = collection(&tree, 0);
    assert_eq!(
        insert_member(&mut tree, &map, 99, "k", &Value::Null, &layout),
        Err(refused.clone())
    );
    assert_eq!(
        set_collection_style(&mut tree, &wrong, CollectionStyle::Flow, &layout).map(|_| ()),
        Err(refused.clone())
    );
    assert_eq!(
        insert_document(&mut tree, 99, &Value::Null, &layout),
        Err(refused.clone())
    );

    let value = scalar(&tree, 1);
    assert_eq!(
        replace_value(&mut tree, &value, &Value::Integer(2), &layout),
        Err(refused.clone())
    );
    let entry = entry(&tree, 0);
    assert_eq!(
        set_value_placement(&mut tree, &entry, ValuePlacement::SameLine, &layout),
        Err(refused)
    );
    assert_eq!(tree.emit(), "a: 1\n");
}

#[test]
fn the_builder_and_reindent_refuse_a_width_that_cannot_be_written() {
    let value = nested();
    for (layout, expected) in bad() {
        assert_eq!(
            value.to_yaml_string_with(&layout),
            Err(BuildError::Layout(expected.clone()))
        );
        assert_eq!(
            value.build_with(&layout).map(|tree| tree.emit()),
            Err(BuildError::Layout(expected.clone()))
        );
        assert_eq!(
            Value::to_multi_string_with(&[], &layout),
            Err(BuildError::Layout(expected.clone()))
        );

        assert_eq!(
            Value::Integer(1).to_yaml_string_with(&layout),
            Err(BuildError::Layout(expected.clone()))
        );
        let source = "a:\n    b: 1\n";
        let mut tree = crate::parse(source).unwrap();
        assert_eq!(reindent_with(&mut tree, &layout), Err(expected.clone()));
        assert_eq!(tree.emit(), source);
        assert_eq!(layout.check(), Err(expected));
    }

    let zero = LayoutError::IndentZero.to_string();
    assert!(
        zero.contains("indent 0") && zero.contains("1 to 9"),
        "{zero}"
    );
    let wide = EditError::Layout(LayoutError::TooWide(
        crate::TooWide::check("indent", 12, 9).unwrap_err(),
    ))
    .to_string();
    assert!(
        wide.contains("indent 12 is too wide") && wide.contains("limit is 9"),
        "{wide}"
    );
}

#[test]
fn no_width_is_the_plain_call() {
    let sources = [
        "a:\n    b: 1\nc:\n- 1\n",
        "a:\n b: 1\n",
        "- a\n- k:\n     - 1\n",
        "a: {b: [1, 2]}\n",
        "k: |\n      text\n",
    ];
    let none = LayoutOptions::default();
    for source in sources {
        let both_ways =
            |plain: &dyn Fn(&mut SyntaxTree) -> Result<(), EditError>,
             with: &dyn Fn(&mut SyntaxTree) -> Result<(), EditError>| {
                let (mut a, mut b) = (crate::parse(source).unwrap(), crate::parse(source).unwrap());
                assert_eq!(plain(&mut a).is_ok(), with(&mut b).is_ok(), "{source:?}");
                assert_eq!(a.emit(), b.emit(), "{source:?}");
            };
        let root = |tree: &SyntaxTree| collection(tree, 0);
        if root(&crate::parse(source).unwrap()).kind() == SyntaxKind::BLOCK_MAPPING {
            both_ways(
                &|t| {
                    edit::node::push_member(
                        t,
                        &root(t),
                        "n",
                        &nested(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ())
                },
                &|t| push_member(t, &root(t), "n", &nested(), &none).map(|_| ()),
            );
            both_ways(
                &|t| {
                    edit::node::set_value_placement(
                        t,
                        &entry(t, 0),
                        ValuePlacement::NextLine,
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ())
                },
                &|t| {
                    set_value_placement(t, &entry(t, 0), ValuePlacement::NextLine, &none)
                        .map(|_| ())
                },
            );
        } else {
            both_ways(
                &|t| {
                    edit::node::push_element(
                        t,
                        &root(t),
                        &nested(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ())
                },
                &|t| push_element(t, &root(t), &nested(), &none).map(|_| ()),
            );
        }

        let last_scalar = |tree: &SyntaxTree| {
            let count = tree
                .root()
                .descendants()
                .filter(|n| n.kind() == SyntaxKind::SCALAR)
                .count();
            scalar(tree, count - 1)
        };
        let last_collection = |tree: &SyntaxTree| {
            let count = tree
                .root()
                .descendants()
                .filter(|n| is_collection(n.kind()))
                .count();
            collection(tree, count - 1)
        };
        both_ways(
            &|t| {
                edit::node::replace_value(
                    t,
                    &last_scalar(t),
                    &nested(),
                    &crate::LayoutOptions::default(),
                )
                .map(|_| ())
            },
            &|t| replace_value(t, &last_scalar(t), &nested(), &none).map(|_| ()),
        );
        both_ways(
            &|t| {
                edit::node::replace_value(
                    t,
                    &last_scalar(t),
                    &Value::from("p\nq\n"),
                    &crate::LayoutOptions::default(),
                )
                .map(|_| ())
            },
            &|t| replace_value(t, &last_scalar(t), &Value::from("p\nq\n"), &none).map(|_| ()),
        );
        for style in [CollectionStyle::Block, CollectionStyle::Flow] {
            both_ways(
                &|t| {
                    edit::node::set_collection_style(
                        t,
                        &last_collection(t),
                        style,
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ())
                },
                &|t| set_collection_style(t, &last_collection(t), style, &none).map(|_| ()),
            );
        }
        both_ways(
            &|t| edit::push_document(t, &nested(), &crate::LayoutOptions::default()).map(|_| ()),
            &|t| push_document(t, &nested(), &none).map(|_| ()),
        );
        both_ways(
            &|t| {
                edit::set_document_root(t, 0, &nested(), &crate::LayoutOptions::default())
                    .map(|_| ())
            },
            &|t| set_document_root(t, 0, &nested(), &none).map(|_| ()),
        );
        both_ways(
            &|t| {
                reindent(t);
                Ok(())
            },
            &|t| {
                reindent_with(t, &none).unwrap();
                Ok(())
            },
        );
    }
}
