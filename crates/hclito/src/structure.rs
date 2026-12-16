use rowan::{GreenNodeBuilder, Language};

use crate::error::{ParseError, ParseErrorKind};
use crate::lexer::{code_token, is_ident_start, trivia_token};
use crate::scan::Scanner;
use crate::syntax::{HclLang, SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxTree};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Root,

    Multi,
}

struct S<'a> {
    src: &'a str,
    pos: usize,
    b: GreenNodeBuilder<'static>,
    errors: Vec<ParseError>,

    depth: usize,
    max_depth: usize,

    scan: Scanner<'a>,

    max_errors: usize,

    aborted: bool,
}

pub(crate) fn parse(
    src: &str,
    o: &crate::ParseOptions,
    max_errors: usize,
) -> (SyntaxTree, Vec<ParseError>) {
    if u32::try_from(src.len()).is_err() {
        let mut b = GreenNodeBuilder::new();
        b.start_node(raw(ROOT));
        b.start_node(raw(BODY));
        b.finish_node();
        b.finish_node();
        let errors = vec![ParseError::with_kind(
            ParseErrorKind::TooLarge,
            0,
            "the input is larger than 4 GiB, which this crate cannot hold",
        )];
        let tree = SyntaxTree::new(SyntaxNode::new_root(b.finish()), *o, errors.clone());
        return (tree, errors);
    }
    let mut s = S {
        src,
        pos: 0,
        b: GreenNodeBuilder::new(),
        errors: Vec::new(),
        depth: 0,
        max_depth: o.effective_max_depth(),
        scan: Scanner::new(src, o.multiline_strings),
        max_errors,
        aborted: false,
    };
    s.start(ROOT);
    s.start(BODY);
    s.body_items(Ctx::Root);
    s.finish();
    s.finish();
    let green = s.b.finish();
    let kept = if max_errors > crate::ParseOptions::MAX_ERRORS {
        cap(s.errors.clone())
    } else {
        s.errors.clone()
    };
    (
        SyntaxTree::new(SyntaxNode::new_root(green), *o, kept),
        s.errors,
    )
}

fn raw(kind: SyntaxKind) -> rowan::SyntaxKind {
    HclLang::kind_to_raw(kind)
}

