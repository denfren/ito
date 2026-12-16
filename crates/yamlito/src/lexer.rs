use std::cell::Cell;

use crate::syntax::SyntaxKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LexHint {
    Token(SyntaxKind),

    PlainStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlainStop {
    BlockKey,
    BlockValue,
    FlowKey,
    FlowValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LexError {
    UnterminatedSingleQuoted { start: usize },
    UnterminatedDoubleQuoted { start: usize },
    EmptyAnchorName { start: usize },
    EmptyAliasName { start: usize },
    UnterminatedVerbatimTag { start: usize },
    MalformedBlockScalarHeader { start: usize },

    InvalidEscape { at: usize },

    TabInBlockScalarIndent { at: usize },

    DocumentMarkerInQuoted { at: usize },

    BlockScalarCommentWithoutSpace { at: usize },

    BlockScalarLeadingSpaces { at: usize, indent: usize },
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

#[derive(Debug)]
pub(crate) struct Lexer<'a> {
    src: &'a str,
    pos: usize,

    line: Cell<(usize, usize)>,

    flow_depth: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self::at(src, 0)
    }

    fn at(src: &'a str, pos: usize) -> Self {
        Self {
            src,
            pos,
            line: Cell::new((0, 0)),
            flow_depth: 0,
        }
    }

    pub fn enter_flow(&mut self) {
        self.flow_depth += 1;
    }

    pub fn in_flow(&self) -> bool {
        self.flow_depth > 0
    }

    pub fn leave_flow(&mut self) {
        self.flow_depth = self.flow_depth.saturating_sub(1);
    }

    pub fn reset_flow(&mut self) {
        self.flow_depth = 0;
    }

    pub fn source(&self) -> &'a str {
        self.src
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    pub fn at_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    pub fn column(&self) -> usize {
        let start = self.line_start();
        let column = self.pos - start;
        if column >= BOM.len() && self.src.as_bytes()[start..].starts_with(BOM) {
            column - BOM.len()
        } else {
            column
        }
    }

    pub fn at_line_start(&self) -> bool {
        self.pos == self.line_start()
    }

    fn after_bom(&self) -> bool {
        self.pos >= BOM.len() && self.src.as_bytes()[self.pos - BOM.len()..self.pos] == *BOM
    }

    pub fn line_start(&self) -> usize {
        let bytes = self.src.as_bytes();
        let (start, upto) = self.line.get();
        let is_break = |i: usize| matches!(bytes[i], b'\n' | b'\r');
        if self.pos >= upto {
            let start = (upto..self.pos)
                .rev()
                .find(|&i| is_break(i))
                .map_or(start, |i| i + 1);
            self.line.set((start, self.pos));
            start
        } else if self.pos >= start {
            start
        } else {
            let start = (0..self.pos)
                .rev()
                .find(|&i| is_break(i))
                .map_or(0, |i| i + 1);
            self.line.set((start, self.pos));
            start
        }
    }

    fn byte_at(&self, off: usize) -> Option<u8> {
        self.src.as_bytes().get(off).copied()
    }

    fn peek_byte(&self) -> Option<u8> {
        self.byte_at(self.pos)
    }

    pub fn peek(&self) -> Option<LexHint> {
        let b = self.peek_byte()?;
        match b {
            b'-' | b'.'
                if self.flow_depth > 0
                    && self.column() == 0
                    && is_document_marker(self.src.as_bytes(), self.pos) =>
            {
                Some(LexHint::Token(if b == b'-' {
                    SyntaxKind::DIRECTIVES_END
                } else {
                    SyntaxKind::DOCUMENT_END
                }))
            }
            b' ' | b'\t' => Some(LexHint::Token(SyntaxKind::WHITESPACE)),
            b'\n' | b'\r' => Some(LexHint::Token(SyntaxKind::NEWLINE)),
            b'#' => {
                let is_comment = self.pos == 0
                    || matches!(
                        self.byte_at(self.pos - 1),
                        Some(b' ' | b'\t' | b'\n' | b'\r')
                    )
                    || self.after_bom();
                if is_comment {
                    Some(LexHint::Token(SyntaxKind::COMMENT))
                } else {
                    Some(LexHint::PlainStart)
                }
            }

            0xEF if self.byte_at(self.pos + 1) == Some(0xBB)
                && self.byte_at(self.pos + 2) == Some(0xBF) =>
            {
                Some(LexHint::Token(SyntaxKind::BOM))
            }

            b':' => {
                if matches!(
                    self.byte_at(self.pos + 1),
                    None | Some(b' ' | b'\t' | b'\n' | b'\r')
                ) {
                    Some(LexHint::Token(SyntaxKind::COLON))
                } else {
                    Some(LexHint::PlainStart)
                }
            }
            b',' => Some(LexHint::Token(SyntaxKind::COMMA)),
            b'{' => Some(LexHint::Token(SyntaxKind::L_BRACE)),
            b'}' => Some(LexHint::Token(SyntaxKind::R_BRACE)),
            b'[' => Some(LexHint::Token(SyntaxKind::L_BRACKET)),
            b']' => Some(LexHint::Token(SyntaxKind::R_BRACKET)),

            b'-' => {
                let next = self.byte_at(self.pos + 1);
                if matches!(next, None | Some(b' ' | b'\t' | b'\n' | b'\r'))
                    || (self.flow_depth > 0
                        && matches!(next, Some(b',' | b'[' | b']' | b'{' | b'}')))
                {
                    Some(LexHint::Token(SyntaxKind::DASH))
                } else {
                    Some(LexHint::PlainStart)
                }
            }

            b'?' => {
                if matches!(
                    self.byte_at(self.pos + 1),
                    None | Some(b' ' | b'\t' | b'\n' | b'\r')
                ) {
                    Some(LexHint::Token(SyntaxKind::QUESTION))
                } else {
                    Some(LexHint::PlainStart)
                }
            }
            b'\'' => Some(LexHint::Token(SyntaxKind::SINGLE_QUOTED_SCALAR)),
            b'"' => Some(LexHint::Token(SyntaxKind::DOUBLE_QUOTED_SCALAR)),
            b'&' => Some(LexHint::Token(SyntaxKind::ANCHOR)),
            b'*' => Some(LexHint::Token(SyntaxKind::ALIAS)),
            b'!' => Some(LexHint::Token(SyntaxKind::TAG)),
            b'|' => Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR)),
            b'>' => Some(LexHint::Token(SyntaxKind::FOLDED_SCALAR)),

            b'%' if self.flow_depth == 0 && self.column() == 0 => {
                Some(LexHint::Token(SyntaxKind::DIRECTIVE))
            }
            b'%' => Some(LexHint::PlainStart),
            _ => Some(LexHint::PlainStart),
        }
    }

    pub fn bump_simple(&mut self) -> (SyntaxKind, &'a str) {
        let start = self.pos;
        let hint = self.peek().expect("bump_simple at EOF");
        let kind = match hint {
            LexHint::Token(k) => k,
            LexHint::PlainStart => {
                panic!("bump_simple called on PlainStart")
            }
        };
        match kind {
            SyntaxKind::WHITESPACE => {
                while let Some(b) = self.peek_byte() {
                    if b == b' ' || b == b'\t' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
            }
            SyntaxKind::NEWLINE => {
                let bytes = self.src.as_bytes();
                self.consume_newline(bytes);
            }
            SyntaxKind::COMMENT => {
                while let Some(b) = self.peek_byte() {
                    if b == b'\n' || b == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
            }
            SyntaxKind::BOM => {
                self.pos += 3;
            }
            SyntaxKind::COLON
            | SyntaxKind::COMMA
            | SyntaxKind::L_BRACE
            | SyntaxKind::R_BRACE
            | SyntaxKind::L_BRACKET
            | SyntaxKind::R_BRACKET
            | SyntaxKind::DASH
            | SyntaxKind::QUESTION => {
                self.pos += 1;
            }
            SyntaxKind::DIRECTIVE => {
                while let Some(b) = self.peek_byte() {
                    if b == b'\n' || b == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
            }
            SyntaxKind::DIRECTIVES_END => {
                self.pos += 3;
            }
            SyntaxKind::DOCUMENT_END => {
                self.pos += 3;
            }
            SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR => {
                panic!("quoted scalars must be consumed via bump_quoted")
            }
            _ => unreachable!("unexpected simple kind {kind:?}"),
        }
        (kind, &self.src[start..self.pos])
    }

    pub fn bump_colon(&mut self) -> (SyntaxKind, &'a str) {
        debug_assert_eq!(self.peek_byte(), Some(b':'));
        let start = self.pos;
        self.pos += 1;
        (SyntaxKind::COLON, &self.src[start..self.pos])
    }

    pub fn bump_quoted(&mut self) -> Result<(SyntaxKind, &'a str), LexError> {
        let start = self.pos;
        let b = self.peek_byte().expect("bump_quoted at EOF");
        match b {
            b'\'' => {
                self.pos += 1;
                loop {
                    self.check_marker_in_quoted()?;
                    match self.peek_byte() {
                        None => return Err(LexError::UnterminatedSingleQuoted { start }),
                        Some(b'\'') => {
                            if self.byte_at(self.pos + 1) == Some(b'\'') {
                                self.pos += 2;
                            } else {
                                self.pos += 1;
                                return Ok((
                                    SyntaxKind::SINGLE_QUOTED_SCALAR,
                                    &self.src[start..self.pos],
                                ));
                            }
                        }
                        Some(_) => self.pos += 1,
                    }
                }
            }
            b'"' => {
                self.pos += 1;
                loop {
                    self.check_marker_in_quoted()?;
                    match self.peek_byte() {
                        None => return Err(LexError::UnterminatedDoubleQuoted { start }),
                        Some(b'\\') => match self.byte_at(self.pos + 1) {
                            None => {
                                return Err(LexError::UnterminatedDoubleQuoted { start });
                            }

                            Some(b'\n' | b'\r') => self.pos += 2,
                            Some(_) => match crate::quoting::escape_len(self.src, self.pos) {
                                Ok(len) => self.pos += len,
                                Err(_) => {
                                    return Err(LexError::InvalidEscape { at: self.pos });
                                }
                            },
                        },
                        Some(b'"') => {
                            self.pos += 1;
                            return Ok((
                                SyntaxKind::DOUBLE_QUOTED_SCALAR,
                                &self.src[start..self.pos],
                            ));
                        }
                        Some(_) => self.pos += 1,
                    }
                }
            }
            _ => panic!("bump_quoted called at non-quote byte"),
        }
    }

    fn check_marker_in_quoted(&self) -> Result<(), LexError> {
        let bytes = self.src.as_bytes();
        let after_break = match self.pos.checked_sub(1).map(|i| bytes[i]) {
            Some(b'\n') => true,
            Some(b'\r') => bytes.get(self.pos) != Some(&b'\n'),
            _ => false,
        };
        if after_break && is_document_marker(bytes, self.pos) {
            return Err(LexError::DocumentMarkerInQuoted { at: self.pos });
        }
        Ok(())
    }

    pub fn read_plain_with(&mut self, stop: PlainStop, min_indent: Option<isize>) -> &'a str {
        let start = self.pos;
        let mut last_non_space_end = self.scan_plain_line(stop);

        let is_flow = matches!(stop, PlainStop::FlowKey | PlainStop::FlowValue);
        let multiline_ok = (matches!(stop, PlainStop::BlockValue | PlainStop::BlockKey)
            && min_indent.is_some())
            || is_flow;
        if multiline_ok {
            let min = min_indent.unwrap_or(0);
            loop {
                let line_end = self.pos;
                let Some(cont_indent) = self.skip_blank_lines_for_continuation() else {
                    self.pos = line_end;
                    break;
                };

                if self.src.as_bytes().get(self.pos) == Some(&b'#') {
                    self.pos = line_end;
                    break;
                }

                if is_flow && cont_indent == 0 && is_document_marker(self.src.as_bytes(), self.pos)
                {
                    self.pos = line_end;
                    break;
                }
                if !is_flow && (cont_indent as isize) <= min {
                    self.pos = line_end;
                    break;
                }

                let structural_indent = min.max(0);
                let break_on_dash_question = (cont_indent as isize) <= structural_indent;
                if !is_flow
                    && self.line_starts_with_block_indicator_or_key(stop, break_on_dash_question)
                {
                    self.pos = line_end;
                    break;
                }

                let content_start = self.pos;
                let line_content_end = self.scan_plain_line(stop);
                if line_content_end == content_start {
                    self.pos = line_end;
                    break;
                }
                last_non_space_end = line_content_end;
            }
        }

        self.pos = last_non_space_end;
        &self.src[start..self.pos]
    }

    fn scan_plain_line(&mut self, stop: PlainStop) -> usize {
        let bytes = self.src.as_bytes();
        let mut last_non_space_end = self.pos;
        while let Some(&b) = bytes.get(self.pos) {
            match b {
                b'\n' | b'\r' => break,
                b' ' | b'\t' => {
                    let mut look = self.pos + 1;
                    while let Some(&c) = bytes.get(look) {
                        if c == b' ' || c == b'\t' {
                            look += 1;
                        } else {
                            break;
                        }
                    }
                    match bytes.get(look) {
                        None | Some(b'\n' | b'\r') => break,
                        Some(b'#') => break,

                        _ => self.pos = look,
                    }
                }
                b':' if matches!(stop, PlainStop::BlockKey | PlainStop::BlockValue)
                    && matches!(
                        bytes.get(self.pos + 1),
                        None | Some(b' ' | b'\t' | b'\n' | b'\r')
                    ) =>
                {
                    break;
                }
                b':' if matches!(stop, PlainStop::FlowKey | PlainStop::FlowValue)
                    && matches!(
                        bytes.get(self.pos + 1),
                        None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}' | b']')
                    ) =>
                {
                    break;
                }
                b',' | b'}' | b']' if matches!(stop, PlainStop::FlowKey | PlainStop::FlowValue) => {
                    break;
                }
                _ => {
                    self.pos += 1;
                    last_non_space_end = self.pos;
                }
            }
        }
        last_non_space_end
    }

    fn consume_newline(&mut self, bytes: &[u8]) {
        match bytes.get(self.pos) {
            Some(b'\r') => {
                self.pos += 1;
                if bytes.get(self.pos) == Some(&b'\n') {
                    self.pos += 1;
                }
            }
            Some(b'\n') => self.pos += 1,
            _ => {}
        }
    }

    fn skip_blank_lines_for_continuation(&mut self) -> Option<usize> {
        let bytes = self.src.as_bytes();

        while matches!(bytes.get(self.pos), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
        if !matches!(bytes.get(self.pos), Some(b'\n' | b'\r')) {
            return None;
        }
        loop {
            self.consume_newline(bytes);
            let line_start = self.pos;
            while let Some(b' ' | b'\t') = bytes.get(self.pos).copied() {
                self.pos += 1;
            }

            match bytes.get(self.pos) {
                Some(b'\n' | b'\r') => continue,
                None => return None,
                _ => return Some(self.pos - line_start),
            }
        }
    }

    fn line_starts_with_block_indicator_or_key(
        &self,
        stop: PlainStop,
        break_on_dash_question: bool,
    ) -> bool {
        let bytes = self.src.as_bytes();
        let b = match bytes.get(self.pos) {
            Some(&b) => b,
            None => return false,
        };
        if break_on_dash_question
            && matches!(b, b'-' | b'?')
            && matches!(
                bytes.get(self.pos + 1),
                None | Some(b' ' | b'\t' | b'\n' | b'\r')
            )
        {
            return true;
        }

        if self.column() == 0
            && (bytes[self.pos..].starts_with(BOM) || is_document_marker(bytes, self.pos))
        {
            return true;
        }

        let mut probe = Lexer::at(self.src, self.pos);
        let _ = probe.scan_plain_line(PlainStop::BlockKey);
        probe.is_block_colon_indicator()
            && matches!(stop, PlainStop::BlockValue | PlainStop::BlockKey)
    }

    pub fn bump_anchor(&mut self) -> Result<&'a str, LexError> {
        self.bump_named(b'&', true)
    }

    pub fn bump_alias(&mut self) -> Result<&'a str, LexError> {
        self.bump_named(b'*', false)
    }

    fn bump_named(&mut self, sigil: u8, is_anchor: bool) -> Result<&'a str, LexError> {
        let start = self.pos;
        debug_assert_eq!(self.peek_byte(), Some(sigil));
        self.pos += 1;
        let name_start = self.pos;
        while let Some(&b) = self.src.as_bytes().get(self.pos) {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}' => break,
                _ => self.pos += 1,
            }
        }
        if self.pos == name_start {
            self.pos = start;
            return Err(if is_anchor {
                LexError::EmptyAnchorName { start }
            } else {
                LexError::EmptyAliasName { start }
            });
        }
        Ok(&self.src[start..self.pos])
    }

    pub fn bump_tag(&mut self) -> Result<&'a str, LexError> {
        let start = self.pos;
        debug_assert_eq!(self.peek_byte(), Some(b'!'));
        self.pos += 1;
        let bytes = self.src.as_bytes();

        if self.peek_byte() == Some(b'<') {
            self.pos += 1;
            loop {
                match bytes.get(self.pos) {
                    None | Some(b'\n' | b'\r') => {
                        self.pos = start;
                        return Err(LexError::UnterminatedVerbatimTag { start });
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        return Ok(&self.src[start..self.pos]);
                    }
                    Some(_) => self.pos += 1,
                }
            }
        }

        let mut saw_second_bang = false;
        while let Some(&b) = bytes.get(self.pos) {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}' => break,
                b'!' if !saw_second_bang => {
                    saw_second_bang = true;
                    self.pos += 1;
                }
                b'!' => break,
                _ => self.pos += 1,
            }
        }

        Ok(&self.src[start..self.pos])
    }

    pub fn bump_block_scalar(
        &mut self,
        parent_indent: isize,
    ) -> Result<(SyntaxKind, &'a str), LexError> {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let sigil = bytes[self.pos];
        debug_assert!(sigil == b'|' || sigil == b'>');
        self.pos += 1;

        let mut explicit_indent: Option<usize> = None;
        let mut chomp_seen = false;
        let mut keep = false;
        for _ in 0..2 {
            match bytes.get(self.pos) {
                Some(&d @ b'1'..=b'9') if explicit_indent.is_none() => {
                    explicit_indent = Some((d - b'0') as usize);
                    self.pos += 1;
                }
                Some(&c @ (b'+' | b'-')) if !chomp_seen => {
                    chomp_seen = true;
                    keep = c == b'+';
                    self.pos += 1;
                }
                _ => break,
            }
        }

        let indicators_end = self.pos;
        while matches!(bytes.get(self.pos), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
        if bytes.get(self.pos) == Some(&b'#') && self.pos == indicators_end {
            let at = self.pos;
            self.pos = start;
            return Err(LexError::BlockScalarCommentWithoutSpace { at });
        }
        if bytes.get(self.pos) == Some(&b'#') {
            while let Some(&b) = bytes.get(self.pos) {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                self.pos += 1;
            }
        }

        match bytes.get(self.pos) {
            None => {
                let kind = if sigil == b'|' {
                    SyntaxKind::LITERAL_SCALAR
                } else {
                    SyntaxKind::FOLDED_SCALAR
                };
                return Ok((kind, &self.src[start..self.pos]));
            }
            Some(b'\n' | b'\r') => {}
            Some(_) => {
                self.pos = start;
                return Err(LexError::MalformedBlockScalarHeader { start });
            }
        }

        let effective_indent =
            explicit_indent.map(|n| (parent_indent + n as isize).max(0) as usize);
        let mut detected_indent = effective_indent;

        let mut widest_leading: Option<(usize, usize)> = None;
        let mut last_included_pos = self.pos;
        self.consume_newline(bytes);

        loop {
            let line_start = self.pos;
            while matches!(bytes.get(self.pos), Some(b' ')) {
                self.pos += 1;
            }
            let indent = self.pos - line_start;

            let is_blank = matches!(bytes.get(self.pos), None | Some(b'\n' | b'\r'))
                && match detected_indent {
                    Some(n) => indent <= n,
                    None => true,
                };
            if is_blank {
                if bytes.get(self.pos).is_none() {
                    last_included_pos = if keep { self.pos } else { line_start };
                    break;
                }
                if detected_indent.is_none() && widest_leading.is_none_or(|(w, _)| indent > w) {
                    widest_leading = Some((indent, line_start));
                }

                self.consume_newline(bytes);
                last_included_pos = self.pos;
                continue;
            }

            if indent == 0
                && (bytes[line_start..].starts_with(BOM) || is_document_marker(bytes, line_start))
            {
                self.pos = line_start;
                break;
            }

            let belongs = match detected_indent {
                Some(n) => indent >= n,
                None => (indent as isize) > parent_indent,
            };
            if !belongs {
                let tab_line = bytes.get(self.pos) == Some(&b'\t')
                    && (detected_indent.is_none() || rest_of_line_is_blank(bytes, self.pos));
                if tab_line && !document_ends_after_comment_lines(bytes, line_start) {
                    let at = self.pos;
                    self.pos = start;
                    return Err(LexError::TabInBlockScalarIndent { at });
                }
                self.pos = line_start;
                break;
            }
            if detected_indent.is_none() {
                if let Some((widest, line)) = widest_leading
                    && widest > indent
                {
                    self.pos = start;
                    return Err(LexError::BlockScalarLeadingSpaces {
                        at: line + indent,
                        indent,
                    });
                }
                detected_indent = Some(indent);
            }
            while let Some(&b) = bytes.get(self.pos) {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                self.pos += 1;
            }
            if bytes.get(self.pos).is_none() {
                last_included_pos = self.pos;
                break;
            }
            self.consume_newline(bytes);
            last_included_pos = self.pos;
        }

        self.pos = last_included_pos;
        let kind = if sigil == b'|' {
            SyntaxKind::LITERAL_SCALAR
        } else {
            SyntaxKind::FOLDED_SCALAR
        };
        Ok((kind, &self.src[start..self.pos]))
    }

    pub fn is_block_colon_indicator(&self) -> bool {
        self.peek_byte() == Some(b':')
            && matches!(
                self.byte_at(self.pos + 1),
                None | Some(b' ' | b'\t' | b'\n' | b'\r')
            )
    }

    pub fn is_flow_colon_indicator(&self) -> bool {
        self.peek_byte() == Some(b':')
            && matches!(
                self.byte_at(self.pos + 1),
                None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}' | b']')
            )
    }

    pub fn is_flow_colon_indicator_after_quoted(&self) -> bool {
        self.peek_byte() == Some(b':')
    }
}

