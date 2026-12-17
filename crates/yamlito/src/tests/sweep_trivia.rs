use crate::edit::{self, EditError};
use crate::tests::common::{Report, Rng};
use crate::{Seg, SyntaxKind, SyntaxNode, SyntaxTree, TriviaErrorKind, ast};

#[derive(Clone, Copy, Debug)]
enum Slot {
    Before,
    After,
    Inside,
}

const VALID: &[&str] = &[
    "",
    "# c",
    "#",
    "#x",
    "  # deep",
    "      # deeper",
    "\t# tab",
    "  ",
    "# a: b",
    "# - x",
    "# --- ",
    "    ",
];
const INVALID: &[&str] = &[
    "---",
    "...",
    "%YAML 1.2",
    "k: v",
    "- x",
    "x # y",
    "[",
    "\u{a0}",
    "a#b",
    "# a\u{1}",
];

fn entry_kind(k: SyntaxKind) -> bool {
    matches!(
        k,
        SyntaxKind::BLOCK_MAPPING_ENTRY
            | SyntaxKind::FLOW_MAPPING_ENTRY
            | SyntaxKind::BLOCK_SEQUENCE_ENTRY
            | SyntaxKind::FLOW_SEQUENCE_ENTRY
    )
}

fn addresses(tree: &SyntaxTree) -> Vec<Vec<Seg<'static>>> {
    fn walk(node: &SyntaxNode, prefix: &mut Vec<Seg<'static>>, out: &mut Vec<Vec<Seg<'static>>>) {
        let mut index = 0;
        for child in node.children() {
            if entry_kind(child.kind()) {
                prefix.push(Seg::Index(index));
                index += 1;
                out.push(prefix.clone());

                let mut keyed = !matches!(
                    child.kind(),
                    SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY
                );
                for el in child.children_with_tokens() {
                    match el {
                        rowan::NodeOrToken::Token(t) if t.kind() == SyntaxKind::COLON => {
                            keyed = true;
                        }
                        rowan::NodeOrToken::Node(inner) if keyed => walk(&inner, prefix, out),
                        _ => {}
                    }
                }
                prefix.pop();
            } else {
                walk(&child, prefix, out);
            }
        }
    }
    let mut out = vec![vec![]];
    for (d, doc) in tree
        .root()
        .children()
        .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
        .enumerate()
    {
        let mut prefix = if d == 0 {
            vec![]
        } else {
            vec![Seg::Document(d)]
        };
        if d > 0 {
            out.push(prefix.clone());
        }
        walk(&doc, &mut prefix, &mut out);
    }
    out
}

