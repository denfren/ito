use rowan::{GreenNodeBuilder, Language};

use crate::error::ParseError;
use crate::lexer::{escape_len, heredoc_close, heredoc_marker, heredoc_open};
use crate::scan::Scanner;
use crate::syntax::{HclLang, SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxTree};

struct T<'a> {
    text: &'a str,

    pos: usize,
    b: GreenNodeBuilder<'static>,
    errors: Vec<ParseError>,

    scan: Scanner<'a>,

    dead: bool,
}

fn raw(kind: SyntaxKind) -> rowan::SyntaxKind {
    HclLang::kind_to_raw(kind)
}

pub(crate) fn parse(
    text: &str,
    heredoc: bool,
    o: &crate::ParseOptions,
) -> (SyntaxTree, Vec<ParseError>) {
    let mut t = T {
        text,
        pos: 0,
        b: GreenNodeBuilder::new(),
        errors: Vec::new(),
        scan: Scanner::new(text, o.multiline_strings),
        dead: false,
    };
    t.b.start_node(raw(ROOT));
    if heredoc && heredoc_open(text).is_some() {
        t.heredoc()
    } else if !heredoc && text.starts_with('"') {
        t.quoted()
    } else {
        t.error(
            0,
            if heredoc {
                "expected a heredoc opener (`<<MARKER`)"
            } else {
                "expected a string starting with `\"`"
            },
        );
        if !text.is_empty() {
            t.emit(ERROR, text.len());
        }
    }
    t.b.finish_node();
    let green = t.b.finish();
    (
        SyntaxTree::new(SyntaxNode::new_root(green), *o, Vec::new()),
        t.errors,
    )
}

