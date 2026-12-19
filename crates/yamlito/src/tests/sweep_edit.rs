use crate::ast::{AstNode, Node, Stream};
use crate::edit::node::{
    insert_element, insert_member, push_element, push_member, remove_element, remove_member,
    rename_key_at, replace_value, set_collection_style,
};
use crate::edit::{CollectionStyle, EditError};
use crate::tests::common::{Collection, Doc, Report};
use crate::{SyntaxNode, SyntaxTree, Value};

#[derive(Clone, Copy, PartialEq)]
enum Family {
    InsertMap,
    RemoveMap,
    InsertSeq,
    RemoveSeq,

    ReplaceMap,

    ReplaceSeq,
    RenameKey,
}

fn inserted_values() -> Vec<Value> {
    vec![
        Value::Integer(7),
        Value::String("new".into()),
        Value::String("multi\nline".into()),
        Value::Null,
        Value::Array(vec![]),
        Value::Object(vec![]),
        Value::Array(vec![
            Value::Integer(1),
            Value::Object(vec![("x".into(), Value::String("y: z".into()))]),
        ]),
        Value::Object(vec![
            ("k1".into(), Value::Array(vec![Value::Bool(true)])),
            (
                "k 2".into(),
                Value::Object(vec![("d".into(), Value::Float(1.5))]),
            ),
        ]),
    ]
}

fn inserted_key(n: usize) -> Value {
    match n {
        1 => Value::Integer(7),
        2 => Value::String("7".into()),
        3 => Value::Null,
        4 => Value::Array(vec![Value::String("k".into()), Value::Integer(1)]),
        5 => Value::Object(vec![(Value::Array(vec![]), Value::String("a, b".into()))]),
        _ => Value::String(format!("new{n}")),
    }
}

const PARSER_GAPS: &[(Family, &str, &str)] = &[(
    Family::RenameKey,
    "---\n{ \"foo\" # comment\n  :bar }\n",
    "a comment between a key and its `:`",
)];

const UNRESOLVED: &[&str] = &[
    "a: *nope\nb: 1\n",
    "- *nope\n- x\n- [*nope, {k: *other}]\n",
    "a: &x\n  b: *x\n  c: 1\n",
    "&x [a, *x]\n",
    "- &x\n  - *x\n  - b\n",
    "a: &x 1\nb: &x 2\nc: *x\n",
    "a: *x\nb: &x 1\n",
    "*nope : 1\nb: 2\n",
    "{a: *nope, b: &y [*y], &y c: *y}\n",
    "--- &x\na: *x\n--- \nb: *x\n",
];

fn corpus() -> Vec<Doc> {
    let mut docs = crate::tests::common::decodable_corpus();
    for source in UNRESOLVED {
        let tree = crate::parse(source).expect("an UNRESOLVED document parses");
        let value =
            crate::tests::common::structure(&tree).expect("an UNRESOLVED document has a shape");
        docs.push(Doc {
            source: source.to_string(),
            tree,
            value,
        });
    }
    docs
}

#[test]
fn unresolved_documents_do_not_decode() {
    let mut undecodable = 0;
    for source in UNRESOLVED {
        let tree = crate::parse(source).expect("parses");
        crate::tests::common::structure(&tree).expect("has a shape");
        if Value::from_stream(&tree).is_err() {
            undecodable += 1;
        }
    }
    assert_eq!(undecodable, UNRESOLVED.len() - 1);
}

type TreeOp = Box<dyn Fn(&mut SyntaxTree, &SyntaxNode) -> Result<SyntaxNode, EditError>>;

#[derive(Clone, Copy)]
enum RemovedComments {
    None,
    Entry(usize),
    Replace(usize),
    Key(usize),
}

struct Op {
    name: String,
    tree: TreeOp,
    model: Box<dyn Fn(&mut Value)>,
    removed_comments: RemovedComments,
}

fn replaced(old: &Value, new: &Value) -> Value {
    let scalar = |v: &Value| match v {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) | Value::String(_) => {
            true
        }
        Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => false,
    };
    if !scalar(old.without_tag()) || !scalar(new) {
        return new.clone();
    }
    let mut out = new.clone();
    let core = |tag: &str| {
        tag.strip_prefix("tag:yaml.org,2002:").is_some_and(|name| {
            matches!(
                name,
                "str" | "int" | "float" | "bool" | "null" | "map" | "seq"
            )
        })
    };
    if let Some(tag) = old.tag().filter(|t| !core(t)) {
        out = Value::Tagged(tag.to_string(), Box::new(out));
    }
    if let Value::Anchored(name, _) = old {
        out = Value::Anchored(name.clone(), Box::new(out));
    }
    out
}

fn entry_nodes(collection: &SyntaxNode, index: usize) -> (Option<SyntaxNode>, Option<SyntaxNode>) {
    let node = Node::cast(collection.clone()).expect("a collection node");
    let syntax = |n: Option<Node>| n.map(|n| n.syntax().clone());
    match node.as_mapping() {
        Some(mapping) => match mapping.pairs().nth(index) {
            Some((key, value)) => (syntax(key), syntax(value)),
            None => (None, None),
        },
        None => (
            None,
            syntax(node.as_sequence().and_then(|s| s.iter().nth(index))),
        ),
    }
}

fn some_entries(len: usize) -> Vec<usize> {
    let mut positions = vec![0, len / 2, len.saturating_sub(1)];
    positions.dedup();
    positions.retain(|i| *i < len);
    positions
}

fn position(index: usize, len: usize) -> &'static str {
    if index == 0 {
        "first"
    } else if index == len {
        "end"
    } else {
        "middle"
    }
}

fn ops_for(family: Family, len: usize, target: &Collection, value: &Value) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut positions = vec![0, len / 2, len];
    positions.dedup();
    match family {
        Family::InsertMap => {
            for &index in &positions {
                for (n, value) in inserted_values().into_iter().enumerate() {
                    let key = inserted_key(n);
                    let (key2, value2) = (key.clone(), value.clone());
                    ops.push(Op {
                        name: format!("insert_member[{}]", position(index, len)),
                        removed_comments: RemovedComments::None,
                        tree: Box::new(move |tree, node| {
                            insert_member(
                                tree,
                                node,
                                index,
                                key.clone(),
                                &value,
                                &crate::LayoutOptions::default(),
                            )
                        }),
                        model: Box::new(move |v| match v {
                            Value::Object(pairs) => {
                                pairs.insert(index, (key2.clone(), value2.clone()))
                            }
                            other => panic!("not a mapping: {other:?}"),
                        }),
                    });
                }
            }
        }
        Family::InsertSeq => {
            for &index in &positions {
                for value in inserted_values() {
                    let value2 = value.clone();
                    ops.push(Op {
                        name: format!("insert_element[{}]", position(index, len)),
                        removed_comments: RemovedComments::None,
                        tree: Box::new(move |tree, node| {
                            insert_element(
                                tree,
                                node,
                                index,
                                &value,
                                &crate::LayoutOptions::default(),
                            )
                        }),
                        model: Box::new(move |v| match v {
                            Value::Array(items) => items.insert(index, value2.clone()),
                            other => panic!("not a sequence: {other:?}"),
                        }),
                    });
                }
            }
        }
        Family::RemoveMap => {
            for index in 0..len {
                ops.push(Op {
                    name: format!("remove_member{}", if len == 1 { "[last]" } else { "" }),
                    removed_comments: RemovedComments::Entry(index),
                    tree: Box::new(move |tree, node| remove_member(tree, node, index)),
                    model: Box::new(move |v| match v {
                        Value::Object(pairs) => {
                            pairs.remove(index);
                        }
                        other => panic!("not a mapping: {other:?}"),
                    }),
                });
            }
        }
        Family::RemoveSeq => {
            for index in 0..len {
                ops.push(Op {
                    name: format!("remove_element{}", if len == 1 { "[last]" } else { "" }),
                    removed_comments: RemovedComments::Entry(index),
                    tree: Box::new(move |tree, node| remove_element(tree, node, index)),
                    model: Box::new(move |v| match v {
                        Value::Array(items) => {
                            items.remove(index);
                        }
                        other => panic!("not a sequence: {other:?}"),
                    }),
                });
            }
        }
        Family::ReplaceMap | Family::ReplaceSeq => {
            for index in some_entries(len) {
                if entry_nodes(&target.node, index).1.is_none() {
                    continue;
                }
                for new in inserted_values() {
                    let new2 = new.clone();
                    ops.push(Op {
                        name: "replace_value".to_string(),
                        removed_comments: RemovedComments::Replace(index),
                        tree: Box::new(move |tree, node| {
                            let value = entry_nodes(node, index).1.expect("a value node");
                            replace_value(tree, &value, &new, &crate::LayoutOptions::default())
                        }),
                        model: Box::new(move |v| match v {
                            Value::Object(pairs) => {
                                pairs[index].1 = replaced(&pairs[index].1, &new2)
                            }
                            Value::Array(items) => items[index] = replaced(&items[index], &new2),
                            other => panic!("not a collection: {other:?}"),
                        }),
                    });
                }
            }
        }
        Family::RenameKey => {
            let Value::Object(pairs) = value else {
                panic!("not a mapping: {value:?}")
            };
            for index in some_entries(len) {
                if entry_nodes(&target.node, index).0.is_none() {
                    continue;
                }
                for n in 0..6 {
                    let new = inserted_key(n);

                    if pairs
                        .iter()
                        .enumerate()
                        .any(|(i, (key, _))| i != index && key.key_eq(&new))
                    {
                        continue;
                    }
                    let new2 = new.clone();
                    ops.push(Op {
                        name: "rename_key_at".to_string(),
                        removed_comments: RemovedComments::Key(index),
                        tree: Box::new(move |tree, node| {
                            rename_key_at(tree, node, index, new.clone())
                        }),
                        model: Box::new(move |v| match v {
                            Value::Object(pairs) => {
                                pairs[index].0 = replaced(&pairs[index].0, &new2)
                            }
                            other => panic!("not a mapping: {other:?}"),
                        }),
                    });
                }
            }
        }
    }
    ops
}

fn comment_texts(tree: &SyntaxTree) -> Vec<String> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| token.kind() == crate::SyntaxKind::COMMENT)
        .map(|token| token.text().to_string())
        .collect()
}

fn comments_in(node: &SyntaxNode) -> Vec<String> {
    node.descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| token.kind() == crate::SyntaxKind::COMMENT)
        .map(|token| token.text().to_string())
        .collect()
}

fn entry_node(collection: &SyntaxNode, index: usize) -> Option<SyntaxNode> {
    let (mapping, block) = match collection.kind() {
        crate::SyntaxKind::BLOCK_MAPPING => (true, true),
        crate::SyntaxKind::FLOW_MAPPING => (true, false),
        crate::SyntaxKind::BLOCK_SEQUENCE => (false, true),
        crate::SyntaxKind::FLOW_SEQUENCE => (false, false),
        _ => return None,
    };
    let entry_kind = match (mapping, block) {
        (true, true) => crate::SyntaxKind::BLOCK_MAPPING_ENTRY,
        (true, false) => crate::SyntaxKind::FLOW_MAPPING_ENTRY,
        (false, true) => crate::SyntaxKind::BLOCK_SEQUENCE_ENTRY,
        (false, false) => crate::SyntaxKind::FLOW_SEQUENCE_ENTRY,
    };
    collection
        .children()
        .filter(|child| child.kind() == entry_kind)
        .nth(index)
}

fn entry_count(collection: &SyntaxNode) -> usize {
    let (mapping, block) = match collection.kind() {
        crate::SyntaxKind::BLOCK_MAPPING => (true, true),
        crate::SyntaxKind::FLOW_MAPPING => (true, false),
        crate::SyntaxKind::BLOCK_SEQUENCE => (false, true),
        crate::SyntaxKind::FLOW_SEQUENCE => (false, false),
        _ => return 0,
    };
    let entry_kind = match (mapping, block) {
        (true, true) => crate::SyntaxKind::BLOCK_MAPPING_ENTRY,
        (true, false) => crate::SyntaxKind::FLOW_MAPPING_ENTRY,
        (false, true) => crate::SyntaxKind::BLOCK_SEQUENCE_ENTRY,
        (false, false) => crate::SyntaxKind::FLOW_SEQUENCE_ENTRY,
    };
    collection
        .children()
        .filter(|child| child.kind() == entry_kind)
        .count()
}

fn last_significant_token(node: &SyntaxNode) -> Option<crate::SyntaxToken> {
    let start = node.text_range().start();
    let mut current = crate::syntax::tree_utils::last_token(node);
    while let Some(token) = current {
        if !token.kind().is_trivia() {
            return Some(token);
        }
        current = crate::syntax::tree_utils::prev_token(&token)
            .filter(|prev| prev.text_range().start() >= start);
    }
    None
}

/// Comments that live inside an entry's removed lines: anything before the
/// entry's last real token, plus a trailing comment on that same line. A
/// comment written on a later line is not part of the removed range even if
/// the parser attached it to the entry node after a block scalar.
fn entry_core_comments(source: &str, entry: &SyntaxNode) -> Vec<String> {
    let Some(last) = last_significant_token(entry) else {
        return comments_in(entry);
    };
    let end = usize::from(last.text_range().end());
    let cut = if source[..end].ends_with(['\n', '\r']) {
        end
    } else {
        end + source[end..]
            .find(['\n', '\r'])
            .unwrap_or(source.len() - end)
    };
    entry
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| token.kind() == crate::SyntaxKind::COMMENT)
        .filter(|token| usize::from(token.text_range().start()) < cut)
        .map(|token| token.text().to_string())
        .collect()
}