impl S<'_> {
    fn start(&mut self, kind: SyntaxKind) {
        self.b.start_node(raw(kind));
    }

    fn finish(&mut self) {
        self.b.finish_node();
    }

    fn emit(&mut self, kind: SyntaxKind, end: usize) {
        self.b.token(raw(kind), &self.src[self.pos..end]);
        self.pos = end;
    }

    fn error(&mut self, at: usize, msg: &str) {
        if self.aborted || self.errors.len() > self.max_errors {
            return;
        }
        if self.errors.len() == self.max_errors {
            self.errors.push(ParseError::with_kind(
                ParseErrorKind::TooManyErrors,
                at,
                "too many errors; the rest are not reported",
            ));
            return;
        }
        self.errors.push(ParseError::new(at, msg));
    }

    fn too_deep(&mut self) {
        self.errors.push(ParseError::with_kind(
            ParseErrorKind::DepthLimit {
                max_depth: self.max_depth,
            },
            self.pos,
            "nesting is too deep",
        ));
        self.aborted = true;
        self.start(ERROR_NODE);
        self.emit(ERROR, self.src.len());
        self.finish();
    }

    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    fn line_break(&self) -> Option<usize> {
        let r = self.rest();
        if r.starts_with("\r\n") {
            Some(2)
        } else if r.starts_with('\n') {
            Some(1)
        } else {
            None
        }
    }

    fn at_end_or_break(&self) -> bool {
        self.rest().is_empty() || self.line_break().is_some()
    }

    fn trivia(&mut self) {
        if self.pos == 0 && self.src.starts_with('\u{feff}') {
            let bom = '\u{feff}'.len_utf8();
            let end = trivia_token(self.src, bom, false)
                .filter(|&(k, _)| k == WHITESPACE)
                .map_or(bom, |(_, e)| e);
            self.emit(WHITESPACE, end);
        }
        while let Some((k, e)) = trivia_token(self.src, self.pos, false) {
            if k == COMMENT
                && self.src[self.pos..e].starts_with("/*")
                && !self.src[self.pos..e].ends_with("*/")
            {
                self.error(self.pos, "unterminated block comment");
            }
            self.emit(k, e);
        }
    }

    fn trivia_end(&self, mut p: usize) -> usize {
        while let Some((_, e)) = trivia_token(self.src, p, false) {
            p = e;
        }
        p
    }

    fn body_items(&mut self, ctx: Ctx) {
        loop {
            self.trivia();
            if let Some(n) = self.line_break() {
                self.emit(NEWLINE, self.pos + n);
                continue;
            }
            match self.rest().chars().next() {
                None => break,
                Some('}') if ctx == Ctx::Multi => break,
                Some(c) if is_ident_start(c) => {
                    if self.is_attribute() {
                        self.attribute();
                    } else if self.depth >= self.max_depth {
                        self.too_deep();
                        break;
                    } else {
                        self.depth += 1;
                        self.block();
                        self.depth -= 1;
                    }
                    self.end_of_item(ctx);
                }
                Some(_) => {
                    self.error(self.pos, "expected an attribute or block");
                    self.junk_to_line_end(ctx);
                }
            }
        }
    }

    fn is_attribute(&self) -> bool {
        let (_, e) = code_token(self.src, self.pos);
        let p = self.trivia_end(e);
        let r = &self.src[p..];
        r.starts_with('=') && !r.starts_with("==") && !r.starts_with("=>")
    }

    fn attribute(&mut self) {
        self.start(ATTRIBUTE);
        let (_, e) = code_token(self.src, self.pos);
        self.emit(IDENT, e);
        self.trivia();
        self.emit(EQ, self.pos + 1);
        self.trivia();
        if self.at_end_or_break() || self.rest().starts_with('}') {
            self.error(self.pos, "expected a value after `=`");
        } else {
            let (end, ok, heredoc) = self.scan.scan_value(self.pos);
            if end == self.pos {
                self.error(self.pos, "expected a value after `=`");
            } else {
                if !ok {
                    self.error(self.pos, "this value has an unclosed or mismatched bracket");
                } else if heredoc && self.src[end..].trim_matches([' ', '\t']).is_empty() {
                    self.error(
                        end,
                        "unterminated heredoc: its closing marker must be followed by a line break",
                    );
                }
                self.emit(RAW, end);
            }
        }
        self.finish();
    }

    fn block(&mut self) {
        self.start(BLOCK);
        let (_, e) = code_token(self.src, self.pos);
        self.emit(IDENT, e);
        loop {
            self.trivia();
            match self.rest().chars().next() {
                Some(c) if is_ident_start(c) => {
                    let (_, e) = code_token(self.src, self.pos);
                    self.emit(IDENT, e);
                }
                Some('"') => {
                    let (e, closed) = self.scan.skip_quoted(self.pos);
                    if !closed {
                        self.error(self.pos, "unterminated block label");
                    }
                    self.emit(STRING, e);
                }
                Some('{') => break,
                _ => {
                    self.error(self.pos, "expected a block label or `{`");
                    self.finish();
                    return;
                }
            }
        }
        self.emit(L_BRACE, self.pos + 1);
        let next = self.trivia_end(self.pos);
        let multi = {
            let r = &self.src[next..];
            r.starts_with('\n') || r.starts_with("\r\n")
        };
        self.start(BODY);
        if multi {
            self.body_items(Ctx::Multi);
        } else {
            self.one_line_body();
        }
        self.finish();
        if self.rest().starts_with('}') {
            self.emit(R_BRACE, self.pos + 1);
        } else {
            self.error(self.pos, "unclosed block: expected `}`");
        }
        self.finish();
    }

    fn one_line_body(&mut self) {
        self.trivia();
        if self.rest().chars().next().is_some_and(is_ident_start) && self.is_attribute() {
            self.attribute();
            self.trivia();
        }
        if self.rest().is_empty() || self.rest().starts_with('}') {
            return;
        }
        self.error(
            self.pos,
            "a single-line block holds one attribute and ends with `}` on the same line",
        );
        self.start(ERROR_NODE);
        let b = self.src.as_bytes();
        let mut end = self.pos;
        while end < b.len()
            && b[end] != b'}'
            && b[end] != b'\n'
            && !(b[end] == b'\r' && b.get(end + 1) == Some(&b'\n'))
        {
            end += 1;
        }
        self.emit(ERROR, end);
        self.finish();
    }

    fn end_of_item(&mut self, ctx: Ctx) {
        self.trivia();
        if self.at_end_or_break() {
            return;
        }
        if ctx == Ctx::Multi && self.rest().starts_with('}') {
            self.error(self.pos, "the closing `}` must be on its own line");
            return;
        }
        self.error(self.pos, "expected a line break after this item");
        self.junk_to_line_end(ctx);
    }

    fn junk_to_line_end(&mut self, ctx: Ctx) {
        self.start(ERROR_NODE);
        let b = self.src.as_bytes();
        let mut end = self.pos;
        while end < b.len()
            && !(b[end] == b'\n' || (b[end] == b'\r' && b.get(end + 1) == Some(&b'\n')))
        {
            if b[end] == b'}' && ctx == Ctx::Multi && end > self.pos {
                break;
            }
            end += 1;
        }
        while !self.src.is_char_boundary(end) {
            end += 1;
        }
        self.emit(ERROR, end);
        self.finish();
    }
}

pub(crate) fn cap(mut errors: Vec<ParseError>) -> Vec<ParseError> {
    use crate::ParseOptions;
    if errors.len() > ParseOptions::MAX_ERRORS
        && errors[ParseOptions::MAX_ERRORS].kind != ParseErrorKind::TooManyErrors
    {
        let at = usize::from(errors[ParseOptions::MAX_ERRORS].offset);
        errors.truncate(ParseOptions::MAX_ERRORS);
        errors.push(ParseError::with_kind(
            ParseErrorKind::TooManyErrors,
            at,
            "too many errors; the rest are not reported",
        ));
    }
    errors
}
