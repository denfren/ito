use rowan::{GreenNode, GreenNodeBuilder, GreenToken, Language, NodeOrToken};

use crate::error::{ParseError, ParseErrorKind};
use itocore::text::{LineBreakPolicy, bom_len, line_break_len_at};

use crate::lexer::{comment_end, key_part, value_token, ws_end};
use crate::syntax::SyntaxKind::{self, *};
use crate::syntax::{SyntaxNode, SyntaxTree, TomlLang};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseOptions {
    pub max_depth: usize,
}

impl ParseOptions {
    pub const DEFAULT_MAX_DEPTH: usize = itocore::DEFAULT_MAX_DEPTH;

    pub const MAX_ERRORS: usize = itocore::MAX_ERRORS;

    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
        }
    }
}

pub fn parse(source: &str) -> Result<SyntaxTree, ParseError> {
    parse_with(source, &ParseOptions::default())
}

pub fn parse_with(source: &str, options: &ParseOptions) -> Result<SyntaxTree, ParseError> {
    let (tree, mut errors) = run(source, options, Mode::Strict);
    match tree {
        Some(tree) if errors.is_empty() => Ok(tree),
        _ => Err(errors.remove(0)),
    }
}

pub fn parse_recover(source: &str) -> (SyntaxTree, Vec<ParseError>) {
    parse_recover_with(source, &ParseOptions::default())
}

pub fn parse_recover_with(source: &str, options: &ParseOptions) -> (SyntaxTree, Vec<ParseError>) {
    let (tree, errors) = run(source, options, Mode::Recover { cap: true });
    (tree.expect("a recovering parse builds a tree"), errors)
}

pub(crate) fn parse_uncapped(
    source: &str,
    options: &ParseOptions,
) -> (SyntaxTree, Vec<ParseError>) {
    let (tree, errors) = run(source, options, Mode::Recover { cap: false });
    (tree.expect("a recovering parse builds a tree"), errors)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Strict,

    Recover { cap: bool },
}

fn run(source: &str, options: &ParseOptions, mode: Mode) -> (Option<SyntaxTree>, Vec<ParseError>) {
    if u32::try_from(source.len()).is_err() {
        let e = ParseError::of(
            ParseErrorKind::TooLarge,
            0,
            "the source is larger than 4 GiB, which a syntax tree cannot hold",
        );
        let mut b = GreenNodeBuilder::new();
        b.start_node(TomlLang::kind_to_raw(DOCUMENT));
        b.finish_node();
        let root = SyntaxNode::new_root(b.finish());
        return (
            Some(SyntaxTree::new_too_large(root, options.clone())),
            vec![e],
        );
    }
    let mut p = Parser {
        src: source,
        pos: 0,
        events: Vec::new(),
        opts: options.clone(),
        depth: 0,
        base: 0,
    };
    let mut errors = Vec::new();
    let complete = p.document(&mut errors, mode);
    if !complete {
        return (None, errors);
    }
    let tree = p.finish();
    debug_assert_eq!(tree.emit(), source, "round-trip invariant");
    (Some(tree), errors)
}

enum Ev {
    Start(SyntaxKind),
    Tok(SyntaxKind, usize),
    Finish,
}

type Res<T> = Result<T, ParseError>;

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    events: Vec<Ev>,
    opts: ParseOptions,
    depth: usize,

    base: usize,
}

#[derive(Clone, Copy)]
struct Trivia {
    kind: SyntaxKind,
    len: usize,
}