fn leading_comments(tree: &SyntaxTree, entry: &SyntaxNode) -> Vec<String> {
    let Some((start, end)) = crate::ast::leading_span(entry) else {
        return Vec::new();
    };
    tree.root()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| token.kind() == crate::SyntaxKind::COMMENT)
        .filter(|token| {
            let at = usize::from(token.text_range().start());
            at >= start && at < end
        })
        .map(|token| token.text().to_string())
        .collect()
}

fn removed_comments_for(
    doc: &Doc,
    collection: &SyntaxNode,
    removed: RemovedComments,
) -> Vec<String> {
    match removed {
        RemovedComments::None => Vec::new(),
        RemovedComments::Replace(index) => entry_node(collection, index)
            .map(|entry| comments_in(&entry))
            .unwrap_or_default(),
        RemovedComments::Key(index) => entry_nodes(collection, index)
            .0
            .map(|node| comments_in(&node))
            .unwrap_or_default(),
        RemovedComments::Entry(index) => {
            let Some(entry) = entry_node(collection, index) else {
                return Vec::new();
            };
            let flow = collection.kind().is_flow();
            if flow && entry_count(collection) == 1 {
                return comments_in(collection);
            }
            let mut comments = if flow {
                comments_in(&entry)
            } else {
                entry_core_comments(&doc.source, &entry)
            };
            if !flow && entry_count(collection) > 1 {
                comments.extend(leading_comments(&doc.tree, &entry));
            }
            comments
        }
    }
}

fn comment_counts(comments: &[String]) -> std::collections::BTreeMap<String, usize> {
    let mut counts = std::collections::BTreeMap::new();
    for comment in comments {
        *counts.entry(comment.clone()).or_insert(0) += 1;
    }
    counts
}

fn without_comments(mut comments: Vec<String>, removed: &[String]) -> Vec<String> {
    comments.sort();
    for text in removed {
        if let Some(index) = comments.iter().position(|comment| comment == text) {
            comments.remove(index);
        }
    }
    comments
}

fn run_op(doc: &Doc, may_refuse: bool, target: &Collection, op: &Op, report: &mut Report) -> bool {
    let category = |what: &str| format!("{} {:?}: {what}", op.name, target.node.kind());
    let before_comments = comment_texts(&doc.tree);
    let allowed_comments = removed_comments_for(doc, &target.node, op.removed_comments);
    let expected_comments = without_comments(before_comments.clone(), &allowed_comments);
    let mut tree = doc.tree.clone();
    let (output, returned) = match crate::tests::common::catch(|| {
        let result = (op.tree)(&mut tree, &target.node);
        (result, tree.emit())
    }) {
        Ok((Ok(live), output)) => {
            if !live.ancestors().any(|n| &n == tree.root()) {
                report.checked();
                report.fail(
                    category("returned node is not in the tree"),
                    format!("{:?}", doc.source),
                );
            }
            (output, Some(live.clone()))
        }

        Ok((Err(refusal), output)) => {
            report.checked();
            let example = format!("{:?}: {refusal}", doc.source);
            if output != doc.source {
                report.fail(category("refused, but the tree changed"), example);
            } else if !may_refuse {
                let what = format!("refused ({})", refusal_kind(&refusal));
                report.fail(category(&what), example);
            }
            return true;
        }
        Err(panic) => {
            report.checked();
            report.fail(
                category(&format!("panic: {panic}")),
                format!("{:?}", doc.source),
            );
            return false;
        }
    };
    let example = format!("{:?} -> {output:?}", doc.source);

    let after_comments = without_comments(comment_texts(&tree), &[]);
    let before_counts = comment_counts(&before_comments);
    let after_counts = comment_counts(&after_comments);
    let expected_counts = comment_counts(&expected_comments);
    let missing: Vec<(String, usize)> = expected_counts
        .iter()
        .filter_map(|(text, want)| {
            let got = after_counts.get(text).copied().unwrap_or(0);
            (got < *want).then(|| (text.clone(), *want - got))
        })
        .collect();
    let extra: Vec<(String, usize)> = after_counts
        .iter()
        .filter_map(|(text, got)| {
            let limit = if matches!(op.removed_comments, RemovedComments::Replace(_)) {
                before_counts.get(text).copied().unwrap_or(0)
            } else {
                expected_counts.get(text).copied().unwrap_or(0)
            };
            (*got > limit).then(|| (text.clone(), *got - limit))
        })
        .collect();
    if !missing.is_empty() || !extra.is_empty() {
        report.checked();
        report.fail(
            category("comments lost or duplicated"),
            format!("{example}; missing {missing:?}, extra {extra:?}"),
        );
    }

    let mut expected = doc.value.clone();
    (op.model)(crate::tests::common::value_at(&mut expected, &target.path));

    let outcome = crate::tests::common::reparse(&output).and_then(|(reparsed, value)| {
        if crate::tests::common::same_value(&value, &expected) {
            Ok(reparsed)
        } else {
            Err("output has the wrong value".to_string())
        }
    });
    match outcome {
        Ok(_) => {
            report.checked();
            let Some(new_target) = crate::tests::common::node_at_path(&tree, &target.path) else {
                report.fail(
                    category("edited collection is missing at its expected path"),
                    example,
                );
                return false;
            };
            if let Some(live) = &returned
                && !live.ancestors().any(|n| n == new_target)
            {
                report.fail(
                    category("returned node is not at the expected collection path"),
                    &example,
                );
            }
            if let Err(what) =
                crate::tests::common::check_locality(&doc.tree, &target.node, &tree, &new_target)
            {
                report.fail(category(&what), example);
            }
        }
        Err(what) => {
            report.checked();
            report.fail(category(&what), example);
        }
    }
    false
}

fn refusal_text(e: &EditError) -> Option<&str> {
    match e {
        EditError::Internal(i) => Some(&i.message),
        EditError::Unrepresentable(u) => Some(&u.reason),
        EditError::InvalidInput(i) => Some(&i.reason),
        _ => None,
    }
}

fn refusal_kind(refusal: &EditError) -> String {
    match refusal {
        other if refusal_text(other).is_some() => refusal_text(other)
            .unwrap_or_default()
            .split(['(', '{', '"'])
            .next()
            .unwrap_or_default()
            .trim()
            .to_string(),
        other => format!("{other:?}"),
    }
}

fn sweep(family: Family) {
    let wants_mapping = matches!(
        family,
        Family::InsertMap | Family::RemoveMap | Family::ReplaceMap | Family::RenameKey
    );
    let mut report = Report::default();
    let invalid: std::collections::HashSet<String> = crate::tests::common::suite_cases()
        .into_iter()
        .filter(|case| case.invalid)
        .map(|case| case.input)
        .collect();
    let mut refused_gaps = std::collections::HashSet::new();
    for doc in corpus() {
        let Some(targets) = crate::tests::common::collections(&doc) else {
            continue;
        };
        let gap = PARSER_GAPS
            .iter()
            .any(|(f, source, _)| *f == family && *source == doc.source);
        for target in targets.iter().filter(|t| t.is_mapping() == wants_mapping) {
            let mut values = doc.value.clone();
            let value = crate::tests::common::value_at(&mut values, &target.path);
            let len = match value {
                Value::Array(items) => items.len(),
                Value::Object(pairs) => pairs.len(),
                other => panic!("collection path names {other:?}"),
            };
            for op in ops_for(family, len, target, value) {
                let may_refuse = gap || invalid.contains(&doc.source);
                if run_op(&doc, may_refuse, target, &op, &mut report) && gap {
                    refused_gaps.insert(doc.source.clone());
                }
            }
        }
    }
    for (_, source, item) in PARSER_GAPS.iter().filter(|(f, ..)| *f == family) {
        if !refused_gaps.contains(*source) {
            report.fail(
                format!("PARSER_GAPS lists a document that is no longer refused ({item})"),
                format!("{source:?}: remove the entry"),
            );
        }
    }
    report.finish();
}

#[test]
fn insert_map_entry_value() {
    sweep(Family::InsertMap);
}

#[test]
fn remove_map_entry_value() {
    sweep(Family::RemoveMap);
}

#[test]
fn insert_seq_item_value() {
    sweep(Family::InsertSeq);
}

#[test]
fn remove_seq_item_value() {
    sweep(Family::RemoveSeq);
}

#[test]
fn replace_map_value_value() {
    sweep(Family::ReplaceMap);
}

#[test]
fn replace_seq_item_value() {
    sweep(Family::ReplaceSeq);
}

#[test]
fn rename_key_value() {
    sweep(Family::RenameKey);
}

#[test]
fn replace_root_value_and_shape() {
    let mut report = Report::default();
    let invalid: std::collections::HashSet<String> = crate::tests::common::suite_cases()
        .into_iter()
        .filter(|case| case.invalid)
        .map(|case| case.input)
        .collect();
    for doc in corpus() {
        let roots: Vec<Option<SyntaxNode>> = Stream::cast(doc.tree.root().clone())
            .expect("a stream")
            .documents()
            .map(|d| d.root_node().map(|n| n.syntax().clone()))
            .collect();

        if roots.len() != doc.value.len() {
            continue;
        }
        for (i, root) in roots.iter().enumerate() {
            let Some(root) = root else { continue };
            for new in inserted_values() {
                report.checked();
                let category = |what: &str| format!("replace_value root {:?}: {what}", root.kind());
                let mut tree = doc.tree.clone();
                let result = crate::tests::common::catch(|| {
                    let result =
                        replace_value(&mut tree, root, &new, &crate::LayoutOptions::default());
                    (result, tree.emit())
                });
                let (live, output) = match result {
                    Ok((Ok(live), output)) => (live, output),
                    Ok((Err(refusal), output)) => {
                        let example = format!("{:?}: {refusal}", doc.source);
                        if output != doc.source {
                            report.fail(category("refused, but the tree changed"), example);
                        } else if !invalid.contains(&doc.source) {
                            let what = format!("refused ({})", refusal_kind(&refusal));
                            report.fail(category(&what), example);
                        }
                        continue;
                    }
                    Err(panic) => {
                        report.fail(
                            category(&format!("panic: {panic}")),
                            format!("{:?}", doc.source),
                        );
                        continue;
                    }
                };
                let example = format!("{:?} -> {output:?}", doc.source);
                let mut expected = doc.value.clone();
                expected[i] = replaced(&expected[i], &new);
                match crate::tests::common::reparse(&output) {
                    Ok((_, value)) => {
                        if !crate::tests::common::same_value(&value, &expected) {
                            report.fail(category("output has the wrong value"), example);
                        } else {
                            let Some(new_root) = crate::tests::common::node_at_path(&tree, &[i])
                            else {
                                report.fail(category("root missing at expected path"), example);
                                continue;
                            };
                            if let Err(what) = crate::tests::common::check_locality(
                                &doc.tree, root, &tree, &new_root,
                            ) {
                                report.fail(category(&what), &example);
                            }
                            if !live.ancestors().any(|n| n == new_root) {
                                report.fail(
                                    category("returned value is not under the replaced root"),
                                    example,
                                );
                            }
                        }
                    }
                    Err(what) => report.fail(category(&what), example),
                }
            }
        }
    }
    report.finish();
}

fn rescaled(doc: &Doc, factor: usize) -> Option<Doc> {
    let mut source = String::with_capacity(doc.source.len() * 2);
    for line in doc.source.split_inclusive('\n') {
        let body = line.trim_start_matches(' ');
        source.push_str(&" ".repeat((line.len() - body.len()) * factor));
        source.push_str(body);
    }
    let tree = crate::parse(&source).ok()?;
    let value = crate::tests::common::structure(&tree).ok()?;
    crate::tests::common::same_value(&value, &doc.value).then_some(Doc {
        source,
        tree,
        value,
    })
}

fn column(source: &str, offset: usize) -> usize {
    let start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    source[start..offset].chars().count()
}

fn offsets_below_keys(doc: &Doc) -> (Vec<usize>, Vec<usize>) {
    use crate::SyntaxKind::*;
    let first = |node: &SyntaxNode| {
        node.descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
            .map(|t| usize::from(t.text_range().start()))
    };
    let (mut mappings, mut sequences) = (Vec::new(), Vec::new());
    for entry in doc
        .tree
        .root()
        .descendants()
        .filter(|n| n.kind() == BLOCK_MAPPING_ENTRY)
    {
        let mut colon = false;
        let mut value = None;
        for el in entry.children_with_tokens() {
            match el {
                rowan::NodeOrToken::Token(t) => colon |= t.kind() == COLON,
                rowan::NodeOrToken::Node(n) if colon && n.kind() != NODE_PROPERTIES => {
                    value = Some(n);
                    break;
                }
                rowan::NodeOrToken::Node(_) => {}
            }
        }
        let Some(value) = value else { continue };
        let (Some(key), Some(child)) = (first(&entry), first(&value)) else {
            continue;
        };
        if !doc.source[key..child].contains('\n') {
            continue;
        }
        let Some(offset) = column(&doc.source, child).checked_sub(column(&doc.source, key)) else {
            continue;
        };
        match value.kind() {
            BLOCK_MAPPING if offset > 0 => mappings.push(offset),
            BLOCK_SEQUENCE => sequences.push(offset),
            _ => {}
        }
    }
    (mappings, sequences)
}

fn unanimous(samples: &[usize]) -> Option<usize> {
    let first = *samples.first()?;
    samples.iter().all(|s| *s == first).then_some(first)
}

