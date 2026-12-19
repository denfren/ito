use crate::dialect::*;
use crate::document::{BindingData, EntryData, Eol, Kind, QuoteStyle};
use crate::error::*;
use crate::template::*;

pub(crate) struct Parsed {
    pub bom: bool,
    pub lines: Vec<(Kind, Eol)>,
    pub errors: Vec<ParseError>,
}

fn parser<'a>(body: &'a str, d: &'a Dialect) -> P<'a> {
    P {
        s: body,
        pos: 0,
        d,
        line: 1,
        line_start: 0,
        entry_line: 1,
    }
}

pub(crate) fn parse_lines(src: &str, d: &Dialect) -> Result<Parsed, ParseError> {
    let (bom, body) = match src.strip_prefix('\u{feff}') {
        Some(rest) => {
            if d.bom == Bom::Reject {
                return Err(ParseError {
                    kind: ParseErrorKind::BomNotAllowed,
                    location: Location { line: 1, column: 1 },
                });
            }
            (true, rest)
        }
        None => (false, src),
    };
    let mut p = parser(body, d);
    let mut lines = Vec::new();
    while p.pos < p.s.len() {
        let kind = p.line()?;
        let eol = p.take_eol();
        lines.push((kind, eol));
    }
    Ok(Parsed {
        bom,
        lines,
        errors: Vec::new(),
    })
}

/// Recover line by line: failed lines are kept verbatim as `Kind::Invalid` so
/// the returned document still writes back every input byte. The first error
/// is identical to the one `parse_lines` returns for the same input.
pub(crate) fn parse_lines_recover(src: &str, d: &Dialect) -> Parsed {
    let mut errors = Vec::new();
    let (bom, body) = match src.strip_prefix('\u{feff}') {
        Some(rest) => {
            if d.bom == Bom::Reject {
                errors.push(ParseError {
                    kind: ParseErrorKind::BomNotAllowed,
                    location: Location { line: 1, column: 1 },
                });
            }
            (true, rest)
        }
        None => (false, src),
    };
    let mut p = parser(body, d);
    let mut lines = Vec::new();
    while p.pos < p.s.len() {
        let start = p.mark();
        match p.line() {
            Ok(kind) => {
                let eol = p.take_eol();
                lines.push((kind, eol));
            }
            Err(e) => {
                errors.push(e);
                p.pos = start.pos;
                p.line = start.line;
                p.line_start = start.line_start;

                let content_start = p.pos;
                let (content_end, eol) = match p.s[content_start..].find('\n') {
                    Some(i) => {
                        let nl = content_start + i;
                        if nl > content_start && p.s.as_bytes()[nl - 1] == b'\r' {
                            (nl - 1, Eol::CrLf)
                        } else {
                            (nl, Eol::Lf)
                        }
                    }
                    None => (p.s.len(), Eol::None),
                };
                let text = p.s[content_start..content_end].to_string();
                p.pos = match eol {
                    Eol::Lf => content_end + 1,
                    Eol::CrLf => content_end + 2,
                    Eol::None => content_end,
                };
                if eol != Eol::None {
                    p.line += 1;
                    p.line_start = p.pos;
                }
                lines.push((Kind::Invalid(text), eol));
            }
        }
    }
    Parsed { bom, lines, errors }
}

#[derive(Clone, Copy)]
struct Mark {
    pos: usize,
    line: usize,
    line_start: usize,
}

struct P<'a> {
    s: &'a str,
    pos: usize,
    d: &'a Dialect,

    line: usize,
    line_start: usize,

    entry_line: usize,
}

