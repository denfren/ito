use itocore::{TriviaError, TriviaErrorKind, check_trivia_lines};

use crate::ast::{GapSlot, Resolve};
use crate::edit::EditError;
use crate::edit::paths::missing;
use crate::edit::reparse::{
    Compare, Patch, line_ending, parse_edited, patched, same_tokens, text_of,
};
use crate::{Seg, SyntaxTree, Value};

pub fn set_trivia_before(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set(tree, path, GapSlot::Before, lines)
}

pub fn set_trivia_after(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set(tree, path, GapSlot::After, lines)
}

pub fn set_trivia_inside(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set(tree, path, GapSlot::Inside, lines)
}

fn err(kind: TriviaErrorKind, reason: impl std::fmt::Display) -> EditError {
    EditError::Trivia(TriviaError::new(kind, reason))
}

fn set(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    slot: GapSlot,
    lines: &[String],
) -> Result<(), EditError> {
    check_trivia_lines(lines)?;
    let src = text_of(tree);
    let gap = crate::ast::resolve_gap(tree, &src, path, slot).map_err(|e| match e {
        Resolve::Missing(m) => missing(m, path),
        Resolve::NoGap(reason) => err(
            TriviaErrorKind::NoGap,
            format_args!("there is no gap {} that place: {reason}", slot.name()),
        ),
    })?;

    if gap.read() == lines {
        return Ok(());
    }
    check_lexical(lines)?;
    if gap.same_line {
        return Err(err(
            TriviaErrorKind::NoGap,
            "the two tokens that bound the gap share a line, so no line fits between them; \
             put them on lines of their own first",
        ));
    }

    let eol = line_ending(&src);
    let rendered: Vec<String> = lines
        .iter()
        .map(|line| {
            if line.chars().all(|c| c == ' ' || c == '\t') {
                if gap.after_block_scalar {
                    String::new()
                } else {
                    line.clone()
                }
            } else {
                format!("{}{line}", gap.indent)
            }
        })
        .collect();
    let mut text = String::new();
    if !rendered.is_empty() {
        let unterminated_end = gap.end == src.len()
            && !src.is_empty()
            && !src.ends_with(['\n', '\r'])
            && rendered.last().is_some_and(|l| !l.is_empty());
        if gap.needs_break {
            text.push_str(eol);
        }
        text.push_str(&rendered.join(eol));
        if !unterminated_end {
            text.push_str(eol);
        }
    }
    let new_src = patched(&src, vec![Patch::replace(gap.start..gap.end, text)])
        .ok_or_else(|| EditError::internal("the trivia write produced overlapping changes"))?;
    let new = match parse_edited(&src, &new_src) {
        Ok(tree) => tree,
        Err(EditError::Internal(e)) => {
            return Err(err(
                TriviaErrorKind::ChangesValue {
                    detail: format!("the document would not parse any more: {}", e.message),
                },
                "it would turn into something else",
            ));
        }
        Err(e) => return Err(e),
    };
    if let Err(detail) = same_document(tree, &new) {
        return Err(err(
            TriviaErrorKind::ChangesValue { detail },
            "the lines would become content of the document, or end content",
        ));
    }

    let norm = |l: &str| -> String {
        if l.chars().all(|c| c == ' ' || c == '\t') {
            String::new()
        } else {
            l.to_string()
        }
    };
    let new_text = text_of(&new);
    let back = crate::ast::resolve_gap(&new, &new_text, path, slot)
        .map(|g| g.read())
        .ok();
    let wanted: Vec<String> = lines.iter().map(|l| norm(l)).collect();
    if back.map(|b| b.iter().map(|l| norm(l)).collect::<Vec<_>>()) != Some(wanted) {
        return Err(err(
            TriviaErrorKind::Rejected,
            "the lines do not read back from the gap they were written to",
        ));
    }
    tree.set_root(new.root().clone());
    Ok(())
}

fn check_lexical(lines: &[String]) -> Result<(), TriviaError> {
    for (i, line) in lines.iter().enumerate() {
        let mut chars = line.chars().enumerate();
        let mut comment = false;
        let bad = loop {
            match chars.next() {
                None => break None,
                Some((_, ' ' | '\t')) if !comment => {}
                Some((_, '#')) if !comment => comment = true,
                Some((col, c)) if comment && (!c.is_control() || c == '\t') => {
                    let _ = col;
                }
                Some((col, _)) => break Some(col),
            }
        };
        if let Some(col) = bad {
            let found: String = line.chars().skip(col).take(24).collect();
            return Err(TriviaError::new(
                TriviaErrorKind::NotTrivia {
                    line: i + 1,
                    col: col + 1,
                    found: found.clone(),
                },
                format_args!(
                    "line {} has {found:?} at column {}, which is neither white space nor a \
                     `#` comment",
                    i + 1,
                    col + 1
                ),
            ));
        }
    }
    Ok(())
}

fn same_document(old: &SyntaxTree, new: &SyntaxTree) -> Result<(), String> {
    if same_tokens(old.root(), new.root()).is_ok() {
        return Ok(());
    }
    match (
        crate::value::document_shapes(old),
        crate::value::document_shapes(new),
    ) {
        (Ok(a), Ok(b)) => {
            for (i, (x, y)) in a.iter().zip(&b).enumerate() {
                let mut at = vec![format!("document {i}")];
                if let Some(d) = first_difference(x, y, &mut at) {
                    return Err(d);
                }
            }
            if a.len() != b.len() {
                return Err(format!(
                    "the stream would have {} documents instead of {}",
                    b.len(),
                    a.len()
                ));
            }
        }
        (Ok(_), Err(e)) => return Err(format!("the document would no longer decode: {e}")),
        _ => {}
    }
    Compare::default().nodes(old.root(), new.root())
}

fn short(v: &Value) -> String {
    let s = format!("{v:?}");
    match s.char_indices().nth(60) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s,
    }
}

fn first_difference(a: &Value, b: &Value, at: &mut Vec<String>) -> Option<String> {
    if format!("{a:?}") == format!("{b:?}") {
        return None;
    }
    let here = |at: &[String]| at.join(", ");
    match (a, b) {
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                at.push(format!("item {i}"));
                if let Some(d) = first_difference(p, q, at) {
                    return Some(d);
                }
                at.pop();
            }
            None
        }
        (Value::Object(x), Value::Object(y)) if x.len() == y.len() => {
            for (i, ((k1, v1), (k2, v2))) in x.iter().zip(y).enumerate() {
                at.push(format!("entry {i}"));
                if format!("{k1:?}") != format!("{k2:?}") {
                    return Some(format!(
                        "the key at {} would change from {} to {}",
                        here(at),
                        short(k1),
                        short(k2)
                    ));
                }
                if let Some(d) = first_difference(v1, v2, at) {
                    return Some(d);
                }
                at.pop();
            }
            None
        }
        _ => Some(format!(
            "the value at {} would change from {} to {}",
            here(at),
            short(a),
            short(b)
        )),
    }
}
