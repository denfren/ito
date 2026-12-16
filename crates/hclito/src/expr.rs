use rowan::{Checkpoint, GreenNodeBuilder, Language};

use crate::error::ParseError;
use crate::lexer::*;
use crate::scan::Scanner;
use crate::syntax::{HclLang, SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxTree};

#[derive(Clone, Copy)]
struct Tok {
    kind: SyntaxKind,
    start: usize,
    end: usize,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    b: GreenNodeBuilder<'static>,
    errors: Vec<ParseError>,

    nl: Vec<bool>,
    depth: usize,
    max_depth: usize,
    scan: Scanner<'a>,
}

pub(crate) fn parse(
    src: &str,
    newlines_are_trivia: bool,
    o: &crate::ParseOptions,
) -> (SyntaxTree, Vec<ParseError>) {
    let mut p = Parser {
        src,
        pos: 0,
        b: GreenNodeBuilder::new(),
        errors: Vec::new(),
        nl: Vec::new(),
        depth: 0,
        max_depth: o.effective_max_depth(),
        scan: Scanner::new(src, o.multiline_strings),
    };
    if newlines_are_trivia {
        p.nl.push(true);
    }
    p.start_raw(ROOT);
    p.flush_trivia();
    p.expr();
    p.flush_trivia();
    if p.peek().kind != EOF {
        p.error_here("unexpected input after the expression");
        p.consume_rest_as_error();
    }
    p.finish();
    let green = p.b.finish();
    (
        SyntaxTree::new(SyntaxNode::new_root(green), *o, Vec::new()),
        p.errors,
    )
}

fn raw(kind: SyntaxKind) -> rowan::SyntaxKind {
    HclLang::kind_to_raw(kind)
}

impl<'a> Parser<'a> {
    fn skip_nl(&self) -> bool {
        self.nl.last().copied().unwrap_or(false)
    }

    fn trivia_end(&self, mut p: usize, skip_nl: bool) -> usize {
        while let Some((_, e)) = trivia_token(self.src, p, skip_nl) {
            p = e;
        }
        p
    }

    fn peek(&self) -> Tok {
        self.peek_from(self.pos, self.skip_nl())
    }

    fn peek_from(&self, from: usize, skip_nl: bool) -> Tok {
        let start = self.trivia_end(from, skip_nl);
        let (kind, end) = code_token(self.src, start);
        Tok { kind, start, end }
    }

    fn peek_after(&self, t: Tok, skip_nl: bool) -> Tok {
        self.peek_from(t.end, skip_nl)
    }