#[test]
fn inserts_follow_the_sampled_indentation() {
    use crate::edit::node::push_member;
    let mut report = Report::default();
    let mut widths = std::collections::BTreeSet::new();
    for doc in corpus() {
        for factor in [1, 2, 3] {
            let Some(doc) = rescaled(&doc, factor) else {
                continue;
            };
            let Some(targets) = crate::tests::common::collections(&doc) else {
                continue;
            };
            let (mappings, sequences) = offsets_below_keys(&doc);

            let indent = match (unanimous(&mappings), mappings.is_empty()) {
                (Some(width), _) => width,
                (None, false) => continue,
                (None, true) => match (unanimous(&sequences), sequences.is_empty()) {
                    (Some(width), _) if width > 0 => width,
                    (Some(_), _) | (None, true) => 2,
                    (None, false) => continue,
                },
            };
            let seq_indent = match (unanimous(&sequences), sequences.is_empty()) {
                (Some(width), _) => width,
                (None, true) => indent,
                (None, false) => continue,
            };
            for target in targets
                .iter()
                .filter(|t| t.node.kind() == crate::SyntaxKind::BLOCK_MAPPING)
            {
                let value = Value::Object(vec![
                    (
                        "probe-map".into(),
                        Value::Object(vec![("probe-inner".into(), Value::Integer(1))]),
                    ),
                    ("probe-seq".into(), Value::Array(vec![Value::Integer(1)])),
                ]);
                let mut tree = doc.tree.clone();
                if push_member(
                    &mut tree,
                    &target.node,
                    "probe",
                    &value,
                    &crate::LayoutOptions::default(),
                )
                .is_err()
                {
                    continue;
                }
                let output = tree.emit();
                let lines: Vec<&str> = output.lines().collect();
                let indent_of = |line: &str| line.len() - line.trim_start_matches(' ').len();

                let Some(at) = lines.iter().position(|l| {
                    let key = l.trim_start_matches(' ').trim_start_matches(['\'', '"']);
                    key.starts_with("probe") && !key.starts_with("probe-")
                }) else {
                    report.checked();
                    report.fail(
                        "the pushed entry is not in the output",
                        format!("{output:?}"),
                    );
                    continue;
                };
                let step = |below: usize, above: usize| {
                    indent_of(lines[at + below]) as isize - indent_of(lines[at + above]) as isize
                };
                let found = (step(1, 0), step(2, 1), step(4, 3));
                report.checked();
                widths.insert(indent);
                if found != (indent as isize, indent as isize, seq_indent as isize) {
                    report.fail(
                        format!(
                            "pushed at {found:?}, the document is indented by ({indent}, \
                             {indent}, {seq_indent})"
                        ),
                        format!("{:?} -> {output:?}", doc.source),
                    );
                }
            }
        }
    }

    assert!(
        widths.len() >= 3 && widths.iter().any(|w| *w > 2),
        "indent widths seen: {widths:?}"
    );
    report.finish();
}

const TO_FLOW_REFUSALS: &[&str] = &["between a key and its value", "another comment already"];

const TO_BLOCK_REFUSALS: &[&str] = &[
    "an empty collection has no block form",
    "inside a flow collection",
    "between a key and its value",
    "another comment already",
];

#[test]
fn set_collection_style_value_and_shape() {
    use crate::SyntaxKind::{FLOW_MAPPING, FLOW_SEQUENCE};
    let mut report = Report::default();
    let invalid: std::collections::HashSet<String> = crate::tests::common::suite_cases()
        .into_iter()
        .filter(|case| case.invalid)
        .map(|case| case.input)
        .collect();
    let mut applied = std::collections::BTreeMap::new();
    let mut refusals = std::collections::BTreeSet::new();
    for doc in corpus() {
        let Some(targets) = crate::tests::common::collections(&doc) else {
            continue;
        };
        for target in &targets {
            for style in [CollectionStyle::Flow, CollectionStyle::Block] {
                let was_flow = matches!(target.node.kind(), FLOW_MAPPING | FLOW_SEQUENCE);
                let already = was_flow == (style == CollectionStyle::Flow);
                let name = match style {
                    CollectionStyle::Flow => "to flow",
                    CollectionStyle::Block => "to block",
                };
                let category = |what: &str| format!("{name} {:?}: {what}", target.node.kind());
                report.checked();
                let mut tree = doc.tree.clone();
                let result = crate::tests::common::catch(|| {
                    let result = set_collection_style(
                        &mut tree,
                        &target.node,
                        style,
                        &crate::LayoutOptions::default(),
                    );
                    (result, tree.emit())
                });
                let (live, output) = match result {
                    Ok((Ok(live), output)) => (live, output),
                    Ok((Err(refusal), output)) => {
                        let message = refusal.to_string();
                        let example = format!("{:?}: {message}", doc.source);
                        let documented = match style {
                            CollectionStyle::Flow => TO_FLOW_REFUSALS,
                            CollectionStyle::Block => TO_BLOCK_REFUSALS,
                        };
                        let reason = documented.iter().find(|r| message.contains(**r));
                        if output != doc.source {
                            report.fail(category("refused, but the tree changed"), example);
                        } else if let Some(reason) = reason {
                            refusals.insert((name, *reason));
                        } else if !invalid.contains(&doc.source) {
                            let what = format!("refused ({})", refusal_kind(&refusal));
                            report.fail(category(&what), example);
                        }
                        continue;
                    }
                    Err(panic) => {
                        report.fail(
                            category(&format!("panic: {panic}")),
                            format!("{:?}", doc.source),
                        );
                        continue;
                    }
                };
                let example = format!("{:?} -> {output:?}", doc.source);
                if already {
                    if output != doc.source {
                        report.fail(category("had the style, but the text changed"), example);
                    }
                    continue;
                }
                let now_flow = matches!(live.kind(), FLOW_MAPPING | FLOW_SEQUENCE);
                if !live.ancestors().any(|n| &n == tree.root()) {
                    report.fail(category("returned node is not in the tree"), example);
                } else if now_flow != (style == CollectionStyle::Flow) {
                    report.fail(category("returned node has the other style"), example);
                } else {
                    match crate::tests::common::reparse(&output) {
                        Ok((_, value)) => {
                            if !crate::tests::common::same_value(&value, &doc.value) {
                                report.fail(category("output has another value"), example);
                            } else if let Some(found) =
                                crate::tests::common::node_at_path(&tree, &target.path)
                                && found != live
                            {
                                report.fail(
                                    category("returned node is not at the expected path"),
                                    example,
                                );
                            } else if let Err(what) = crate::tests::common::check_locality(
                                &doc.tree,
                                &target.node,
                                &tree,
                                &live,
                            ) {
                                report.fail(category(&what), example);
                            } else {
                                *applied.entry((name, target.is_mapping())).or_insert(0usize) += 1;
                            }
                        }
                        Err(what) => report.fail(category(&what), example),
                    }
                }
            }
        }
    }
    for name in ["to flow", "to block"] {
        for mapping in [true, false] {
            let kind = if mapping { "mapping" } else { "sequence" };
            if applied.get(&(name, mapping)).copied().unwrap_or(0) == 0 {
                report.fail(format!("{name} was never applied to a {kind}"), "");
            }
        }
    }
    let documented = TO_FLOW_REFUSALS
        .iter()
        .map(|r| ("to flow", *r))
        .chain(TO_BLOCK_REFUSALS.iter().map(|r| ("to block", *r)));
    for (name, reason) in documented {
        if !refusals.contains(&(name, reason)) {
            report.fail(
                format!("{name}: the refusal {reason:?} never occurred"),
                "remove it from the list, or add a document that meets it",
            );
        }
    }
    report.finish();
}

const NO_VALUE_REFUSALS: &[&str] = &[
    "no value to move",
    "a key without a `:`",
    "no `---` line",
    "a flow sequence item has no",
];

const NEXT_LINE_REFUSALS: &[&str] = &["block scalar, whose header", "inside an implicit key"];

const SAME_LINE_REFUSALS: &[&str] = &[
    "cannot start on the key's line",
    "does not start on the `---` line",
    "with an anchor or tag",
    "leaves no room for a space",
    "the line the value would move to",
    "a comment line",
    "anchor and tag are on two lines",
];

fn content_tokens(tree: &SyntaxTree) -> Vec<(SyntaxKind, String)> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t: &SyntaxToken| !t.kind().is_trivia())
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

fn placement_targets(tree: &SyntaxTree) -> Vec<SyntaxNode> {
    tree.root()
        .descendants()
        .filter(|n| is_entry(n) || n.kind() == SyntaxKind::DOCUMENT)
        .collect()
}

#[test]
fn set_value_placement_everything() {
    use crate::edit::ValuePlacement;
    use crate::edit::node::{set_value_placement, value_placement};
    let mut report = Report::default();
    let invalid = invalid_inputs();
    let mut applied = std::collections::BTreeMap::new();
    let mut refusals = std::collections::BTreeSet::new();
    for doc in corpus() {
        let targets = placement_targets(&doc.tree);
        let comments = comments_of(&doc.tree);
        let tokens = content_tokens(&doc.tree);
        let attached: Vec<Option<[String; 3]>> = targets
            .iter()
            .map(|n| is_entry(n).then(|| entry_comments(n)))
            .collect();
        for (index, target) in targets.iter().enumerate() {
            let was = value_placement(target);
            for placement in [ValuePlacement::NextLine, ValuePlacement::SameLine] {
                let name = match placement {
                    ValuePlacement::NextLine => "to the next line",
                    ValuePlacement::SameLine => "to the same line",
                };
                let category = |what: &str| format!("{name} {:?}: {what}", target.kind());
                report.checked();
                let mut tree = doc.tree.clone();
                let result = crate::tests::common::catch(|| {
                    let result = set_value_placement(
                        &mut tree,
                        target,
                        placement,
                        &crate::LayoutOptions::default(),
                    );
                    (result, tree.emit())
                });
                let (live, output) = match result {
                    Ok((Ok(live), output)) => (live, output),
                    Ok((Err(refusal), output)) => {
                        let message = refusal.to_string();
                        let example = format!("{:?}: {message}", doc.source);
                        let documented = match placement {
                            ValuePlacement::NextLine => NEXT_LINE_REFUSALS,
                            ValuePlacement::SameLine => SAME_LINE_REFUSALS,
                        };
                        let reason = NO_VALUE_REFUSALS
                            .iter()
                            .chain(documented)
                            .find(|r| message.contains(**r));
                        if output != doc.source {
                            report.fail(category("refused, but the tree changed"), example);
                        } else if was.is_none()
                            != reason.is_some_and(|r| NO_VALUE_REFUSALS.contains(r))
                        {
                            report.fail(category("refusal and reading disagree"), example);
                        } else if let Some(reason) = reason {
                            refusals.insert((name, *reason));
                        } else if !invalid.contains(&doc.source) {
                            let what = format!("refused ({})", refusal_kind(&refusal));
                            report.fail(category(&what), example);
                        }
                        continue;
                    }
                    Err(panic) => {
                        report.fail(
                            category(&format!("panic: {panic}")),
                            format!("{:?}", doc.source),
                        );
                        continue;
                    }
                };
                let example = format!("{:?} -> {output:?}", doc.source);
                if was == Some(placement) {
                    if output != doc.source {
                        report.fail(category("was in place, but the text changed"), example);
                    }
                    continue;
                }
                if !live.ancestors().any(|n| &n == tree.root()) {
                    report.fail(category("returned node is not in the tree"), example);
                    continue;
                }
                if value_placement(&live) != Some(placement) {
                    report.fail(category("returned node has the other placement"), example);
                    continue;
                }
                let (_, value) = match crate::tests::common::reparse(&output) {
                    Ok(reparsed) => reparsed,
                    Err(what) => {
                        report.fail(category(&what), example);
                        continue;
                    }
                };
                if !crate::tests::common::same_value(&value, &doc.value) {
                    report.fail(category("output has another value"), example);
                    continue;
                }
                if let Err(what) =
                    crate::tests::common::check_locality(&doc.tree, target, &tree, &live)
                {
                    report.fail(category(&what), example);
                    continue;
                }
                if content_tokens(&tree) != tokens {
                    report.fail(category("a token changed"), example);
                    continue;
                }
                if comments_of(&tree) != comments {
                    report.fail(category("a comment changed"), example);
                    continue;
                }

                let moved = placement_targets(&tree);
                if moved.len() != targets.len() || moved.get(index) != Some(&live) {
                    report.fail(category("the entries are not where they were"), example);
                    continue;
                }
                let value_kind = live
                    .children()
                    .filter(|c| c.kind() != SyntaxKind::NODE_PROPERTIES)
                    .last()
                    .map(|c| (c.kind(), c.first_token().map(|t| t.kind())));
                let shares = matches!(
                    value_kind,
                    Some((SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE, _))
                        | Some((
                            _,
                            Some(SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR)
                        ))
                );
                let detached = moved.iter().zip(&attached).position(|(node, before)| {
                    let Some(before) = before else {
                        return false;
                    };
                    let after = entry_comments(node);
                    if shares && live.ancestors().any(|a| &a == node) {
                        after[0] != before[0]
                    } else {
                        &after != before
                    }
                });
                if let Some(at) = detached {
                    report.fail(
                        category("an entry reads other comments"),
                        format!("{example} (entry {at})"),
                    );
                    continue;
                }

                let back = match placement {
                    ValuePlacement::NextLine => ValuePlacement::SameLine,
                    ValuePlacement::SameLine => ValuePlacement::NextLine,
                };
                let mut again = tree.clone();
                match set_value_placement(&mut again, &live, back, &crate::LayoutOptions::default())
                {
                    Ok(_) => {
                        let text = again.emit();

                        let one_space = {
                            let indicator = target
                                .children_with_tokens()
                                .filter_map(|el| el.into_token())
                                .find(|t| {
                                    matches!(
                                        t.kind(),
                                        SyntaxKind::COLON
                                            | SyntaxKind::DASH
                                            | SyntaxKind::DIRECTIVES_END
                                    )
                                });
                            let at = indicator.map_or(0, |t| usize::from(t.text_range().end()));
                            let rest = &doc.source[at..];
                            rest.starts_with(' ') && !rest[1..].starts_with([' ', '\t'])
                        };
                        if placement == ValuePlacement::NextLine && one_space && text != doc.source
                        {
                            report.fail(
                                category("down and up did not restore the text"),
                                format!("{example} -> {text:?}"),
                            );
                            continue;
                        }
                        if !crate::tests::common::same_value(
                            &crate::tests::common::structure(&again).unwrap_or_default(),
                            &doc.value,
                        ) {
                            report.fail(category("there and back has another value"), example);
                            continue;
                        }
                    }

                    Err(refusal)
                        if (placement == ValuePlacement::SameLine
                            && refusal.to_string().contains(NEXT_LINE_REFUSALS[0]))
                            || (invalid.contains(&doc.source)
                                && refusal.to_string().contains("`---` line")) => {}
                    Err(refusal) => {
                        report.fail(
                            category("the move back was refused"),
                            format!("{example}: {refusal}"),
                        );
                        continue;
                    }
                }
                let what = match target.kind() {
                    SyntaxKind::BLOCK_MAPPING_ENTRY => "a mapping entry",
                    SyntaxKind::BLOCK_SEQUENCE_ENTRY => "a sequence item",
                    SyntaxKind::FLOW_MAPPING_ENTRY => "a flow mapping entry",
                    _ => "a document",
                };
                *applied.entry((name, what)).or_insert(0usize) += 1;
            }
        }
    }
    for name in ["to the next line", "to the same line"] {
        for what in [
            "a mapping entry",
            "a sequence item",
            "a flow mapping entry",
            "a document",
        ] {
            if applied.get(&(name, what)).copied().unwrap_or(0) == 0 {
                report.fail(format!("{name} was never applied to {what}"), "");
            }
        }
    }
    let documented = ["to the next line", "to the same line"]
        .into_iter()
        .flat_map(|name| NO_VALUE_REFUSALS.iter().map(move |r| (name, *r)))
        .chain(NEXT_LINE_REFUSALS.iter().map(|r| ("to the next line", *r)))
        .chain(SAME_LINE_REFUSALS.iter().map(|r| ("to the same line", *r)));
    for (name, reason) in documented {
        if !refusals.contains(&(name, reason)) {
            report.fail(
                format!("{name}: the refusal {reason:?} never occurred"),
                "remove it from the list, or add a document that meets it",
            );
        }
    }
    report.finish();
}

