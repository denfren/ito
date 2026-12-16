use crate::error::ParseError;
use crate::syntax::SyntaxKind;

#[derive(Debug)]
pub(crate) struct LexError {
    pub error: ParseError,

    pub resume: usize,
}

pub(crate) fn lex(src: &str, pos: usize) -> Result<Option<(SyntaxKind, usize)>, LexError> {
    lex_token(src, pos).map_err(|error| LexError {
        resume: resume_after(src, pos),
        error,
    })
}

pub(crate) fn is_number(s: &str) -> bool {
    matches!(s.as_bytes().first(), Some(b'-' | b'0'..=b'9')) && number(s, 0) == Ok(s.len())
}

fn resume_after(src: &str, pos: usize) -> usize {
    let bytes = src.as_bytes();
    match bytes.get(pos) {
        Some(b'"') => {
            let mut i = pos + 1;
            loop {
                match bytes.get(i) {
                    Some(b'\\') => i += 2,
                    Some(b'"') => return i + 1,
                    Some(b'\n' | b'\r') | None => return i.min(src.len()).max(pos + 1),
                    Some(_) => i += 1,
                }
            }
        }

        Some(b'/') if bytes.get(pos + 1) == Some(&b'*') => src.len(),
        _ => pos + src[pos..].chars().next().map_or(1, char::len_utf8),
    }
}

fn lex_token(src: &str, pos: usize) -> Result<Option<(SyntaxKind, usize)>, ParseError> {
    use SyntaxKind::*;
    let bytes = src.as_bytes();
    let Some(&b) = bytes.get(pos) else {
        return Ok(None);
    };
    let tok = match b {
        b' ' | b'\t' => {
            let mut i = pos;
            while matches!(bytes.get(i), Some(b' ' | b'\t')) {
                i += 1;
            }
            (WHITESPACE, i)
        }
        b'\n' => (NEWLINE, pos + 1),

        b'\r' => (
            NEWLINE,
            if bytes.get(pos + 1) == Some(&b'\n') {
                pos + 2
            } else {
                pos + 1
            },
        ),
        b'{' => (L_BRACE, pos + 1),
        b'}' => (R_BRACE, pos + 1),
        b'[' => (L_BRACKET, pos + 1),
        b']' => (R_BRACKET, pos + 1),
        b',' => (COMMA, pos + 1),
        b':' => (COLON, pos + 1),
        b'"' => (STRING, string(src, pos)?),
        b'-' | b'0'..=b'9' => (NUMBER, number(src, pos)?),
        b't' => (TRUE_KW, literal(src, pos, "true")?),
        b'f' => (FALSE_KW, literal(src, pos, "false")?),
        b'n' => (NULL_KW, literal(src, pos, "null")?),
        b'/' => comment(src, pos)?,
        _ => return Err(unexpected(src, pos)),
    };
    Ok(Some(tok))
}

fn unexpected(src: &str, pos: usize) -> ParseError {
    let c = src[pos..].chars().next().unwrap_or('?');
    ParseError::at(pos, format!("unexpected character {c:?}"))
}

fn comment(src: &str, pos: usize) -> Result<(SyntaxKind, usize), ParseError> {
    let bytes = src.as_bytes();
    match bytes.get(pos + 1) {
        Some(b'/') => {
            let mut i = pos + 2;
            while !matches!(bytes.get(i), None | Some(b'\n' | b'\r')) {
                i += 1;
            }
            Ok((SyntaxKind::LINE_COMMENT, i))
        }
        Some(b'*') => match src[pos + 2..].find("*/") {
            Some(rel) => Ok((SyntaxKind::BLOCK_COMMENT, pos + 2 + rel + 2)),
            None => Err(ParseError::at(pos, "unterminated block comment")),
        },
        _ => Err(unexpected(src, pos)),
    }
}

fn literal(src: &str, pos: usize, word: &str) -> Result<usize, ParseError> {
    let end = pos + word.len();
    if !src[pos..].starts_with(word) {
        return Err(unexpected_word(src, pos));
    }
    if src.as_bytes().get(end).is_some_and(|&b| is_word_byte(b)) {
        return Err(unexpected_word(src, pos));
    }
    Ok(end)
}

fn unexpected_word(src: &str, pos: usize) -> ParseError {
    let end = src[pos..]
        .bytes()
        .position(|b| !is_word_byte(b))
        .map_or(src.len(), |n| pos + n);
    ParseError::at(pos, format!("invalid literal {:?}", &src[pos..end]))
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn number(src: &str, pos: usize) -> Result<usize, ParseError> {
    let bytes = src.as_bytes();
    let bad = |_: usize| ParseError::at(pos, "invalid number");
    let mut i = pos;
    if bytes[i] == b'-' {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
        }
        _ => return Err(bad(i)),
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return Err(bad(i));
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return Err(bad(i));
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b) if is_word_byte(*b) || matches!(b, b'.' | b'+' | b'-')) {
        return Err(bad(i));
    }
    Ok(i)
}

