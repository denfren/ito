use itocore::trivia::{first_token_difference, not_trivia, shorten};
use itocore::{TriviaError, TriviaErrorKind, check_trivia_lines};

use crate::ast::Node;
use crate::ast::trivia::{Gap, Slot, gap_at};
use crate::lexer::trivia_token;
use crate::path::Seg;
use crate::syntax::{SyntaxKind::*, SyntaxTree};
use crate::value::Value;

use super::plan::{nl_of, target};
use super::{EditError, Origin, TextEdit, apply_checked};

pub(crate) fn check_lexical(lines: &[String]) -> Result<(), TriviaError> {
    let joined = lines.join("\n");
    let mut p = 0;
    while p < joined.len() {
        let bad = match trivia_token(&joined, p, true) {
            Some((COMMENT, end)) => {
                let c = &joined[p..end];
                if c.starts_with("/*") && !(c.len() >= 4 && c.ends_with("*/")) {
                    Some((p, c.to_string(), true))
                } else {
                    p = end;
                    None
                }
            }
            Some((_, end)) => {
                p = end;
                None
            }
            None => Some((p, joined[p..].to_string(), false)),
        };
        if let Some((at, found, unterminated)) = bad {
            let before = &joined[..at];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            let shown = if unterminated {
                "an unterminated `/*` comment".to_string()
            } else {
                format!("`{}`", shorten(&found))
            };
            return Err(not_trivia(
                line,
                col,
                &found,
                format_args!(
                    "line {line}, column {col}: {shown} is neither white space nor a comment"
                ),
            ));
        }
    }
    Ok(())
}

fn skeleton(tree: &SyntaxTree) -> Vec<(crate::syntax::SyntaxKind, String)> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|e| match e {
            rowan::NodeOrToken::Token(t) => match t.kind() {
                WHITESPACE | NEWLINE | COMMENT => None,
                k => Some((k, t.text().to_string())),
            },
            rowan::NodeOrToken::Node(n) => Some((n.kind(), String::new())),
        })
        .collect()
}

pub(crate) fn same_content(before: &SyntaxTree, after: &SyntaxTree) -> Result<(), String> {
    if let Some(d) = first_token_difference(&skeleton(before), &skeleton(after)) {
        return Err(format!("the document's structure changes: {d}"));
    }
    if let (Ok(x), Ok(y)) = (Value::from_tree(before), Value::from_tree(after))
        && x != y
    {
        return Err("the decoded value of the document changes".to_string());
    }
    Ok(())
}

fn new_text(text: &str, gap: &Gap, lines: &[String], nl: &str) -> String {
    let mut out = String::new();

    let bom = itocore::text::bom_len(text);
    if !lines.is_empty() && gap.start > bom && !text[..gap.start].ends_with('\n') {
        out.push_str(nl);
    }
    for l in lines {
        out.push_str(l);
        out.push_str(nl);
    }
    out
}

fn set_trivia(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
    slot: Slot,
) -> Result<(), EditError> {
    check_trivia_lines(lines)?;
    let t: Node = target(tree, path)?;
    let gap = gap_at(&t, slot).map_err(|why| TriviaError::new(TriviaErrorKind::NoGap, why))?;
    check_lexical(lines)?;
    if gap.lines == lines {
        return Ok(());
    }
    let text = tree.emit();
    let nl = nl_of(&text);
    let edit = TextEdit::replace(gap.start, gap.end, new_text(&text, &gap, lines, nl));
    let next = apply_checked(&text, tree, vec![edit], Origin::Caller).map_err(|e| match e {
        EditError::WouldBreak { source } => TriviaError::new(
            TriviaErrorKind::ChangesValue {
                detail: source.to_string(),
            },
            format_args!("the document would no longer parse: {source}"),
        )
        .into(),
        other => other,
    })?;
    same_content(tree, &next).map_err(|detail| {
        EditError::from(TriviaError::new(
            TriviaErrorKind::ChangesValue {
                detail: detail.clone(),
            },
            detail,
        ))
    })?;
    *tree = next;
    Ok(())
}

pub fn set_trivia_before(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, lines, Slot::Before)
}

pub fn set_trivia_after(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, lines, Slot::After)
}

pub fn set_trivia_inside(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, lines, Slot::Inside)
}

pub(crate) fn is_comment_line(line: &str) -> bool {
    let t = line.trim_matches([' ', '\t']);
    !t.is_empty()
        && matches!(trivia_token(t, 0, true), Some((COMMENT, end)) if end == t.len())
        && !(t.starts_with("/*") && !(t.len() >= 4 && t.ends_with("*/")))
}

pub(crate) fn attached_len(before: &[String]) -> usize {
    before
        .iter()
        .rev()
        .take_while(|l| is_comment_line(l))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(s: &str) -> SyntaxTree {
        crate::parse_recover(s).0
    }

    #[test]
    fn same_content_ignores_trivia_and_names_a_difference() {
        assert!(
            same_content(
                &tree("a = 1\nb = 2\n"),
                &tree("a = 1 # x\n\n/* y */\nb = 2\n")
            )
            .is_ok()
        );
        let e = same_content(&tree("a = 1\n"), &tree("a = 2\n")).unwrap_err();
        assert!(
            e.contains("the token `1` would become the token `2`"),
            "{e}"
        );

        let e = same_content(&tree("a = 1\nb = 2\n"), &tree("a = 1 b = 2\n")).unwrap_err();
        assert!(!e.is_empty());
        assert!(same_content(&tree("a = 1\n"), &tree("a = 1\nb = 2\n")).is_err());
    }

    #[test]
    fn lexical_check() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_lexical(&l(&[])).is_ok());
        assert!(check_lexical(&l(&["", " \t", "# a", "// b", "/* c */", "/* d", "e */"])).is_ok());
        let e = check_lexical(&l(&["# a", "  ab"])).unwrap_err();
        assert_eq!(
            e.kind,
            TriviaErrorKind::NotTrivia {
                line: 2,
                col: 3,
                found: "ab".into()
            }
        );
        let e = check_lexical(&l(&["x", "/* d"])).unwrap_err();
        assert!(matches!(
            e.kind,
            TriviaErrorKind::NotTrivia {
                line: 1,
                col: 1,
                ..
            }
        ));
        let e = check_lexical(&l(&["", "/* d"])).unwrap_err();
        assert!(matches!(
            e.kind,
            TriviaErrorKind::NotTrivia {
                line: 2,
                col: 1,
                ..
            }
        ));
    }

    #[test]
    fn attached_run() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(attached_len(&l(&["", "# a", "  // b", "/* c */"])), 3);
        assert_eq!(attached_len(&l(&["# a", "/* x", "y */"])), 0);
        assert_eq!(attached_len(&l(&["/* a */ /* b */"])), 0);
        assert_eq!(attached_len(&l(&["# a", ""])), 0);
    }
}