use crate::ast::{BlockMappingEntry, BlockSequenceEntry, FlowMappingEntry, FlowSequenceEntry};
use crate::edit::node::{move_entry, sort_members};
use crate::edit::{SortOrder, insert_document, push_document, remove_document, set_document_root};
use crate::value::compare_values;
use crate::{SyntaxKind, SyntaxToken};

fn is_entry(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::BLOCK_MAPPING_ENTRY
            | SyntaxKind::BLOCK_SEQUENCE_ENTRY
            | SyntaxKind::FLOW_MAPPING_ENTRY
            | SyntaxKind::FLOW_SEQUENCE_ENTRY
    )
}

fn entry_comments(entry: &SyntaxNode) -> [String; 3] {
    use crate::ast::Entry;
    fn read(e: impl Entry) -> [String; 3] {
        [e.leading_comment(), e.key_comment(), e.trailing_comment()].map(Option::unwrap_or_default)
    }
    let node = entry.clone();
    match entry.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY => read(BlockMappingEntry::cast(node).unwrap()),
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => read(BlockSequenceEntry::cast(node).unwrap()),
        SyntaxKind::FLOW_MAPPING_ENTRY => read(FlowMappingEntry::cast(node).unwrap()),
        _ => read(FlowSequenceEntry::cast(node).unwrap()),
    }
}

fn attachments(entry: &SyntaxNode) -> Vec<[String; 3]> {
    entry
        .descendants()
        .filter(is_entry)
        .map(|e| entry_comments(&e))
        .collect()
}

fn entries_of(collection: &SyntaxNode) -> Vec<SyntaxNode> {
    collection.children().filter(is_entry).collect()
}

fn comments_of(tree: &SyntaxTree) -> Vec<String> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t: &SyntaxToken| t.kind() == SyntaxKind::COMMENT)
        .map(|t| t.text().to_string())
        .collect()
}

fn invalid_inputs() -> std::collections::HashSet<String> {
    crate::tests::common::suite_cases()
        .into_iter()
        .filter(|case| case.invalid)
        .map(|case| case.input)
        .collect()
}

fn is_documented_move_refusal(refusal: &EditError) -> bool {
    refusal_text(refusal)
        .is_some_and(|reason| reason.contains("no place for one") || reason.contains("the scalar"))
}

fn move_positions(len: usize) -> Vec<usize> {
    let mut positions: Vec<usize> = if len <= 5 {
        (0..len).collect()
    } else {
        vec![0, 1, len / 2, len - 2, len - 1]
    };
    positions.dedup();
    positions
}

fn reordered(value: &mut Value, order: &[usize]) {
    fn pick<T: Clone>(items: &mut Vec<T>, order: &[usize]) {
        *items = order.iter().map(|&i| items[i].clone()).collect();
    }
    match value {
        Value::Array(items) => pick(items, order),
        Value::Object(pairs) => pick(pairs, order),
        other => panic!("not a collection: {other:?}"),
    }
}

fn check_reorder(
    doc: &Doc,
    may_refuse: bool,
    target: &Collection,
    name: &str,
    order: &[usize],
    op: &dyn Fn(&mut SyntaxTree, &SyntaxNode) -> Result<SyntaxNode, EditError>,
    report: &mut Report,
) -> Option<SyntaxTree> {
    report.checked();
    let category = |what: &str| format!("{name} {:?}: {what}", target.node.kind());
    let mut tree = doc.tree.clone();
    let result = crate::tests::common::catch(|| {
        let result = op(&mut tree, &target.node);
        (result, tree.emit())
    });
    let (live, output) = match result {
        Ok((Ok(live), output)) => (live, output),
        Ok((Err(refusal), output)) => {
            let example = format!("{:?}: {refusal}", doc.source);
            if output != doc.source {
                report.fail(category("refused, but the tree changed"), example);
            } else if !may_refuse && !is_documented_move_refusal(&refusal) {
                let what = format!("refused ({})", refusal_kind(&refusal));
                report.fail(category(&what), example);
            }
            return None;
        }
        Err(panic) => {
            report.fail(
                category(&format!("panic: {panic}")),
                format!("{:?}", doc.source),
            );
            return None;
        }
    };
    let example = format!("{:?} {order:?} -> {output:?}", doc.source);
    if !live.ancestors().any(|n| &n == tree.root()) {
        report.fail(
            category("returned node is not in the tree"),
            example.clone(),
        );
        return None;
    }
    let mut expected = doc.value.clone();
    reordered(
        crate::tests::common::value_at(&mut expected, &target.path),
        order,
    );
    let _reparsed = match crate::tests::common::reparse(&output) {
        Ok((reparsed, value)) if crate::tests::common::same_value(&value, &expected) => reparsed,
        Ok(_) => {
            report.fail(category("output has the wrong value"), example);
            return None;
        }
        Err(what) => {
            report.fail(category(&what), example);
            return None;
        }
    };
    if let Some(found) = crate::tests::common::node_at_path(&tree, &target.path)
        && found != live
    {
        report.fail(
            category("returned node is not at the expected path"),
            example.clone(),
        );
    }
    if let Err(what) = crate::tests::common::check_locality(&doc.tree, &target.node, &tree, &live) {
        report.fail(category(&what), example.clone());
    }

    let (mut before, mut after) = (comments_of(&doc.tree), comments_of(&tree));
    before.sort();
    after.sort();
    if before != after {
        report.fail(category("the comments changed"), example.clone());
    }

    let (old_entries, new_entries) = (entries_of(&target.node), entries_of(&live));
    if old_entries.len() != new_entries.len() || old_entries.len() != order.len() {
        report.fail(category("the entries cannot be paired"), example);
        return None;
    }
    for (j, new_entry) in new_entries.iter().enumerate() {
        if attachments(&old_entries[order[j]]) != attachments(new_entry) {
            report.fail(
                category("a comment belongs to another entry"),
                example.clone(),
            );
            break;
        }
    }
    Some(tree)
}

#[test]
fn move_entry_everything() {
    let mut report = Report::default();
    let invalid = invalid_inputs();
    for doc in corpus() {
        let Some(targets) = crate::tests::common::collections(&doc) else {
            continue;
        };
        let may_refuse = invalid.contains(&doc.source);
        for target in &targets {
            let len = entries_of(&target.node).len();
            let positions = move_positions(len);
            for &from in &positions {
                for &to in &positions {
                    let mut order: Vec<usize> = (0..len).filter(|&i| i != from).collect();
                    order.insert(to, from);
                    let op = move |tree: &mut SyntaxTree, node: &SyntaxNode| {
                        move_entry(tree, node, from, to)
                    };
                    let moved = check_reorder(
                        &doc,
                        may_refuse,
                        target,
                        "move_entry",
                        &order,
                        &op,
                        &mut report,
                    );
                    let Some(mut moved) = moved else { continue };
                    if from == to {
                        if moved.emit() != doc.source {
                            report
                                .fail("move_entry to the same place changed the text", &doc.source);
                        }
                        continue;
                    }

                    report.checked();
                    let example = format!("{:?} {from} -> {to} -> {:?}", doc.source, moved.emit());
                    let path = node_path(&target.node);
                    let Some(node) = node_at(&moved, &path) else {
                        report.fail("move_entry there and back: collection not found", example);
                        continue;
                    };
                    let there = moved.emit();
                    match move_entry(&mut moved, &node, to, from) {
                        Ok(_) if moved.emit() == doc.source => {}
                        Ok(_) if is_one_way(&doc.source, &there) => {}
                        Ok(_) => report.fail(
                            "move_entry there and back: another text",
                            format!("{example} -> {:?}", moved.emit()),
                        ),
                        Err(_) if may_refuse => {}
                        Err(refusal) => report.fail(
                            format!(
                                "move_entry there and back: refused ({})",
                                refusal_kind(&refusal)
                            ),
                            format!("{example}: {refusal}"),
                        ),
                    }
                }
            }
        }
    }
    report.finish();
}

fn is_one_way(source: &str, moved: &str) -> bool {
    let bare_indicators = |text: &str| {
        text.lines()
            .filter(|line| {
                let line = line.trim();
                let line = line.split(" #").next().unwrap_or(line).trim();
                !line.is_empty()
                    && line.split(' ').all(|word| {
                        matches!(word, "-" | "?" | ":" | "---") || word.starts_with(['&', '!'])
                    })
            })
            .count()
    };
    let block_scalar = source.contains('|') || source.contains('>');
    let ends = |text: &str| text.ends_with(['\n', '\r']);
    bare_indicators(moved) > bare_indicators(source)
        || (block_scalar
            && (ends(source) != ends(moved)
                || source.contains("\n\n")
                || source.contains("\n \n")
                || source.contains("\r\n\r\n")))
}

fn node_path(node: &SyntaxNode) -> Vec<usize> {
    let mut path = Vec::new();
    let mut cur = node.clone();
    while let Some(parent) = cur.parent() {
        path.push(parent.children().position(|c| c == cur).unwrap());
        cur = parent;
    }
    path.reverse();
    path
}

fn node_at(tree: &SyntaxTree, path: &[usize]) -> Option<SyntaxNode> {
    path.iter()
        .try_fold(tree.root().clone(), |node, &i| node.children().nth(i))
}

#[test]
fn sort_members_everything() {
    let mut report = Report::default();
    let invalid = invalid_inputs();
    for doc in corpus() {
        let Some(targets) = crate::tests::common::collections(&doc) else {
            continue;
        };
        let may_refuse = invalid.contains(&doc.source);
        for target in &targets {
            let mut values = doc.value.clone();
            let keys: Vec<Value> = match crate::tests::common::value_at(&mut values, &target.path) {
                Value::Array(items) => items.clone(),
                Value::Object(pairs) => pairs.iter().map(|(key, _)| key.clone()).collect(),
                other => panic!("collection path names {other:?}"),
            };
            for direction in [SortOrder::Ascending, SortOrder::Descending] {
                let mut order: Vec<usize> = (0..keys.len()).collect();

                order.sort_by(|&a, &b| {
                    let ordering = compare_values(&keys[a], &keys[b]);
                    match direction {
                        SortOrder::Ascending => ordering,
                        SortOrder::Descending => ordering.reverse(),
                    }
                });
                let op = move |tree: &mut SyntaxTree, node: &SyntaxNode| {
                    sort_members(tree, node, direction)
                };
                let name = format!("sort_members[{direction:?}]");
                let sorted =
                    check_reorder(&doc, may_refuse, target, &name, &order, &op, &mut report);

                if let Some(mut sorted) = sorted {
                    let text = sorted.emit();
                    let again = node_at(&sorted, &node_path(&target.node))
                        .map(|node| sort_members(&mut sorted, &node, direction));
                    if !matches!(again, Some(Ok(_))) || sorted.emit() != text {
                        report.fail(format!("{name}: a second sort changed the text"), text);
                    }
                }
            }
        }
    }
    report.finish();
}

fn document_comments(tree: &SyntaxTree, values: usize) -> Option<Vec<String>> {
    let comments: Vec<String> = Stream::cast(tree.root().clone())?
        .documents()
        .map(|d| d.leading_comment().unwrap_or_default())
        .collect();
    (comments.len() == values).then_some(comments)
}

