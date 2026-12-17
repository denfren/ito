use crate::ast::{
    AstNode, BlockMappingEntry, BlockSequenceEntry, CommentError, CommentErrorKind, CommentSlot,
    Entry, FlowMappingEntry, FlowSequenceEntry, Node, ScalarStyle,
};
use crate::tests::common::Report;
use crate::{SyntaxNode, SyntaxTree};

#[derive(Clone, Copy, PartialEq)]
enum Op {
    SetLeading,
    ClearLeading,
    SetTrailing,
    ClearTrailing,
    SetKey,
    ClearKey,
}

const LEADING: &str = "first line\nsecond line";
const TRAILING: &str = "note";
const KEY: &str = "about the value";

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::SetLeading => "set_leading_comment",
            Op::ClearLeading => "remove_leading_comment()",
            Op::SetTrailing => "set_trailing_comment",
            Op::ClearTrailing => "clear_trailing_comment",
            Op::SetKey => "set_key_comment",
            Op::ClearKey => "clear_key_comment",
        }
    }

    fn apply(self, entry: &dyn Entry, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        match self {
            Op::SetLeading => entry.set_leading_comment(tree, LEADING),
            Op::ClearLeading => entry.remove_leading_comment(tree),
            Op::SetTrailing => entry.set_trailing_comment(tree, TRAILING),
            Op::ClearTrailing => entry.remove_trailing_comment(tree),
            Op::SetKey => entry.set_key_comment(tree, KEY),
            Op::ClearKey => entry.remove_key_comment(tree),
        }
    }

    fn expected(self) -> &'static str {
        match self {
            Op::SetLeading => LEADING,
            Op::SetTrailing => TRAILING,
            Op::SetKey => KEY,
            Op::ClearLeading | Op::ClearTrailing | Op::ClearKey => "",
        }
    }

    fn read(self, entry: &dyn Entry) -> String {
        match self {
            Op::SetLeading | Op::ClearLeading => entry.leading_comment(),
            Op::SetTrailing | Op::ClearTrailing => entry.trailing_comment(),
            Op::SetKey | Op::ClearKey => entry.key_comment(),
        }
        .unwrap_or_default()
    }

    fn read_other(self, entry: &dyn Entry) -> Option<String> {
        match self {
            Op::SetLeading | Op::ClearLeading => None,
            Op::SetTrailing | Op::ClearTrailing => Some(entry.key_comment().unwrap_or_default()),
            Op::SetKey | Op::ClearKey => Some(entry.trailing_comment().unwrap_or_default()),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Value,
    ReadBack,
}

fn as_entry(node: &SyntaxNode) -> Option<Box<dyn Entry>> {
    let node = node.clone();
    None.or_else(|| BlockMappingEntry::cast(node.clone()).map(|e| Box::new(e) as Box<dyn Entry>))
        .or_else(|| BlockSequenceEntry::cast(node.clone()).map(|e| Box::new(e) as Box<dyn Entry>))
        .or_else(|| FlowMappingEntry::cast(node.clone()).map(|e| Box::new(e) as Box<dyn Entry>))
        .or_else(|| FlowSequenceEntry::cast(node).map(|e| Box::new(e) as Box<dyn Entry>))
}

fn sweep(op: Op, check: Check) {
    let mut report = Report::default();
    let mut refused = 0usize;
    for doc in crate::tests::common::decodable_corpus() {
        let entries: Vec<SyntaxNode> = doc
            .tree
            .root()
            .descendants()
            .filter(|n| as_entry(n).is_some())
            .collect();
        for (ordinal, node) in entries.iter().enumerate() {
            let entry = as_entry(node).unwrap();
            let category = |what: &str| format!("{} {:?}: {what}", op.name(), node.kind());
            let mut tree = doc.tree.clone();
            let output = match crate::tests::common::catch(|| op.apply(entry.as_ref(), &mut tree)) {
                Ok(Ok(())) => tree.emit(),
                Ok(Err(_refused)) => {
                    refused += 1;
                    continue;
                }
                Err(panic) => {
                    if check == Check::Value {
                        report.checked();
                        report.fail(
                            category(&format!("panic: {panic}")),
                            format!("{:?}", doc.source),
                        );
                    }
                    continue;
                }
            };
            let example = format!("{:?} -> {output:?}", doc.source);

            let outcome = crate::tests::common::reparse(&output).and_then(|(reparsed, value)| {
                if crate::tests::common::same_value(&value, &doc.value) {
                    Ok(reparsed)
                } else {
                    Err("output has a different value".to_string())
                }
            });
            let reparsed = match (check, outcome) {
                (Check::Value, Ok(_)) => {
                    report.checked();
                    continue;
                }
                (Check::Value, Err(what)) => {
                    report.checked();
                    report.fail(category(&what), example);
                    continue;
                }
                (Check::ReadBack, Err(what)) => {
                    report.checked();
                    report.fail(category(&what), example);
                    continue;
                }
                (Check::ReadBack, Ok(reparsed)) => reparsed,
            };

            report.checked();
            let new_entry = tree
                .root()
                .descendants()
                .filter(|n| as_entry(n).is_some())
                .nth(ordinal);
            match new_entry {
                Some(new_entry) => {
                    if let Err(what) =
                        crate::tests::common::check_locality(&doc.tree, node, &tree, &new_entry)
                    {
                        report.fail(category(&what), &example);
                    }
                }
                None => report.fail(category("the edited entry disappeared"), &example),
            }
            match check {
                Check::ReadBack => {
                    let read = reparsed
                        .root()
                        .descendants()
                        .filter(|n| as_entry(n).is_some())
                        .nth(ordinal)
                        .and_then(|n| as_entry(&n))
                        .map(|e| op.read(e.as_ref()));
                    if read.as_deref() != Some(op.expected()) {
                        report.fail(
                            category("entry does not read back what was written"),
                            format!("{example} reads {read:?}"),
                        );
                    }

                    let other = reparsed
                        .root()
                        .descendants()
                        .filter(|n| as_entry(n).is_some())
                        .nth(ordinal)
                        .and_then(|n| as_entry(&n))
                        .and_then(|e| op.read_other(e.as_ref()));
                    if other != op.read_other(entry.as_ref()) {
                        report.fail(
                            category("the entry's other comment position changed"),
                            format!("{example} reads {other:?}"),
                        );
                    }
                }
                Check::Value => unreachable!(),
            }
        }
    }
    let floor = match op {
        Op::SetKey => 901,
        Op::SetLeading => 300,
        Op::SetTrailing => 383,
        Op::ClearLeading | Op::ClearTrailing | Op::ClearKey => 0,
    };
    assert!(
        refused >= floor,
        "{} refused only {refused} times (floor {floor})",
        op.name()
    );
    report.finish();
}

#[test]
fn refusals_are_the_documented_ones() {
    const LEADING_REASONS: &[&str] = &["does not start its line"];
    const TRAILING_REASONS: &[&str] = &[
        "more content follows the entry on its line",
        "the entry ends inside a multi-line scalar",
        "the entry is empty",
        "the entry's value is a block scalar",
        "the entry's value is a block mapping or sequence",
        "shares its trailing comment with the first nested entry",
    ];
    const KEY_REASONS: &[&str] = &[
        "the entry is empty",
        "a flow sequence item has no `key:` or `- `",
        "the entry has no value",
        "the value starts on the line of its `key:` or `- `",
        "the entry's value is a block collection that starts on the entry's own line",
    ];
    let mut report = Report::default();
    for doc in crate::tests::common::decodable_corpus() {
        for node in doc.tree.root().descendants() {
            let Some(entry) = as_entry(&node) else {
                continue;
            };
            for (op, documented) in [
                (Op::SetLeading, LEADING_REASONS),
                (Op::ClearLeading, &[][..]),
                (Op::SetTrailing, TRAILING_REASONS),
                (Op::ClearTrailing, &[][..]),
                (Op::SetKey, KEY_REASONS),
                (Op::ClearKey, &[][..]),
            ] {
                let mut tree = doc.tree.clone();
                report.checked();
                let Ok(Err(refusal)) =
                    crate::tests::common::catch(|| op.apply(entry.as_ref(), &mut tree))
                else {
                    continue;
                };
                if !documented.iter().any(|d| refusal.message.contains(d)) {
                    report.fail(
                        format!("{} {:?}: {refusal}", op.name(), node.kind()),
                        format!("{:?}", doc.source),
                    );
                }
            }
        }
    }
    report.finish();
}

#[test]
fn set_leading_comment_value() {
    sweep(Op::SetLeading, Check::Value);
}

#[test]
fn clear_leading_comment_value() {
    sweep(Op::ClearLeading, Check::Value);
}

#[test]
fn set_trailing_comment_value() {
    sweep(Op::SetTrailing, Check::Value);
}

#[test]
fn clear_trailing_comment_value() {
    sweep(Op::ClearTrailing, Check::Value);
}

#[test]
fn set_leading_comment_read_back() {
    sweep(Op::SetLeading, Check::ReadBack);
}

#[test]
fn clear_leading_comment_read_back() {
    sweep(Op::ClearLeading, Check::ReadBack);
}

#[test]
fn set_trailing_comment_read_back() {
    sweep(Op::SetTrailing, Check::ReadBack);
}

#[test]
fn clear_trailing_comment_read_back() {
    sweep(Op::ClearTrailing, Check::ReadBack);
}

#[test]
fn set_key_comment_value() {
    sweep(Op::SetKey, Check::Value);
}

#[test]
fn clear_key_comment_value() {
    sweep(Op::ClearKey, Check::Value);
}

#[test]
fn set_key_comment_read_back() {
    sweep(Op::SetKey, Check::ReadBack);
}

#[test]
fn clear_key_comment_read_back() {
    sweep(Op::ClearKey, Check::ReadBack);
}

fn has_block_scalar_value(entry: &dyn Entry) -> bool {
    matches!(
        entry.value(),
        Some(Node::Scalar(s))
            if matches!(s.style(), Some(ScalarStyle::Literal | ScalarStyle::Folded))
    )
}

#[test]
fn block_scalar_entries_take_a_key_comment() {
    let mut report = Report::default();
    let mut seen = 0usize;
    for doc in crate::tests::common::decodable_corpus() {
        let entries: Vec<SyntaxNode> = doc
            .tree
            .root()
            .descendants()
            .filter(|n| as_entry(n).is_some())
            .collect();
        let nth = |tree: &SyntaxTree, ordinal: usize| {
            let mut found = tree.root().descendants().filter(|n| as_entry(n).is_some());
            found.nth(ordinal).and_then(|n| as_entry(&n))
        };
        for (ordinal, node) in entries.iter().enumerate() {
            let entry = as_entry(node).unwrap();
            if !has_block_scalar_value(entry.as_ref()) {
                continue;
            }
            seen += 1;
            report.checked();
            let example = || format!("{:?}", doc.source);
            let mut fail = |what: &str, detail: String| {
                report.fail(format!("{:?}: {what}", node.kind()), detail);
            };

            let mut tree = doc.tree.clone();
            match entry.set_trailing_comment(&mut tree, TRAILING) {
                Err(refusal)
                    if refusal.kind
                        == (CommentErrorKind::NoSlot {
                            instead: Some(CommentSlot::Key),
                        }) => {}
                other => fail(
                    "trailing set not refused with the key comment named",
                    format!("{} gives {other:?}", example()),
                ),
            }

            if let Err(refusal) = entry.set_key_comment(&mut tree, KEY) {
                fail(
                    "set_key_comment refused",
                    format!("{}: {refusal}", example()),
                );
                continue;
            }
            let set = tree.emit();
            let reads = nth(&tree, ordinal).map(|e| e.key_comment());
            if reads.flatten().as_deref() != Some(KEY) {
                fail(
                    "set does not read back",
                    format!("{} -> {set:?}", example()),
                );
            }
            match crate::tests::common::reparse(&set) {
                Ok((_, value)) if crate::tests::common::same_value(&value, &doc.value) => {}
                _ => fail("set changed the value", format!("{} -> {set:?}", example())),
            }

            let Some(live) = nth(&tree, ordinal) else {
                continue;
            };
            if let Err(refusal) = live.remove_key_comment(&mut tree) {
                fail("clear_key_comment refused", format!("{set:?}: {refusal}"));
                continue;
            }
            let cleared = tree.emit();
            let reads = nth(&tree, ordinal).map(|e| e.key_comment());
            if reads != Some(None) {
                fail("clear leaves a comment", format!("{set:?} -> {cleared:?}"));
            }
            match crate::tests::common::reparse(&cleared) {
                Ok((_, value)) if crate::tests::common::same_value(&value, &doc.value) => {
                    let new_entry = tree
                        .root()
                        .descendants()
                        .filter(|n| as_entry(n).is_some())
                        .nth(ordinal);
                    match new_entry {
                        Some(new_entry) => {
                            if let Err(what) = crate::tests::common::check_locality(
                                &doc.tree, node, &tree, &new_entry,
                            ) {
                                fail(&what, format!("{cleared:?}"));
                            }
                        }
                        None => fail("the entry disappeared", format!("{cleared:?}")),
                    }
                }
                _ => fail("clear changed the value", format!("{set:?} -> {cleared:?}")),
            }
        }
    }
    assert!(
        seen > 0,
        "the corpus has no entry with a block scalar value"
    );
    report.finish();
}

#[test]
fn every_operation_is_applied_somewhere() {
    for op in [
        Op::SetLeading,
        Op::SetTrailing,
        Op::SetKey,
        Op::ClearLeading,
        Op::ClearTrailing,
        Op::ClearKey,
    ] {
        let mut applied = 0usize;
        for doc in crate::tests::common::decodable_corpus() {
            for node in doc.tree.root().descendants() {
                let Some(entry) = as_entry(&node) else {
                    continue;
                };
                let had = op.read(entry.as_ref());
                let mut tree = doc.tree.clone();
                if let Ok(Ok(())) =
                    crate::tests::common::catch(|| op.apply(entry.as_ref(), &mut tree))
                    && (op.expected() != "" || !had.is_empty())
                {
                    applied += 1;
                }
            }
        }
        assert!(applied > 0, "{} was never applied", op.name());
    }
}