fn is_key_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<char> {
        self.s[self.pos..].chars().next()
    }

    fn peek2(&self) -> Option<char> {
        self.s[self.pos..].chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.line_start = self.pos;
        }
        Some(c)
    }

    fn mark(&self) -> Mark {
        Mark {
            pos: self.pos,
            line: self.line,
            line_start: self.line_start,
        }
    }

    fn err_at(&self, m: Mark, kind: ParseErrorKind) -> ParseError {
        let column = self.s[m.line_start..m.pos].chars().count() + 1;
        ParseError {
            kind,
            location: Location {
                line: m.line,
                column,
            },
        }
    }

    fn err(&self, kind: ParseErrorKind) -> ParseError {
        self.err_at(self.mark(), kind)
    }

    fn offset(&self, m: Mark) -> Offset {
        let column = self.s[m.line_start..m.pos].chars().count() + 1;
        Offset {
            line: m.line - self.entry_line,
            column,
        }
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    fn at_eol(&self) -> bool {
        match self.peek() {
            None | Some('\n') => true,
            Some('\r') => self.peek2() == Some('\n'),
            _ => false,
        }
    }

    fn take_eol(&mut self) -> Eol {
        match self.peek() {
            Some('\n') => {
                self.bump();
                Eol::Lf
            }
            Some('\r') => {
                self.bump();
                self.bump();
                Eol::CrLf
            }
            _ => Eol::None,
        }
    }

    fn skip_to_eol(&mut self) -> Result<(), ParseError> {
        while !self.at_eol() {
            if self.peek() == Some('\r') {
                return Err(self.err(ParseErrorKind::StrayCarriageReturn));
            }
            self.bump();
        }
        Ok(())
    }

    fn value_newline(&mut self, allowed: bool, report_at: Option<Mark>) -> Result<(), ParseError> {
        if !allowed {
            let kind = ParseErrorKind::MultilineNotAllowed;
            return Err(match report_at {
                Some(m) => self.err_at(m, kind),
                None => self.err(kind),
            });
        }
        if self.peek() == Some('\r') {
            self.bump();
        }
        self.bump();
        Ok(())
    }

    fn line(&mut self) -> Result<Kind, ParseError> {
        let start = self.pos;
        self.entry_line = self.line;
        self.ws();
        let indent_end = self.pos;
        if self.at_eol() {
            return Ok(Kind::Blank(self.s[start..self.pos].to_string()));
        }
        if self.peek() == Some('#') {
            self.skip_to_eol()?;
            return Ok(Kind::Comment(self.s[start..self.pos].to_string()));
        }

        let export_start = self.pos;
        if self.s[self.pos..].starts_with("export") {
            let rest = &self.s[self.pos + 6..];
            if matches!(rest.chars().next(), Some(' ' | '\t'))
                && rest
                    .trim_start_matches([' ', '\t'])
                    .chars()
                    .next()
                    .is_some_and(is_key_start)
            {
                if self.d.export == Export::Reject {
                    return Err(self.err(ParseErrorKind::ExportNotAllowed));
                }
                self.pos += 6;
                self.ws();
            }
        }
        let export = self.s[export_start..self.pos].to_string();

        let key_mark = self.mark();
        match self.peek() {
            Some(c) if is_key_start(c) => {}
            found => return Err(self.err(ParseErrorKind::ExpectedKey { found })),
        }
        let key_start = self.pos;
        while let Some(c) = self.peek() {
            let ok = c.is_ascii_alphanumeric()
                || c == '_'
                || (self.d.key_chars == KeyChars::Loose && matches!(c, '.' | '-'));
            if !ok {
                break;
            }
            self.pos += 1;
        }
        let key = self.s[key_start..self.pos].to_string();

        let ws1_mark = self.mark();
        self.ws();
        let has_ws1 = self.pos > ws1_mark.pos;
        let comment_ok = self.d.inline_comment == InlineComment::AfterSpace && has_ws1;

        let indent = self.s[start..indent_end].to_string();
        match self.peek() {
            _ if self.at_eol() || (self.peek() == Some('#') && comment_ok) => {
                if self.d.bare_keys == BareKeys::Reject {
                    return Err(self.err_at(key_mark, ParseErrorKind::BareKeyNotAllowed));
                }
                self.skip_to_eol()?;
                Ok(Kind::Entry(EntryData {
                    indent,
                    export,
                    key,
                    eq: String::new(),
                    binding: BindingData::Bare,
                    value_raw: String::new(),
                    tail: self.s[ws1_mark.pos..self.pos].to_string(),
                }))
            }
            Some('=') => {
                if has_ws1 && self.d.eq_spacing == EqSpacing::Strict {
                    return Err(self.err_at(ws1_mark, ParseErrorKind::SpaceBeforeEquals));
                }
                self.bump();
                let eq_end = self.pos;
                let ws2_mark = self.mark();
                self.ws();
                let has_ws2 = self.pos > eq_end;
                let empty = self.at_eol()
                    || (self.peek() == Some('#')
                        && self.d.inline_comment.starts_after_quote(has_ws2));
                if empty {
                    self.pos = eq_end;
                    self.skip_to_eol()?;
                    return Ok(Kind::Entry(EntryData {
                        indent,
                        export,
                        key,
                        eq: self.s[ws1_mark.pos..eq_end].to_string(),
                        binding: BindingData::Assigned {
                            template: Template::new(),
                            style: QuoteStyle::Unquoted,
                        },
                        value_raw: String::new(),
                        tail: self.s[eq_end..self.pos].to_string(),
                    }));
                }
                if has_ws2 && self.d.eq_spacing == EqSpacing::Strict {
                    return Err(self.err_at(ws2_mark, ParseErrorKind::SpaceAfterEquals));
                }
                let value_start = self.pos;
                let (template, style) = self.value()?;
                let value_end = self.pos;
                self.skip_to_eol()?;
                Ok(Kind::Entry(EntryData {
                    indent,
                    export,
                    key,
                    eq: self.s[ws1_mark.pos..value_start].to_string(),
                    binding: BindingData::Assigned { template, style },
                    value_raw: self.s[value_start..value_end].to_string(),
                    tail: self.s[value_end..self.pos].to_string(),
                }))
            }
            Some(c) if !has_ws1 => Err(self.err(ParseErrorKind::InvalidKeyChar { ch: c })),
            Some(c) => Err(self.err(ParseErrorKind::ExpectedEquals { found: c })),
            None => unreachable!("at_eol covers the end of input"),
        }
    }

    fn value(&mut self) -> Result<(Template, QuoteStyle), ParseError> {
        match self.peek() {
            Some(q @ ('"' | '\'' | '`')) => {
                let q_ok = match q {
                    '"' => self.d.quotes.double,
                    '\'' => self.d.quotes.single,
                    _ => self.d.quotes.backtick,
                };
                if !q_ok {
                    return Err(self.err(ParseErrorKind::QuoteNotEnabled { quote: q }));
                }
                let t = self.quoted(q)?;

                let after = self.mark();
                self.ws();
                let has_ws = self.pos > after.pos;
                let ok = self.at_eol()
                    || (self.peek() == Some('#')
                        && self.d.inline_comment.starts_after_quote(has_ws));
                if !ok {
                    return Err(self.err(ParseErrorKind::TextAfterQuote));
                }
                self.pos = after.pos;
                let style = match q {
                    '"' => QuoteStyle::Double,
                    '\'' => QuoteStyle::Single,
                    _ => QuoteStyle::Backtick,
                };
                Ok((t, style))
            }
            _ => Ok((self.unquoted()?, QuoteStyle::Unquoted)),
        }
    }

    fn unquoted(&mut self) -> Result<Template, ParseError> {
        let mut b = TemplateBuilder::new();

        let mut pending = String::new();
        let mut pending_start = self.pos;
        loop {
            if self.at_eol() {
                break;
            }
            let c = self.peek().expect("not at eol");
            match c {
                '\r' => return Err(self.err(ParseErrorKind::StrayCarriageReturn)),
                ' ' | '\t' => {
                    if pending.is_empty() {
                        pending_start = self.pos;
                    }
                    pending.push(c);
                    self.pos += 1;
                }
                '#' if self.d.inline_comment == InlineComment::FirstHash
                    || (!pending.is_empty()
                        && self.d.inline_comment == InlineComment::AfterSpace) =>
                {
                    break;
                }
                _ => {
                    b.lit_str(&pending);
                    pending.clear();
                    match c {
                        '\\' => self.backslash_unquoted(&mut b)?,
                        '$' if self.d.expansion != Expansion::Off => self.dollar(&mut b)?,
                        _ => {
                            self.bump();
                            b.lit(c);
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.pos = pending_start;
        }
        Ok(b.finish())
    }

    fn backslash_unquoted(&mut self, b: &mut TemplateBuilder) -> Result<(), ParseError> {
        self.bump();
        if self.d.expansion != Expansion::Off
            && self.d.dollar_escape.backslash
            && self.peek() == Some('$')
        {
            self.bump();
            b.lit('$');
            return Ok(());
        }
        let at_newline = self.at_eol() && self.peek().is_some();
        if self.d.continuation == Continuation::Backslash && self.peek().is_none() {
            return Ok(());
        }
        if self.d.continuation == Continuation::Backslash && at_newline {
            self.value_newline(true, None)?;
            return Ok(());
        }
        if self.d.escapes == Escapes::Posix && self.peek().is_some() {
            if at_newline {
                self.value_newline(true, None)?;
            } else {
                let c = self.bump().expect("peeked");
                b.lit(c);
            }
            return Ok(());
        }
        b.lit('\\');
        Ok(())
    }

    fn quoted(&mut self, q: char) -> Result<Template, ParseError> {
        let open = self.mark();
        self.bump();
        let newline_ok = match q {
            '"' => self.d.multiline != Multiline::Off,
            _ => self.d.multiline == Multiline::AnyQuoted,
        };
        let mut b = TemplateBuilder::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err_at(open, ParseErrorKind::UnterminatedQuote { quote: q }));
            };
            if c == q {
                self.bump();
                return Ok(b.finish());
            }
            match c {
                '\r' if self.peek2() == Some('\n') => {
                    self.value_newline(newline_ok, Some(open))?;
                    b.lit('\n');
                }
                '\r' => return Err(self.err(ParseErrorKind::StrayCarriageReturn)),
                '\n' => {
                    self.value_newline(newline_ok, Some(open))?;
                    b.lit('\n');
                }
                '\\' if q == '"' => self.escape_double(&mut b)?,
                '$' if q == '"' && self.d.expansion != Expansion::Off => self.dollar(&mut b)?,
                _ => {
                    self.bump();
                    b.lit(c);
                }
            }
        }
    }

    fn escape_double(&mut self, b: &mut TemplateBuilder) -> Result<(), ParseError> {
        let m = self.mark();
        self.bump();
        let Some(n) = self.peek() else {
            return Err(self.err_at(m, ParseErrorKind::UnterminatedQuote { quote: '"' }));
        };
        if n == '$' && self.d.expansion != Expansion::Off && self.d.dollar_escape.backslash {
            self.bump();
            b.lit('$');
            return Ok(());
        }
        match self.d.escapes {
            Escapes::Standard => {
                let out = match n {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    '\\' => '\\',
                    '"' => '"',
                    '$' => '$',
                    other => {
                        return Err(self.err(ParseErrorKind::UnknownEscape { ch: other }));
                    }
                };
                self.bump();
                b.lit(out);
            }
            Escapes::Posix => match n {
                '\\' | '"' | '$' | '`' => {
                    self.bump();
                    b.lit(n);
                }
                '\n' | '\r' if self.at_eol() => {
                    self.value_newline(true, None)?;
                }
                _ => b.lit('\\'),
            },
            Escapes::None => b.lit('\\'),
            Escapes::Node => match n {
                'n' => {
                    self.bump();
                    b.lit('\n');
                }
                'r' => {
                    self.bump();
                    b.lit('\r');
                }
                '"' => {
                    self.bump();
                    b.lit('\\');
                    b.lit('"');
                }
                _ => b.lit('\\'),
            },
        }
        Ok(())
    }

    fn dollar(&mut self, b: &mut TemplateBuilder) -> Result<(), ParseError> {
        let m = self.mark();
        let at = self.offset(m);
        self.bump();
        match self.peek() {
            Some('$') if self.d.dollar_escape.doubled => {
                self.bump();
                b.lit('$');
                Ok(())
            }
            Some('{') => {
                self.bump();
                self.braced(m, at, b)
            }
            Some(c) if is_name_start(c) => {
                let name = self.name();
                b.var(VarRef { name, op: None, at });
                Ok(())
            }
            _ => Err(self.err_at(m, ParseErrorKind::InvalidDollar)),
        }
    }

    fn name(&mut self) -> String {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if is_name_char(c)) {
            self.pos += 1;
        }
        self.s[start..self.pos].to_string()
    }

    fn braced(&mut self, m: Mark, at: Offset, b: &mut TemplateBuilder) -> Result<(), ParseError> {
        match self.peek() {
            Some(c) if is_name_start(c) => {}
            None => return Err(self.err_at(m, ParseErrorKind::UnterminatedExpansion)),
            _ => return Err(self.err_at(m, ParseErrorKind::InvalidExpansion)),
        }
        let name = self.name();
        match self.peek() {
            Some('}') => {
                self.bump();
                b.var(VarRef { name, op: None, at });
                Ok(())
            }
            Some(c @ (':' | '-' | '?' | '+' | '=')) => {
                if c == '=' {
                    return Err(self.err_at(m, ParseErrorKind::AssignmentNotSupported));
                }
                if self.d.expansion != Expansion::Operators {
                    return Err(self.err_at(m, ParseErrorKind::OperatorNotAllowed));
                }
                let if_empty = c == ':';
                if if_empty {
                    self.bump();
                }
                let kind = match self.peek() {
                    Some('-') => OpKind::Default,
                    Some('?') => OpKind::Required,
                    Some('+') => OpKind::Alternate,
                    Some('=') => return Err(self.err_at(m, ParseErrorKind::AssignmentNotSupported)),
                    _ => return Err(self.err_at(m, ParseErrorKind::InvalidExpansion)),
                };
                self.bump();
                let word = self.word(m)?;
                b.var(VarRef {
                    name,
                    op: Some(Operator {
                        kind,
                        if_empty,
                        word,
                    }),
                    at,
                });
                Ok(())
            }
            None => Err(self.err_at(m, ParseErrorKind::UnterminatedExpansion)),
            _ => Err(self.err_at(m, ParseErrorKind::InvalidExpansion)),
        }
    }

    fn word(&mut self, open: Mark) -> Result<Template, ParseError> {
        let mut b = TemplateBuilder::new();
        let newline_ok = self.d.multiline != Multiline::Off;
        loop {
            match self.peek() {
                None => return Err(self.err_at(open, ParseErrorKind::UnterminatedExpansion)),
                Some('}') => {
                    self.bump();
                    return Ok(b.finish());
                }
                Some('$') => self.dollar(&mut b)?,
                Some('\\') => {
                    self.bump();
                    match self.peek() {
                        Some(c @ ('$' | '}' | '\\')) => {
                            self.bump();
                            b.lit(c);
                        }
                        _ => b.lit('\\'),
                    }
                }
                Some('\r') if self.peek2() == Some('\n') => {
                    self.value_newline(newline_ok, None)?;
                    b.lit('\n');
                }
                Some('\r') => return Err(self.err(ParseErrorKind::StrayCarriageReturn)),
                Some('\n') => {
                    self.value_newline(newline_ok, None)?;
                    b.lit('\n');
                }
                Some(c) => {
                    self.bump();
                    b.lit(c);
                }
            }
        }
    }
}
