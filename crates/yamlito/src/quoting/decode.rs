use crate::ast::Scalar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarStyle {
    Plain,

    SingleQuoted,

    DoubleQuoted,

    Literal,

    Folded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    Empty,

    MalformedQuoted,

    InvalidEscape { at: usize, text: String },

    InvalidHex { at: usize, text: String },

    InvalidCodePoint { at: usize, text: String },

    LoneSurrogate { at: usize, text: String },

    MalformedBlockHeader,

    BlockIndentMismatch,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn shown(text: &str) -> String {
            let mut out = String::new();
            for c in text.chars() {
                if c.is_control() {
                    out.extend(c.escape_default());
                } else {
                    out.push(c);
                }
            }
            out
        }
        match self {
            Self::Empty => f.write_str("scalar has no value token"),
            Self::MalformedQuoted => f.write_str("quoted scalar is missing its quotes"),
            Self::InvalidEscape { text, .. } => write!(
                f,
                "invalid escape sequence {} in double-quoted scalar",
                shown(text)
            ),
            Self::InvalidHex { text, .. } => {
                let digits = match text.as_bytes().get(1) {
                    Some(b'x') => 2,
                    Some(b'u') => 4,
                    _ => 8,
                };
                write!(
                    f,
                    "invalid escape sequence {} in double-quoted scalar: \
                     {} takes {digits} hexadecimal digits",
                    shown(text),
                    text.get(..2).unwrap_or(text),
                )
            }
            Self::InvalidCodePoint { text, .. } => write!(
                f,
                "invalid escape sequence {text} in double-quoted scalar: \
                 the last Unicode character is \\U0010FFFF"
            ),
            Self::LoneSurrogate { text, .. } => write!(
                f,
                "invalid escape sequence {text} in double-quoted scalar: \
                 a surrogate is only valid as a pair, \\uD800-\\uDBFF \
                 followed by \\uDC00-\\uDFFF"
            ),
            Self::MalformedBlockHeader => f.write_str("malformed block scalar header"),
            Self::BlockIndentMismatch => {
                f.write_str("block scalar indentation indicator conflicts with its content")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

pub(crate) fn decode_text(
    raw: &str,
    style: ScalarStyle,
    parent_indent: usize,
) -> Result<String, DecodeError> {
    match style {
        ScalarStyle::Plain => Ok(decode_plain(raw)),
        ScalarStyle::SingleQuoted => decode_single_quoted(raw),
        ScalarStyle::DoubleQuoted => decode_double_quoted(raw),
        ScalarStyle::Literal => decode_block(raw, BlockStyle::Literal, parent_indent),
        ScalarStyle::Folded => decode_block(raw, BlockStyle::Folded, parent_indent),
    }
}

pub fn decoded_text(scalar: &Scalar) -> Result<String, DecodeError> {
    let raw = scalar.text().ok_or(DecodeError::Empty)?;
    let style = scalar.style().ok_or(DecodeError::Empty)?;
    decode_text(&raw, style, scalar.block_parent_indent())
}

pub(crate) trait ScalarText {
    fn decoded_text(&self) -> Result<String, DecodeError>;
}

impl ScalarText for Scalar {
    fn decoded_text(&self) -> Result<String, DecodeError> {
        decoded_text(self)
    }
}

fn decode_plain(raw: &str) -> String {
    fold_lines(split_lines(raw).map(trim_line_spaces))
}

fn decode_single_quoted(raw: &str) -> Result<String, DecodeError> {
    let inner = raw
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or(DecodeError::MalformedQuoted)?;

    let unescaped = inner.replace("''", "\x00");
    let folded = fold_quoted_lines(split_lines(&unescaped).collect());
    Ok(folded.replace('\x00', "'"))
}

fn decode_double_quoted(raw: &str) -> Result<String, DecodeError> {
    let inner = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or(DecodeError::MalformedQuoted)?;

    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let mut i = 0;

    let mut pending_newlines: usize = 0;
    // An escaped line break removes itself but empty lines after it are kept
    // as line feeds, so `pending_newlines == 1` in that case emits nothing.
    let mut escaped_break = false;

    let mut protected_len = 0usize;
    while i < bytes.len() {
        let b = bytes[i];

        if b == b'\n' || b == b'\r' {
            while out.len() > protected_len && matches!(out.as_bytes().last(), Some(b' ' | b'\t')) {
                out.pop();
            }
            pending_newlines += 1;
            i += 1;

            if b == b'\r' && i < bytes.len() && bytes[i] == b'\n' {
                i += 1;
            }

            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
            continue;
        }

        if pending_newlines > 0 {
            if escaped_break {
                for _ in 1..pending_newlines {
                    out.push('\n');
                }
            } else if pending_newlines == 1 {
                out.push(' ');
            } else {
                for _ in 0..(pending_newlines - 1) {
                    out.push('\n');
                }
            }
            pending_newlines = 0;
            escaped_break = false;

            protected_len = out.len();
        }
        if b == b'\\' {
            if i + 1 < bytes.len() && matches!(bytes[i + 1], b'\n' | b'\r') {
                i += 2;

                if bytes[i - 1] == b'\r' && i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                if pending_newlines == 0 {
                    pending_newlines = 1;
                    escaped_break = true;
                }
                continue;
            }

            let (decoded, consumed) = decode_dq_escape(inner, i)?;
            out.push(decoded);
            protected_len = out.len();
            i += consumed;
            continue;
        }

        let ch = inner[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    if pending_newlines > 0 {
        if escaped_break {
            for _ in 1..pending_newlines {
                out.push('\n');
            }
        } else if pending_newlines == 1 {
            out.push(' ');
        } else {
            for _ in 0..(pending_newlines - 1) {
                out.push('\n');
            }
        }
    }
    Ok(out)
}

pub(crate) fn escape_len(text: &str, at: usize) -> Result<usize, DecodeError> {
    decode_dq_escape(text, at).map(|(_, len)| len)
}

fn decode_dq_escape(text: &str, at: usize) -> Result<(char, usize), DecodeError> {
    let bytes = text.as_bytes();
    debug_assert_eq!(bytes[at], b'\\');
    let next = bytes
        .get(at + 1)
        .copied()
        .ok_or(DecodeError::InvalidEscape {
            at,
            text: "\\".into(),
        })?;
    let (decoded, extra) = match next {
        b'0' => ('\0', 0),
        b'a' => ('\x07', 0),
        b'b' => ('\x08', 0),
        b't' | b'\t' => ('\t', 0),
        b'n' => ('\n', 0),
        b'v' => ('\x0B', 0),
        b'f' => ('\x0C', 0),
        b'r' => ('\r', 0),
        b'e' => ('\x1B', 0),
        b' ' => (' ', 0),
        b'"' => ('"', 0),
        b'/' => ('/', 0),
        b'\\' => ('\\', 0),
        b'N' => ('\u{85}', 0),
        b'_' => ('\u{A0}', 0),
        b'L' => ('\u{2028}', 0),
        b'P' => ('\u{2029}', 0),
        b'x' => (scalar_value(text, at, hex_escape(text, at, 2)?)?, 2),
        b'u' => {
            let unit = hex_escape(text, at, 4)?;
            match unit {
                0xD800..=0xDBFF => {
                    let low = (bytes.get(at + 6..at + 8) == Some(b"\\u"))
                        .then(|| hex_escape(text, at + 6, 4).ok())
                        .flatten()
                        .filter(|low| (0xDC00..=0xDFFF).contains(low));
                    let Some(low) = low else {
                        return Err(DecodeError::LoneSurrogate {
                            at,
                            text: text[at..at + 6].to_string(),
                        });
                    };
                    let code = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                    (scalar_value(text, at, code)?, 10)
                }
                _ => (scalar_value(text, at, unit)?, 4),
            }
        }
        b'U' => (scalar_value(text, at, hex_escape(text, at, 8)?)?, 8),
        _ => {
            let escaped = text[at + 1..].chars().next().unwrap_or('\u{FFFD}');
            return Err(DecodeError::InvalidEscape {
                at,
                text: format!("\\{escaped}"),
            });
        }
    };
    Ok((decoded, 2 + extra))
}

fn hex_escape(text: &str, at: usize, digits: usize) -> Result<u32, DecodeError> {
    let start = at + 2;
    text.as_bytes()
        .get(start..start + digits)
        .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        .and_then(|hex| u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok())
        .ok_or_else(|| {
            let written: String = text[start..]
                .chars()
                .take(digits)
                .take_while(|c| !matches!(c, '"' | '\\' | '\n' | '\r'))
                .collect();
            DecodeError::InvalidHex {
                at,
                text: format!("{}{written}", &text[at..start]),
            }
        })
}

fn scalar_value(text: &str, at: usize, code: u32) -> Result<char, DecodeError> {
    char::from_u32(code).ok_or_else(|| {
        let len = if text.as_bytes()[at + 1] == b'U' {
            10
        } else {
            6
        };
        let text = text[at..at + len].to_string();
        if (0xD800..=0xDFFF).contains(&code) {
            DecodeError::LoneSurrogate { at, text }
        } else {
            DecodeError::InvalidCodePoint { at, text }
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockStyle {
    Literal,
    Folded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chomp {
    Strip,
    Clip,
    Keep,
}

fn decode_block(raw: &str, style: BlockStyle, parent_indent: usize) -> Result<String, DecodeError> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !matches!(bytes[0], b'|' | b'>') {
        return Err(DecodeError::MalformedBlockHeader);
    }
    let mut i = 1;
    let mut explicit_indent: Option<usize> = None;
    let mut chomp = Chomp::Clip;
    for _ in 0..2 {
        match bytes.get(i) {
            Some(&d @ b'1'..=b'9') if explicit_indent.is_none() => {
                explicit_indent = Some((d - b'0') as usize);
                i += 1;
            }
            Some(b'+') if chomp == Chomp::Clip => {
                chomp = Chomp::Keep;
                i += 1;
            }
            Some(b'-') if chomp == Chomp::Clip => {
                chomp = Chomp::Strip;
                i += 1;
            }
            _ => break,
        }
    }

    while let Some(&b) = bytes.get(i) {
        if b == b'\n' || b == b'\r' {
            break;
        }
        i += 1;
    }

    let body_start = match bytes.get(i) {
        Some(b'\r') if bytes.get(i + 1) == Some(&b'\n') => i + 2,
        Some(b'\n' | b'\r') => i + 1,
        None => return Ok(String::new()),
        _ => unreachable!(),
    };
    let body = &raw[body_start..];
    if body.is_empty() {
        return Ok(apply_chomp(String::new(), chomp));
    }

    let mut lines: Vec<&str> = split_lines(body).collect();

    if body.ends_with('\n') {
        lines.pop();
    }

    let base_indent = match explicit_indent {
        Some(n) => parent_indent + n,
        None => detect_indent(&lines),
    };

    let stripped: Vec<String> = lines
        .iter()
        .map(|&line| {
            let strip = line
                .bytes()
                .take(base_indent)
                .take_while(|&b| b == b' ')
                .count();
            line[strip..].to_string()
        })
        .collect();

    let joined = match style {
        BlockStyle::Literal => join_literal(&stripped),
        BlockStyle::Folded => join_folded(&stripped),
    };
    Ok(apply_chomp(joined, chomp))
}

fn detect_indent(lines: &[&str]) -> usize {
    for line in lines {
        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        if leading_spaces < line.len() {
            return leading_spaces;
        }
    }

    lines
        .iter()
        .map(|line| line.bytes().take_while(|&b| b == b' ').count())
        .max()
        .unwrap_or(0)
}

fn join_literal(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn join_folded(lines: &[String]) -> String {
    let is_more_indented = |s: &str| s.starts_with(' ') || s.starts_with('\t');

    let mut out = String::new();
    let mut i = 0;

    while i < lines.len() && lines[i].is_empty() {
        out.push('\n');
        i += 1;
    }
    if i == lines.len() {
        return out;
    }
    out.push_str(&lines[i]);
    i += 1;
    while i < lines.len() {
        let run_start = i;
        while i < lines.len() && lines[i].is_empty() {
            i += 1;
        }
        let blanks = i - run_start;
        if i == lines.len() {
            for _ in 0..blanks {
                out.push('\n');
            }
            break;
        }
        let cur = &lines[i];
        let prev_content = &lines[run_start - 1];
        let prev_more = is_more_indented(prev_content);
        let cur_more = is_more_indented(cur);
        if blanks == 0 {
            if prev_more || cur_more {
                out.push('\n');
            } else {
                out.push(' ');
            }
        } else {
            let count = if prev_more || cur_more {
                blanks + 1
            } else {
                blanks
            };
            for _ in 0..count {
                out.push('\n');
            }
        }
        out.push_str(cur);
        i += 1;
    }

    out.push('\n');
    out
}

fn apply_chomp(mut s: String, chomp: Chomp) -> String {
    match chomp {
        Chomp::Keep => s,
        Chomp::Strip => {
            while s.ends_with('\n') {
                s.pop();
            }
            s
        }
        Chomp::Clip => {
            let had = s.ends_with('\n');
            while s.ends_with('\n') {
                s.pop();
            }
            if had && !s.is_empty() {
                s.push('\n');
            }
            s
        }
    }
}

fn trim_line_spaces(line: &str) -> &str {
    line.trim_matches(|c: char| c == ' ' || c == '\t')
}

fn fold_quoted_lines(lines: Vec<&str>) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let last = lines.len() - 1;
    let mut out = String::new();
    let mut pending_breaks = 0usize;
    for (i, &line) in lines.iter().enumerate() {
        let line = if i == 0 {
            line
        } else {
            line.trim_start_matches([' ', '\t'])
        };
        let line = if i == last {
            line
        } else {
            line.trim_end_matches([' ', '\t'])
        };

        if i > 0 {
            pending_breaks += 1;
        }
        if !line.is_empty() {
            flush_flow_breaks(&mut out, pending_breaks);
            pending_breaks = 0;
            out.push_str(line);
        }
    }

    flush_flow_breaks(&mut out, pending_breaks);
    out
}

fn flush_flow_breaks(out: &mut String, n: usize) {
    match n {
        0 => {}
        1 => out.push(' '),
        _ => {
            for _ in 0..(n - 1) {
                out.push('\n');
            }
        }
    }
}

fn split_lines(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
}

fn fold_lines<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let lines: Vec<&str> = lines.collect();
    if lines.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(lines.iter().map(|l| l.len()).sum::<usize>() + lines.len());
    let mut i = 0;

    while i < lines.len() && lines[i].is_empty() {
        i += 1;
    }
    if i == lines.len() {
        return String::new();
    }
    out.push_str(lines[i]);
    i += 1;
    while i < lines.len() {
        let mut blanks = 0;
        while i < lines.len() && lines[i].is_empty() {
            blanks += 1;
            i += 1;
        }
        if i == lines.len() {
            break;
        }
        if blanks == 0 {
            out.push(' ');
        } else {
            for _ in 0..blanks {
                out.push('\n');
            }
        }
        out.push_str(lines[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {

    use super::{DecodeError, ScalarText, decode_double_quoted};
    use crate::ast::{AstNode, Node, Scalar, Stream};

    fn first_scalar(src: &'static str) -> Scalar {
        let tree = crate::parse(src).expect("parse");
        let stream = Stream::cast(tree.root().clone()).expect("stream");
        let doc = stream.documents().next().expect("doc");
        let root = doc.root_node().expect("root");
        fn find(node: Node) -> Option<Scalar> {
            match node {
                Node::Scalar(s) => Some(s),
                Node::BlockMapping(m) => m.entries().next().and_then(|e| e.value()).and_then(find),
                Node::BlockSequence(s) => s.entries().next().and_then(|e| e.value()).and_then(find),
                Node::FlowMapping(m) => m.entries().next().and_then(|e| e.value()).and_then(find),
                Node::FlowSequence(s) => s.entries().next().and_then(|e| e.value()).and_then(find),
                _ => None,
            }
        }
        find(root).expect("scalar")
    }

    #[test]
    fn plain_simple() {
        assert_eq!(first_scalar("hello\n").decoded_text().unwrap(), "hello");
    }

    #[test]
    fn plain_with_internal_spaces() {
        assert_eq!(
            first_scalar("hello world\n").decoded_text().unwrap(),
            "hello world"
        );
    }

    #[test]
    fn plain_in_mapping_value() {
        assert_eq!(first_scalar("k: v\n").decoded_text().unwrap(), "v");
    }

    #[test]
    fn plain_multiline_folds_newline_to_space() {
        assert_eq!(
            first_scalar("k: line one\n  line two\n")
                .decoded_text()
                .unwrap(),
            "line one line two"
        );
    }

    #[test]
    fn plain_multiline_three_lines() {
        assert_eq!(
            first_scalar("k: a\n  b\n  c\n").decoded_text().unwrap(),
            "a b c"
        );
    }

    #[test]
    fn plain_multiline_blank_line_is_newline() {
        assert_eq!(
            first_scalar("k: a\n\n  b\n").decoded_text().unwrap(),
            "a\nb"
        );
    }

    #[test]
    fn plain_multiline_two_blank_lines_is_two_newlines() {
        assert_eq!(
            first_scalar("k: a\n\n\n  b\n").decoded_text().unwrap(),
            "a\n\nb"
        );
    }

    #[test]
    fn single_quoted_simple() {
        assert_eq!(first_scalar("'hello'\n").decoded_text().unwrap(), "hello");
    }

    #[test]
    fn single_quoted_with_escape() {
        assert_eq!(first_scalar("'it''s'\n").decoded_text().unwrap(), "it's");
    }

    #[test]
    fn single_quoted_empty() {
        assert_eq!(first_scalar("''\n").decoded_text().unwrap(), "");
    }

    #[test]
    fn single_quoted_multiline_folds() {
        assert_eq!(
            first_scalar("k: 'line one\n  line two'\n")
                .decoded_text()
                .unwrap(),
            "line one line two"
        );
    }

    #[test]
    fn single_quoted_multiline_blank_is_newline() {
        assert_eq!(
            first_scalar("k: 'a\n\n  b'\n").decoded_text().unwrap(),
            "a\nb"
        );
    }

    #[test]
    fn single_quoted_escape_across_lines() {
        assert_eq!(
            first_scalar("k: 'it''s\n  great'\n")
                .decoded_text()
                .unwrap(),
            "it's great"
        );
    }

    #[test]
    fn double_quoted_simple() {
        assert_eq!(first_scalar("\"hello\"\n").decoded_text().unwrap(), "hello");
    }

    #[test]
    fn double_quoted_empty() {
        assert_eq!(first_scalar("\"\"\n").decoded_text().unwrap(), "");
    }

    #[test]
    fn double_quoted_escape_newline() {
        assert_eq!(first_scalar("\"a\\nb\"\n").decoded_text().unwrap(), "a\nb");
    }

    #[test]
    fn double_quoted_escape_tab() {
        assert_eq!(first_scalar("\"a\\tb\"\n").decoded_text().unwrap(), "a\tb");
    }

    #[test]
    fn double_quoted_escape_backslash() {
        assert_eq!(first_scalar("\"a\\\\b\"\n").decoded_text().unwrap(), "a\\b");
    }

    #[test]
    fn double_quoted_escape_quote() {
        assert_eq!(first_scalar("\"a\\\"b\"\n").decoded_text().unwrap(), "a\"b");
    }

    #[test]
    fn double_quoted_hex_escape() {
        assert_eq!(first_scalar("\"A\\x41\"\n").decoded_text().unwrap(), "AA");
    }

    #[test]
    fn double_quoted_unicode_4hex() {
        assert_eq!(first_scalar("\"\\u00e9\"\n").decoded_text().unwrap(), "é");
    }

    #[test]
    fn double_quoted_unicode_8hex() {
        assert_eq!(
            first_scalar("\"\\U0001F600\"\n").decoded_text().unwrap(),
            "😀"
        );
    }

    #[test]
    fn double_quoted_null_escape() {
        assert_eq!(first_scalar("\"a\\0b\"\n").decoded_text().unwrap(), "a\0b");
    }

    #[test]
    fn double_quoted_line_continuation_backslash_newline() {
        assert_eq!(first_scalar("\"a\\\n  b\"\n").decoded_text().unwrap(), "ab");
    }

    #[test]
    fn double_quoted_escaped_line_break_keeps_following_empty_line() {
        assert_eq!(
            first_scalar("\"a\\\n\n b\"\n").decoded_text().unwrap(),
            "a\nb"
        );
        assert_eq!(
            first_scalar("\"a\\\n\n\n b\"\n").decoded_text().unwrap(),
            "a\n\nb"
        );
    }

    #[test]
    fn double_quoted_escaped_line_break_skips_tab_like_space() {
        // Document level, flow context, and after space indentation.
        for src in [
            "\"a\\\n\tb\"\n",
            "\"a\\\n \tb\"\n",
            "k: \"a\\\n \tb\"\n",
            "{\"k\": \"a\\\n\tb\"}\n",
            "[\"a\\\n\tb\"]\n",
        ] {
            assert_eq!(
                first_scalar(src).decoded_text().unwrap(),
                "ab",
                "source: {src:?}"
            );
        }
    }

    #[test]
    fn double_quoted_multiline_folds() {
        assert_eq!(
            first_scalar("k: \"line one\n  line two\"\n")
                .decoded_text()
                .unwrap(),
            "line one line two"
        );
    }

    #[test]
    fn double_quoted_multiline_blank_is_newline() {
        assert_eq!(
            first_scalar("k: \"a\n\n  b\"\n").decoded_text().unwrap(),
            "a\nb"
        );
    }

    #[test]
    fn double_quoted_invalid_escape_is_error() {
        let err = crate::parse("\"a\\qb\"\n").unwrap_err();
        assert_eq!(usize::from(err.offset), 2);
        assert_eq!(
            err.message,
            "invalid escape sequence \\q in double-quoted scalar"
        );

        assert_eq!(
            decode_double_quoted("\"a\\qb\""),
            Err(DecodeError::InvalidEscape {
                at: 1,
                text: "\\q".into()
            })
        );
    }

    #[test]
    fn escape_errors_say_what_is_wrong() {
        let message = |raw: &str| decode_double_quoted(raw).unwrap_err().to_string();
        assert_eq!(
            message("\"\\x4\""),
            "invalid escape sequence \\x4 in double-quoted scalar: \
             \\x takes 2 hexadecimal digits"
        );
        assert_eq!(
            message("\"\\u+123\""),
            "invalid escape sequence \\u+123 in double-quoted scalar: \
             \\u takes 4 hexadecimal digits"
        );
        assert_eq!(
            message("\"\\U00110000\""),
            "invalid escape sequence \\U00110000 in double-quoted scalar: \
             the last Unicode character is \\U0010FFFF"
        );
        assert_eq!(
            message("\"\\ud83d\""),
            "invalid escape sequence \\ud83d in double-quoted scalar: \
             a surrogate is only valid as a pair, \\uD800-\\uDBFF followed by \\uDC00-\\uDFFF"
        );
        assert_eq!(
            message("\"\\\u{1}\""),
            "invalid escape sequence \\\\u{1} in double-quoted scalar"
        );
    }

    #[test]
    fn double_quoted_surrogate_pair() {
        assert_eq!(decode_double_quoted("\"\\ud83d\\ude00\""), Ok("😀".into()));
        assert_eq!(
            decode_double_quoted("\"\\uD834\\uDD1E!\""),
            Ok("\u{1D11E}!".into())
        );
    }

    #[test]
    fn double_quoted_slash_escape() {
        assert_eq!(first_scalar("\"a\\/b\"\n").decoded_text().unwrap(), "a/b");
    }

    #[test]
    fn double_quoted_space_escape() {
        assert_eq!(first_scalar("\"a\\ b\"\n").decoded_text().unwrap(), "a b");
    }

    #[test]
    fn literal_single_line_clip() {
        assert_eq!(
            first_scalar("k: |\n  hello\n").decoded_text().unwrap(),
            "hello\n"
        );
    }

    #[test]
    fn literal_two_lines_clip() {
        assert_eq!(
            first_scalar("k: |\n  hello\n  world\n")
                .decoded_text()
                .unwrap(),
            "hello\nworld\n"
        );
    }

    #[test]
    fn literal_strip() {
        assert_eq!(
            first_scalar("k: |-\n  hello\n").decoded_text().unwrap(),
            "hello"
        );
    }

    #[test]
    fn literal_keep() {
        assert_eq!(
            first_scalar("k: |+\n  hello\n\n").decoded_text().unwrap(),
            "hello\n\n"
        );
    }

    #[test]
    fn literal_preserves_blank_lines_inside() {
        assert_eq!(
            first_scalar("k: |\n  a\n\n  b\n").decoded_text().unwrap(),
            "a\n\nb\n"
        );
    }

    #[test]
    fn literal_explicit_indent_indicator() {
        assert_eq!(
            first_scalar("k: |2\n  hello\n").decoded_text().unwrap(),
            "hello\n"
        );
    }

    #[test]
    fn literal_empty_body() {
        assert_eq!(first_scalar("k: |\n").decoded_text().unwrap(), "");
    }

    #[test]
    fn literal_more_indented_lines_preserve_extra_indent() {
        assert_eq!(
            first_scalar("k: |\n  a\n    extra\n  b\n")
                .decoded_text()
                .unwrap(),
            "a\n  extra\nb\n"
        );
    }

    #[test]
    fn folded_single_line_clip() {
        assert_eq!(
            first_scalar("k: >\n  hello\n").decoded_text().unwrap(),
            "hello\n"
        );
    }

    #[test]
    fn folded_two_lines_fold_to_space() {
        assert_eq!(
            first_scalar("k: >\n  hello\n  world\n")
                .decoded_text()
                .unwrap(),
            "hello world\n"
        );
    }

    #[test]
    fn folded_blank_line_becomes_newline() {
        assert_eq!(
            first_scalar("k: >\n  a\n\n  b\n").decoded_text().unwrap(),
            "a\nb\n"
        );
    }

    #[test]
    fn folded_more_indented_line_keeps_newlines() {
        assert_eq!(
            first_scalar("k: >\n  a\n    indent\n  b\n")
                .decoded_text()
                .unwrap(),
            "a\n  indent\nb\n"
        );
    }

    #[test]
    fn folded_strip() {
        assert_eq!(
            first_scalar("k: >-\n  a\n  b\n").decoded_text().unwrap(),
            "a b"
        );
    }

    #[test]
    fn plain_crlf_no_carriage_return() {
        assert_eq!(
            first_scalar("k: a\r\n  b\r\n").decoded_text().unwrap(),
            "a b"
        );
    }

    #[test]
    fn single_quoted_crlf_no_carriage_return() {
        assert_eq!(
            first_scalar("k: 'a\r\n  b'\r\n").decoded_text().unwrap(),
            "a b"
        );
    }

    #[test]
    fn double_quoted_crlf_no_carriage_return() {
        assert_eq!(
            first_scalar("k: \"a\r\n  b\"\r\n").decoded_text().unwrap(),
            "a b"
        );
    }

    #[test]
    fn literal_crlf_no_carriage_return() {
        assert_eq!(
            first_scalar("k: |\r\n  a\r\n  b\r\n")
                .decoded_text()
                .unwrap(),
            "a\nb\n"
        );
    }

    #[test]
    fn folded_crlf_no_carriage_return() {
        assert_eq!(
            first_scalar("k: >\r\n  a\r\n  b\r\n")
                .decoded_text()
                .unwrap(),
            "a b\n"
        );
    }

    #[test]
    fn indentation_indicator_in_a_mapping_that_starts_with_an_empty_key() {
        assert_eq!(
            first_scalar("k:\n  : |1\n    x\n").decoded_text().unwrap(),
            first_scalar("k:\n  a: |1\n    x\n").decoded_text().unwrap(),
        );
        assert_eq!(
            first_scalar("k:\n  : |1\n    x\n").decoded_text().unwrap(),
            " x\n"
        );
        assert_eq!(
            first_scalar("- : |1\n    x\n").decoded_text().unwrap(),
            " x\n"
        );
        assert_eq!(
            first_scalar("- - : >2\n        x\n")
                .decoded_text()
                .unwrap(),
            "  x\n"
        );
    }

    #[test]
    fn double_quoted_escaped_carriage_return_preserved() {
        assert_eq!(first_scalar("\"a\\rb\"\n").decoded_text().unwrap(), "a\rb");
    }
}