fn string(src: &str, pos: usize) -> Result<usize, ParseError> {
    let bytes = src.as_bytes();
    let mut i = pos + 1;
    loop {
        match bytes.get(i) {
            None => return Err(ParseError::at(pos, "unterminated string")),
            Some(b'"') => return Ok(i + 1),
            Some(b'\\') => match bytes.get(i + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => i += 2,
                Some(b'u') => {
                    let ok = bytes
                        .get(i + 2..i + 6)
                        .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
                    if !ok {
                        return Err(ParseError::at(i, "invalid \\u escape"));
                    }
                    i += 6;
                }
                _ => return Err(ParseError::at(i, "invalid escape sequence")),
            },
            Some(&b) if b < 0x20 => {
                return Err(ParseError::at(
                    i,
                    "control character in string must be escaped",
                ));
            }
            Some(_) => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SyntaxKind::*;

    fn one(s: &str) -> Result<(SyntaxKind, usize), ParseError> {
        lex(s, 0).map(|t| t.unwrap()).map_err(|e| e.error)
    }

    #[test]
    fn is_number_is_whole_string() {
        for ok in ["0", "-0", "1.50", "1e9", "-1.5E+3"] {
            assert!(is_number(ok), "{ok}");
        }
        for bad in [
            "", " 1", "1 ", "01", "1.", "-", "+1", "1,", "\"1\"", "1 // c", "NaN",
        ] {
            assert!(!is_number(bad), "{bad:?}");
        }
    }

    #[test]
    fn resume_skips_the_bad_token() {
        let at = |s: &str| lex(s, 0).unwrap_err().resume;
        assert_eq!(at("\"a\\xb\" , 1"), 6, "past the closing quote");
        assert_eq!(at("\"abc\nx"), 4, "to the end of the line");
        assert_eq!(at("\"abc"), 4, "to the end of input");
        assert_eq!(at("/* open\n..."), 11, "the rest of the input");
        assert_eq!(at("@x"), 1);
        assert_eq!(at("\u{a0}1"), 2, "a whole character");
        assert_eq!(at("01"), 1);
    }

    #[test]
    fn numbers() {
        for ok in [
            "0", "-0", "7", "-12", "1.5", "1e3", "1E+3", "-1.5e-3", "0.0",
        ] {
            assert_eq!(one(ok).unwrap(), (NUMBER, ok.len()), "{ok}");
        }
        for bad in [
            "-", "01", "1.", ".5", "1e", "1e+", "--1", "1-2", "0x1", "1a", "+1",
        ] {
            assert!(one(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn number_stops_at_delimiters() {
        assert_eq!(one("12,").unwrap(), (NUMBER, 2));
        assert_eq!(one("12]").unwrap(), (NUMBER, 2));
        assert_eq!(one("12 ").unwrap(), (NUMBER, 2));
        assert_eq!(one("12\"").unwrap(), (NUMBER, 2));
    }

    #[test]
    fn literals() {
        assert_eq!(one("true").unwrap(), (TRUE_KW, 4));
        assert_eq!(one("false,").unwrap(), (FALSE_KW, 5));
        assert_eq!(one("null}").unwrap(), (NULL_KW, 4));
        for bad in ["tru", "True", "nullx", "truefalse", "nul"] {
            assert!(one(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn strings() {
        assert_eq!(one(r#""a\"b""#).unwrap(), (STRING, 6));
        assert_eq!(one(r#""éé""#).unwrap().0, STRING);
        assert!(one("\"a\nb\"").is_err());
        assert!(one("\"abc").is_err());
        assert!(one(r#""\x""#).is_err());
        assert!(one(r#""\u12""#).is_err());

        assert!(one(r#""\ud800""#).is_ok());
    }

    #[test]
    fn comments() {
        assert_eq!(one("// hi\nx").unwrap(), (LINE_COMMENT, 5));
        assert_eq!(one("// hi").unwrap(), (LINE_COMMENT, 5));
        assert_eq!(one("/* a\n*/x").unwrap(), (BLOCK_COMMENT, 7));
        assert!(one("/* open").is_err());
        assert!(one("/x").is_err());
        assert!(one("/").is_err());
    }

    #[test]
    fn newlines() {
        assert_eq!(one("\r\n").unwrap(), (NEWLINE, 2));
        assert_eq!(one("\r").unwrap(), (NEWLINE, 1));
        assert_eq!(one("\n").unwrap(), (NEWLINE, 1));
    }
}
