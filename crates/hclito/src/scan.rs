use std::collections::HashMap;

use crate::lexer::{heredoc_close, heredoc_marker, heredoc_open};

fn is_line_break(src: &str, i: usize) -> bool {
    let b = src.as_bytes();
    b[i] == b'\n' || (b[i] == b'\r' && b.get(i + 1) == Some(&b'\n'))
}

const MAX_NESTING: usize = crate::ParseOptions::HARD_MAX_DEPTH;

#[derive(Clone, Copy)]
enum Seq {
    Closed(usize),

    Unclosed { limited: bool },
}

#[derive(Clone, Copy)]
struct Leaf {
    end: usize,
    closed: bool,

    poisoned: bool,
    limited: bool,
}

pub(crate) struct Scanner<'s> {
    src: &'s str,
    ml: bool,
    seqs: HashMap<usize, Option<usize>>,
}

impl<'s> Scanner<'s> {
    pub(crate) fn new(src: &'s str, multiline: bool) -> Self {
        Self {
            src,
            ml: multiline,
            seqs: HashMap::new(),
        }
    }

    pub(crate) fn skip_quoted(&mut self, p: usize) -> (usize, bool) {
        let l = self.quoted_at(p, 0);
        (l.end, l.closed)
    }

    pub(crate) fn skip_sequence(&mut self, p: usize) -> Option<usize> {
        match self.sequence_at(p, 1) {
            Seq::Closed(e) => Some(e),
            Seq::Unclosed { .. } => None,
        }
    }

    pub(crate) fn skip_heredoc(&mut self, p: usize) -> (usize, bool) {
        let l = self.heredoc_at(p, 0);
        (l.end, l.closed)
    }

    fn quoted_at(&mut self, p: usize, nesting: usize) -> Leaf {
        let src = self.src;
        let b = src.as_bytes();
        let ml = self.ml;
        let mut i = p + 1;
        while i < b.len() {
            match b[i] {
                b'"' => {
                    return Leaf {
                        end: i + 1,
                        closed: true,
                        poisoned: false,
                        limited: false,
                    };
                }
                _ if !ml && is_line_break(src, i) => {
                    return Leaf {
                        end: i,
                        closed: false,
                        poisoned: false,
                        limited: false,
                    };
                }
                b'\\' => {
                    i += 1;
                    if i < b.len() && (ml || !is_line_break(src, i)) {
                        i += 1;
                    }
                }
                c @ (b'$' | b'%') => {
                    if src[i..].starts_with(if c == b'$' { "$${" } else { "%%{" }) {
                        i += 3;
                    } else if b.get(i + 1) == Some(&b'{') {
                        match self.sequence_at(i + 2, nesting + 1) {
                            Seq::Closed(e) => i = e,

                            Seq::Unclosed { limited } => {
                                return Leaf {
                                    end: line_end(src, i),
                                    closed: false,
                                    poisoned: true,
                                    limited,
                                };
                            }
                        }
                    } else {
                        i += 1;
                    }
                }
                _ => i += 1,
            }
        }
        Leaf {
            end: src.len(),
            closed: false,
            poisoned: false,
            limited: false,
        }
    }