impl<'a> Parser<'a> {
    fn finish(self) -> SyntaxTree {
        type Child = NodeOrToken<GreenNode, GreenToken>;
        let mut stack: Vec<(SyntaxKind, Vec<Child>)> = Vec::new();
        let mut root: Option<GreenNode> = None;
        let mut at = 0;
        for ev in &self.events {
            match *ev {
                Ev::Start(k) => stack.push((k, Vec::new())),
                Ev::Tok(k, len) => {
                    let token = GreenToken::new(TomlLang::kind_to_raw(k), &self.src[at..at + len]);
                    at += len;
                    stack
                        .last_mut()
                        .expect("a token is inside a node")
                        .1
                        .push(NodeOrToken::Token(token));
                }
                Ev::Finish => {
                    let (k, children) = stack.pop().expect("finish matches a start");
                    let node = GreenNode::new(TomlLang::kind_to_raw(k), children);
                    match stack.last_mut() {
                        Some(parent) => parent.1.push(NodeOrToken::Node(node)),
                        None => root = Some(node),
                    }
                }
            }
        }
        SyntaxTree::new(
            SyntaxNode::new_root(root.expect("the document node")),
            self.opts,
        )
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn bump(&mut self, kind: SyntaxKind, end: usize) {
        debug_assert!(end > self.pos);
        self.events.push(Ev::Tok(kind, end - self.pos));
        self.pos = end;
    }

    fn bump_n(&mut self, kind: SyntaxKind, n: usize) {
        self.bump(kind, self.pos + n);
    }

    fn start(&mut self, kind: SyntaxKind) {
        self.events.push(Ev::Start(kind));
    }

    fn finish_node(&mut self) {
        self.events.push(Ev::Finish);
    }

    fn ws(&mut self) {
        let end = ws_end(self.src, self.pos);
        if end > self.pos {
            self.bump(WHITESPACE, end);
        }
    }

    fn trivia(&mut self) -> Res<()> {
        loop {
            self.ws();
            if let Some(n) = line_break_len_at(self.src, self.pos, LineBreakPolicy::LfAndCrLf) {
                self.bump_n(NEWLINE, n);
            } else if self.peek() == Some(b'#') {
                let end = comment_end(self.src, self.pos)?;
                self.bump(COMMENT, end);
            } else {
                return Ok(());
            }
        }
    }

    fn line_end(&mut self, after: &str) -> Res<()> {
        self.ws();
        if self.peek() == Some(b'#') {
            let end = comment_end(self.src, self.pos)?;
            self.bump(COMMENT, end);
        }
        if let Some(n) = line_break_len_at(self.src, self.pos, LineBreakPolicy::LfAndCrLf) {
            self.bump_n(NEWLINE, n);
            Ok(())
        } else if self.pos >= self.src.len() {
            Ok(())
        } else {
            Err(ParseError::new(
                self.pos,
                format!("expected a newline after the {after}"),
            ))
        }
    }

    fn scan_trivia(&self, mut from: usize) -> Vec<Trivia> {
        let mut out = Vec::new();
        loop {
            let e = ws_end(self.src, from);
            if e > from {
                out.push(Trivia {
                    kind: WHITESPACE,
                    len: e - from,
                });
                from = e;
            }
            if let Some(n) = line_break_len_at(self.src, from, LineBreakPolicy::LfAndCrLf) {
                out.push(Trivia {
                    kind: NEWLINE,
                    len: n,
                });
                from += n;
            } else if self.src.as_bytes().get(from) == Some(&b'#') {
                match comment_end(self.src, from) {
                    Ok(e) => {
                        out.push(Trivia {
                            kind: COMMENT,
                            len: e - from,
                        });
                        from = e;
                    }
                    Err(_) => return out,
                }
            } else {
                return out;
            }
        }
    }

    fn push_trivia(&mut self, t: &[Trivia]) {
        for x in t {
            self.events.push(Ev::Tok(x.kind, x.len));
            self.pos += x.len;
        }
    }

    fn document(&mut self, errors: &mut Vec<ParseError>, mode: Mode) -> bool {
        self.start(DOCUMENT);
        let bom = bom_len(self.src);
        if bom > 0 {
            self.bump_n(BOM, bom);
        }
        let mut in_table = false;
        loop {
            let trivia = self.scan_trivia(self.pos);
            let after: usize = self.pos + trivia.iter().map(|t| t.len).sum::<usize>();
            if after >= self.src.len() {
                self.push_trivia(&trivia);
                break;
            }
            let item_start = after;
            let result = if self.src.as_bytes()[after] == b'[' {
                let split = comment_block_start(&trivia, self.at_line_start());
                let head = &trivia[..split];
                let tail = &trivia[split..];
                self.push_trivia(head);
                let tail_start = self.pos;
                self.pos += tail.iter().map(|t| t.len).sum::<usize>();
                let mark = self.events.len();
                let r = self.header_line();
                if r.is_ok() {
                    let hdr = self.events.split_off(mark);
                    if in_table {
                        self.finish_node();
                    }
                    self.start(TABLE);
                    for x in tail {
                        self.events.push(Ev::Tok(x.kind, x.len));
                    }
                    self.events.extend(hdr);
                    in_table = true;
                } else {
                    self.events.truncate(mark);
                    self.pos = tail_start;
                    self.push_trivia(tail);
                }
                r
            } else {
                self.push_trivia(&trivia);
                let mark = self.events.len();
                let r = self.entry_line();
                if r.is_err() {
                    self.events.truncate(mark);
                    self.pos = item_start;
                }
                r
            };
            if let Err(e) = result {
                self.depth = 0;
                if mode == Mode::Strict {
                    errors.push(e);
                    return false;
                }
                if mode == (Mode::Recover { cap: true }) && errors.len() == ParseOptions::MAX_ERRORS
                {
                    let at = self.pos;
                    errors.push(ParseError::of(
                        ParseErrorKind::TooManyErrors,
                        at,
                        format!("more than {} errors, giving up", ParseOptions::MAX_ERRORS),
                    ));
                    if at < self.src.len() {
                        self.bump(ERROR, self.src.len());
                    }
                    break;
                }
                let resume = usize::from(e.offset).max(self.pos);
                errors.push(e);
                self.recover(resume);
            }
        }
        if in_table {
            self.finish_node();
        }
        self.finish_node();
        true
    }

    fn at_line_start(&self) -> bool {
        let bom = bom_len(self.src);
        self.pos == 0 || self.src.as_bytes()[self.pos - 1] == b'\n' || (bom > 0 && self.pos == bom)
    }

    fn recover(&mut self, at: usize) {
        let b = self.src.as_bytes();
        let mut end = at.min(b.len());
        while end < b.len() && b[end] != b'\n' {
            end += 1;
        }
        if end > self.pos && b[end - 1] == b'\r' && end < b.len() {
            end -= 1;
        }
        if end <= self.pos {
            end = self.pos
                + self.src[self.pos..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8);
        }
        if end > self.pos {
            self.bump(ERROR, end);
        }
    }

    fn header_line(&mut self) -> Res<()> {
        let open = self.pos;
        self.start(HEADER);
        self.bump_n(L_BRACKET, 1);
        let aot = self.peek() == Some(b'[');
        if aot {
            self.bump_n(L_BRACKET, 1);
        }
        self.ws();
        let key_at = self.pos;
        let parts = self.key()?;

        let levels = parts + usize::from(aot);
        self.check_depth(levels, key_at)?;
        self.ws();
        if self.peek() != Some(b']') {
            return Err(ParseError::new(
                self.pos,
                "expected `]` to close the table header",
            ));
        }
        self.bump_n(R_BRACKET, 1);
        if aot {
            if self.peek() != Some(b']') {
                return Err(ParseError::new(
                    open,
                    "expected `]]` to close the array-of-tables header",
                ));
            }
            self.bump_n(R_BRACKET, 1);
        }
        self.finish_node();
        self.base = levels;
        self.line_end("table header")
    }

    fn entry_line(&mut self) -> Res<()> {
        self.entry()?;
        self.line_end("value")
    }

    fn entry(&mut self) -> Res<()> {
        self.start(ENTRY);
        let key_at = self.pos;
        let parts = self.key()?;

        let extra = parts - 1;
        self.check_depth(extra, key_at)?;
        self.ws();
        if self.peek() != Some(b'=') {
            return Err(ParseError::new(self.pos, "expected `=` after the key"));
        }
        self.bump_n(EQ, 1);
        self.ws();
        self.depth += extra;
        self.value()?;
        self.depth -= extra;
        self.finish_node();
        Ok(())
    }

    fn key(&mut self) -> Res<usize> {
        self.start(KEY);
        let (kind, end) = key_part(self.src, self.pos)?;
        self.bump(kind, end);
        let mut parts = 1;
        loop {
            let after_ws = ws_end(self.src, self.pos);
            if self.src.as_bytes().get(after_ws) != Some(&b'.') {
                break;
            }
            self.ws();
            self.bump_n(DOT, 1);
            self.ws();
            let (kind, end) = key_part(self.src, self.pos)?;
            self.bump(kind, end);
            parts += 1;
        }
        self.finish_node();
        Ok(parts)
    }

    fn check_depth(&self, levels: usize, at: usize) -> Res<()> {
        if self.base + self.depth + levels > self.opts.max_depth {
            return Err(ParseError::of(
                ParseErrorKind::DepthLimit {
                    max_depth: self.opts.max_depth,
                },
                at,
                format!("nested deeper than {} levels", self.opts.max_depth),
            ));
        }
        Ok(())
    }

    fn enter(&mut self) -> Res<()> {
        self.depth += 1;
        self.check_depth(0, self.pos)
    }

    fn value(&mut self) -> Res<()> {
        match self.peek() {
            Some(b'[') => self.array(),
            Some(b'{') => self.inline_table(),
            _ => {
                let (kind, end) = value_token(self.src, self.pos)?;
                self.start(SCALAR);
                self.bump(kind, end);
                self.finish_node();
                Ok(())
            }
        }
    }

    fn array(&mut self) -> Res<()> {
        let open = self.pos;
        self.enter()?;
        self.start(ARRAY);
        self.bump_n(L_BRACKET, 1);
        loop {
            self.trivia()?;
            match self.peek() {
                None => return Err(ParseError::new(open, "unterminated array")),
                Some(b']') => {
                    self.bump_n(R_BRACKET, 1);
                    break;
                }
                _ => {}
            }
            self.value()?;
            self.trivia()?;
            match self.peek() {
                Some(b',') => self.bump_n(COMMA, 1),
                Some(b']') => {
                    self.bump_n(R_BRACKET, 1);
                    break;
                }
                None => return Err(ParseError::new(open, "unterminated array")),
                Some(_) => {
                    return Err(ParseError::new(
                        self.pos,
                        "expected `,` or `]` in the array",
                    ));
                }
            }
        }
        self.finish_node();
        self.depth -= 1;
        Ok(())
    }

    fn inline_table(&mut self) -> Res<()> {
        let open = self.pos;
        self.enter()?;
        self.start(INLINE_TABLE);
        self.bump_n(L_BRACE, 1);
        loop {
            self.trivia()?;
            match self.peek() {
                None => return Err(ParseError::new(open, "unterminated inline table")),
                Some(b'}') => {
                    self.bump_n(R_BRACE, 1);
                    break;
                }
                _ => {}
            }
            self.entry()?;
            self.trivia()?;
            match self.peek() {
                Some(b',') => self.bump_n(COMMA, 1),
                Some(b'}') => {
                    self.bump_n(R_BRACE, 1);
                    break;
                }
                None => return Err(ParseError::new(open, "unterminated inline table")),
                Some(_) => {
                    return Err(ParseError::new(
                        self.pos,
                        "expected `,` or `}` in the inline table",
                    ));
                }
            }
        }
        self.finish_node();
        self.depth -= 1;
        Ok(())
    }
}

fn comment_block_start(trivia: &[Trivia], line_start: bool) -> usize {
    let mut end = trivia.len();

    if end > 0 && trivia[end - 1].kind == WHITESPACE {
        end -= 1;
    }

    let mut split = end;
    let mut i = end;
    loop {
        if i == 0 || trivia[i - 1].kind != NEWLINE {
            break;
        }
        let mut j = i - 1;
        if j == 0 || trivia[j - 1].kind != COMMENT {
            break;
        }
        j -= 1;
        if j > 0 && trivia[j - 1].kind == WHITESPACE {
            j -= 1;
        }

        let starts_line = if j == 0 {
            line_start
        } else {
            trivia[j - 1].kind == NEWLINE
        };
        if !starts_line {
            break;
        }
        split = j;
        i = j;
    }

    split
}
