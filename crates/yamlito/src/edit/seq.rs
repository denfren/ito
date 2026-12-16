use itocore::RemoveOptions;

use crate::SyntaxTree;
use crate::edit::collection::{Fragment, Target};
use crate::edit::entry::flow_value_text;
use crate::edit::units::SEQUENCE;
use crate::edit::{EditError, flow};
use crate::layout::{LayoutOptions, Widths};
use crate::syntax::SyntaxNode;
use crate::value::Value;

pub fn insert_element<'v>(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: usize,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(
        tree,
        seq,
        Some(index),
        value.into(),
        layout,
        "insert_element",
    )
}

pub fn push_element<'v>(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(tree, seq, None, value.into(), layout, "push_element")
}

fn insert_fragment(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: Option<usize>,
    value: crate::Fragment<'_, Value>,
    layout: &LayoutOptions,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let widths = layout.checked()?;
    match value {
        crate::Fragment::Value(v) => insert(tree, seq, index, v.clone(), widths, operation),
        crate::Fragment::Text(text) => {
            crate::edit::paths::insert_text_at(tree, seq, index, None, text, layout)
        }
    }
}

pub fn remove_element(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: usize,
) -> Result<SyntaxNode, EditError> {
    remove_element_with(tree, seq, index, &RemoveOptions::default())
}

pub fn remove_element_with(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: usize,
    options: &RemoveOptions,
) -> Result<SyntaxNode, EditError> {
    let target = Target::resolve(tree, seq, SEQUENCE, "remove_element")?;
    let index = target.remove_index(index)?;
    remove(tree, &target, index, options)
}

pub fn remove_element_if_present(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: usize,
) -> Result<Option<SyntaxNode>, EditError> {
    let target = Target::resolve(tree, seq, SEQUENCE, "remove_element_if_present")?;
    if index >= target.len() {
        return Ok(None);
    }
    remove(tree, &target, index, &RemoveOptions::default()).map(Some)
}

fn insert(
    tree: &mut SyntaxTree,
    seq: &SyntaxNode,
    index: Option<usize>,
    value: Value,
    layout: Widths,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let target = Target::resolve(tree, seq, SEQUENCE, operation)?.with_layout(layout);
    let index = target.insert_index(index)?;
    let style = target.style(None, &value, layout);
    let fragment = Fragment::seq_item(&value, &style)?;
    let patches = if target.is_block() {
        target.block_insert(index, &fragment)?
    } else {
        let core = flow_value_text(&value, &style)?;
        target.flow_insert(flow::SEQUENCE, index, &core, &style)?
    };
    target.commit_insert(tree, index, patches, &fragment)
}