impl T<'_> {
    fn emit(&mut self, kind: SyntaxKind, end: usize) {
        self.b.token(raw(kind), &self.text[self.pos..end]);
        self.pos = end;
    }

    fn error(&mut self, at: usize, msg: &str) {
        self.errors.push(ParseError::new(at, msg));
    }

    fn flush(&mut self, i: usize) {
        if self.pos < i {
            self.emit(TEMPLATE_LITERAL, i);
        }
    }

    fn dollar(&mut self, i: usize) -> usize {
        let c = self.text.as_bytes()[i];
        let esc = if c == b'$' { "$${" } else { "%%{" };
        if self.text[i..].starts_with(esc) {
            i + 3
        } else if self.text.as_bytes().get(i + 1) == Some(&b'{') {
            if self.dead {
                return i + 2;
            }
            let Some(end) = self.scan.skip_sequence(i + 2) else {
                self.error(i, "unclosed template sequence: expected `}`");
                self.dead = true;
                return i + 2;
            };
            self.flush(i);
            self.sequence(c == b'$', end);
            self.pos
        } else {
            i + 1
        }
    }

    fn sequence(&mut self, interpolation: bool, end: usize) {
        let start = self.pos;
        self.b.start_node(raw(if interpolation {
            INTERPOLATION
        } else {
            DIRECTIVE
        }));
        self.emit(
            if interpolation { L_INTERP } else { L_DIRECTIVE },
            start + 2,
        );
        if self.text[self.pos..].starts_with('~') {
            self.emit(TILDE, self.pos + 1);
        }
        let mut inner_end = end - 1;
        let tilde = inner_end > self.pos && self.text.as_bytes()[inner_end - 1] == b'~';
        if tilde {
            inner_end -= 1;
        }
        if inner_end > self.pos {
            self.emit(RAW, inner_end);
        }
        if tilde {
            self.emit(TILDE, inner_end + 1);
        }
        self.emit(R_BRACE, end);
        self.b.finish_node();
    }

    fn quoted(&mut self) {
        let len = self.text.len();
        self.emit(QUOTE, 1);
        let mut i = 1;
        loop {
            if i >= len {
                self.flush(len);
                self.error(len, "unterminated string");
                return;
            }
            match self.text.as_bytes()[i] {
                b'"' => {
                    self.flush(i);
                    self.emit(QUOTE, i + 1);
                    if self.pos < len {
                        self.error(self.pos, "unexpected text after the closing quote");
                        self.emit(ERROR, len);
                    }
                    return;
                }
                b'\\' => match escape_len(&self.text[i..]) {
                    Ok(n) => i += n,
                    Err(n) => {
                        self.error(i, "invalid escape sequence");
                        i += n;
                    }
                },
                b'$' | b'%' => i = self.dollar(i),
                _ => i += 1,
            }
            i = i.min(len);
        }
    }

    fn heredoc(&mut self) {
        let len = self.text.len();
        let open = heredoc_open(self.text).expect("a heredoc leaf starts with its opener");
        let marker = heredoc_marker(&self.text[..open]).to_string();
        self.emit(HEREDOC_OPEN, open);
        let mut i = open;
        let mut line_start = true;
        loop {
            if line_start && let Some((ws, end)) = heredoc_close(&self.text[i..], &marker) {
                self.flush(i);
                if ws > 0 {
                    self.emit(WHITESPACE, i + ws);
                }
                self.emit(HEREDOC_CLOSE, i + end);
                if self.pos < len {
                    self.error(self.pos, "unexpected text after the heredoc");
                    self.emit(ERROR, len);
                }
                return;
            }
            line_start = false;
            if i >= len {
                self.flush(len);
                self.error(len, "unterminated heredoc");
                return;
            }
            match self.text.as_bytes()[i] {
                b'\n' => {
                    i += 1;
                    line_start = true;
                }
                b'$' | b'%' => i = self.dollar(i),
                _ => i += 1,
            }
            i = i.min(len);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DirectiveInfo {
    pub keyword: String,

    pub expr: Option<std::ops::Range<usize>>,

    pub errors: Vec<ParseError>,
}

pub(crate) fn directive_info(inner: &str, base: usize) -> DirectiveInfo {
    use crate::lexer::code_token;
    let mut errors = Vec::new();
    let mut err = |p: usize, m: String| errors.push(ParseError::new(base + p, m));
    let skip_ws = |mut p: usize| {
        while inner[p..].starts_with([' ', '\t', '\r', '\n']) {
            p += 1;
        }
        p
    };
    let ident = |p: usize| match code_token(inner, p) {
        (IDENT, e) => Some((&inner[p..e], e)),
        _ => None,
    };
    let start = skip_ws(0);
    let p = start;
    let Some((keyword, mut p)) = ident(p) else {
        err(
            p,
            "expected `if`, `else`, `endif`, `for` or `endfor`".into(),
        );
        return DirectiveInfo {
            keyword: String::new(),
            expr: None,
            errors,
        };
    };
    let mut expr = None;
    match keyword {
        "if" => {
            let s = skip_ws(p);
            expr = Some(base + s..base + inner.len());
        }
        "for" => {
            p = skip_ws(p);
            let mut ok = false;
            if let Some((_, e)) = ident(p) {
                p = skip_ws(e);
                if inner[p..].starts_with(',') {
                    p = skip_ws(p + 1);
                    match ident(p) {
                        Some((_, e)) => p = skip_ws(e),
                        None => err(p, "expected an iteration variable".into()),
                    }
                }
                if let Some(("in", e)) = ident(p) {
                    expr = Some(base + skip_ws(e)..base + inner.len());
                    ok = true;
                }
            }
            if !ok {
                err(p, "expected `for <name>[, <name>] in <expression>`".into());
            }
        }
        "else" | "endif" | "endfor" => {
            let s = skip_ws(p);
            if s < inner.len() {
                err(s, format!("unexpected text after `{keyword}`"));
            }
        }
        other => err(start, format!("`{other}` is not a template directive")),
    }
    DirectiveInfo {
        keyword: keyword.to_string(),
        expr,
        errors,
    }
}