pub(crate) fn block_scalar_indicators_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'|' | b'>')));
    let (mut digit, mut sign) = (false, false);
    while i > 0 && i < 3 {
        match bytes.get(i) {
            Some(b'1'..=b'9') if !digit => digit = true,
            Some(b'+' | b'-') if !sign => sign = true,
            _ => break,
        }
        i += 1;
    }
    i
}

pub(crate) fn block_scalar_header_comment(text: &str) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let indicators_end = block_scalar_indicators_len(text);
    let mut comment_start = indicators_end;
    while matches!(bytes.get(comment_start), Some(b' ' | b'\t')) {
        comment_start += 1;
    }
    if bytes.get(comment_start) != Some(&b'#') {
        return None;
    }
    let comment_end = text[comment_start..]
        .find(['\n', '\r'])
        .map_or(text.len(), |i| comment_start + i);
    Some((indicators_end, comment_start, comment_end))
}

fn skip_bom(bytes: &[u8], i: usize) -> usize {
    if bytes[i.min(bytes.len())..].starts_with(BOM) {
        i + BOM.len()
    } else {
        i
    }
}

fn is_document_marker(bytes: &[u8], i: usize) -> bool {
    matches!(bytes.get(i..i + 3), Some(b"---" | b"..."))
        && matches!(bytes.get(i + 3), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
}

fn rest_of_line_is_blank(bytes: &[u8], mut i: usize) -> bool {
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    matches!(bytes.get(i), None | Some(b'\n' | b'\r'))
}

fn document_ends_after_comment_lines(bytes: &[u8], mut i: usize) -> bool {
    loop {
        i = skip_bom(bytes, i);
        if is_document_marker(bytes, i) {
            return true;
        }
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'#') {
            while !matches!(bytes.get(i), None | Some(b'\n' | b'\r')) {
                i += 1;
            }
        }
        match bytes.get(i) {
            None => return true,
            Some(b'\n') => i += 1,
            Some(b'\r') => {
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                }
            }
            Some(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(src: &str) -> Lexer<'_> {
        Lexer::new(src)
    }

    fn bump<'a>(l: &mut Lexer<'a>) -> (SyntaxKind, &'a str) {
        l.bump_simple()
    }

    #[test]
    fn column_is_right_after_any_jump() {
        let src = "ab\ncde\r\n\rf\n\nghij";
        let naive = |pos: usize| {
            let line = &src.as_bytes()[..pos];
            pos - line
                .iter()
                .rposition(|b| matches!(b, b'\n' | b'\r'))
                .map_or(0, |i| i + 1)
        };
        let mut l = lex(src);

        for from in 0..=src.len() {
            for to in 0..=src.len() {
                l.set_pos(from);
                assert_eq!(l.column(), naive(from), "at {from}");
                l.set_pos(to);
                assert_eq!(l.column(), naive(to), "{from} -> {to}");
            }
        }
    }

    #[test]
    fn empty_is_eof() {
        let l = lex("");
        assert!(l.at_eof());
        assert_eq!(l.peek(), None);
    }

    #[test]
    fn whitespace_spaces_and_tabs_combined_no_newline() {
        let mut l = lex("  \t  \nX");
        let (k, t) = bump(&mut l);
        assert_eq!(k, SyntaxKind::WHITESPACE);
        assert_eq!(t, "  \t  ");
        assert_eq!(l.pos(), 5);
    }

    #[test]
    fn newline_lf_crlf_cr() {
        let mut l = lex("\n\r\n\rX");
        assert_eq!(bump(&mut l), (SyntaxKind::NEWLINE, "\n"));
        assert_eq!(bump(&mut l), (SyntaxKind::NEWLINE, "\r\n"));
        assert_eq!(bump(&mut l), (SyntaxKind::NEWLINE, "\r"));
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
    }

    #[test]
    fn comment_at_line_start() {
        let mut l = lex("# hello\n");
        let (k, t) = bump(&mut l);
        assert_eq!(k, SyntaxKind::COMMENT);
        assert_eq!(t, "# hello");

        assert_eq!(bump(&mut l), (SyntaxKind::NEWLINE, "\n"));
    }

    #[test]
    fn comment_after_space_is_comment() {
        let mut l = lex("x #c");

        assert_eq!(l.peek(), Some(LexHint::PlainStart));
        l.pos = 1;
        assert_eq!(bump(&mut l), (SyntaxKind::WHITESPACE, " "));
        assert_eq!(bump(&mut l), (SyntaxKind::COMMENT, "#c"));
    }

    #[test]
    fn hash_not_after_whitespace_is_plain() {
        let mut l = lex("a#b");
        l.pos = 1;
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
    }

    #[test]
    fn bom_bytes_classified() {
        let l = lex("\u{FEFF}x");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::BOM)));
    }

    #[test]
    fn bom_consumed_three_bytes() {
        let mut l = lex("\u{FEFF}x");
        assert_eq!(bump(&mut l), (SyntaxKind::BOM, "\u{FEFF}"));
        assert_eq!(l.pos(), 3);
    }

    #[test]
    fn colon_and_punctuation() {
        let mut l = lex(": ,{}[]");
        for expected in [
            SyntaxKind::COLON,
            SyntaxKind::WHITESPACE,
            SyntaxKind::COMMA,
            SyntaxKind::L_BRACE,
            SyntaxKind::R_BRACE,
            SyntaxKind::L_BRACKET,
            SyntaxKind::R_BRACKET,
        ] {
            let (k, _) = bump(&mut l);
            assert_eq!(k, expected);
        }
    }

    #[test]
    fn colon_indicator_vs_plain() {
        let l = lex(": v");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::COLON)));
        let l = lex(":\n");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::COLON)));
        let l = lex(":");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::COLON)));

        let l = lex("::");
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
        let l = lex(":foo");
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
    }

    #[test]
    fn dash_indicator_vs_plain() {
        let l = lex("- x");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::DASH)));

        let l = lex("-x");
        assert_eq!(l.peek(), Some(LexHint::PlainStart));

        let l = lex("-");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::DASH)));

        let l = lex("-\n");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::DASH)));
    }

    #[test]
    fn question_indicator_classified() {
        let l = lex("? key");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::QUESTION)));
    }

    #[test]
    fn question_not_indicator_is_plain() {
        let l = lex("?foo");
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
    }

    #[test]
    fn percent_at_column_0_is_directive() {
        let l = lex("%YAML 1.2");
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::DIRECTIVE)));
    }

    #[test]
    fn percent_at_column_0_in_a_flow_collection_is_plain() {
        let mut l = lex("%y]");
        l.enter_flow();
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
        l.leave_flow();
        assert_eq!(l.peek(), Some(LexHint::Token(SyntaxKind::DIRECTIVE)));
    }

    #[test]
    fn percent_not_at_column_0_is_plain() {
        let mut l = lex("a %x");
        l.pos = 2;
        assert_eq!(l.peek(), Some(LexHint::PlainStart));
    }

    #[test]
    fn bump_directive_consumes_to_end_of_line() {
        let mut l = lex("%YAML 1.2\n---");
        let (k, t) = l.bump_simple();
        assert_eq!(k, SyntaxKind::DIRECTIVE);
        assert_eq!(t, "%YAML 1.2");
    }

    #[test]
    fn block_scalar_sigils_classified() {
        assert_eq!(
            lex("| x").peek(),
            Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR))
        );
        assert_eq!(
            lex("> x").peek(),
            Some(LexHint::Token(SyntaxKind::FOLDED_SCALAR))
        );
    }

    #[test]
    fn bump_block_scalar_basic_literal() {
        let mut l = lex("|\n  hello\n");
        let (k, t) = l.bump_block_scalar(0).unwrap();
        assert_eq!(k, SyntaxKind::LITERAL_SCALAR);

        assert_eq!(t, "|\n  hello\n");
    }

    #[test]
    fn block_scalar_header_comment_offsets() {
        assert_eq!(block_scalar_header_comment("| # c\n  x\n"), Some((1, 2, 5)));
        assert_eq!(block_scalar_header_comment(">2-\t#c"), Some((3, 4, 6)));
        assert_eq!(
            block_scalar_header_comment("|-1 # c\r\n x"),
            Some((3, 4, 7))
        );
        assert_eq!(block_scalar_header_comment("|\n  # not the header\n"), None);
        assert_eq!(block_scalar_header_comment("|+  \n x\n"), None);
        assert_eq!(block_scalar_indicators_len("|\n"), 1);
        assert_eq!(block_scalar_indicators_len(">+9\n"), 3);
        assert_eq!(block_scalar_indicators_len("|--"), 2);
        assert_eq!(block_scalar_indicators_len("|12"), 2);
    }

    #[test]
    fn bump_block_scalar_chomp_keep() {
        let mut l = lex("|+\n  a\n\n");
        let (_, t) = l.bump_block_scalar(0).unwrap();
        assert_eq!(t, "|+\n  a\n\n");
    }

    #[test]
    fn bump_block_scalar_terminated_by_lower_indent() {
        let mut l = lex("|\n  a\n  b\nnext\n");
        let (_, t) = l.bump_block_scalar(0).unwrap();

        assert_eq!(t, "|\n  a\n  b\n");
        assert_eq!(l.peek_byte(), Some(b'n'));
    }

    #[test]
    fn anchor_alias_tag_classified() {
        assert_eq!(
            lex("&anchor").peek(),
            Some(LexHint::Token(SyntaxKind::ANCHOR))
        );
        assert_eq!(
            lex("*alias").peek(),
            Some(LexHint::Token(SyntaxKind::ALIAS))
        );
        assert_eq!(lex("!tag").peek(), Some(LexHint::Token(SyntaxKind::TAG)));
    }

    #[test]
    fn bump_anchor_consumes_name() {
        let mut l = lex("&abc rest");
        let s = l.bump_anchor().unwrap();
        assert_eq!(s, "&abc");
        assert_eq!(l.peek_byte(), Some(b' '));
    }

    #[test]
    fn bump_alias_stops_at_flow_indicator() {
        let mut l = lex("*a,b");
        let s = l.bump_alias().unwrap();
        assert_eq!(s, "*a");
        assert_eq!(l.peek_byte(), Some(b','));
    }

    #[test]
    fn bump_anchor_empty_is_error() {
        let mut l = lex("& ");
        assert_eq!(l.bump_anchor(), Err(LexError::EmptyAnchorName { start: 0 }));
    }

    #[test]
    fn bump_tag_bare() {
        let mut l = lex("! x");
        let s = l.bump_tag().unwrap();
        assert_eq!(s, "!");
    }

    #[test]
    fn bump_tag_secondary_shorthand() {
        let mut l = lex("!!str x");
        let s = l.bump_tag().unwrap();
        assert_eq!(s, "!!str");
    }

    #[test]
    fn bump_tag_named_handle() {
        let mut l = lex("!e!foo x");
        let s = l.bump_tag().unwrap();
        assert_eq!(s, "!e!foo");
    }

    #[test]
    fn bump_tag_local() {
        let mut l = lex("!local x");
        let s = l.bump_tag().unwrap();
        assert_eq!(s, "!local");
    }

    #[test]
    fn bump_tag_verbatim() {
        let mut l = lex("!<tag:example.com,2024:foo> x");
        let s = l.bump_tag().unwrap();
        assert_eq!(s, "!<tag:example.com,2024:foo>");
    }

    #[test]
    fn bump_tag_verbatim_unterminated() {
        let mut l = lex("!<oops\n");
        assert_eq!(
            l.bump_tag(),
            Err(LexError::UnterminatedVerbatimTag { start: 0 })
        );
    }

    #[test]
    fn block_colon_indicator_detection() {
        assert!(lex(": x").is_block_colon_indicator());
        assert!(lex(":\n").is_block_colon_indicator());
        assert!(lex(":\t").is_block_colon_indicator());
        assert!(lex(":").is_block_colon_indicator());
        let l = lex(":x");
        assert!(!l.is_block_colon_indicator());
    }

    #[test]
    fn flow_colon_indicator_detection() {
        assert!(lex(": ").is_flow_colon_indicator());
        assert!(lex(":,").is_flow_colon_indicator());
        assert!(lex(":}").is_flow_colon_indicator());
        assert!(lex(":]").is_flow_colon_indicator());
        assert!(!lex(":x").is_flow_colon_indicator());
    }

    #[test]
    fn single_quoted_simple() {
        let mut l = lex("'hello'");
        let (k, t) = l.bump_quoted().unwrap();
        assert_eq!(k, SyntaxKind::SINGLE_QUOTED_SCALAR);
        assert_eq!(t, "'hello'");
        assert!(l.at_eof());
    }

    #[test]
    fn single_quoted_escape() {
        let mut l = lex("'it''s'");
        let (_, t) = l.bump_quoted().unwrap();
        assert_eq!(t, "'it''s'");
        assert!(l.at_eof());
    }

    #[test]
    fn single_quoted_multiline_ok() {
        let mut l = lex("'oops\nmore'");
        let (k, t) = l.bump_quoted().unwrap();
        assert_eq!(k, SyntaxKind::SINGLE_QUOTED_SCALAR);
        assert_eq!(t, "'oops\nmore'");
    }

    #[test]
    fn single_quoted_unterminated_on_eof() {
        let mut l = lex("'oops");
        assert_eq!(
            l.bump_quoted(),
            Err(LexError::UnterminatedSingleQuoted { start: 0 })
        );
    }

    #[test]
    fn double_quoted_simple() {
        let mut l = lex("\"hello\"");
        let (k, t) = l.bump_quoted().unwrap();
        assert_eq!(k, SyntaxKind::DOUBLE_QUOTED_SCALAR);
        assert_eq!(t, "\"hello\"");
    }

    #[test]
    fn double_quoted_escape_does_not_terminate() {
        let mut l = lex(r#""a\"b""#);
        let (_, t) = l.bump_quoted().unwrap();
        assert_eq!(t, r#""a\"b""#);
    }

    #[test]
    fn double_quoted_various_escapes_preserved() {
        let mut l = lex(r#""a\\b\nc\tq""#);
        let (_, t) = l.bump_quoted().unwrap();
        assert_eq!(t, r#""a\\b\nc\tq""#);
    }

    #[test]
    fn double_quoted_multiline_ok() {
        let mut l = lex("\"oops\nmore\"");
        let (k, t) = l.bump_quoted().unwrap();
        assert_eq!(k, SyntaxKind::DOUBLE_QUOTED_SCALAR);
        assert_eq!(t, "\"oops\nmore\"");
    }

    #[test]
    fn double_quoted_line_continuation_escape() {
        let mut l = lex("\"a\\\n  b\"");
        let (_, t) = l.bump_quoted().unwrap();
        assert_eq!(t, "\"a\\\n  b\"");
    }

    #[test]
    fn double_quoted_unterminated_on_eof() {
        let mut l = lex("\"oops");
        assert_eq!(
            l.bump_quoted(),
            Err(LexError::UnterminatedDoubleQuoted { start: 0 })
        );
    }

    #[test]
    fn read_plain_block_key_stops_at_colon_space() {
        let mut l = lex("key: value");
        let s = l.read_plain_with(PlainStop::BlockKey, None);
        assert_eq!(s, "key");
        assert_eq!(l.pos(), 3);
    }

    #[test]
    fn read_plain_block_key_stops_at_colon_eol() {
        let mut l = lex("key:\n");
        let s = l.read_plain_with(PlainStop::BlockKey, None);
        assert_eq!(s, "key");
        assert_eq!(l.pos(), 3);
    }

    #[test]
    fn read_plain_block_key_stops_at_colon_eof() {
        let mut l = lex("key:");
        let s = l.read_plain_with(PlainStop::BlockKey, None);
        assert_eq!(s, "key");
    }

    #[test]
    fn read_plain_block_value_stops_at_newline() {
        let mut l = lex("hello world\n");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "hello world");
        assert_eq!(l.peek_byte(), Some(b'\n'));
    }

    #[test]
    fn read_plain_block_value_stops_at_eof() {
        let mut l = lex("hello");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "hello");
        assert!(l.at_eof());
    }

    #[test]
    fn read_plain_block_value_stops_at_space_hash_comment() {
        let mut l = lex("hello #comment\n");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "hello");

        assert_eq!(l.peek_byte(), Some(b' '));
    }

    #[test]
    fn read_plain_block_value_allows_hash_inside() {
        let mut l = lex("a#b\n");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "a#b");
    }

    #[test]
    fn read_plain_trailing_spaces_excluded() {
        let mut l = lex("hello   \n");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "hello");
        assert_eq!(l.peek_byte(), Some(b' '));
    }

    #[test]
    fn read_plain_block_value_stops_at_colon_space() {
        let mut l = lex("a: b\n");
        let s = l.read_plain_with(PlainStop::BlockValue, None);
        assert_eq!(s, "a");
        assert_eq!(l.peek_byte(), Some(b':'));
    }

    #[test]
    fn read_plain_flow_value_stops_at_comma() {
        let mut l = lex("x, y");
        let s = l.read_plain_with(PlainStop::FlowValue, None);
        assert_eq!(s, "x");
    }

    #[test]
    fn read_plain_flow_value_stops_at_rbrace() {
        let mut l = lex("x}");
        let s = l.read_plain_with(PlainStop::FlowValue, None);
        assert_eq!(s, "x");
    }

    #[test]
    fn read_plain_flow_value_stops_at_rbracket() {
        let mut l = lex("x]");
        let s = l.read_plain_with(PlainStop::FlowValue, None);
        assert_eq!(s, "x");
    }

    #[test]
    fn read_plain_flow_key_stops_at_colon_flow_indicator() {
        let mut l = lex("k:v");

        let s = l.read_plain_with(PlainStop::FlowKey, None);
        assert_eq!(s, "k:v");

        let mut l = lex("k: v");
        let s = l.read_plain_with(PlainStop::FlowKey, None);
        assert_eq!(s, "k");

        let mut l = lex("k:,");
        let s = l.read_plain_with(PlainStop::FlowKey, None);
        assert_eq!(s, "k");

        let mut l = lex("k:}");
        let s = l.read_plain_with(PlainStop::FlowKey, None);
        assert_eq!(s, "k");
    }

    #[test]
    fn read_plain_empty_at_terminator() {
        let mut l = lex(":");
        let s = l.read_plain_with(PlainStop::BlockKey, None);
        assert_eq!(s, "");
        assert_eq!(l.pos(), 0);
    }

    #[test]
    fn column_tracking() {
        let mut l = lex("a\nbc\ndef");
        assert_eq!(l.column(), 0);
        l.pos = 1;
        assert_eq!(l.column(), 1);
        l.pos = 2;
        assert_eq!(l.column(), 0);
        l.pos = 4;
        assert_eq!(l.column(), 2);
        l.pos = 5;
        assert_eq!(l.column(), 0);
        l.pos = 8;
        assert_eq!(l.column(), 3);
    }
}
