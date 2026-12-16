use itocore::RemoveOptions;

use crate::SyntaxTree;
use crate::edit::collection::{Fragment, Target};
use crate::edit::units::MAPPING;
use crate::edit::{EditError, flow};
use crate::layout::{LayoutOptions, Widths};
use crate::style::Style;
use crate::syntax::SyntaxNode;
use crate::value::Value;

pub fn insert_member<'v>(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
    key: impl Into<Value>,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(
        tree,
        map,
        Some(index),
        key.into(),
        value.into(),
        layout,
        "insert_member",
    )
}

pub fn push_member<'v>(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    key: impl Into<Value>,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(
        tree,
        map,
        None,
        key.into(),
        value.into(),
        layout,
        "push_member",
    )
}

fn insert_fragment(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: Option<usize>,
    key: Value,
    value: crate::Fragment<'_, Value>,
    layout: &LayoutOptions,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let widths = layout.checked()?;
    match value {
        crate::Fragment::Value(v) => insert(tree, map, index, &key, v.clone(), widths, operation),
        crate::Fragment::Text(text) => {
            crate::edit::paths::insert_text_at(tree, map, index, Some(key), text, layout)
        }
    }
}

pub fn remove_member(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
) -> Result<SyntaxNode, EditError> {
    remove_member_with(tree, map, index, &RemoveOptions::default())
}

pub fn remove_member_with(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
    options: &RemoveOptions,
) -> Result<SyntaxNode, EditError> {
    let target = Target::resolve(tree, map, MAPPING, "remove_member")?;
    let index = target.remove_index(index)?;
    remove(tree, &target, index, options)
}

pub fn remove_member_if_present(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: usize,
) -> Result<Option<SyntaxNode>, EditError> {
    let target = Target::resolve(tree, map, MAPPING, "remove_member_if_present")?;
    if index >= target.len() {
        return Ok(None);
    }
    remove(tree, &target, index, &RemoveOptions::default()).map(Some)
}

fn insert(
    tree: &mut SyntaxTree,
    map: &SyntaxNode,
    index: Option<usize>,
    key: &Value,
    value: Value,
    layout: Widths,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let target = Target::resolve(tree, map, MAPPING, operation)?.with_layout(layout);
    let index = target.insert_index(index)?;
    let style = target.style(Some(key), &value, layout);
    let fragment = Fragment::map_entry(key, &value, &style)?;
    let patches = if target.is_block() {
        target.block_insert(index, &fragment)?
    } else {
        let core = flow_entry_text(key, &value, &style)?;
        target.flow_insert(flow::MAPPING, index, &core, &style)?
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
        flow::remove(&target.node, index, flow::MAPPING, target.nl)
    };
    target.commit_remove(tree, index, patches)
}

pub(crate) fn flow_entry_text(
    key: &Value,
    value: &Value,
    style: &Style,
) -> Result<String, EditError> {
    Value::flow_entry_text(key, value, style).map_err(EditError::from)
}