    fn text(&self, t: Tok) -> &'a str {
        &self.src[t.start..t.end]
    }

    fn is_word(&self, t: Tok, word: &str) -> bool {
        t.kind == IDENT && self.text(t) == word
    }

    fn flush_trivia(&mut self) {
        while let Some((k, e)) = trivia_token(self.src, self.pos, self.skip_nl()) {
            if k == COMMENT
                && self.src[self.pos..e].starts_with("/*")
                && !self.src[self.pos..e].ends_with("*/")
            {
                self.error_at(self.pos, "unterminated block comment");
            }
            self.b.token(raw(k), &self.src[self.pos..e]);
            self.pos = e;
        }
    }

    fn emit(&mut self, kind: SyntaxKind, end: usize) {
        self.b.token(raw(kind), &self.src[self.pos..end]);
        self.pos = end;
    }

    fn bump(&mut self) {
        self.flush_trivia();
        let t = self.peek();
        if t.kind != EOF {
            self.emit(t.kind, t.end);
        }
    }

    fn bump_as(&mut self, kind: SyntaxKind) {
        self.flush_trivia();
        let t = self.peek();
        if t.kind != EOF {
            self.emit(kind, t.end);
        }
    }

    fn bump_index_number(&mut self) {
        self.flush_trivia();
        let t = self.peek();
        if self.text(t).contains('.') {
            self.error_at(
                t.start,
                "invalid legacy index syntax: chaining two indexes together is not permitted; use `[ ]` for the second",
            );
        }
        self.emit(t.kind, t.end);
    }

    fn start(&mut self, kind: SyntaxKind) {
        self.flush_trivia();
        self.b.start_node(raw(kind));
    }

    fn start_raw(&mut self, kind: SyntaxKind) {
        self.b.start_node(raw(kind));
    }

    fn checkpoint(&mut self) -> Checkpoint {
        self.flush_trivia();
        self.b.checkpoint()
    }

    fn start_at(&mut self, cp: Checkpoint, kind: SyntaxKind) {
        self.b.start_node_at(cp, raw(kind));
    }

    fn finish(&mut self) {
        self.b.finish_node();
    }

    fn consume_rest_as_error(&mut self) {
        if self.pos < self.src.len() {
            self.b.token(raw(ERROR), &self.src[self.pos..]);
            self.pos = self.src.len();
        }
    }

    fn error_at(&mut self, offset: usize, msg: &str) {
        self.errors.push(ParseError::new(offset, msg));
    }

    fn error_here(&mut self, msg: &str) {
        let at = self.peek().start;
        self.error_at(at, msg);
    }

    fn expect(&mut self, kind: SyntaxKind, what: &str) -> bool {
        if self.peek().kind == kind {
            self.bump();
            true
        } else {
            self.error_here(&format!("expected {what}"));
            false
        }
    }

    fn depth_exceeded(&mut self) {
        let at = self.peek().start;
        self.errors.push(ParseError::with_kind(
            crate::error::ParseErrorKind::DepthLimit {
                max_depth: self.max_depth,
            },
            at,
            "nesting is too deep",
        ));
        self.consume_rest_as_error();
    }

    fn nested(&mut self, f: impl FnOnce(&mut Self)) {
        if self.depth >= self.max_depth {
            self.depth_exceeded();
            return;
        }
        self.depth += 1;
        f(self);
        self.depth -= 1;
    }

    fn can_wrap(&mut self, wraps: &mut usize) -> bool {
        if self.depth + *wraps >= self.max_depth {
            self.depth_exceeded();
            return false;
        }
        *wraps += 1;
        true
    }

    fn expr(&mut self) {
        self.nested(|p| p.conditional());
    }

    fn conditional(&mut self) {
        let cp = self.checkpoint();
        self.binary(1);
        if self.peek().kind == QUESTION {
            self.start_at(cp, CONDITIONAL_EXPR);
            self.bump();
            self.expr();
            self.expect(COLON, "`:` in conditional");
            self.expr();
            self.finish();
        }
    }

    fn binop_prec(kind: SyntaxKind) -> Option<u8> {
        Some(match kind {
            PIPE_PIPE => 1,
            AMP_AMP => 2,
            EQ_EQ | BANG_EQ => 3,
            LT | GT | LT_EQ | GT_EQ => 4,
            PLUS | MINUS => 5,
            STAR | SLASH | PERCENT => 6,
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8) {
        let cp = self.checkpoint();
        self.unary();
        let mut wraps = 0;
        while let Some(prec) = Self::binop_prec(self.peek().kind) {
            if prec < min || !self.can_wrap(&mut wraps) {
                break;
            }
            self.start_at(cp, BINARY_EXPR);
            self.bump();
            self.nested(|p| p.binary(prec + 1));
            self.finish();
        }
    }

    fn unary(&mut self) {
        if matches!(self.peek().kind, MINUS | BANG) {
            self.start(UNARY_EXPR);
            self.bump();
            self.nested(|p| p.unary());
            self.finish();
        } else {
            self.postfix();
        }
    }

    fn postfix(&mut self) {
        let cp = self.checkpoint();
        self.primary();
        let mut wraps = 0;
        loop {
            let t = self.peek();
            if matches!(t.kind, DOT | L_BRACKET) && !self.can_wrap(&mut wraps) {
                break;
            }
            match t.kind {
                DOT => {
                    let n = self.peek_from(t.end, self.skip_nl());
                    match n.kind {
                        IDENT => {
                            self.start_at(cp, ATTR_EXPR);
                            self.bump();
                            self.bump();
                        }
                        NUMBER => {
                            self.start_at(cp, LEGACY_INDEX_EXPR);
                            self.bump();
                            self.bump_index_number();
                        }
                        STAR => {
                            self.start_at(cp, SPLAT_EXPR);
                            self.bump();
                            self.bump();
                        }
                        _ => {
                            self.error_at(n.start, "expected an attribute name after `.`");
                            self.start_at(cp, ATTR_EXPR);
                            self.bump();
                        }
                    }
                    self.finish();
                }
                L_BRACKET => {
                    let n = self.peek_after(t, true);

                    let c = self.peek_after(n, true);
                    if n.kind == STAR
                        && c.kind == R_BRACKET
                        && !self.src[t.end..n.start].contains('\n')
                        && !self.src[n.end..c.start].contains('\n')
                    {
                        self.start_at(cp, SPLAT_EXPR);
                        self.bump();
                        self.nl.push(true);
                        self.bump();
                        self.bump();
                        self.nl.pop();
                    } else {
                        self.start_at(cp, INDEX_EXPR);
                        self.bump();
                        self.nl.push(true);
                        self.expr();
                        self.expect(R_BRACKET, "`]`");
                        self.nl.pop();
                    }
                    self.finish();
                }
                _ => break,
            }
        }
    }

    fn primary(&mut self) {
        let t = self.peek();
        match t.kind {
            NUMBER => {
                self.start(LITERAL_EXPR);
                self.bump();
                self.finish();
            }
            IDENT => self.ident_expr(t),
            QUOTE => self.string_expr(),
            HEREDOC_OPEN => self.heredoc_expr(),
            L_PAREN => {
                self.start(PAREN_EXPR);
                self.bump();
                self.nl.push(true);
                self.expr();
                self.expect(R_PAREN, "`)`");
                self.nl.pop();
                self.finish();
            }
            L_BRACKET => self.tuple_or_for(t),
            L_BRACE => self.object_or_for(t),
            _ => self.error_here("expected an expression"),
        }
    }

    fn ident_expr(&mut self, t: Tok) {
        let n = self.peek_after(t, self.skip_nl());
        if matches!(n.kind, L_PAREN | COLON_COLON) {
            self.call();
            return;
        }
        let kind = if matches!(self.text(t), "true" | "false" | "null") {
            LITERAL_EXPR
        } else {
            VARIABLE_EXPR
        };
        self.start(kind);
        self.bump();
        self.finish();
    }

    fn call(&mut self) {
        self.start(CALL_EXPR);
        self.bump();
        while self.peek().kind == COLON_COLON {
            self.bump();
            self.expect(IDENT, "a function name after `::`");
        }
        if self.expect(L_PAREN, "`(`") {
            self.nl.push(true);
            self.list(R_PAREN, true);
            self.expect(R_PAREN, "`)`");
            self.nl.pop();
        }
        self.finish();
    }

    fn list(&mut self, close: SyntaxKind, ellipsis: bool) {
        loop {
            let t = self.peek();
            if t.kind == close || t.kind == EOF {
                break;
            }
            self.expr();
            let t = self.peek();
            match t.kind {
                COMMA => self.bump(),
                ELLIPSIS if ellipsis => {
                    self.bump();
                    let n = self.peek();
                    if n.kind != close {
                        self.error_at(
                            t.start,
                            "`...` must follow the last argument, directly before `)`",
                        );
                        if n.kind == COMMA {
                            self.bump();
                        }
                    }
                }
                k if k == close || k == EOF => {}
                _ => {
                    self.error_here("expected `,` or a closing bracket");
                    self.bump_as(ERROR);
                }
            }
        }
    }

    fn tuple_or_for(&mut self, open: Tok) {
        let n = self.peek_after(open, true);

        if self.is_word(n, "for") {
            self.for_expr(R_BRACKET, false);
            return;
        }
        self.start(TUPLE_EXPR);
        self.bump();
        self.nl.push(true);
        self.list(R_BRACKET, false);
        self.expect(R_BRACKET, "`]`");
        self.nl.pop();
        self.finish();
    }

    fn for_expr(&mut self, close: SyntaxKind, object: bool) {
        self.start(FOR_EXPR);
        self.bump();
        self.nl.push(true);
        self.start(FOR_INTRO);
        self.bump();
        self.expect(IDENT, "an iteration variable");
        if self.peek().kind == COMMA {
            self.bump();
            self.expect(IDENT, "an iteration variable");
        }
        let t = self.peek();
        if self.is_word(t, "in") {
            self.bump();
        } else {
            self.error_here("expected `in`");
        }
        self.expr();
        self.expect(COLON, "`:`");
        self.finish();
        self.expr();
        if object {
            self.expect(FAT_ARROW, "`=>`");
            self.expr();
            if self.peek().kind == ELLIPSIS {
                self.bump();
            }
        }
        let t = self.peek();
        if self.is_word(t, "if") {
            self.start(FOR_COND);
            self.bump();
            self.expr();
            self.finish();
        }
        self.expect(close, "the closing bracket of the `for` expression");
        self.nl.pop();
        self.finish();
    }

    fn object_or_for(&mut self, open: Tok) {
        let n = self.peek_after(open, true);
        if self.is_word(n, "for") {
            self.for_expr(R_BRACE, true);
            return;
        }
        self.start(OBJECT_EXPR);
        self.bump();
        self.nl.push(false);

        let mut comma_ok = false;
        loop {
            let t = self.peek();
            match t.kind {
                EOF | R_BRACE => break,
                NEWLINE => {
                    comma_ok = false;
                    self.bump();
                }
                COMMA => {
                    if !comma_ok {
                        self.error_here("unexpected `,`: a comma must directly follow an item");
                    }
                    comma_ok = false;
                    self.bump();
                }
                _ => {
                    comma_ok = true;
                    self.start(OBJECT_ITEM);
                    self.expr();
                    if matches!(self.peek().kind, EQ | COLON) {
                        self.bump();
                    } else {
                        self.error_here("expected `=` or `:` after the object key");
                    }
                    self.expr();
                    self.finish();
                    match self.peek().kind {
                        NEWLINE | COMMA | R_BRACE | EOF => {}
                        _ => {
                            self.error_here(
                                "expected `,`, a line break or `}` after the object value",
                            );
                            self.bump_as(ERROR);
                        }
                    }
                }
            }
        }
        self.expect(R_BRACE, "`}`");
        self.nl.pop();
        self.finish();
    }

    fn string_expr(&mut self) {
        self.start(STRING_EXPR);
        let at = self.peek().start;
        let (end, closed) = self.scan.skip_quoted(at);
        self.flush_trivia();
        self.emit(STRING, end);
        if !closed {
            self.error_at(at, "unterminated string");
        }
        self.finish();
    }

    fn heredoc_expr(&mut self) {
        self.start(HEREDOC_EXPR);
        let at = self.peek().start;
        let (end, closed) = self.scan.skip_heredoc(at);
        self.flush_trivia();
        self.emit(HEREDOC, end);
        if !closed {
            self.error_at(at, "unterminated heredoc");
        }
        self.finish();
    }
}
