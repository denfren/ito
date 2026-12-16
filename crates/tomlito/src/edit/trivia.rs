use itocore::trivia::{first_token_difference, not_trivia, shorten};
use itocore::{TriviaError, TriviaErrorKind, check_trivia_lines};

use super::*;
use crate::syntax::SyntaxKind;
use crate::value::DuplicateKeys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Before,
    After,
    Inside,
}

#[derive(Debug)]
pub(crate) struct Gap {
    pub range: Range<usize>,

    pub lines: Vec<String>,

    pub same_line: bool,

    pub prefix_newline: bool,

    pub unterminated: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Flat {
    pub start: usize,
    pub end: usize,
}

type Edges = (Option<usize>, Option<usize>);

fn no_gap(verb: &str, reason: impl std::fmt::Display) -> EditError {
    TriviaError::of(verb, TriviaErrorKind::NoGap, reason).into()
}

impl Doc {
    pub(crate) fn flat(&self) -> Vec<Flat> {
        self.items
            .iter()
            .map(|it| {
                let n = match &it.kind {
                    IKind::Table { node } => node
                        .children()
                        .find(|n| n.kind() == HEADER)
                        .unwrap_or_else(|| node.clone()),
                    IKind::Entry { node, .. } => node.clone(),
                };
                let r = rng(&n);
                Flat {
                    start: r.start,
                    end: r.end,
                }
            })
            .collect()
    }

    pub(crate) fn gap(
        &self,
        prev_end: Option<usize>,
        next_start: Option<usize>,
    ) -> Result<Gap, String> {
        let src = &self.src;
        let bom = if src.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let (start, prefix_newline, rest) = match prev_end {
            None => (bom, false, bom),
            Some(e) => match src[e..].find('\n') {
                Some(i) => (e + i + 1, false, e),
                None => (src.len(), true, e),
            },
        };
        let end = match next_start {
            None => src.len(),
            Some(n) => src[..n].rfind('\n').map_or(bom, |i| i + 1),
        };
        if end < start {
            return Ok(Gap {
                range: start..start,
                lines: Vec::new(),
                same_line: true,
                prefix_newline: false,
                unterminated: false,
            });
        }

        for t in self
            .root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
        {
            let r = usize::from(t.text_range().start())..usize::from(t.text_range().end());
            if r.end <= rest {
                continue;
            }
            if r.start >= end {
                break;
            }
            if !matches!(t.kind(), WHITESPACE | NEWLINE | COMMENT) {
                return Err(format!(
                    "the gap holds {:?}, which is not whitespace or a comment",
                    t.text()
                ));
            }
        }
        let mut lines = Vec::new();
        let mut unterminated = false;
        for seg in src[start..end].split_inclusive('\n') {
            match seg.strip_suffix('\n') {
                Some(l) => lines.push(l.strip_suffix('\r').unwrap_or(l).to_string()),
                None => {
                    lines.push(seg.to_string());
                    unterminated = true;
                }
            }
        }
        Ok(Gap {
            range: start..end,
            lines,
            same_line: false,
            prefix_newline,
            unterminated,
        })
    }

    fn render(&self, gap: &Gap, lines: &[String]) -> String {
        let mut out = String::new();
        if lines.is_empty() {
            return out;
        }
        if gap.prefix_newline {
            out.push_str(self.nl);
        }
        out.push_str(&self.lines_text(lines, gap.unterminated));
        out
    }

    pub(crate) fn trivia_gap(&self, p: &[P], side: Side, verb: &str) -> Result<Gap, EditError> {
        let (prev, next) = self.edges(p, side, verb)?;
        self.gap(prev, next).map_err(|why| no_gap(verb, why))
    }