fn remove(
    tree: &mut SyntaxTree,
    target: &Target,
    index: usize,
    opts: &RemoveOptions,
) -> Result<SyntaxNode, EditError> {
    let patches = if target.is_block() {
        target.block_remove(index, opts)?
    } else {
        flow::remove(&target.node, index, flow::SEQUENCE, target.nl)
    };
    target.commit_remove(tree, index, patches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::SyntaxKind;

    fn block_seq(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::BLOCK_SEQUENCE)
            .expect("block sequence")
    }

    fn flow_seq(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::FLOW_SEQUENCE)
            .expect("flow sequence")
    }

    fn reparse(tree: &SyntaxTree) {
        crate::parse(&tree.emit()).expect("emitted text must reparse");
    }

    #[test]
    fn block_push_at_top_level() {
        let mut tree = crate::parse("- a\n- b\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- b\n- c\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_returns_live_node_for_chained_edit() {
        let mut tree = crate::parse("- a\n- b\n").unwrap();
        let seq = block_seq(&tree);
        let new = push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(new.kind(), SyntaxKind::BLOCK_SEQUENCE);

        let n2 = push_element(
            &mut tree,
            &new,
            &Value::String("d".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(n2.kind(), SyntaxKind::BLOCK_SEQUENCE);
        let out = tree.emit();
        assert_eq!(out, "- a\n- b\n- c\n- d\n");
        assert!(out.contains("- c\n"));
        assert!(out.contains("- d\n"));
        reparse(&tree);
    }

    #[test]
    fn block_push_no_trailing_newline() {
        let mut tree = crate::parse("- a\n- b").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- b\n- c");
        reparse(&tree);
    }

    #[test]
    fn block_push_into_single() {
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- b\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_at_front() {
        let mut tree = crate::parse("- b\n- c\n").unwrap();
        let seq = block_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- b\n- c\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_in_middle() {
        let mut tree = crate::parse("- a\n- c\n").unwrap();
        let seq = block_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- b\n- c\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_index_past_end_is_an_error() {
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = block_seq(&tree);
        assert_eq!(
            insert_element(
                &mut tree,
                &seq,
                2,
                &Value::Integer(2),
                &LayoutOptions::default()
            ),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                2,
                1
            )))
        );
        assert_eq!(tree.emit(), "- a\n");
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- 2\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_into_nested_indented() {
        let mut tree = crate::parse("items:\n  - a\n  - b\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  - a\n  - b\n  - c\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_front_nested_indented() {
        let mut tree = crate::parse("items:\n  - b\n").unwrap();
        let seq = block_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  - a\n  - b\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_deeply_nested() {
        let mut tree = crate::parse("a:\n  b:\n    - x\n    - y\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("z".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a:\n  b:\n    - x\n    - y\n    - z\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_map_item() {
        let mut tree = crate::parse("- k: 1\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Object(vec![("k".into(), Value::Integer(2))]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- k: 1\n- k: 2\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_multiline_map_top_level() {
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Object(vec![
                ("k".into(), Value::Integer(1)),
                ("j".into(), Value::Integer(2)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- k: 1\n  j: 2\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_multiline_map_nested_col2() {
        let mut tree = crate::parse("items:\n  - a\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Object(vec![
                ("k".into(), Value::Integer(1)),
                ("j".into(), Value::Integer(2)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  - a\n  - k: 1\n    j: 2\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_multiline_map_deep_col4() {
        let mut tree = crate::parse("a:\n  b:\n    - x\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Object(vec![
                ("k".into(), Value::Integer(1)),
                ("j".into(), Value::Integer(2)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a:\n  b:\n    - x\n    - k: 1\n      j: 2\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_front_multiline_map() {
        let mut tree = crate::parse("items:\n  - b\n").unwrap();
        let seq = block_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::Object(vec![
                ("k".into(), Value::Integer(1)),
                ("j".into(), Value::Integer(2)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  - k: 1\n    j: 2\n  - b\n");
        reparse(&tree);
    }

    #[test]
    fn block_insert_middle_multiline_map() {
        let mut tree = crate::parse("items:\n  - a\n  - c\n").unwrap();
        let seq = block_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::Object(vec![
                ("k".into(), Value::Integer(1)),
                ("j".into(), Value::Integer(2)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  - a\n  - k: 1\n    j: 2\n  - c\n");
        reparse(&tree);
    }

    #[test]
    fn block_push_nested_seq_value() {
        let mut tree = crate::parse("items:\n  - a\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Array(vec![
                Value::Integer(1),
                Value::Integer(2),
                Value::Integer(3),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(
            tree.emit(),
            "items:\n  - a\n  -\n    - 1\n    - 2\n    - 3\n"
        );
        reparse(&tree);
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(
            v,
            Value::Object(vec![(
                "items".into(),
                Value::Array(vec![
                    Value::String("a".into()),
                    Value::Array(vec![
                        Value::Integer(1),
                        Value::Integer(2),
                        Value::Integer(3)
                    ]),
                ]),
            )])
        );
    }

    #[test]
    fn block_push_string_quoted_when_needed() {
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("true".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "- a\n- 'true'\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_first() {
        let mut tree = crate::parse("- a\n- b\n- c\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "- b\n- c\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_middle() {
        let mut tree = crate::parse("- a\n- b\n- c\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "- a\n- c\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_last() {
        let mut tree = crate::parse("- a\n- b\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "- a\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_nested_indented() {
        let mut tree = crate::parse("items:\n  - a\n  - b\n  - c\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "items:\n  - a\n  - c\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_out_of_range_is_an_error() {
        let mut tree = crate::parse("- a\n- b\n").unwrap();
        let seq = block_seq(&tree);
        assert_eq!(
            remove_element(&mut tree, &seq, 5),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                5,
                2
            )))
        );
        assert_eq!(remove_element_if_present(&mut tree, &seq, 5), Ok(None));
        assert_eq!(tree.emit(), "- a\n- b\n");
    }

    #[test]
    fn wrong_kind_is_an_error() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = tree.root().descendants().nth(2).unwrap();
        assert_eq!(map.kind(), SyntaxKind::BLOCK_MAPPING);
        assert!(matches!(
            push_element(&mut tree, &map, &Value::Null, &LayoutOptions::default()),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Mapping,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "a: 1\n");
    }

    #[test]
    fn block_remove_only_item_collapses_to_flow_empty() {
        let mut tree = crate::parse("items:\n  - a\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "items: []\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_down_to_empty_then_push() {
        let mut tree = crate::parse("items:\n  - a\n").unwrap();
        let seq = block_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "items: []\n");

        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items: [b]\n");
        reparse(&tree);
    }

    #[test]
    fn block_remove_only_item_returns_live_flow_node() {
        let mut tree = crate::parse("items:\n  - a\n").unwrap();
        let seq = block_seq(&tree);
        let empty = remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "items: []\n");
        assert_eq!(empty.kind(), SyntaxKind::FLOW_SEQUENCE);

        let grown = push_element(
            &mut tree,
            &empty,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(grown.kind(), SyntaxKind::FLOW_SEQUENCE);
        assert_eq!(tree.emit(), "items: [b]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_with_spaces() {
        let mut tree = crate::parse("[a, b]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a, b, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_returns_live_node_for_chained_edit() {
        let mut tree = crate::parse("[a, b]\n").unwrap();
        let seq = flow_seq(&tree);
        let new = push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(new.kind(), SyntaxKind::FLOW_SEQUENCE);
        let n2 = push_element(
            &mut tree,
            &new,
            &Value::String("d".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(n2.kind(), SyntaxKind::FLOW_SEQUENCE);
        let out = tree.emit();
        assert_eq!(out, "[a, b, c, d]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_without_spaces() {
        let mut tree = crate::parse("[a,b]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a,b,c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_into_single() {
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a, b]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_at_front_with_spaces() {
        let mut tree = crate::parse("[b, c]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a, b, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_at_front_no_spaces() {
        let mut tree = crate::parse("[b,c]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a,b,c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_in_middle() {
        let mut tree = crate::parse("[a, c]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a, b, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_index_past_end_is_an_error() {
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = flow_seq(&tree);
        assert!(matches!(
            insert_element(
                &mut tree,
                &seq,
                2,
                &Value::Integer(2),
                &LayoutOptions::default()
            ),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange {
                index: 2,
                len: 1,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "[a]\n");
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a, 2]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_into_empty() {
        let mut tree = crate::parse("[]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_into_empty() {
        let mut tree = crate::parse("[]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("a".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_into_empty_with_inner_space() {
        for (src, want) in [("[ ]\n", "[a ]\n"), ("[\n]\n", "[a\n]\n")] {
            let mut tree = crate::parse(src).unwrap();
            let seq = flow_seq(&tree);
            insert_element(
                &mut tree,
                &seq,
                0,
                &Value::String("a".into()),
                &LayoutOptions::default(),
            )
            .unwrap();
            assert_eq!(tree.emit(), want);
            reparse(&tree);
        }
    }

    #[test]
    fn flow_push_continues_lines_after_a_comment() {
        let mut tree = crate::parse("[\n  a, # first\n  b\n]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a, # first\n  b,\n  c\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_into_empty_under_key() {
        let mut tree = crate::parse("items: []\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items: [1]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_first_with_spaces() {
        let mut tree = crate::parse("[a, b, c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[b, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_middle_with_spaces() {
        let mut tree = crate::parse("[a, b, c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "[a, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_last_with_spaces() {
        let mut tree = crate::parse("[a, b, c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 2).unwrap();
        assert_eq!(tree.emit(), "[a, b]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_first_no_spaces() {
        let mut tree = crate::parse("[a,b,c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[b,c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_last_no_spaces() {
        let mut tree = crate::parse("[a,b,c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 2).unwrap();
        assert_eq!(tree.emit(), "[a,b]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_only_item_leaves_empty() {
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_out_of_range_is_an_error() {
        let mut tree = crate::parse("[a, b]\n").unwrap();
        let seq = flow_seq(&tree);
        assert!(matches!(
            remove_element(&mut tree, &seq, 5),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange {
                index: 5,
                len: 2,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "[a, b]\n");
    }

    #[test]
    fn flow_remove_down_to_empty_then_push() {
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[]\n");
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[b]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_multiline_trailing_comma() {
        let mut tree = crate::parse("[\n  a,\n  b,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  b,\n  c,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_multiline_no_trailing_comma() {
        let mut tree = crate::parse("[\n  a,\n  b\n]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  b,\n  c\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_multiline_single_item() {
        let mut tree = crate::parse("[\n  a,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  b,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_multiline_four_space_indent() {
        let mut tree = crate::parse("[\n    a,\n    b,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n    a,\n    b,\n    c,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_multiline_under_key_preserves_indent() {
        let mut tree = crate::parse("items:\n  [\n    a,\n    b,\n  ]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "items:\n  [\n    a,\n    b,\n    c,\n  ]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_front_multiline() {
        let mut tree = crate::parse("[\n  a,\n  b,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            0,
            &Value::String("z".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  z,\n  a,\n  b,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_middle_multiline() {
        let mut tree = crate::parse("[\n  a,\n  c,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::String("b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  b,\n  c,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_before_last_multiline_no_trailing_comma() {
        let mut tree = crate::parse("[\n  a,\n  b\n]\n").unwrap();
        let seq = flow_seq(&tree);
        insert_element(
            &mut tree,
            &seq,
            1,
            &Value::String("x".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  x,\n  b\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_multiline_first() {
        let mut tree = crate::parse("[\n  a,\n  b,\n  c,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[\n  b,\n  c,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_multiline_middle() {
        let mut tree = crate::parse("[\n  a,\n  b,\n  c,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n  c,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_multiline_last_trailing_comma() {
        let mut tree = crate::parse("[\n  a,\n  b,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "[\n  a,\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_multiline_last_no_trailing_comma() {
        let mut tree = crate::parse("[\n  a,\n  b\n]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 1).unwrap();
        assert_eq!(tree.emit(), "[\n  a\n]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_multiline_only_item_collapses() {
        let mut tree = crate::parse("[\n  a,\n]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        assert_eq!(tree.emit(), "[]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_stray_newline_after_first_comma_falls_back_inline() {
        let mut tree = crate::parse("[a,\nb, c]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("d".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[a,\nb, c,d]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_push_leading_newline_only_falls_back_inline() {
        let mut tree = crate::parse("[\na, b]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::String("c".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[\na, b, c]\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_stray_newline_reparses() {
        let mut tree = crate::parse("[a,\nb, c]\n").unwrap();
        let seq = flow_seq(&tree);
        remove_element(&mut tree, &seq, 0).unwrap();
        reparse(&tree);
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(
            v,
            Value::Array(vec![Value::String("b".into()), Value::String("c".into())])
        );
    }

    #[test]
    fn block_inserted_value_reads_back() {
        let mut tree = crate::parse("- 1\n").unwrap();
        let seq = block_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(v, Value::Array(vec![Value::Integer(1), Value::Integer(2)]));
    }

    fn assert_flow_push_round_trips(value: Value) {
        let mut tree = crate::parse("[x]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(&mut tree, &seq, &value, &LayoutOptions::default()).unwrap();
        reparse(&tree);
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(v, Value::Array(vec![Value::String("x".into()), value]));
    }

    #[test]
    fn flow_push_string_with_comma_no_data_loss() {
        assert_flow_push_round_trips(Value::String("a,b".into()));
    }

    #[test]
    fn flow_push_string_with_close_bracket_no_panic() {
        assert_flow_push_round_trips(Value::String("a]b".into()));
    }

    #[test]
    fn flow_push_string_with_close_brace() {
        assert_flow_push_round_trips(Value::String("a}b".into()));
    }

    #[test]
    fn flow_push_string_with_colon_space() {
        assert_flow_push_round_trips(Value::String("a: b".into()));
    }

    #[test]
    fn flow_push_map_with_hostile_key_round_trips() {
        assert_flow_push_round_trips(Value::Object(vec![("a: b".into(), Value::Integer(1))]));
    }

    #[test]
    fn flow_push_map_with_comma_key_and_value() {
        assert_flow_push_round_trips(Value::Object(vec![(
            "k,1".into(),
            Value::String("v,2".into()),
        )]));
    }

    #[test]
    fn flow_inserted_nested_seq_reads_back() {
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = flow_seq(&tree);
        push_element(
            &mut tree,
            &seq,
            &Value::Array(vec![Value::Integer(1), Value::Integer(2)]),
            &LayoutOptions::default(),
        )
        .unwrap();
        reparse(&tree);
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(
            v,
            Value::Array(vec![
                Value::String("a".into()),
                Value::Array(vec![Value::Integer(1), Value::Integer(2)])
            ])
        );
    }
}