fn read(t: &SyntaxTree, slot: Slot, path: &[Seg<'_>]) -> Option<Vec<String>> {
    match slot {
        Slot::Before => ast::trivia_before(t, path),
        Slot::After => ast::trivia_after(t, path),
        Slot::Inside => ast::trivia_inside(t, path),
    }
    .ok()
    .flatten()
}

fn write(
    t: &mut SyntaxTree,
    slot: Slot,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    match slot {
        Slot::Before => edit::set_trivia_before(t, path, lines),
        Slot::After => edit::set_trivia_after(t, path, lines),
        Slot::Inside => edit::set_trivia_inside(t, path, lines),
    }
}

fn blankish(l: &str) -> String {
    if l.chars().all(|c| c == ' ' || c == '\t') {
        String::new()
    } else {
        l.to_string()
    }
}

#[test]
fn random_trivia_never_changes_the_value() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut report = Report::default();
    let (mut accepted, mut refused) = (0usize, 0usize);
    for doc in crate::tests::common::decodable_corpus() {
        let paths = addresses(&doc.tree);

        let stride = (paths.len() / 24).max(1);
        for path in paths.iter().step_by(stride) {
            for slot in [Slot::Before, Slot::After, Slot::Inside] {
                let current = read(&doc.tree, slot, path);

                if let Some(lines) = &current {
                    let mut t = doc.tree.clone();
                    report.checked();
                    match crate::tests::common::catch(|| write(&mut t, slot, path, lines)) {
                        Ok(Ok(())) if t.emit() == doc.source => {}
                        other => report.fail(
                            format!("{slot:?}: set(get()) is not the identity"),
                            format!(
                                "{:?} {path:?} {lines:?} {:?}",
                                doc.source,
                                other.map(|r| r.map_err(|e| e.to_string()))
                            ),
                        ),
                    }
                }

                for round in 0..4 {
                    let n = rng.below(4);
                    let mut lines: Vec<String> = (0..n)
                        .map(|_| VALID[rng.below(VALID.len())].to_string())
                        .collect();
                    let invalid = round == 3 && n > 0;
                    if invalid {
                        let at = rng.below(lines.len());
                        lines[at] = INVALID[rng.below(INVALID.len())].to_string();
                    }
                    let mut t = doc.tree.clone();
                    report.checked();
                    let example = format!("{:?} {path:?} {slot:?} {lines:?}", doc.source);
                    let result =
                        match crate::tests::common::catch(|| write(&mut t, slot, path, &lines)) {
                            Ok(r) => r,
                            Err(panic) => {
                                report.fail(format!("{slot:?}: panic: {panic}"), example);
                                continue;
                            }
                        };
                    match result {
                        Err(EditError::Trivia(e)) => {
                            refused += 1;
                            if t.emit() != doc.source {
                                report.fail("a refused write changed the tree", &example);
                            }
                            match e.kind.clone() {
                                TriviaErrorKind::NoGap
                                | TriviaErrorKind::NotTrivia { .. }
                                | TriviaErrorKind::ChangesValue { .. } => {}
                                other => report.fail(
                                    format!("{slot:?}: refused as {other:?}"),
                                    format!("{example}: {e}"),
                                ),
                            }
                        }
                        Err(
                            EditError::NotFound(_)
                            | EditError::IndexOutOfRange(_)
                            | EditError::WrongKind(_),
                        ) => {
                            refused += 1;
                        }
                        Err(other) => report.fail(
                            format!("{slot:?}: refused as {other:?}"),
                            format!("{example}: {other}"),
                        ),
                        Ok(()) => {
                            accepted += 1;
                            if invalid {
                                report.fail(
                                    "a line that is not trivia was accepted",
                                    example.clone(),
                                );
                            }
                            let out = t.emit();
                            match crate::tests::common::reparse(&out) {
                                Err(what) => report.fail(what, format!("{example} -> {out:?}")),
                                Ok((reparsed, value)) => {
                                    if !crate::tests::common::same_value(&value, &doc.value) {
                                        report.fail(
                                            "an accepted write changed the value",
                                            format!("{example} -> {out:?}"),
                                        );
                                    }
                                    let kinds = |tree: &SyntaxTree| {
                                        crate::tests::common::content_tokens(tree)
                                            .into_iter()
                                            .map(|(kind, _)| kind)
                                            .collect::<Vec<_>>()
                                    };
                                    if kinds(&t) != kinds(&doc.tree) {
                                        report.fail(
                                            "a trivia write changed the content-token structure",
                                            format!("{example} -> {out:?}"),
                                        );
                                    }
                                    let back = read(&reparsed, slot, path);
                                    let wanted: Vec<String> =
                                        lines.iter().map(|l| blankish(l)).collect();
                                    let got: Option<Vec<String>> =
                                        back.map(|b| b.iter().map(|l| blankish(l)).collect());
                                    if got.as_ref() != Some(&wanted) {
                                        report.fail(
                                            "an accepted write does not read back",
                                            format!("{example} -> {out:?} reads {got:?}"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(accepted > 1000, "only {accepted} writes were accepted");
    assert!(refused > 100, "only {refused} writes were refused");
    report.finish();
}