    fn edges(&self, p: &[P], side: Side, verb: &str) -> Result<Edges, EditError> {
        let flat = self.flat();
        let items_below = |what: &str| {
            no_gap(
                verb,
                format!(
                    "it has items, so it has no gap inside; the gaps are before and after {what}"
                ),
            )
        };
        let around = |i: usize, last: usize| -> Edges {
            match side {
                Side::Before => ((i > 0).then(|| flat[i - 1].end), Some(flat[i].start)),
                _ => (Some(flat[last].end), flat.get(last + 1).map(|f| f.start)),
            }
        };
        match self.resolve(p)? {
            Loc::Root => match side {
                Side::Inside if flat.is_empty() => Ok((None, None)),
                Side::Inside => Err(items_below("its first or last item")),
                _ => Err(no_gap(
                    verb,
                    "the document has no neighbours; its gaps are inside an empty document, or before and after its items",
                )),
            },
            Loc::Section(i) => {
                let last = i + self.items[i + 1..]
                    .iter()
                    .take_while(
                        |it| matches!(it.kind, IKind::Entry { section: Some(s), .. } if s == i),
                    )
                    .count();
                match side {
                    Side::Inside if last > i => Err(items_below("its first entry")),
                    Side::Inside => Ok(around(i, last)).map(|(_, n)| (Some(flat[i].end), n)),
                    _ => Ok(around(i, last)),
                }
            }
            Loc::Member(e) if e.parent().is_some_and(|p| p.kind() == INLINE_TABLE) => {
                self.list_edges(&e, side, verb)
            }
            Loc::Member(e) => {
                let i = self
                    .items
                    .iter()
                    .position(|it| matches!(&it.kind, IKind::Entry { node, .. } if *node == e))
                    .expect("a resolved entry is in the outline");
                if side == Side::Inside {
                    let v = ast::Entry(e).value().ok_or_else(|| not_found(p))?;
                    return self.inside_of(v.syntax(), verb);
                }
                Ok(around(i, i))
            }
            Loc::Element(n) => self.list_edges(&n, side, verb),
            Loc::Virtual | Loc::InlineVirtual(..) => Err(no_gap(
                verb,
                "the table has no node of its own (dotted keys or an implicit parent); its keys have gaps"
                    .to_string(),
            )),
            Loc::Aot(_) => Err(no_gap(
                verb,
                "an array of tables as a whole has no gap; its elements have".to_string(),
            )),
        }
    }

    fn inside_of(&self, v: &SyntaxNode, verb: &str) -> Result<Edges, EditError> {
        if !matches!(v.kind(), ARRAY | INLINE_TABLE) {
            return Err(no_gap(
                verb,
                "a string or number has no gap inside".to_string(),
            ));
        }
        let (items, open, close) = list_parts(v);
        if !items.is_empty() {
            return Err(no_gap(
                verb,
                "it has items, so it has no gap inside; the gaps are before and after its items"
                    .to_string(),
            ));
        }
        match (open, close) {
            (Some(o), Some(c)) => Ok((Some(o), Some(c))),
            _ => Err(no_gap(verb, "it is not closed".to_string())),
        }
    }

    fn list_edges(&self, n: &SyntaxNode, side: Side, verb: &str) -> Result<Edges, EditError> {
        if side == Side::Inside {
            let v = if n.kind() == ENTRY {
                ast::Entry(n.clone()).value().map(|v| v.syntax().clone())
            } else {
                Some(n.clone())
            };
            let v = v.ok_or_else(|| no_gap(verb, "it has no value".to_string()))?;
            return self.inside_of(&v, verb);
        }
        let parent = n.parent().expect("a list item has a parent");
        let (items, open, close) = list_parts(&parent);
        let me = items.iter().position(|x| x == n).expect("item in its list");
        let (Some(open), Some(close)) = (open, close) else {
            return Err(no_gap(
                verb,
                "it is in a list that is not closed".to_string(),
            ));
        };
        let before = if me == 0 {
            open
        } else {
            with_comma(&items[me - 1])
        };
        let after = items.get(me + 1).map_or(close, |x| rng(x).start);
        Ok(match side {
            Side::Before => (Some(before), Some(rng(n).start)),
            _ => (Some(with_comma(n)), Some(after)),
        })
    }