fn document_content(node: &SyntaxNode) -> String {
    crate::ast::Document::cast(node.clone())
        .and_then(|d| d.root_node())
        .map(|root| {
            root.syntax()
                .descendants_with_tokens()
                .filter_map(|el| el.into_token())
                .filter(|token| !token.kind().is_trivia())
                .map(|token| token.text().to_string())
                .collect::<Vec<_>>()
                .join("\u{0}")
                .trim_end_matches(['\n', '\r', ' ', '\t'])
                .to_string()
        })
        .unwrap_or_default()
}

#[test]
fn document_edits_everything() {
    #[derive(Clone)]
    enum Edit {
        Insert(usize, Value),
        Remove(usize),
        SetRoot(usize, Value),
    }
    let mut report = Report::default();
    let invalid = invalid_inputs();
    for doc in corpus() {
        let Some(leading) = document_comments(&doc.tree, doc.value.len()) else {
            continue;
        };
        let count = doc.value.len();
        let mut edits = Vec::new();
        for index in 0..=count {
            for value in inserted_values() {
                edits.push(Edit::Insert(index, value));
            }
        }
        for index in 0..count {
            edits.push(Edit::Remove(index));
            edits.push(Edit::SetRoot(
                index,
                Value::Object(vec![("k".into(), Value::Integer(1))]),
            ));
            edits.push(Edit::SetRoot(index, Value::String("multi\nline".into())));
        }
        for edit in edits {
            report.checked();
            let name = match &edit {
                Edit::Insert(index, _) if *index == count => "push_document",
                Edit::Insert(..) => "insert_document",
                Edit::Remove(_) => "remove_document",
                Edit::SetRoot(..) => "set_document_root",
            };
            let category = |what: &str| format!("{name}: {what}");
            let mut tree = doc.tree.clone();
            let result = crate::tests::common::catch(|| {
                let result = match edit.clone() {
                    Edit::Insert(index, value) => {
                        insert_document(&mut tree, index, &value, &crate::LayoutOptions::default())
                            .map(|_| ())
                    }
                    Edit::Remove(index) => remove_document(&mut tree, index),
                    Edit::SetRoot(index, value) => set_document_root(
                        &mut tree,
                        index,
                        &value,
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ()),
                };
                (result, tree.emit())
            });
            let output = match result {
                Ok((Ok(()), output)) => output,
                Ok((Err(refusal), output)) => {
                    let example = format!("{:?}: {refusal}", doc.source);
                    if output != doc.source {
                        report.fail(category("refused, but the tree changed"), example);
                    } else if !invalid.contains(&doc.source) {
                        let what = format!("refused ({})", refusal_kind(&refusal));
                        report.fail(category(&what), example);
                    }
                    continue;
                }
                Err(panic) => {
                    report.fail(
                        category(&format!("panic: {panic}")),
                        format!("{:?}", doc.source),
                    );
                    continue;
                }
            };
            let example = format!("{:?} -> {output:?}", doc.source);
            let mut expected = doc.value.clone();
            let mut expected_leading = leading.clone();
            match &edit {
                Edit::Insert(index, value) => {
                    expected.insert(*index, value.clone());
                    expected_leading.insert(*index, String::new());
                }
                Edit::Remove(index) => {
                    expected.remove(*index);
                    expected_leading.remove(*index);
                }
                Edit::SetRoot(index, value) => {
                    expected[*index] = match (&expected[*index], value) {
                        (old, new @ Value::String(_)) => replaced(old, new),
                        (_, new) => new.clone(),
                    };
                }
            }
            let _reparsed = match crate::tests::common::reparse(&output) {
                Ok((reparsed, value)) if crate::tests::common::same_value(&value, &expected) => {
                    reparsed
                }
                Ok(_) => {
                    report.fail(category("output has the wrong value"), example);
                    continue;
                }
                Err(what) => {
                    report.fail(category(&what), example);
                    continue;
                }
            };
            match &edit {
                Edit::SetRoot(index, _) => {
                    let old_roots: Vec<_> = Stream::cast(doc.tree.root().clone())
                        .expect("a stream")
                        .documents()
                        .map(|d| d.root_node().map(|n| n.syntax().clone()))
                        .collect();
                    let new_roots: Vec<_> = Stream::cast(tree.root().clone())
                        .expect("a stream")
                        .documents()
                        .map(|d| d.root_node().map(|n| n.syntax().clone()))
                        .collect();
                    if let (Some(Some(old_root)), Some(Some(new_root))) =
                        (old_roots.get(*index), new_roots.get(*index))
                        && let Err(what) = crate::tests::common::check_locality(
                            &doc.tree, old_root, &tree, new_root,
                        )
                    {
                        report.fail(category(&what), example.clone());
                    }
                }
                Edit::Insert(index, _) => {
                    let contents = |tree: &SyntaxTree| -> Vec<String> {
                        tree.root()
                            .children()
                            .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
                            .map(|d| document_content(&d))
                            .collect()
                    };
                    let old_docs = contents(&doc.tree);
                    let mut new_docs = contents(&tree);
                    if *index < new_docs.len() {
                        new_docs.remove(*index);
                    }
                    if old_docs != new_docs {
                        report.fail(category("an unrelated document changed"), example.clone());
                    }
                }
                Edit::Remove(index) => {
                    let contents = |tree: &SyntaxTree| -> Vec<String> {
                        tree.root()
                            .children()
                            .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
                            .map(|d| document_content(&d))
                            .collect()
                    };
                    let mut remaining = contents(&doc.tree);
                    let removed = if *index < remaining.len() {
                        remaining.remove(*index)
                    } else {
                        String::new()
                    };
                    let new_docs = contents(&tree);
                    if new_docs != remaining {
                        report.fail(
                            category("another document changed when one was removed"),
                            format!("{example} (removed {removed:?})"),
                        );
                    }
                }
            }

            let (before, after) = (comments_of(&doc.tree), comments_of(&tree));
            let kept = match &edit {
                Edit::Insert(..) => before == after,
                Edit::Remove(_) | Edit::SetRoot(..) => {
                    let mut rest = before.iter();
                    after.iter().all(|c| rest.any(|b| b == c))
                }
            };
            if !kept {
                report.fail(category("the comments changed"), example.clone());
            }
            if !matches!(edit, Edit::SetRoot(..))
                && document_comments(&tree, expected.len()) != Some(expected_leading)
            {
                report.fail(category("a document's leading comment changed"), example);
            }
        }
    }
    report.finish();
}

use crate::edit::move_document;
use crate::edit::node::move_entry_to;

fn is_documented_transfer_refusal(refusal: &EditError) -> bool {
    refusal_text(refusal).is_some_and(|reason| {
        reason.contains("no line of its own")
            || reason.contains("has no place for it")
            || reason.contains("would end a line that ends in another comment")
            || reason.contains("two comments")
            || reason.contains("the scalar")
            || reason.contains("unsupported layout")
            || reason.contains("nesting")
    })
}

fn is_flow(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::FLOW_MAPPING | SyntaxKind::FLOW_SEQUENCE
    )
}

const COMMENTED: &[&str] = &[
    "# top\na:\n  # lead x\n  x: 1 # tx\n\n  # detached\n\n  y: # ky\n    v # ty\n  z: | # hz\n    text\nb:\n  # lead w\n  w: [1, 2] # tw\nc: {\n  # lead p\n  p: 1, # tp\n  q: 2\n}\nd: {\n  r: 3, # tr\n  # lead s\n  s: 4, # ts\n}\ne: {t: 5, u: 6}\n",
    "# top\n- # k0\n  - a # ta\n  # lead b\n  - b\n-\n  # lead c\n  - c # tc\n\n  # detached\n\n  - |+\n    keep\n\n  - d\n- [\n  # lead e\n  e, # te\n  f\n]\n- [\n  g, # tg\n  # lead h\n  h, # th\n]\n- [i, j]\n- - k # tk\n  - l\n",
    "- m0: 1 # t0\n  # lead m1\n  m1: 2\n- # kd\n  n0: 1\n  n1: # kn\n    - x # tx\n- o0: {\n    # lead p\n    p: 1, # tp\n    q: 2 # tq\n  }\n  o1: {r: 1}\n--- # second\ns0: 0 # ts\n# lead s1\ns1:\n  # lead t\n  t: 1\n",
];

fn take_entry(value: &mut Value, index: usize) -> Value {
    match value {
        Value::Array(items) => items.remove(index),
        Value::Object(pairs) => {
            let (key, value) = pairs.remove(index);
            Value::Array(vec![key, value])
        }
        other => panic!("not a collection: {other:?}"),
    }
}

fn put_entry(value: &mut Value, index: usize, entry: Value) {
    match (value, entry) {
        (Value::Array(items), entry) => items.insert(index, entry),
        (Value::Object(pairs), Value::Array(mut pair)) => {
            let value = pair.pop().unwrap();
            pairs.insert(index, (pair.pop().unwrap(), value));
        }
        (other, _) => panic!("not a collection: {other:?}"),
    }
}