    fn sequence_at(&mut self, p: usize, nesting: usize) -> Seq {
        if nesting > MAX_NESTING {
            return Seq::Unclosed { limited: true };
        }
        if let Some(&known) = self.seqs.get(&p) {
            return known.map_or(Seq::Unclosed { limited: false }, Seq::Closed);
        }
        let src = self.src;
        let b = src.as_bytes();
        let (mut i, mut depth) = (p, 1usize);
        let outcome = loop {
            if i >= b.len() {
                break Seq::Unclosed { limited: false };
            }
            match b[i] {
                b'"' => {
                    let l = self.quoted_at(i, nesting);
                    if l.poisoned {
                        break Seq::Unclosed { limited: l.limited };
                    }
                    i = l.end.max(i + 1);
                }
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        break Seq::Closed(i);
                    }
                }
                b'#' => i = line_end(src, i),
                b'/' if src[i..].starts_with("//") => i = line_end(src, i),
                b'/' if src[i..].starts_with("/*") => i = block_comment_end(src, i),
                b'<' if heredoc_open(&src[i..]).is_some() => {
                    let l = self.heredoc_at(i, nesting);
                    if l.poisoned {
                        break Seq::Unclosed { limited: l.limited };
                    }
                    i = l.end;
                }
                _ => i += 1,
            }
        };
        match outcome {
            Seq::Closed(e) => {
                self.seqs.insert(p, Some(e));
            }
            Seq::Unclosed { limited: false } => {
                self.seqs.insert(p, None);
            }
            Seq::Unclosed { limited: true } => {}
        }
        outcome
    }

    fn heredoc_at(&mut self, p: usize, nesting: usize) -> Leaf {
        let src = self.src;
        let open = heredoc_open(&src[p..]).expect("caller checked for a heredoc opener");
        let marker = heredoc_marker(&src[p..p + open]);
        let b = src.as_bytes();
        let mut i = p + open;
        let mut line_start = true;
        let (mut poisoned, mut limited) = (false, false);
        loop {
            if line_start && let Some((_, end)) = heredoc_close(&src[i..], marker) {
                return Leaf {
                    end: i + end,
                    closed: true,
                    poisoned,
                    limited,
                };
            }
            line_start = false;
            if i >= b.len() {
                return Leaf {
                    end: src.len(),
                    closed: false,
                    poisoned,
                    limited,
                };
            }
            match b[i] {
                b'\n' => {
                    i += 1;
                    line_start = true;
                }
                c @ (b'$' | b'%') => {
                    if src[i..].starts_with(if c == b'$' { "$${" } else { "%%{" }) {
                        i += 3;
                    } else if !poisoned && b.get(i + 1) == Some(&b'{') {
                        match self.sequence_at(i + 2, nesting + 1) {
                            Seq::Closed(e) => i = e,
                            Seq::Unclosed { limited: l } => {
                                poisoned = true;
                                limited = l;
                                i += 1;
                            }
                        }
                    } else {
                        i += 1;
                    }
                }
                _ => i += 1,
            }
        }
    }

    pub(crate) fn scan_value(&mut self, p: usize) -> (usize, bool, bool) {
        let src = self.src;
        let b = src.as_bytes();
        let mut stack: Vec<u8> = Vec::new();
        let (mut i, mut last) = (p, p);
        let mut heredoc_last = false;

        let mut first_line: Option<(usize, bool)> = None;
        let cut = |first_line: Option<(usize, bool)>, last, heredoc_last| {
            let (end, h) = first_line.unwrap_or((last, heredoc_last));
            (end, false, h)
        };
        while i < b.len() {
            match b[i] {
                b'\n' | b'\r' if is_line_break(src, i) => {
                    if stack.is_empty() {
                        return (last, true, heredoc_last);
                    }
                    first_line.get_or_insert((last, heredoc_last));
                    i += 1;
                }
                b' ' | b'\t' | b'\r' => i += 1,
                b'#' => i = line_end(src, i),
                b'/' if src[i..].starts_with("//") => i = line_end(src, i),
                b'/' if src[i..].starts_with("/*") => i = block_comment_end(src, i),
                b'"' => {
                    i = self.skip_quoted(i).0.max(i + 1);
                    last = i;
                    heredoc_last = false;
                }
                b'<' if heredoc_open(&src[i..]).is_some() => {
                    let (end, closed) = self.skip_heredoc(i);
                    i = end;
                    last = i;
                    heredoc_last = closed;
                }
                c @ (b'(' | b'[' | b'{') => {
                    stack.push(c);
                    i += 1;
                    last = i;
                    heredoc_last = false;
                }
                c @ (b')' | b']' | b'}') => {
                    let open = match c {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if stack.last() == Some(&open) {
                        stack.pop();
                        i += 1;
                        last = i;
                        heredoc_last = false;
                    } else if stack.is_empty() && c == b'}' {
                        return (last, true, heredoc_last);
                    } else {
                        return cut(first_line, last, heredoc_last);
                    }
                }
                _ => {
                    i += 1;
                    last = i;
                    heredoc_last = false;
                }
            }
        }
        if stack.is_empty() {
            (last, true, heredoc_last)
        } else {
            cut(first_line, last, heredoc_last)
        }
    }
}

pub(crate) fn line_end(src: &str, i: usize) -> usize {
    let mut j = i;
    while j < src.len() && !is_line_break(src, j) {
        j += 1;
    }
    j
}

fn block_comment_end(src: &str, i: usize) -> usize {
    src[i + 2..].find("*/").map_or(src.len(), |k| i + 2 + k + 2)
}