pub(crate) fn flow_value_text(value: &Value, style: &Style) -> Result<String, EditError> {
    value.flow_text_styled(style).map_err(EditError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{AstNode, Scalar};
    use crate::syntax::SyntaxKind;

    fn map_node(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
            .expect("block mapping")
    }

    fn flow_map_node(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::FLOW_MAPPING)
            .expect("flow mapping")
    }

    fn reparse(tree: &SyntaxTree) {
        crate::parse(&tree.emit()).expect("emitted text must reparse");
    }

    #[test]
    fn insert_keys_of_every_kind() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        let map = push_member(
            &mut tree,
            &map,
            Value::Integer(1),
            &Value::String("int".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        let map = push_member(
            &mut tree,
            &map,
            "1",
            &Value::String("str".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        let map = push_member(
            &mut tree,
            &map,
            Value::Null,
            &Value::Null,
            &LayoutOptions::default(),
        )
        .unwrap();
        let key = Value::Array(vec!["x".into(), Value::Integer(2)]);
        let map = insert_member(
            &mut tree,
            &map,
            1,
            key.clone(),
            &Value::Array(vec![Value::Integer(3)]),
            &LayoutOptions::default(),
        )
        .unwrap();
        push_member(
            &mut tree,
            &map,
            String::from("s"),
            &Value::Bool(true),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(
            tree.emit(),
            "a: 1\n? [x, 2]\n:\n  - 3\n1: int\n'1': str\nnull: null\ns: true\n"
        );
        reparse(&tree);
        assert_eq!(
            Value::from_tree(&tree).unwrap(),
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                (key, Value::Array(vec![Value::Integer(3)])),
                (Value::Integer(1), "int".into()),
                ("1".into(), "str".into()),
                (Value::Null, Value::Null),
                ("s".into(), Value::Bool(true)),
            ])
        );
    }

    #[test]
    fn flow_insert_keys_of_every_kind() {
        let mut tree = crate::parse("{a: 1}\n").unwrap();
        let map = flow_map_node(&tree);
        let map = push_member(
            &mut tree,
            &map,
            Value::Integer(1),
            &Value::String("1".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        let key = Value::Object(vec![("k".into(), Value::Array(vec![]))]);
        push_member(
            &mut tree,
            &map,
            key.clone(),
            &Value::Null,
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1, 1: '1', ? {k: []}: null}\n");
        assert_eq!(
            Value::from_tree(&tree).unwrap(),
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                (Value::Integer(1), "1".into()),
                (key, Value::Null),
            ])
        );
    }

    #[test]
    fn insert_past_the_nesting_limit_is_an_error() {
        let limit = crate::ParseOptions::DEFAULT_MAX_DEPTH;
        let nest = |levels: usize| {
            let mut v = Value::Integer(1);
            for _ in 0..levels {
                v = Value::Array(vec![v]);
            }
            v
        };

        for source in ["a: 1\n", "{a: 1}\n", "k:\n  a: 1\n"] {
            let node = |tree: &SyntaxTree| {
                tree.root()
                    .descendants()
                    .filter(|n| {
                        matches!(
                            n.kind(),
                            SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING
                        )
                    })
                    .last()
                    .unwrap()
            };
            let depth = if source.starts_with("k:") { 2 } else { 1 };
            let mut tree = crate::parse(source).unwrap();
            for (key, value) in [
                (Value::from("new"), nest(limit - depth + 1)),
                (nest(limit - depth + 1), Value::Null),
            ] {
                let map = node(&tree);
                let err = push_member(&mut tree, &map, key, &value, &LayoutOptions::default())
                    .unwrap_err();
                assert!(
                    matches!(err, EditError::InvalidInput(_)),
                    "{source:?}: {err}"
                );
                assert_eq!(tree.emit(), source);
            }

            let map = node(&tree);
            push_member(
                &mut tree,
                &map,
                "new",
                &nest(limit - depth),
                &LayoutOptions::default(),
            )
            .unwrap();
            reparse(&tree);
        }
    }

    #[test]
    fn insert_at_end() {
        let mut tree = crate::parse("a: 1\nb: 2\n").unwrap();
        let map = map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "c",
            &Value::Integer(3),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nb: 2\nc: 3\n");
        reparse(&tree);
    }

    #[test]
    fn insert_at_front() {
        let mut tree = crate::parse("b: 2\n").unwrap();
        let map = map_node(&tree);
        insert_member(
            &mut tree,
            &map,
            0,
            "a",
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nb: 2\n");
    }

    #[test]
    fn insert_string_value_quoted_when_needed() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "b",
            &Value::String("true".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nb: 'true'\n");
    }

    #[test]
    fn insert_nested_map_value() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "b",
            &Value::Object(vec![("c".into(), Value::Integer(2))]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nb:\n  c: 2\n");
        reparse(&tree);
    }

    #[test]
    fn insert_into_nested_mapping_indents() {
        let mut tree = crate::parse("outer:\n  a: 1\n").unwrap();

        let inner = tree
            .root()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
            .nth(1)
            .expect("inner map");
        push_member(
            &mut tree,
            &inner,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "outer:\n  a: 1\n  b: 2\n");
        reparse(&tree);
    }

    #[test]
    fn insert_multiline_map_value_nested_indents() {
        let mut tree = crate::parse("outer:\n  a: 1\n").unwrap();
        let inner = tree
            .root()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
            .nth(1)
            .expect("inner map");
        push_member(
            &mut tree,
            &inner,
            "b",
            &Value::Object(vec![
                ("c".into(), Value::Integer(2)),
                ("d".into(), Value::Integer(3)),
            ]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "outer:\n  a: 1\n  b:\n    c: 2\n    d: 3\n");
        reparse(&tree);
    }

    #[test]
    fn insert_returns_live_node_for_chained_edit() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        let new = push_member(
            &mut tree,
            &map,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(new.kind(), SyntaxKind::BLOCK_MAPPING);
        let n2 = push_member(
            &mut tree,
            &new,
            "c",
            &Value::Integer(3),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(n2.kind(), SyntaxKind::BLOCK_MAPPING);
        assert_eq!(tree.emit(), "a: 1\nb: 2\nc: 3\n");
        reparse(&tree);
    }

    #[test]
    fn remove_middle_entry() {
        let mut tree = crate::parse("a: 1\nb: 2\nc: 3\n").unwrap();
        let map = map_node(&tree);
        remove_member(&mut tree, &map, 1).unwrap();
        assert_eq!(tree.emit(), "a: 1\nc: 3\n");
        reparse(&tree);
    }

    #[test]
    fn remove_last_entry() {
        let mut tree = crate::parse("a: 1\nb: 2\n").unwrap();
        let map = map_node(&tree);
        remove_member(&mut tree, &map, 1).unwrap();
        assert_eq!(tree.emit(), "a: 1\n");
        reparse(&tree);
    }

    #[test]
    fn remove_out_of_range_is_an_error() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        assert_eq!(
            remove_member(&mut tree, &map, 5),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                5,
                1
            )))
        );
        assert_eq!(remove_member_if_present(&mut tree, &map, 5), Ok(None));
        assert_eq!(tree.emit(), "a: 1\n");
    }

    #[test]
    fn insert_past_the_end_is_an_error() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        assert_eq!(
            insert_member(
                &mut tree,
                &map,
                2,
                "b",
                &Value::Integer(2),
                &LayoutOptions::default()
            ),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                2,
                1
            )))
        );
        assert_eq!(tree.emit(), "a: 1\n");
        insert_member(
            &mut tree,
            &map,
            1,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nb: 2\n");
    }

    #[test]
    fn wrong_kind_is_an_error() {
        let mut tree = crate::parse("- a\n").unwrap();
        let seq = tree.root().descendants().nth(2).unwrap();
        assert_eq!(seq.kind(), SyntaxKind::BLOCK_SEQUENCE);
        assert!(matches!(
            push_member(
                &mut tree,
                &seq,
                "k",
                &Value::Null,
                &LayoutOptions::default()
            ),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Sequence,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "- a\n");
    }

    #[test]
    fn remove_only_entry_collapses_to_flow_empty_under_key() {
        let mut tree = crate::parse("key:\n  a: 1\n").unwrap();

        let inner = tree
            .root()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
            .nth(1)
            .expect("inner map");
        remove_member(&mut tree, &inner, 0).unwrap();
        assert_eq!(tree.emit(), "key: {}\n");
        reparse(&tree);
    }

    #[test]
    fn remove_only_entry_root_collapses_to_flow_empty() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        remove_member(&mut tree, &map, 0).unwrap();
        assert_eq!(tree.emit(), "{}\n");
        reparse(&tree);
    }

    #[test]
    fn remove_only_entry_returns_live_flow_node() {
        let mut tree = crate::parse("key:\n  a: 1\n").unwrap();
        let inner = tree
            .root()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING)
            .nth(1)
            .expect("inner map");
        let empty = remove_member(&mut tree, &inner, 0).unwrap();
        assert_eq!(tree.emit(), "key: {}\n");
        assert_eq!(empty.kind(), SyntaxKind::FLOW_MAPPING);

        let grown = push_member(
            &mut tree,
            &empty,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(grown.kind(), SyntaxKind::FLOW_MAPPING);
        assert_eq!(tree.emit(), "key: {b: 2}\n");
        reparse(&tree);
    }

    #[test]
    fn inserted_entry_is_readable() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();

        let scalar = tree
            .root()
            .descendants()
            .filter_map(Scalar::cast)
            .find(|s| s.text().as_deref() == Some("2"));
        assert!(scalar.is_some());
    }

    #[test]
    fn flow_insert_at_end_with_spaces() {
        let mut tree = crate::parse("{a: 1, b: 2}\n").unwrap();
        let map = flow_map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "c",
            &Value::Integer(3),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1, b: 2, c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_at_end_tight() {
        let mut tree = crate::parse("{a: 1,b: 2}\n").unwrap();
        let map = flow_map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "c",
            &Value::Integer(3),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1,b: 2,c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_at_front() {
        let mut tree = crate::parse("{b: 2, c: 3}\n").unwrap();
        let map = flow_map_node(&tree);
        insert_member(
            &mut tree,
            &map,
            0,
            "a",
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1, b: 2, c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_into_empty() {
        let mut tree = crate::parse("{}\n").unwrap();
        let map = flow_map_node(&tree);
        insert_member(
            &mut tree,
            &map,
            0,
            "a",
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "{a: 1}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_insert_into_empty_under_key() {
        let mut tree = crate::parse("m: {}\n").unwrap();
        let map = flow_map_node(&tree);
        insert_member(
            &mut tree,
            &map,
            0,
            "a",
            &Value::Integer(1),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "m: {a: 1}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_first_with_spaces() {
        let mut tree = crate::parse("{a: 1, b: 2, c: 3}\n").unwrap();
        let map = flow_map_node(&tree);
        remove_member(&mut tree, &map, 0).unwrap();
        assert_eq!(tree.emit(), "{b: 2, c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_middle_with_spaces() {
        let mut tree = crate::parse("{a: 1, b: 2, c: 3}\n").unwrap();
        let map = flow_map_node(&tree);
        remove_member(&mut tree, &map, 1).unwrap();
        assert_eq!(tree.emit(), "{a: 1, c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_last_with_spaces() {
        let mut tree = crate::parse("{a: 1, b: 2, c: 3}\n").unwrap();
        let map = flow_map_node(&tree);
        remove_member(&mut tree, &map, 2).unwrap();
        assert_eq!(tree.emit(), "{a: 1, b: 2}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_tight() {
        let mut tree = crate::parse("{a: 1,b: 2,c: 3}\n").unwrap();
        let map = flow_map_node(&tree);
        remove_member(&mut tree, &map, 0).unwrap();
        assert_eq!(tree.emit(), "{b: 2,c: 3}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_only_entry_leaves_empty() {
        let mut tree = crate::parse("{a: 1}\n").unwrap();
        let map = flow_map_node(&tree);
        remove_member(&mut tree, &map, 0).unwrap();
        assert_eq!(tree.emit(), "{}\n");
        reparse(&tree);
    }

    #[test]
    fn flow_remove_out_of_range_is_an_error() {
        let mut tree = crate::parse("{a: 1, b: 2}\n").unwrap();
        let map = flow_map_node(&tree);
        assert!(matches!(
            remove_member(&mut tree, &map, 5),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange {
                index: 5,
                len: 2,
                ..
            }))
        ));
        assert_eq!(tree.emit(), "{a: 1, b: 2}\n");
    }

    fn assert_flow_insert_round_trips(key: &str, value: Value) {
        let mut tree = crate::parse("{x: 0}\n").unwrap();
        let map = flow_map_node(&tree);
        push_member(&mut tree, &map, key, &value, &LayoutOptions::default()).unwrap();
        reparse(&tree);
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(
            v,
            Value::Object(vec![("x".into(), Value::Integer(0)), (key.into(), value)])
        );
    }

    #[test]
    fn flow_insert_hostile_key_colon_space() {
        assert_flow_insert_round_trips("a: b", Value::Integer(1));
    }

    #[test]
    fn flow_insert_hostile_key_and_value_comma() {
        assert_flow_insert_round_trips("k,1", Value::String("v,2".into()));
    }

    #[test]
    fn flow_insert_value_with_close_brace() {
        assert_flow_insert_round_trips("k", Value::String("a}b".into()));
    }

    #[test]
    fn flow_insert_nested_map_value_reads_back() {
        assert_flow_insert_round_trips(
            "m",
            Value::Object(vec![("a: b".into(), Value::Integer(1))]),
        );
    }

    #[test]
    fn block_inserted_value_reads_back() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = map_node(&tree);
        push_member(
            &mut tree,
            &map,
            "b",
            &Value::Integer(2),
            &LayoutOptions::default(),
        )
        .unwrap();
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(
            v,
            Value::Object(vec![
                ("a".into(), Value::Integer(1)),
                ("b".into(), Value::Integer(2))
            ])
        );
    }
}
