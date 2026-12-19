use std::fmt;

use crate::error::{Classify, ErrorClass};

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct TriviaError {
    pub kind: TriviaErrorKind,

    pub message: String,

    pub reason: String,
}

impl TriviaError {
    pub fn new(kind: TriviaErrorKind, reason: impl fmt::Display) -> Self {
        Self::of("set", kind, reason)
    }

    pub fn of(verb: &str, kind: TriviaErrorKind, reason: impl fmt::Display) -> Self {
        let reason = reason.to_string();
        Self {
            kind,
            message: format!("cannot {verb} trivia: {reason}"),
            reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TriviaErrorKind {
    NoGap,

    NotTrivia {
        line: usize,

        col: usize,

        found: String,
    },

    SwallowsFollowing {
        line: usize,

        col: usize,

        found: String,
    },

    CommentsDisabled {
        line: usize,

        col: usize,

        found: String,
    },

    ChangesValue {
        detail: String,
    },

    LineBreak,

    StaleHandle,

    Rejected,
}

impl Classify for TriviaError {
    fn class(&self) -> ErrorClass {
        match self.kind {
            TriviaErrorKind::NoGap | TriviaErrorKind::ChangesValue { .. } => {
                ErrorClass::Unrepresentable
            }
            TriviaErrorKind::Rejected => ErrorClass::Internal,
            _ => ErrorClass::InvalidInput,
        }
    }
}

pub fn shorten(s: &str) -> String {
    crate::text::shorten(s, 16)
}

pub fn not_trivia(line: usize, col: usize, found: &str, message: impl fmt::Display) -> TriviaError {
    TriviaError::new(
        TriviaErrorKind::NotTrivia {
            line,
            col,
            found: shorten(found),
        },
        message,
    )
}

pub fn swallows_following(
    line: usize,
    col: usize,
    found: &str,
    message: impl fmt::Display,
) -> TriviaError {
    TriviaError::new(
        TriviaErrorKind::SwallowsFollowing {
            line,
            col,
            found: shorten(found),
        },
        message,
    )
}

pub fn comments_disabled(
    line: usize,
    col: usize,
    found: &str,
    message: impl fmt::Display,
) -> TriviaError {
    TriviaError::new(
        TriviaErrorKind::CommentsDisabled {
            line,
            col,
            found: shorten(found),
        },
        message,
    )
}

pub fn first_token_difference<K: PartialEq + fmt::Debug>(
    old: &[(K, String)],
    new: &[(K, String)],
) -> Option<String> {
    let show = |(k, t): &(K, String)| {
        if t.is_empty() {
            format!("a {k:?} node")
        } else {
            format!("the token `{}`", shorten(t))
        }
    };
    match old.iter().zip(new).position(|(a, b)| a != b) {
        Some(i) => Some(format!("{} would become {}", show(&old[i]), show(&new[i]))),
        None if old.len() > new.len() => {
            Some(format!("{} would be swallowed", show(&old[new.len()])))
        }
        None if new.len() > old.len() => Some(format!("{} would appear", show(&new[old.len()]))),
        None => None,
    }
}

pub fn check_trivia_lines(lines: &[String]) -> Result<(), TriviaError> {
    match lines.iter().position(|l| l.contains(['\n', '\r'])) {
        None => Ok(()),
        Some(i) => Err(TriviaError::new(
            TriviaErrorKind::LineBreak,
            format_args!(
                "line {} contains a line break; pass one entry per line",
                i + 1
            ),
        )),
    }
}

pub fn trivia_line_col(lines: &[String], eol: &str, off: usize) -> (usize, usize) {
    let mut start = 0;
    for (i, l) in lines.iter().enumerate() {
        let end = start + l.len();
        if off <= end || i + 1 == lines.len() {
            let col = l
                .char_indices()
                .take_while(|(b, _)| start + b < off)
                .count();
            return (i + 1, col + 1);
        }
        start = end + eol.len();
    }
    (1, 1)
}

pub fn not_trivia_in_lines(
    lines: &[String],
    eol: &str,
    off: usize,
    found: &str,
    hint: impl fmt::Display,
) -> TriviaError {
    let (line, col) = trivia_line_col(lines, eol, off);
    not_trivia(
        line,
        col,
        found,
        format_args!("line {line}, column {col}: {hint}"),
    )
}

pub fn check_trivia_lines_with(
    lines: &[String],
    mut lex_line: impl FnMut(&str) -> Result<(), (usize, String)>,
    mut on_error: impl FnMut(usize, usize, &str) -> TriviaError,
) -> Result<(), TriviaError> {
    check_trivia_lines(lines)?;
    for (i, line) in lines.iter().enumerate() {
        if let Err((col, found)) = lex_line(line) {
            return Err(on_error(i + 1, col, &found));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlankPolicy {
    Keep,

    Collapse,

    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RemoveOptions {
    pub comment: bool,

    pub blank_before: BlankPolicy,

    pub blank_after: BlankPolicy,
}

impl Default for RemoveOptions {
    fn default() -> Self {
        Self {
            comment: true,
            blank_before: BlankPolicy::Collapse,
            blank_after: BlankPolicy::Collapse,
        }
    }
}

impl RemoveOptions {
    pub const ITEM_ONLY: RemoveOptions = RemoveOptions {
        comment: false,
        blank_before: BlankPolicy::Keep,
        blank_after: BlankPolicy::Keep,
    };
}

pub fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

pub fn attached_run_len(before: &[String]) -> usize {
    before.iter().rev().take_while(|l| !is_blank(l)).count()
}

pub fn tidy_after_removal(
    before: &[String],
    attached: usize,
    after: &[String],
    at_start: bool,
    at_end: bool,
    opts: &RemoveOptions,
) -> Vec<String> {
    let before = if opts.comment {
        &before[..before.len() - attached.min(before.len())]
    } else {
        before
    };
    let b = before.iter().rev().take_while(|l| is_blank(l)).count();
    let head = &before[..before.len() - b];
    let before_run = &before[before.len() - b..];
    let a = after.iter().take_while(|l| is_blank(l)).count();
    let after_run = &after[..a];
    let tail = &after[a..];

    let collapsing = (opts.blank_before == BlankPolicy::Collapse) as usize * b
        + (opts.blank_after == BlankPolicy::Collapse) as usize * a;
    let mut governed = collapsing.min(1);

    let touches_now = (at_start && head.is_empty()) || (at_end && tail.is_empty());
    let touched_before =
        (at_start && head.is_empty() && b > 0) || (at_end && tail.is_empty() && a > 0);
    if touches_now && !touched_before {
        governed = 0;
    }

    let mut out: Vec<String> = head.to_vec();
    if opts.blank_before == BlankPolicy::Keep {
        out.extend_from_slice(before_run);
    }
    out.extend(std::iter::repeat_n(String::new(), governed));
    if opts.blank_after == BlankPolicy::Keep {
        out.extend_from_slice(after_run);
    }
    out.extend_from_slice(tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn gap(spec: &str) -> Vec<String> {
        spec.split_whitespace()
            .map(|t| {
                if t == "b" {
                    String::new()
                } else {
                    t.to_string()
                }
            })
            .collect()
    }

    fn run(before: &str, after: &str, start: bool, end: bool, o: RemoveOptions) -> Vec<String> {
        let before = gap(before);
        let attached = attached_run_len(&before);
        tidy_after_removal(&before, attached, &gap(after), start, end, &o)
    }

    #[test]
    fn the_plan_table() {
        let d = RemoveOptions::default;

        assert_eq!(run("b", "b", false, false, d()), gap("b"));

        assert_eq!(run("b b", "b b", false, false, d()), gap("b"));

        assert_eq!(run("b #B", "b", false, false, d()), gap("b"));

        assert_eq!(run("#h b #B", "", false, false, d()), gap("#h b"));

        let o = RemoveOptions {
            blank_before: BlankPolicy::Remove,
            ..d()
        };
        assert_eq!(run("b b", "b b", false, false, o), gap("b"));

        let o = RemoveOptions {
            blank_before: BlankPolicy::Remove,
            blank_after: BlankPolicy::Remove,
            ..d()
        };
        assert!(run("b b", "b b", false, false, o).is_empty());

        let o = RemoveOptions {
            comment: false,
            ..d()
        };
        assert_eq!(run("b #B", "b", false, false, o), gap("b #B b"));

        assert!(run("b", "", false, true, d()).is_empty());

        assert_eq!(run("b", "b", false, true, d()), gap("b"));

        assert!(run("", "b", true, false, d()).is_empty());

        assert_eq!(run("b", "b", true, false, d()), gap("b"));
    }

    #[test]
    fn keep_leaves_a_side_alone() {
        let o = RemoveOptions {
            blank_before: BlankPolicy::Keep,
            blank_after: BlankPolicy::Collapse,
            ..RemoveOptions::default()
        };
        assert_eq!(run("b b", "b b", false, false, o), gap("b b b"));
        assert_eq!(
            run("b #B", "b b", false, false, RemoveOptions::ITEM_ONLY),
            gap("b #B b b")
        );
    }

    #[test]
    fn comment_lines_are_kept_in_order() {
        assert_eq!(
            tidy_after_removal(
                &s(&["#x", "", "#B"]),
                1,
                &s(&["", "#y"]),
                false,
                false,
                &RemoveOptions::default()
            ),
            s(&["#x", "", "#y"])
        );
    }

    #[test]
    fn line_breaks() {
        assert!(check_trivia_lines(&s(&["a\r"])).is_err());
        assert_eq!(
            TriviaError::new(TriviaErrorKind::NoGap, "inside a token").to_string(),
            "cannot set trivia: inside a token"
        );
    }

    #[test]
    fn line_breaks_reject_lf_and_cr_and_name_the_line() {
        for line in ["a\n", "a\r", "a\r\n"] {
            let e = check_trivia_lines(&s(&[line])).unwrap_err();
            assert_eq!(e.kind, TriviaErrorKind::LineBreak, "{line:?}");
            assert_eq!(
                e.reason,
                "line 1 contains a line break; pass one entry per line"
            );
        }
        let e = check_trivia_lines(&s(&["ok", "bad\n"])).unwrap_err();
        assert!(e.reason.starts_with("line 2 contains a line break"), "{e}");
    }

    #[test]
    fn first_token_difference_reports_the_first_change_or_length_change() {
        let pair = |k: &'static str, t: &str| (k, t.to_string());
        let old = [pair("Key", "a"), pair("Space", " "), pair("Value", "1")];
        assert_eq!(first_token_difference(&old, &old), None);

        assert_eq!(
            first_token_difference(
                &old,
                &[pair("Key", "b"), pair("Space", " "), pair("Value", "1"),]
            ),
            Some("the token `a` would become the token `b`".into())
        );
        assert_eq!(
            first_token_difference(&old[..2], &old),
            Some("the token `1` would appear".into())
        );
        assert_eq!(
            first_token_difference(&old, &old[..2]),
            Some("the token `1` would be swallowed".into())
        );
        assert_eq!(
            first_token_difference(&[pair("Node", "")], &[pair("Node", "")]),
            None
        );
        assert_eq!(
            first_token_difference(&[pair("Node", "")], &[pair("Key", "a")]),
            Some("a \"Node\" node would become the token `a`".into())
        );
        assert_eq!(
            first_token_difference(&[pair("Key", "a")], &[pair("Node", "")]),
            Some("the token `a` would become a \"Node\" node".into())
        );
        let long = "abcdefghijklmnopqrstuvwxyz";
        assert_eq!(
            first_token_difference(&[pair("Key", long)], &[pair("Key", "b")]),
            Some("the token `abcdefghijklmnop…` would become the token `b`".into())
        );
    }

    #[test]
    fn lexical_line_helpers() {
        let lines = s(&["# ok", "  x y"]);
        assert_eq!(trivia_line_col(&lines, "\n", 3), (1, 4));
        assert_eq!(trivia_line_col(&lines, "\n", 5), (2, 1));
        assert_eq!(trivia_line_col(&lines, "\n", 7), (2, 3));

        let e = not_trivia_in_lines(&lines, "\n", 7, "x y", "bad token");
        assert!(matches!(
            e.kind,
            TriviaErrorKind::NotTrivia {
                line: 2,
                col: 3,
                ..
            }
        ));
        assert_eq!(
            e.to_string(),
            "cannot set trivia: line 2, column 3: bad token"
        );

        let e = check_trivia_lines_with(
            &lines,
            |line| {
                if line.contains("x y") {
                    Err((3, "x y".to_string()))
                } else {
                    Ok(())
                }
            },
            |line, col, found| {
                TriviaError::new(
                    TriviaErrorKind::NotTrivia {
                        line,
                        col,
                        found: found.to_string(),
                    },
                    "bad",
                )
            },
        )
        .unwrap_err();
        assert!(matches!(e.kind, TriviaErrorKind::NotTrivia { line: 2, .. }));
        assert!(
            check_trivia_lines_with(&s(&["age\nnext"]), |_| Ok(()), |_, _, _| { unreachable!() })
                .is_err()
        );
    }
}