    fn commit_trivia(
        &self,
        tree: &mut SyntaxTree,
        range: Range<usize>,
        text: String,
    ) -> Result<(), EditError> {
        let options = tree.options().clone();
        let old = tree.diagnostics(|| diagnose(&self.src, &options).1);
        let (new, map) = commit::apply_splices(&self.src, vec![(range, text)])
            .map_err(|e| EditError::internal(format!("the trivia's range does not fit: {e}")))?;
        let (nt, diag) = diagnose(&new, &options);
        let check = commit::check(&old.keys, &diag.keys, &map);
        let changes = |detail: String| -> EditError {
            TriviaError::new(
                TriviaErrorKind::ChangesValue { detail },
                "the document would change",
            )
            .into()
        };
        if let Some(i) = check.first_new() {
            return Err(changes(format!(
                "the document would no longer read: {}",
                diag.messages[i]
            )));
        }
        let decode =
            crate::value::DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
        let before = Value::from_tree_with(tree, &decode);
        let after = Value::from_tree_with(&nt, &decode);
        match (&before, &after) {
            (Ok(a), Ok(b)) => {
                if let Some(d) = first_difference(a, b, "the document") {
                    return Err(changes(d));
                }
            }
            (Ok(_), Err(e)) => {
                return Err(changes(format!("the document would no longer decode: {e}")));
            }
            _ => {}
        }
        let a = tokens(tree.root());
        let b = tokens(nt.root());
        if let Some(d) = first_token_difference(&a, &b) {
            return Err(changes(d));
        }
        tree.set_root(nt.root().clone(), Rc::new(diag));
        Ok(())
    }
}

fn list_parts(parent: &SyntaxNode) -> (Vec<SyntaxNode>, Option<usize>, Option<usize>) {
    let items = parent
        .children()
        .filter(|n| n.kind().is_value() || n.kind() == ENTRY)
        .collect();
    let open = parent
        .first_token()
        .filter(|t| matches!(t.kind(), L_BRACKET | L_BRACE))
        .map(|t| usize::from(t.text_range().end()));
    let close = parent
        .last_token()
        .filter(|t| matches!(t.kind(), R_BRACKET | R_BRACE))
        .map(|t| usize::from(t.text_range().start()));
    (items, open, close)
}

pub(super) fn with_comma(n: &SyntaxNode) -> usize {
    let mut cur = n.next_sibling_or_token();
    while let Some(e) = &cur {
        match e.kind() {
            WHITESPACE => cur = e.next_sibling_or_token(),
            COMMA => return erng(e).end,
            _ => break,
        }
    }
    rng(n).end
}

fn tokens(root: &SyntaxNode) -> Vec<(SyntaxKind, String)> {
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

fn first_difference(a: &Value, b: &Value, what: &str) -> Option<String> {
    match (a, b) {
        (Value::Table(x), Value::Table(y)) => {
            for (k, v) in x.iter() {
                match y.get(k) {
                    None => return Some(format!("the key `{k}` would disappear")),
                    Some(w) => {
                        if let Some(d) = first_difference(v, w, &format!("the value of `{k}`")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.iter()
                .find(|(k, _)| x.get(k).is_none())
                .map(|(k, _)| format!("the key `{k}` would appear"))
        }
        (Value::Array(x), Value::Array(y)) => {
            for (v, w) in x.iter().zip(y) {
                if let Some(d) = first_difference(v, w, &format!("an element of {what}")) {
                    return Some(d);
                }
            }
            (x.len() != y.len()).then(|| format!("{what} would change its length"))
        }
        _ => (a != b).then(|| format!("{what} would change")),
    }
}

fn lex_line(line: &str) -> Result<(), (usize, String)> {
    let mut chars = line.chars().enumerate();
    while let Some((i, c)) = chars.next() {
        match c {
            ' ' | '\t' => {}
            '#' => {
                for (j, c) in chars {
                    if crate::scalar::is_forbidden_control(c) {
                        return Err((j + 1, c.escape_default().to_string()));
                    }
                }
                return Ok(());
            }
            _ => {
                let rest: String = line.chars().skip(i).collect();
                return Err((i + 1, rest));
            }
        }
    }
    Ok(())
}

fn check_lexical(lines: &[String]) -> Result<(), EditError> {
    check_trivia_lines(lines)?;
    for (n, l) in lines.iter().enumerate() {
        if let Err((col, found)) = lex_line(l) {
            let shown = shorten(&found);
            return Err(not_trivia(
                n + 1,
                col,
                &found,
                format_args!(
                    "line {} is not whitespace or a `#` comment (found {shown:?} at column {col})",
                    n + 1
                ),
            )
            .into());
        }
    }
    Ok(())
}

fn set_trivia(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    side: Side,
    lines: &[String],
) -> Result<(), EditError> {
    let p = to_p(path)?;
    check_lexical(lines)?;
    let doc = Doc::new(tree, &LayoutOptions::default())?;
    let gap = doc.trivia_gap(&p, side, "set")?;
    if gap.lines == lines {
        return Ok(());
    }
    if gap.same_line {
        return Err(no_gap(
            "set",
            format!(
                "the neighbours of this gap share a line, so it has no room for a line of its own (it would need a line break); {} has none to write into",
                describe(&p)
            ),
        ));
    }
    let text = doc.render(&gap, lines);
    doc.commit_trivia(tree, gap.range, text)
}

pub(crate) fn read_trivia(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    side: Side,
) -> Result<Option<Vec<String>>, ast::KeyError> {
    super::read_with(tree, path, None, super::read_error, |doc, p| {
        Ok(Some(doc.trivia_gap(p, side, "read")?.lines))
    })
}

pub fn set_trivia_before(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, Side::Before, lines)
}

pub fn set_trivia_after(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, Side::After, lines)
}

pub fn set_trivia_inside(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia(tree, path, Side::Inside, lines)
}

#[cfg(test)]
mod tests {
    use super::lex_line;

    #[test]
    fn lexing_a_trivia_line() {
        assert!(lex_line("").is_ok());
        assert!(lex_line(" \t# a # b \t").is_ok());
        assert_eq!(lex_line("  x = 1"), Err((3, "x = 1".to_string())));
        assert_eq!(lex_line("# a\u{7f}"), Err((4, "\\u{7f}".to_string())));
        assert_eq!(lex_line("\u{a0}# c"), Err((1, "\u{a0}# c".to_string())));
        assert!(lex_line("é").is_err());
        assert!(lex_line("# é").is_ok());
    }
}