#[test]
fn move_entry_to_everything() {
    const PER_KIND: usize = 6;
    let mut report = Report::default();
    let invalid = invalid_inputs();

    let mut applied = std::collections::BTreeMap::new();
    let mut across_documents = 0;
    let mut unresolved = 0;

    let (mut there_and_back, mut one_way) = (0usize, 0usize);
    let mut docs = corpus();

    for source in COMMENTED {
        for source in [
            source.to_string(),
            source.replace('\n', "\r\n"),
            source.trim_end().to_string(),
        ] {
            let tree = crate::parse(&source).expect("a COMMENTED document parses");
            let value =
                crate::tests::common::structure(&tree).expect("a COMMENTED document has a shape");
            docs.push(Doc {
                source,
                tree,
                value,
            });
        }
    }
    for doc in docs {
        let Some(all) = crate::tests::common::collections(&doc) else {
            continue;
        };
        let may_refuse = invalid.contains(&doc.source);
        for mapping in [true, false] {
            let of_kind: Vec<&Collection> = all
                .iter()
                .filter(|c| c.is_mapping() == mapping)
                .take(PER_KIND)
                .collect();
            for source in &of_kind {
                for target in &of_kind {
                    if source.path == target.path {
                        continue;
                    }
                    let (from_len, to_len) = (
                        entries_of(&source.node).len(),
                        entries_of(&target.node).len(),
                    );
                    let mut froms = vec![0, from_len / 2, from_len.saturating_sub(1)];
                    froms.dedup();
                    let mut tos = vec![0, to_len / 2, to_len];
                    tos.dedup();
                    for &from in froms.iter().filter(|&&from| from < from_len) {
                        for &to in &tos {
                            let moved = check_transfer(
                                &doc,
                                may_refuse,
                                source,
                                from,
                                target,
                                to,
                                &mut report,
                            );
                            let ok = moved.is_some();
                            if let Some((tree, moved)) = moved {
                                match check_transfer_back(
                                    &doc,
                                    may_refuse,
                                    (source, from, target),
                                    tree,
                                    &moved,
                                    &mut report,
                                ) {
                                    Back::Exact => there_and_back += 1,
                                    Back::OneWay => one_way += 1,
                                    Back::Failed => {}
                                }
                            }
                            if ok {
                                *applied
                                    .entry((mapping, is_flow(&source.node), is_flow(&target.node)))
                                    .or_insert(0usize) += 1;
                                if source.path[0] != target.path[0] {
                                    across_documents += 1;
                                }
                                if UNRESOLVED.contains(&doc.source.as_str()) {
                                    unresolved += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for mapping in [true, false] {
        for from_flow in [false, true] {
            for to_flow in [false, true] {
                if applied
                    .get(&(mapping, from_flow, to_flow))
                    .copied()
                    .unwrap_or(0)
                    == 0
                {
                    report.fail(
                        "move_entry_to: a combination of kind and style was never applied",
                        format!("mapping: {mapping}, from flow: {from_flow}, to flow: {to_flow}"),
                    );
                }
            }
        }
    }
    if across_documents == 0 {
        report.fail("move_entry_to: no move between two documents", "");
    }
    if unresolved == 0 {
        report.fail(
            "move_entry_to: no move in a document that does not resolve",
            "",
        );
    }

    if there_and_back <= one_way {
        report.fail(
            "move_entry_to there and back: too few exact round trips",
            format!("{there_and_back} exact, {one_way} one-way"),
        );
    }
    report.finish();
}

enum Back {
    Exact,

    OneWay,

    Failed,
}

fn check_transfer_back(
    doc: &Doc,
    may_refuse: bool,
    ends: (&Collection, usize, &Collection),
    mut tree: SyntaxTree,
    moved: &crate::edit::MovedEntry,
    report: &mut Report,
) -> Back {
    report.checked();
    let (source, from, target) = ends;
    let there = tree.emit();
    let to = moved.index;
    let example = format!(
        "{:?} {:?}[{from}] -> [{to}] -> {there:?}",
        doc.source, source.path
    );
    let one_way = is_one_way_transfer(&doc.source, &there, &source.node, &target.node, moved);
    match move_entry_to(
        &mut tree,
        &moved.target,
        to,
        &moved.source,
        from,
        &crate::LayoutOptions::default(),
    ) {
        Ok(_) if tree.emit() == doc.source => Back::Exact,
        Ok(_) if one_way => Back::OneWay,
        Ok(_) => {
            report.fail(
                "move_entry_to there and back: another text",
                format!("{example} -> {:?}", tree.emit()),
            );
            Back::Failed
        }

        Err(refusal)
            if one_way
                || may_refuse
                || is_documented_transfer_refusal(&refusal)
                || matches!(refusal, EditError::KeyExists(_)) =>
        {
            Back::OneWay
        }
        Err(refusal) => {
            report.fail(
                format!(
                    "move_entry_to there and back: refused ({})",
                    refusal_kind(&refusal)
                ),
                format!("{example}: {refusal}"),
            );
            Back::Failed
        }
    }
}

fn is_regular_flow(node: &SyntaxNode) -> bool {
    let text = node.text().to_string();
    let entries = entries_of(node);
    if entries.len() < 2 || text.contains(['\n', '\r', '#']) {
        return false;
    }

    let range = |n: &SyntaxNode| {
        let start = usize::from(node.text_range().start());
        let tokens = || {
            n.descendants_with_tokens()
                .filter_map(|el| el.into_token())
                .filter(|t| !t.kind().is_trivia())
        };
        let first = tokens()
            .next()
            .map_or(n.text_range().start(), |t| t.text_range().start());
        let last = tokens()
            .last()
            .map_or(n.text_range().end(), |t| t.text_range().end());
        usize::from(first) - start..usize::from(last) - start
    };
    let (first, last) = (range(&entries[0]), range(&entries[entries.len() - 1]));
    let (open, close) = (&text[..first.start], &text[last.end..]);
    let padding = open.trim_start_matches(['{', '[']);
    if open.len() - padding.len() != 1
        || close.trim_end_matches(['}', ']']) != padding
        || close.len() - padding.len() != 1
    {
        return false;
    }
    let separator = &text[first.end..range(&entries[1]).start];
    matches!(separator, "," | ", ")
        && entries
            .windows(2)
            .all(|pair| &text[range(&pair[0]).end..range(&pair[1]).start] == separator)
}

fn is_one_way_transfer(
    source: &str,
    there: &str,
    from: &SyntaxNode,
    target: &SyntaxNode,
    moved: &crate::edit::MovedEntry,
) -> bool {
    if is_flow(from) != is_flow(target) {
        return true;
    }

    if is_flow(&moved.source) != is_flow(from) {
        return true;
    }

    if is_flow(from) && !(is_regular_flow(from) && is_regular_flow(target)) {
        return true;
    }

    let lines: Vec<&str> = source.lines().collect();
    let indent = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let misaligned = lines.iter().enumerate().any(|(i, line)| {
        line.trim_start().starts_with('#')
            && lines[i + 1..]
                .iter()
                .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
                .is_some_and(|next| indent(next) != indent(line))
    });
    if misaligned {
        return true;
    }

    is_one_way(source, there)
}

fn check_transfer(
    doc: &Doc,
    may_refuse: bool,
    source: &Collection,
    from: usize,
    target: &Collection,
    to: usize,
    report: &mut Report,
) -> Option<(SyntaxTree, crate::edit::MovedEntry)> {
    report.checked();
    let category = |what: &str| {
        format!(
            "move_entry_to {:?} -> {:?}: {what}",
            source.node.kind(),
            target.node.kind()
        )
    };

    let mut expected = doc.value.clone();
    let depth = source.path.len();
    let inside = target.path.len() > depth
        && target.path[..depth] == source.path[..]
        && target.path[depth] == from;
    let entry = take_entry(
        crate::tests::common::value_at(&mut expected, &source.path),
        from,
    );
    let mut target_path = target.path.clone();
    if target_path.len() > depth
        && target_path[..depth] == source.path[..]
        && target_path[depth] > from
    {
        target_path[depth] -= 1;
    }
    let duplicate = !inside
        && match (
            &entry,
            &*crate::tests::common::value_at(&mut expected, &target_path),
        ) {
            (Value::Array(pair), Value::Object(pairs)) if source.is_mapping() => {
                pairs.iter().any(|(key, _)| key.key_eq(&pair[0]))
            }
            _ => false,
        };
    if !inside && !duplicate {
        put_entry(
            crate::tests::common::value_at(&mut expected, &target_path),
            to,
            entry,
        );
    }

    let mut tree = doc.tree.clone();
    let result = crate::tests::common::catch(|| {
        let result = move_entry_to(
            &mut tree,
            &source.node,
            from,
            &target.node,
            to,
            &crate::LayoutOptions::default(),
        );
        (result, tree.emit())
    });
    let example = format!(
        "{:?} {:?}[{from}] -> {:?}[{to}]",
        doc.source, source.path, target.path
    );
    let (moved, output) = match result {
        Ok((Ok(moved), output)) => (moved, output),
        Ok((Err(refusal), output)) => {
            let example = format!("{example}: {refusal}");
            let by_rule = match &refusal {
                EditError::KeyExists(_) | EditError::ComplexKeyExists { .. } => duplicate,
                EditError::InvalidInput(e) if e.reason.contains("inside the entry that moves") => {
                    inside
                }
                other => !inside && !duplicate && is_documented_transfer_refusal(other),
            };
            if output != doc.source {
                report.fail(category("refused, but the tree changed"), example);
            } else if !by_rule && !may_refuse {
                let what = format!("refused ({})", refusal_kind(&refusal));
                report.fail(category(&what), example);
            }
            return None;
        }
        Err(panic) => {
            report.fail(category(&format!("panic: {panic}")), example);
            return None;
        }
    };
    let example = format!("{example} -> {output:?}");
    if inside || duplicate {
        report.fail(
            category("a move that has to be refused went through"),
            example,
        );
        return None;
    }
    let live = |node: &SyntaxNode| node.ancestors().any(|n| &n == tree.root());
    if !live(&moved.source) || !live(&moved.target) || moved.index != to {
        report.fail(category("returned nodes are not in the tree"), example);
        return None;
    }
    let _reparsed = match crate::tests::common::reparse(&output) {
        Ok((reparsed, value)) if crate::tests::common::same_value(&value, &expected) => reparsed,
        Ok(_) => {
            report.fail(category("output has the wrong value"), example);
            return None;
        }
        Err(what) => {
            report.fail(category(&what), example);
            return None;
        }
    };
    let mut right = true;
    if let Err(what) = crate::tests::common::check_locality_ranges(
        &doc.tree,
        &[
            crate::tests::common::context_range(&source.node),
            crate::tests::common::context_range(&target.node),
        ],
        &tree,
        &[
            crate::tests::common::context_range(&moved.source),
            crate::tests::common::context_range(&moved.target),
        ],
    ) {
        report.fail(category(&what), example.clone());
        right = false;
    }

    let (mut before, mut after) = (comments_of(&doc.tree), comments_of(&tree));
    before.sort();
    after.sort();
    if before != after {
        report.fail(category("the comments changed"), example.clone());
        right = false;
    }

    let (old_source, new_source) = (entries_of(&source.node), entries_of(&moved.source));
    let (old_target, new_target) = (entries_of(&target.node), entries_of(&moved.target));
    if new_source.len() + 1 != old_source.len() || new_target.len() != old_target.len() + 1 {
        report.fail(category("the entries cannot be paired"), example);
        return None;
    }
    let same_style = is_flow(&source.node) == is_flow(&target.node);
    let entry_kept = if same_style {
        attachments(&old_source[from]) == attachments(&new_target[to])
    } else {
        entry_comments(&old_source[from])[0] == entry_comments(&new_target[to])[0]
    };
    let stayed = old_source
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != from)
        .map(|(_, e)| e);
    let others = new_target
        .iter()
        .enumerate()
        .filter(|(j, _)| *j != to)
        .map(|(_, e)| e);

    let same = |a: &SyntaxNode, b: &SyntaxNode, other: &SyntaxNode| {
        let (was, is) = (entry_comments(a), entry_comments(b));
        match other.ancestors().any(|n| &n == a) {
            true => was[..2] == is[..2],
            false => was == is,
        }
    };
    if !entry_kept
        || stayed
            .zip(&new_source)
            .any(|(a, b)| !same(a, b, &target.node))
        || old_target
            .iter()
            .zip(others)
            .any(|(a, b)| !same(a, b, &source.node))
    {
        report.fail(category("a comment belongs to another entry"), example);
        right = false;
    }
    right.then_some((tree, moved))
}

fn is_one_way_document_move(source: &str, moved: &str) -> bool {
    let markers = |text: &str| {
        text.lines()
            .map(|line| line.trim_start_matches('\u{FEFF}'))
            .filter(|line| line.starts_with("---") || line.starts_with("..."))
            .count()
    };
    let block_scalar = source.contains('|') || source.contains('>');
    let ends = |text: &str| text.ends_with(['\n', '\r']);
    markers(moved) > markers(source)
        || moved.trim_start_matches('\u{FEFF}').starts_with('#')
        || (block_scalar
            && (ends(source) != ends(moved)
                || source.contains("\n\n")
                || source.contains("\r\n\r\n")))
}

#[test]
fn move_document_everything() {
    let mut report = Report::default();
    let invalid = invalid_inputs();
    let mut moves = 0;
    for doc in corpus() {
        let Some(leading) = document_comments(&doc.tree, doc.value.len()) else {
            continue;
        };
        let count = doc.value.len();
        let may_refuse = invalid.contains(&doc.source);
        for from in 0..count {
            for to in 0..count {
                report.checked();
                let category = |what: &str| format!("move_document: {what}");
                let mut tree = doc.tree.clone();
                let result = crate::tests::common::catch(|| {
                    let result = move_document(&mut tree, from, to);
                    (result, tree.emit())
                });
                let example = format!("{:?} {from} -> {to}", doc.source);
                let (node, output) = match result {
                    Ok((Ok(node), output)) => (node, output),
                    Ok((Err(refusal), output)) => {
                        let example = format!("{example}: {refusal}");
                        if output != doc.source {
                            report.fail(category("refused, but the tree changed"), example);
                        } else if !may_refuse {
                            let what = format!("refused ({})", refusal_kind(&refusal));
                            report.fail(category(&what), example);
                        }
                        continue;
                    }
                    Err(panic) => {
                        report.fail(category(&format!("panic: {panic}")), example);
                        continue;
                    }
                };
                let example = format!("{example} -> {output:?}");
                if from == to {
                    if output != doc.source {
                        report.fail(
                            category("a move to the same place changed the text"),
                            example,
                        );
                    }
                    continue;
                }
                moves += 1;
                let mut order: Vec<usize> = (0..count).filter(|&i| i != from).collect();
                order.insert(to, from);
                let expected: Vec<Value> = order.iter().map(|&i| doc.value[i].clone()).collect();
                let expected_leading: Vec<String> =
                    order.iter().map(|&i| leading[i].clone()).collect();
                let _reparsed = match crate::tests::common::reparse(&output) {
                    Ok((reparsed, value))
                        if crate::tests::common::same_value(&value, &expected) =>
                    {
                        reparsed
                    }
                    Ok(_) => {
                        report.fail(category("output has the wrong value"), example);
                        continue;
                    }
                    Err(what) => {
                        report.fail(category(&what), example);
                        continue;
                    }
                };
                let old_documents: Vec<SyntaxNode> = doc
                    .tree
                    .root()
                    .children()
                    .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
                    .collect();
                let documents: Vec<SyntaxNode> = tree
                    .root()
                    .children()
                    .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
                    .collect();
                if documents.get(to) != Some(&node) {
                    report.fail(
                        category("the returned node is not the moved document"),
                        example.clone(),
                    );
                }
                let old_others: Vec<String> = old_documents
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != from)
                    .map(|(_, d)| document_content(d))
                    .collect();
                let new_others: Vec<String> = documents
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != to)
                    .map(|(_, d)| document_content(d))
                    .collect();
                if old_others != new_others {
                    report.fail(category("an unrelated document changed"), example.clone());
                }
                let (mut before, mut after) = (comments_of(&doc.tree), comments_of(&tree));
                before.sort();
                after.sort();
                if before != after {
                    report.fail(category("the comments changed"), example.clone());
                }
                if document_comments(&tree, count) != Some(expected_leading) {
                    report.fail(
                        category("a document's leading comment changed"),
                        example.clone(),
                    );
                }

                report.checked();
                let there = tree.emit();
                match move_document(&mut tree, to, from) {
                    Ok(_) if tree.emit() == doc.source => {}
                    Ok(_) if is_one_way_document_move(&doc.source, &there) => {}
                    Ok(_) => report.fail(
                        "move_document there and back: another text",
                        format!("{example} -> {:?}", tree.emit()),
                    ),
                    Err(_) if may_refuse => {}
                    Err(refusal) => report.fail(
                        format!(
                            "move_document there and back: refused ({})",
                            refusal_kind(&refusal)
                        ),
                        format!("{example}: {refusal}"),
                    ),
                }
            }
        }
    }
    assert!(moves > 0, "no stream with two documents was swept");
    report.finish();
}

use crate::LayoutOptions;

struct Asked {
    options: LayoutOptions,
    indent: usize,
    seq_indent: usize,
}

fn explicit_layouts() -> Vec<Asked> {
    let mut out = Vec::new();
    for indent in 1..=8 {
        let options = LayoutOptions::default().with_indent(indent);
        out.push(Asked {
            options: options.clone(),
            indent,
            seq_indent: indent,
        });
        for seq_indent in [0, 9 - indent] {
            out.push(Asked {
                options: options.clone().with_seq_indent(seq_indent),
                indent,
                seq_indent,
            });
        }
    }
    out
}

fn probe() -> Value {
    Value::Object(vec![
        (
            "probe-m".into(),
            Value::Object(vec![("probe-mi".into(), Value::Integer(1))]),
        ),
        (
            "probe-s".into(),
            Value::Array(vec![
                Value::Integer(1),
                Value::Object(vec![(
                    "probe-k".into(),
                    Value::Array(vec![Value::Integer(2)]),
                )]),
            ]),
        ),
        (
            "probe-b".into(),
            Value::String("probe-l1\nprobe-l2\n".into()),
        ),
    ])
}

fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn probe_columns(output: &str, asked: &Asked) -> Result<Option<usize>, String> {
    let lines: Vec<&str> = output.lines().collect();
    let Some(at) = lines.iter().position(|l| l.contains("probe-m:")) else {
        return Err("the probe is not in the output".to_string());
    };
    if lines[at].contains("probe-mi") {
        return Ok(None);
    }
    let first = lines[at];
    let key = first[..first.find("probe-m:").unwrap()].chars().count();
    let (indent, seq) = (asked.indent, asked.seq_indent);

    let expected = [
        (1, "probe-mi: 1", key + indent),
        (2, "probe-s:", key),
        (3, "- 1", key + seq),
        (4, "- probe-k:", key + seq),
        (5, "- 2", key + seq + 2 + seq),
        (6, "probe-b: |", key),
        (7, "probe-l1", key + indent),
        (8, "probe-l2", key + indent),
    ];
    for (below, text, column) in expected {
        let Some(line) = lines.get(at + below) else {
            return Err(format!("the probe ends before `{text}`"));
        };
        if !line.trim_start_matches(' ').starts_with(text) {
            return Err(format!("line {below} of the probe is not `{text}`"));
        }
        if leading_spaces(line) != column {
            return Err(format!(
                "`{text}` is at column {}, asked for {column}",
                leading_spaces(line)
            ));
        }
    }
    Ok(Some(key))
}

fn first_content_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| !t.kind().is_trivia())
}

fn text_column(source: &str, offset: usize) -> usize {
    let start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    source[start..offset]
        .chars()
        .filter(|c| *c != '\u{FEFF}')
        .count()
}

fn column_of(source: &str, node: &SyntaxNode) -> Option<usize> {
    first_content_token(node).map(|t| text_column(source, usize::from(t.text_range().start())))
}

fn value_after_colon(entry: &SyntaxNode) -> Option<SyntaxNode> {
    let mut colon = false;
    for el in entry.children_with_tokens() {
        match el {
            rowan::NodeOrToken::Token(t) => colon |= t.kind() == SyntaxKind::COLON,
            rowan::NodeOrToken::Node(n) if colon && n.kind() != SyntaxKind::NODE_PROPERTIES => {
                return Some(n);
            }
            rowan::NodeOrToken::Node(_) => {}
        }
    }
    None
}

enum Laid {
    Refused(EditError),

    Done(SyntaxTree, String),
}

fn lay_out(
    doc: &Doc,
    name: &str,
    edit: &dyn Fn(&mut SyntaxTree) -> Result<(), EditError>,
    report: &mut Report,
) -> Option<Laid> {
    let mut tree = doc.tree.clone();
    match crate::tests::common::catch(|| {
        let result = edit(&mut tree);
        (result, tree.emit())
    }) {
        Ok((Ok(()), output)) => Some(Laid::Done(tree, output)),
        Ok((Err(refusal), output)) => {
            if output != doc.source {
                report.fail(
                    format!("{name}: refused, but the tree changed"),
                    format!("{:?}: {refusal}", doc.source),
                );
                return None;
            }
            Some(Laid::Refused(refusal))
        }
        Err(panic) => {
            report.fail(
                format!("{name}: panic: {panic}"),
                format!("{:?}", doc.source),
            );
            None
        }
    }
}

struct WidthSweep {
    layouts: Vec<Asked>,
    refused: usize,
    report: Report,
}

impl WidthSweep {
    fn new() -> Self {
        Self {
            layouts: explicit_layouts(),
            refused: 0,
            report: Report::default(),
        }
    }

    fn run(
        &mut self,
        doc: &Doc,
        name: &str,
        plain: &dyn Fn(&mut SyntaxTree) -> Result<(), EditError>,
        with: &dyn Fn(&mut SyntaxTree, &LayoutOptions) -> Result<(), EditError>,
        columns: &dyn Fn(&SyntaxTree, &str, &Asked) -> Result<(), String>,
    ) -> usize {
        let Self {
            layouts,
            refused,
            report,
        } = self;
        sweep_widths(doc, name, layouts, (plain, with, columns), refused, report)
    }
}

type PlainEdit<'a> = &'a dyn Fn(&mut SyntaxTree) -> Result<(), EditError>;
type WidthEdit<'a> = &'a dyn Fn(&mut SyntaxTree, &LayoutOptions) -> Result<(), EditError>;
type Columns<'a> = &'a dyn Fn(&SyntaxTree, &str, &Asked) -> Result<(), String>;

fn sweep_widths(
    doc: &Doc,
    name: &str,
    layouts: &[Asked],
    edit: (PlainEdit, WidthEdit, Columns),
    refused: &mut usize,
    report: &mut Report,
) -> usize {
    let (plain, with, columns) = edit;

    let Some(Laid::Done(_, plain_output)) = lay_out(doc, name, plain, report) else {
        return 0;
    };
    let Ok((_, expected)) = crate::tests::common::reparse(&plain_output) else {
        return 0;
    };

    report.checked();
    match lay_out(
        doc,
        name,
        &|tree| with(tree, &LayoutOptions::default()),
        report,
    ) {
        Some(Laid::Done(_, output)) if output == plain_output => {}
        Some(_) => report.fail(
            format!("{name}: without a width it is not the plain edit"),
            format!("{:?}", doc.source),
        ),
        None => {}
    }
    let mut applied = 0;
    for asked in layouts {
        report.checked();
        let category = |what: &str| format!("{name}: {what}");
        let (tree, output) = match lay_out(doc, name, &|tree| with(tree, &asked.options), report) {
            Some(Laid::Done(tree, output)) => (tree, output),
            Some(Laid::Refused(refusal)) => {
                let reason = refusal.to_string();
                let by_rule = reason.contains("columns below its key")
                    || reason.contains("the scalar")
                    || reason.contains("lose or move a comment");
                if by_rule {
                    *refused += 1;
                } else {
                    report.fail(
                        category(&format!(
                            "refused with a width ({})",
                            refusal_kind(&refusal)
                        )),
                        format!("{:?} {:?}: {refusal}", doc.source, asked.options),
                    );
                }
                continue;
            }
            None => continue,
        };
        let example = format!("{:?} {:?} -> {output:?}", doc.source, asked.options);
        let _reparsed = match crate::tests::common::reparse(&output) {
            Ok((reparsed, value)) if crate::tests::common::same_value(&value, &expected) => {
                reparsed
            }
            Ok(_) => {
                report.fail(category("a width changed the value"), example);
                continue;
            }
            Err(what) => {
                report.fail(category(&what), example);
                continue;
            }
        };
        if let Err(what) = columns(&tree, &output, asked) {
            report.fail(category(&format!("columns: {what}")), example);
            continue;
        }
        applied += 1;
    }
    applied
}

fn some_collections(doc: &Doc, n: usize, pick: impl Fn(&SyntaxNode) -> bool) -> Vec<SyntaxNode> {
    crate::tests::common::collections(doc)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.node)
        .filter(|node| pick(node))
        .take(n)
        .collect()
}

#[test]
fn explicit_widths_insert() {
    let mut sweep = WidthSweep::new();
    let (mut block, mut flow) = (0, 0);
    for doc in corpus() {
        for node in some_collections(&doc, 2, |_| true) {
            let mapping = matches!(
                node.kind(),
                SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING
            );
            let is_block = !is_flow(&node);
            let len = entries_of(&node).len();
            for at in [None, Some(len / 2)] {
                let name = match (mapping, at) {
                    (true, None) => "push_member",
                    (true, Some(_)) => "insert_member",
                    (false, None) => "push_element",
                    (false, Some(_)) => "insert_element",
                };
                let plain = |tree: &mut SyntaxTree| match (mapping, at) {
                    (true, None) => crate::edit::node::push_member(
                        tree,
                        &node,
                        "probe-top",
                        &probe(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ()),
                    (true, Some(at)) => insert_member(
                        tree,
                        &node,
                        at,
                        "probe-top",
                        &probe(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ()),
                    (false, None) => crate::edit::node::push_element(
                        tree,
                        &node,
                        &probe(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ()),
                    (false, Some(at)) => {
                        insert_element(tree, &node, at, &probe(), &crate::LayoutOptions::default())
                            .map(|_| ())
                    }
                };
                let with = |tree: &mut SyntaxTree, layout: &LayoutOptions| match (mapping, at) {
                    (true, None) => {
                        push_member(tree, &node, "probe-top", &probe(), layout).map(|_| ())
                    }
                    (true, Some(at)) => {
                        insert_member(tree, &node, at, "probe-top", &probe(), layout).map(|_| ())
                    }
                    (false, None) => push_element(tree, &node, &probe(), layout).map(|_| ()),
                    (false, Some(at)) => {
                        insert_element(tree, &node, at, &probe(), layout).map(|_| ())
                    }
                };
                let columns = |_: &SyntaxTree, output: &str, asked: &Asked| {
                    let key = match probe_columns(output, asked)? {
                        Some(key) if is_block => key,
                        Some(_) => return Err("a flow collection took block text".to_string()),
                        None if is_block => {
                            return Err("a block collection took flow text".to_string());
                        }
                        None => return Ok(()),
                    };
                    let lines: Vec<&str> = output.lines().collect();
                    let at = lines.iter().position(|l| l.contains("probe-m:")).unwrap();
                    if !mapping {
                        let dash = lines[at][..lines[at].find("probe-m:").unwrap()].trim_end();
                        return match dash.ends_with('-') && key == dash.chars().count() + 1 {
                            true => Ok(()),
                            false => Err("the item is not `- ` and its first key".to_string()),
                        };
                    }

                    let top = lines[at - 1];
                    let Some(start) = top.find("probe-top") else {
                        return Err("the entry's key is not above its value".to_string());
                    };
                    let quote = top[..start].ends_with(['\'', '"']) as usize;
                    let top = top[..start].chars().filter(|c| *c != '\u{FEFF}').count() - quote;
                    match key == top + asked.indent {
                        true => Ok(()),
                        false => Err(format!(
                            "the value is at column {key} below its key at {top}, asked for {}",
                            asked.indent
                        )),
                    }
                };
                let applied = sweep.run(&doc, name, &plain, &with, &columns);
                match is_block {
                    true => block += applied,
                    false => flow += applied,
                }
            }
        }
    }
    assert!(
        block > 10_000 && flow > 1_000,
        "applied: {block} block, {flow} flow"
    );
    sweep.report.finish();
}

#[test]
fn explicit_widths_replace() {
    let mut sweep = WidthSweep::new();
    let mut replaced = 0;
    for doc in corpus() {
        for node in some_collections(&doc, 2, |node| !is_flow(node)) {
            let mapping = node.kind() == SyntaxKind::BLOCK_MAPPING;
            for index in some_entries(entries_of(&node).len()).into_iter().take(2) {
                let Some(value) = entry_nodes(&node, index).1 else {
                    continue;
                };

                let entry = entries_of(&node)[index].clone();
                let Some(entry_column) = column_of(&doc.source, &entry) else {
                    continue;
                };
                let standalone = {
                    let indicator = entry
                        .children_with_tokens()
                        .filter_map(|el| el.into_token())
                        .find(|t| matches!(t.kind(), SyntaxKind::COLON | SyntaxKind::DASH));
                    let start =
                        first_content_token(&value).map(|t| usize::from(t.text_range().start()));
                    let block = matches!(
                        value.kind(),
                        SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
                    );
                    match (indicator, start) {
                        (Some(indicator), Some(start)) => {
                            let end = usize::from(indicator.text_range().end());
                            !block && end <= start && doc.source[end..start].contains(['\n', '\r'])
                        }
                        _ => true,
                    }
                };
                let plain = |tree: &mut SyntaxTree| {
                    replace_value(tree, &value, &probe(), &crate::LayoutOptions::default())
                        .map(|_| ())
                };
                let with = |tree: &mut SyntaxTree, layout: &LayoutOptions| {
                    replace_value(tree, &value, &probe(), layout).map(|_| ())
                };
                let columns = |_: &SyntaxTree, output: &str, asked: &Asked| {
                    let Some(key) = probe_columns(output, asked)? else {
                        return Err("a block entry took flow text".to_string());
                    };
                    let wanted = match mapping {
                        true => entry_column + asked.indent,
                        false => entry_column + 2,
                    };
                    match standalone || key == wanted {
                        true => Ok(()),
                        false => Err(format!(
                            "the value is at column {key}, its entry at {entry_column}"
                        )),
                    }
                };
                replaced += sweep.run(&doc, "replace_value", &plain, &with, &columns);
            }
        }
    }
    assert!(
        replaced > 10_000,
        "applied: {replaced} ({} refused by rule)",
        sweep.refused
    );
    assert!(
        sweep.refused * 100 < replaced,
        "{} of {replaced} refused",
        sweep.refused
    );
    sweep.report.finish();
}

#[test]
fn explicit_widths_documents() {
    let mut sweep = WidthSweep::new();
    let mut documents = 0;
    for doc in corpus() {
        let count = doc.value.len();
        let at_margin =
            |_: &SyntaxTree, output: &str, asked: &Asked| match probe_columns(output, asked)? {
                Some(0) => Ok(()),
                Some(key) => Err(format!("the document's root is at column {key}")),
                None => Err("a document took flow text".to_string()),
            };
        let anywhere =
            |_: &SyntaxTree, output: &str, asked: &Asked| probe_columns(output, asked).map(|_| ());
        documents += sweep.run(
            &doc,
            "push_document",
            &|tree| {
                crate::edit::push_document(tree, &probe(), &crate::LayoutOptions::default())
                    .map(|_| ())
            },
            &|tree, layout| push_document(tree, &probe(), layout).map(|_| ()),
            &at_margin,
        );
        documents += sweep.run(
            &doc,
            "insert_document",
            &|tree| {
                crate::edit::insert_document(
                    tree,
                    count / 2,
                    &probe(),
                    &crate::LayoutOptions::default(),
                )
                .map(|_| ())
            },
            &|tree, layout| insert_document(tree, count / 2, &probe(), layout).map(|_| ()),
            &at_margin,
        );
        if count > 0 {
            documents += sweep.run(
                &doc,
                "set_document_root",
                &|tree| {
                    crate::edit::set_document_root(
                        tree,
                        count - 1,
                        &probe(),
                        &crate::LayoutOptions::default(),
                    )
                    .map(|_| ())
                },
                &|tree, layout| set_document_root(tree, count - 1, &probe(), layout).map(|_| ()),
                &anywhere,
            );
        }
    }
    assert!(
        documents > 10_000,
        "applied: {documents} ({} refused by rule)",
        sweep.refused
    );
    assert!(
        sweep.refused * 100 < documents,
        "{} of {documents} refused",
        sweep.refused
    );
    sweep.report.finish();
}

#[test]
fn explicit_widths_collection_style() {
    let mut sweep = WidthSweep::new();
    let (mut to_block, mut below_key, mut to_flow, mut spanning) = (0, 0, 0, 0);
    let (below, lines) = (std::cell::Cell::new(0usize), std::cell::Cell::new(0usize));
    let mut docs = corpus();
    for source in COMMENTED {
        let tree = crate::parse(source).expect("a COMMENTED document parses");
        let value =
            crate::tests::common::structure(&tree).expect("a COMMENTED document has a shape");
        docs.push(Doc {
            source: source.to_string(),
            tree,
            value,
        });
    }
    for doc in docs {
        for node in some_collections(&doc, 4, |_| true) {
            let style = match is_flow(&node) {
                true => CollectionStyle::Block,
                false => CollectionStyle::Flow,
            };
            let path = node_path(&node);
            let plain = |tree: &mut SyntaxTree| {
                set_collection_style(tree, &node, style, &crate::LayoutOptions::default())
                    .map(|_| ())
            };
            let with = |tree: &mut SyntaxTree, layout: &LayoutOptions| {
                set_collection_style(tree, &node, style, layout).map(|_| ())
            };

            let columns = |tree: &SyntaxTree, output: &str, asked: &Asked| {
                let live = tree
                    .root()
                    .descendants()
                    .filter(|n| {
                        matches!(
                            n.kind(),
                            SyntaxKind::BLOCK_MAPPING
                                | SyntaxKind::BLOCK_SEQUENCE
                                | SyntaxKind::FLOW_MAPPING
                                | SyntaxKind::FLOW_SEQUENCE
                        )
                    })
                    .find(|n| {
                        is_flow(n) == (style == CollectionStyle::Flow)
                            && content_path(n) == content_path_of(&doc.tree, &path)
                    });
                let Some(live) = live else {
                    return Err("the collection is not where it was".to_string());
                };
                let Some(holder) = live.parent() else {
                    return Ok(());
                };
                let (Some(base), Some(at)) = (column_of(output, &holder), column_of(output, &live))
                else {
                    return Ok(());
                };
                let entries = entries_of(&live);
                match style {
                    CollectionStyle::Block => {
                        if holder.kind() != SyntaxKind::BLOCK_MAPPING_ENTRY
                            || value_after_colon(&holder).as_ref() != Some(&live)
                        {
                            return Ok(());
                        }
                        let wanted = match live.kind() {
                            SyntaxKind::BLOCK_MAPPING => asked.indent,
                            _ => asked.seq_indent,
                        };
                        below.set(below.get() + 1);
                        match at == base + wanted {
                            true => Ok(()),
                            false => Err(format!(
                                "the collection is at column {at} below its key at {base}, \
                                 asked for {wanted}"
                            )),
                        }
                    }
                    CollectionStyle::Flow => {
                        if !live.text().contains_char('\n')
                            || !matches!(
                                holder.kind(),
                                SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::BLOCK_SEQUENCE_ENTRY
                            )
                        {
                            return Ok(());
                        }
                        lines.set(lines.get() + 1);
                        for entry in &entries {
                            let Some(token) = first_content_token(entry) else {
                                continue;
                            };
                            let start = usize::from(token.text_range().start());
                            let line = output[..start].rfind('\n').map_or(0, |i| i + 1);
                            let own_line = output[line..start].bytes().all(|b| b == b' ');
                            if !own_line || start - line != base + asked.indent {
                                return Err(format!(
                                    "an entry is at column {} of a collection that opens at \
                                     {base}, asked for {}",
                                    start - line,
                                    asked.indent
                                ));
                            }
                        }
                        Ok(())
                    }
                }
            };
            let applied = sweep.run(&doc, "set_collection_style", &plain, &with, &columns);
            match style {
                CollectionStyle::Block => to_block += applied,
                CollectionStyle::Flow => to_flow += applied,
            }
        }
    }
    below_key += below.get();
    spanning += lines.get();
    assert!(
        to_block > 2_000 && below_key > 300 && to_flow > 5_000 && spanning > 100,
        "applied: {to_block} to block ({below_key} below a key), {to_flow} to flow \
         ({spanning} over lines)"
    );
    sweep.report.finish();
}

fn content_path(node: &SyntaxNode) -> Vec<usize> {
    let mut path = Vec::new();
    let mut cur = node.clone();
    while let Some(parent) = cur.parent() {
        path.push(
            parent
                .children()
                .filter(|c| c.kind() != SyntaxKind::NODE_PROPERTIES)
                .take_while(|c| c != &cur)
                .count(),
        );
        cur = parent;
    }
    path.reverse();
    path
}

fn content_path_of(tree: &SyntaxTree, path: &[usize]) -> Vec<usize> {
    node_at(tree, path)
        .map(|n| content_path(&n))
        .unwrap_or_default()
}

#[test]
fn explicit_widths_value_placement() {
    use crate::edit::ValuePlacement;
    use crate::edit::node::{set_value_placement, value_placement};
    let mut sweep = WidthSweep::new();
    let (mut applied, mut below_key) = (0, 0);
    let below = std::cell::Cell::new(0usize);
    for doc in corpus() {
        let targets = placement_targets(&doc.tree);
        for (index, entry) in targets.iter().enumerate().take(4) {
            if value_placement(entry) != Some(ValuePlacement::SameLine) {
                continue;
            }
            let keyed = matches!(
                entry.kind(),
                SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY
            );
            let plain = |tree: &mut SyntaxTree| {
                set_value_placement(
                    tree,
                    entry,
                    ValuePlacement::NextLine,
                    &crate::LayoutOptions::default(),
                )
                .map(|_| ())
            };
            let with = |tree: &mut SyntaxTree, layout: &LayoutOptions| {
                set_value_placement(tree, entry, ValuePlacement::NextLine, layout).map(|_| ())
            };
            let columns = |tree: &SyntaxTree, output: &str, asked: &Asked| {
                let moved = placement_targets(tree);
                let Some(live) = moved.get(index).filter(|_| moved.len() == targets.len()) else {
                    return Err("the entries are not where they were".to_string());
                };
                if !keyed {
                    return Ok(());
                }

                let after = live
                    .children_with_tokens()
                    .skip_while(|el| el.kind() != SyntaxKind::COLON)
                    .skip(1)
                    .find_map(|el| match el {
                        rowan::NodeOrToken::Node(n) => first_content_token(&n),
                        rowan::NodeOrToken::Token(t) if !t.kind().is_trivia() => Some(t),
                        rowan::NodeOrToken::Token(_) => None,
                    });
                let (Some(base), Some(after)) = (column_of(output, live), after) else {
                    return Ok(());
                };
                let at = text_column(output, usize::from(after.text_range().start()));

                let value = value_after_colon(live);
                if value.is_some_and(|v| {
                    matches!(
                        v.kind(),
                        SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
                    )
                }) {
                    return Ok(());
                }
                below.set(below.get() + 1);
                match at == base + asked.indent {
                    true => Ok(()),
                    false => Err(format!(
                        "the value is at column {at} below its key at {base}, asked for {}",
                        asked.indent
                    )),
                }
            };
            applied += sweep.run(&doc, "set_value_placement", &plain, &with, &columns);
        }
    }
    below_key += below.get();
    assert!(
        applied > 10_000 && below_key > 5_000,
        "applied: {applied} ({below_key} below a key)"
    );
    sweep.report.finish();
}

#[test]
fn explicit_widths_move_entry_to() {
    let mut sweep = WidthSweep::new();
    let (mut applied, mut below_key) = (0, 0);
    let below = std::cell::Cell::new(0usize);
    for doc in corpus() {
        let maps = some_collections(&doc, 3, |node| node.kind() == SyntaxKind::BLOCK_MAPPING);
        for source in &maps {
            for target in &maps {
                if source == target {
                    continue;
                }
                let to = entries_of(target).len();
                for from in some_entries(entries_of(source).len()) {
                    let target_path = node_path(target);
                    let plain = |tree: &mut SyntaxTree| {
                        move_entry_to(
                            tree,
                            source,
                            from,
                            target,
                            to,
                            &crate::LayoutOptions::default(),
                        )
                        .map(|_| ())
                    };

                    let arrived = std::cell::RefCell::new(None);
                    let with = |tree: &mut SyntaxTree, layout: &LayoutOptions| {
                        let moved = move_entry_to(tree, source, from, target, to, layout)?;
                        *arrived.borrow_mut() = Some(moved.target);
                        Ok(())
                    };
                    let columns = |_: &SyntaxTree, output: &str, asked: &Asked| {
                        let _ = &target_path;
                        let Some(live) = arrived.borrow().clone() else {
                            return Err("no target was returned".to_string());
                        };
                        let entries = entries_of(&live);
                        let (Some(entry), Some(witness)) = (entries.get(to), entries.first())
                        else {
                            return Err("the entry is not in the target".to_string());
                        };
                        let (Some(at), Some(others)) =
                            (column_of(output, entry), column_of(output, witness))
                        else {
                            return Ok(());
                        };

                        if to > 0 && entries.len() > 2 {
                            let second = column_of(output, &entries[1]).unwrap_or(others);
                            if at != second {
                                return Err(format!(
                                    "the entry is at column {at}, the target's entries at {second}"
                                ));
                            }
                        }

                        let Some(value) = value_after_colon(entry) else {
                            return Ok(());
                        };
                        let explicit = entry
                            .children_with_tokens()
                            .any(|el| el.kind() == SyntaxKind::QUESTION);
                        let (Some(colon), Some(first)) = (
                            entry
                                .children_with_tokens()
                                .filter_map(|el| el.into_token())
                                .find(|t| t.kind() == SyntaxKind::COLON),
                            first_content_token(&value),
                        ) else {
                            return Ok(());
                        };
                        let (key_start, colon_at, content_at) = (
                            usize::from(entry.text_range().start()),
                            usize::from(colon.text_range().end()),
                            usize::from(first.text_range().start()),
                        );

                        let value_at = entry
                            .descendants_with_tokens()
                            .filter_map(|el| el.into_token())
                            .filter(|t| !t.kind().is_trivia())
                            .map(|t| usize::from(t.text_range().start()))
                            .find(|start| {
                                *start >= colon_at && output[colon_at..*start].contains('\n')
                            })
                            .unwrap_or(content_at);
                        let entry_start = first_content_token(entry)
                            .map_or(key_start, |t| usize::from(t.text_range().start()));
                        if explicit
                            || colon_at > content_at
                            || output[entry_start..colon_at].contains('\n')
                            || !output[colon_at..content_at].contains('\n')
                        {
                            return Ok(());
                        }
                        let wanted = match value.kind() {
                            SyntaxKind::BLOCK_SEQUENCE => asked.seq_indent,
                            SyntaxKind::BLOCK_MAPPING
                            | SyntaxKind::ALIAS_NODE
                            | SyntaxKind::FLOW_MAPPING
                            | SyntaxKind::FLOW_SEQUENCE => asked.indent,
                            SyntaxKind::SCALAR
                                if !matches!(
                                    first.kind(),
                                    SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
                                ) =>
                            {
                                asked.indent
                            }
                            _ => return Ok(()),
                        };
                        below.set(below.get() + 1);
                        let value_column = text_column(output, value_at);
                        match value_column == at + wanted {
                            true => Ok(()),
                            false => Err(format!(
                                "the value is at column {value_column} below its key at {at}, \
                                 asked for {wanted}"
                            )),
                        }
                    };
                    applied += sweep.run(&doc, "move_entry_to", &plain, &with, &columns);
                }
            }
        }
    }
    below_key += below.get();
    assert!(
        applied > 4_000 && below_key > 800,
        "applied: {applied} ({below_key} with a value below its key)"
    );
    sweep.report.finish();
}

#[test]
fn comment_multiset_check_catches_a_lost_comment() {
    let source = "a: 1 # keep\nb: 2 # also\n";
    let tree = crate::parse(source).expect("source parses");
    let value = crate::tests::common::structure(&tree).expect("source decodes");
    let doc = Doc {
        source: source.to_string(),
        tree,
        value,
    };
    let target = crate::tests::common::collections(&doc)
        .expect("collections")
        .into_iter()
        .find(Collection::is_mapping)
        .expect("a mapping");
    let op = Op {
        name: "lose_a_comment".to_string(),
        removed_comments: RemovedComments::None,
        tree: Box::new(|tree, node| remove_member(tree, node, 1)),
        model: Box::new(|v| {
            if let Value::Object(pairs) = v {
                pairs.remove(1);
            }
        }),
    };
    let mut report = Report::default();
    assert!(!run_op(&doc, false, &target, &op, &mut report));
    let message = crate::tests::common::catch(|| report.finish())
        .expect_err("a lost comment must be reported");
    assert!(message.contains("comments lost or duplicated"), "{message}");
}
