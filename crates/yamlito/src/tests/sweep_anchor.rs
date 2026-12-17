use crate::ast::Node;
use crate::edit::node::{remove_anchor, set_anchor};
use crate::syntax::SyntaxKind;
use crate::tests::common::Report;
use crate::{SyntaxNode, SyntaxTree, Value};

fn eligible(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::SCALAR
            | SyntaxKind::BLOCK_MAPPING
            | SyntaxKind::BLOCK_SEQUENCE
            | SyntaxKind::FLOW_MAPPING
            | SyntaxKind::FLOW_SEQUENCE
    )
}

fn nodes(tree: &SyntaxTree) -> Vec<SyntaxNode> {
    tree.root().descendants().filter(eligible).collect()
}

#[test]
fn set_then_remove_gives_the_text_back() {
    let mut report = Report::default();
    let mut written = 0usize;
    let mut refused = 0usize;
    for doc in crate::tests::common::decodable_corpus() {
        for (ordinal, node) in nodes(&doc.tree).iter().enumerate() {
            let had_anchor = Node::cast(node.clone()).and_then(|n| n.anchor()).is_some();
            let example = |what: &str| format!("{what}: {:?} at node {ordinal}", doc.source);
            let mut tree = doc.tree.clone();
            let set = crate::tests::common::catch(|| set_anchor(&mut tree, node, "sweep"));
            match set {
                Err(panic) => {
                    report.checked();
                    report.fail("set_anchor panics", example(&panic));
                    continue;
                }
                Ok(Err(_refused)) => {
                    refused += 1;
                    continue;
                }
                Ok(Ok(())) => {}
            }
            report.checked();
            written += 1;
            let output = tree.emit();

            let live = nodes(&tree);
            let carries = live
                .get(ordinal)
                .and_then(|n| Node::cast(n.clone()))
                .and_then(|n| n.anchor())
                .is_some_and(|a| a.name() == "sweep");
            if !carries {
                report.fail("anchor not on the node", example(&output));
                continue;
            }
            if crate::tests::common::reparse(&output).is_err()
                || (!had_anchor && Value::from_stream(&tree).is_err())
            {
                report.fail("output does not decode", example(&output));
                continue;
            }
            if had_anchor {
                continue;
            }
            let node = live[ordinal].clone();
            match crate::tests::common::catch(|| remove_anchor(&mut tree, &node)) {
                Ok(Ok(())) if tree.emit() == doc.source => {}
                Ok(Ok(())) => report.fail(
                    "remove does not restore the text",
                    example(&format!("{output:?} -> {:?}", tree.emit())),
                ),
                Ok(Err(e)) => report.fail("remove refused", example(&format!("{e}: {output:?}"))),
                Err(panic) => report.fail("remove panics", example(&panic)),
            }
        }
    }
    assert!(written > 100, "the sweep wrote only {written} anchors");
    assert!(
        refused >= 100,
        "set_anchor refused only {refused} times (floor 100)"
    );
    report.finish();
}
