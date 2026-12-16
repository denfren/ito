use crate::error::ParseError;
use crate::scalar::{self, decode_string, is_bare_key_byte, is_forbidden_control};
use crate::syntax::SyntaxKind::{self, *};

type Res<T> = Result<T, ParseError>;

pub(crate) fn ws_end(src: &str, mut pos: usize) -> usize {
    let b = src.as_bytes();
    while pos < b.len() && (b[pos] == b' ' || b[pos] == b'\t') {
        pos += 1;
    }
    pos
}

pub(crate) fn newline_len(src: &str, pos: usize) -> Option<usize> {
    let b = src.as_bytes();
    match b.get(pos) {
        Some(b'\n') => Some(1),
        Some(b'\r') if b.get(pos + 1) == Some(&b'\n') => Some(2),
        _ => None,
    }
}

pub(crate) fn comment_end(src: &str, pos: usize) -> Res<usize> {
    let mut end = pos;
    for (i, c) in src[pos..].char_indices() {
        if c == '\n' {
            break;
        }
        if c == '\r' {
            if src.as_bytes().get(pos + i + 1) == Some(&b'\n') {
                break;
            }
            return Err(ParseError::new(pos + i, "bare carriage return in comment"));
        }
        if is_forbidden_control(c) {
            return Err(ParseError::new(
                pos + i,
                format!("control character {c:?} in comment"),
            ));
        }
        end = pos + i + c.len_utf8();
    }
    Ok(end)
}

pub(crate) fn key_part(src: &str, pos: usize) -> Res<(SyntaxKind, usize)> {
    let b = src.as_bytes();
    match b.get(pos) {
        Some(b'"') | Some(b'\'') => {
            let q = b[pos];
            if b[pos..].starts_with(&[q, q, q]) {
                return Err(ParseError::new(pos, "multi-line strings cannot be keys"));
            }
            single_line_string(src, pos)
        }
        Some(&c) if is_bare_key_byte(c) => {
            let mut end = pos;
            while end < b.len() && is_bare_key_byte(b[end]) {
                end += 1;
            }
            Ok((BARE_KEY, end))
        }
        _ => Err(ParseError::new(pos, "expected a key")),
    }
}

fn single_line_string(src: &str, pos: usize) -> Res<(SyntaxKind, usize)> {
    let b = src.as_bytes();
    let q = b[pos];
    let mut i = pos + 1;
    while i < b.len() {
        match b[i] {
            c if c == q => {
                let kind = if q == b'"' {
                    BASIC_STRING
                } else {
                    LITERAL_STRING
                };
                return validate(src, kind, pos, i + 1);
            }
            b'\\' if q == b'"' => i += 2,
            b'\n' => break,
            b'\r' if b.get(i + 1) == Some(&b'\n') => break,
            _ => i += 1,
        }
    }
    Err(ParseError::new(pos, "unterminated string"))
}

fn multi_line_string(src: &str, pos: usize) -> Res<(SyntaxKind, usize)> {
    let b = src.as_bytes();
    let q = b[pos];
    let mut i = pos + 3;
    while i < b.len() {
        match b[i] {
            c if c == q => {
                let n = b[i..].iter().take_while(|&&x| x == q).count();
                if n >= 3 {
                    if n > 5 {
                        return Err(ParseError::new(i, "too many quotes in a multi-line string"));
                    }
                    let kind = if q == b'"' {
                        ML_BASIC_STRING
                    } else {
                        ML_LITERAL_STRING
                    };
                    return validate(src, kind, pos, i + n);
                }
                i += n;
            }
            b'\\' if q == b'"' => i += 2,
            _ => i += 1,
        }
    }
    Err(ParseError::new(pos, "unterminated multi-line string"))
}

fn validate(src: &str, kind: SyntaxKind, start: usize, end: usize) -> Res<(SyntaxKind, usize)> {
    let end = end.min(src.len());
    match decode_string(kind, &src[start..end]) {
        Ok(_) => Ok((kind, end)),
        Err((off, msg)) => Err(ParseError::new(start + off, msg)),
    }
}

fn is_scalar_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'.' | b':')
}

pub(crate) fn value_token(src: &str, pos: usize) -> Res<(SyntaxKind, usize)> {
    let b = src.as_bytes();
    match b.get(pos) {
        Some(b'"') | Some(b'\'') => {
            let q = b[pos];
            if b[pos..].starts_with(&[q, q, q]) {
                multi_line_string(src, pos)
            } else {
                single_line_string(src, pos)
            }
        }
        Some(&c) if is_scalar_byte(c) => {
            let mut end = pos;
            while end < b.len() && is_scalar_byte(b[end]) {
                end += 1;
            }

            let text = &src[pos..end];
            if text.len() == 10
                && text.as_bytes()[4] == b'-'
                && b.get(end) == Some(&b' ')
                && b.get(end + 1).is_some_and(u8::is_ascii_digit)
            {
                let mut e2 = end + 1;
                while e2 < b.len() && is_scalar_byte(b[e2]) {
                    e2 += 1;
                }
                if crate::datetime::parse_datetime(&src[pos..e2]).is_ok() {
                    return Ok((DATETIME, e2));
                }
            }
            match scalar::classify(text) {
                Ok(kind) => Ok((kind, end)),
                Err(msg) => Err(ParseError::new(pos, msg)),
            }
        }
        _ => Err(ParseError::new(pos, "expected a value")),
    }
}
