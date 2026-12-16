use crate::datetime::parse_datetime;
use crate::syntax::SyntaxKind;

pub(crate) type ScalarError = (usize, String);

fn err<T>(at: usize, msg: impl Into<String>) -> Result<T, ScalarError> {
    Err((at, msg.into()))
}

pub(crate) fn is_forbidden_control(c: char) -> bool {
    (c < ' ' && c != '\t') || c == '\x7f'
}

pub(crate) fn decode_string(kind: SyntaxKind, text: &str) -> Result<String, ScalarError> {
    match kind {
        SyntaxKind::BASIC_STRING => decode_basic(&text[1..text.len() - 1], 1, false),
        SyntaxKind::ML_BASIC_STRING => {
            let (body, off) = strip_first_newline(&text[3..text.len() - 3], 3);
            decode_basic(body, off, true)
        }
        SyntaxKind::LITERAL_STRING => decode_literal(&text[1..text.len() - 1], 1, false),
        SyntaxKind::ML_LITERAL_STRING => {
            let (body, off) = strip_first_newline(&text[3..text.len() - 3], 3);
            decode_literal(body, off, true)
        }
        _ => err(0, "not a string"),
    }
}

fn strip_first_newline(body: &str, off: usize) -> (&str, usize) {
    if let Some(r) = body.strip_prefix("\r\n") {
        (r, off + 2)
    } else if let Some(r) = body.strip_prefix('\n') {
        (r, off + 1)
    } else {
        (body, off)
    }
}

fn decode_literal(body: &str, base: usize, multiline: bool) -> Result<String, ScalarError> {
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\r' && multiline && matches!(chars.peek(), Some((_, '\n'))) {
            continue;
        }
        if c == '\n' && multiline {
            continue;
        }
        if is_forbidden_control(c) || c == '\r' {
            return err(base + i, format!("control character {:?} in string", c));
        }
    }
    Ok(body.to_string())
}

fn decode_basic(body: &str, base: usize, multiline: bool) -> Result<String, ScalarError> {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let Some((_, e)) = chars.next() else {
                    return err(base + i, "dangling backslash");
                };
                match e {
                    'b' => out.push('\u{8}'),
                    't' => out.push('\t'),
                    'n' => out.push('\n'),
                    'f' => out.push('\u{c}'),
                    'r' => out.push('\r'),
                    'e' => out.push('\u{1b}'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'x' | 'u' | 'U' => {
                        let n = match e {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let mut v: u32 = 0;
                        for _ in 0..n {
                            let d = chars.next().and_then(|(_, h)| h.to_digit(16));
                            let Some(d) = d else {
                                return err(base + i, format!("\\{e} needs {n} hex digits"));
                            };
                            v = v.wrapping_mul(16).wrapping_add(d);
                        }

                        match char::from_u32(v) {
                            Some(ch) => out.push(ch),
                            None => {
                                return err(
                                    base + i,
                                    format!("U+{v:X} is not a Unicode scalar value"),
                                );
                            }
                        }
                    }
                    ' ' | '\t' | '\n' | '\r' if multiline => {
                        let mut seen_newline = e == '\n';
                        if e == '\r' {
                            if matches!(chars.peek(), Some((_, '\n'))) {
                                chars.next();
                                seen_newline = true;
                            } else {
                                return err(base + i, "bare carriage return");
                            }
                        }
                        while let Some(&(_, w)) = chars.peek() {
                            match w {
                                ' ' | '\t' => {
                                    chars.next();
                                }
                                '\n' => {
                                    seen_newline = true;
                                    chars.next();
                                }
                                '\r' => {
                                    chars.next();
                                    if matches!(chars.peek(), Some((_, '\n'))) {
                                        chars.next();
                                        seen_newline = true;
                                    } else {
                                        return err(base + i, "bare carriage return");
                                    }
                                }
                                _ => break,
                            }
                        }
                        if !seen_newline {
                            return err(base + i, "backslash must be followed by a newline");
                        }
                    }
                    other => return err(base + i, format!("invalid escape \\{other}")),
                }
            }
            '\r' if multiline && matches!(chars.peek(), Some((_, '\n'))) => out.push('\r'),
            '\n' if multiline => out.push('\n'),
            c if is_forbidden_control(c) || c == '\r' => {
                return err(base + i, format!("control character {:?} in string", c));
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

pub(crate) fn quote_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if is_forbidden_control(c) => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn is_bare_key(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_bare_key_byte)
}

pub(crate) fn is_bare_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

pub(crate) fn format_key(s: &str) -> String {
    if is_bare_key(s) {
        s.to_string()
    } else {
        quote_basic(s)
    }
}

fn digits(s: &str, radix: u32) -> Option<String> {
    if s.is_empty() || s.starts_with('_') || s.ends_with('_') || s.contains("__") {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '_' {
            continue;
        }
        c.to_digit(radix)?;
        out.push(c);
    }
    Some(out)
}

pub(crate) fn parse_integer(t: &str) -> Result<i64, &'static str> {
    for (p, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = t.strip_prefix(p) {
            let d = digits(rest, radix).ok_or("invalid digits in integer")?;
            let v = u64::from_str_radix(&d, radix).map_err(|_| "integer out of range")?;
            return i64::try_from(v).map_err(|_| "integer out of range");
        }
    }
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'+') => (false, &t[1..]),
        Some(b'-') => (true, &t[1..]),
        _ => (false, t),
    };
    let d = digits(rest, 10).ok_or("invalid integer")?;
    if d.len() > 1 && d.starts_with('0') {
        return Err("leading zeros are not allowed");
    }
    let s = if neg { format!("-{d}") } else { d };
    s.parse::<i64>().map_err(|_| "integer out of range")
}

pub(crate) fn parse_float(t: &str) -> Result<f64, &'static str> {
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'+') => (false, &t[1..]),
        Some(b'-') => (true, &t[1..]),
        _ => (false, t),
    };
    if rest == "inf" {
        return Ok(if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if rest == "nan" {
        return Ok(if neg { -f64::NAN } else { f64::NAN });
    }
    let (mant, exp) = match rest.find(['e', 'E']) {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let (int, frac) = match mant.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mant, None),
    };
    let int_d = digits(int, 10).ok_or("invalid float")?;
    if int_d.len() > 1 && int_d.starts_with('0') {
        return Err("leading zeros are not allowed");
    }
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    s.push_str(&int_d);
    if let Some(f) = frac {
        s.push('.');
        s.push_str(&digits(f, 10).ok_or("invalid fraction")?);
    }
    if let Some(e) = exp {
        let (sign, ed) = match e.as_bytes().first() {
            Some(b'+') => ("+", &e[1..]),
            Some(b'-') => ("-", &e[1..]),
            _ => ("", e),
        };
        s.push('e');
        s.push_str(sign);
        s.push_str(&digits(ed, 10).ok_or("invalid exponent")?);
    }
    if frac.is_none() && exp.is_none() {
        return Err("a float needs a fraction or an exponent");
    }
    let mantissa_nonzero = s
        .split(['e', 'E'])
        .next()
        .is_some_and(|m| m.bytes().any(|b| matches!(b, b'1'..=b'9')));
    match s.parse::<f64>() {
        Ok(v) if v.is_infinite() => Err("float out of range"),
        Ok(v) if v == 0.0 && mantissa_nonzero => Err("float too small"),
        Ok(v) => Ok(v),
        Err(_) => Err("invalid float"),
    }
}

pub(crate) fn classify(t: &str) -> Result<SyntaxKind, String> {
    if t == "true" || t == "false" {
        return Ok(SyntaxKind::BOOL);
    }
    let b = t.as_bytes();
    let first = b.first().copied().unwrap_or(b' ');
    if !(first.is_ascii_digit() || matches!(first, b'+' | b'-' | b'i' | b'n')) {
        return Err(format!("invalid value {t:?}"));
    }
    let datetime_like = (b.len() >= 5 && b[2] == b':')
        || (b.len() >= 8 && b[4] == b'-' && b[..4].iter().all(u8::is_ascii_digit));
    if datetime_like {
        return parse_datetime(t)
            .map(|_| SyntaxKind::DATETIME)
            .map_err(|e| format!("{e} in {t:?}"));
    }
    let floaty = t.contains(['.', 'e', 'E']) && !t.starts_with("0x")
        || t.ends_with("inf")
        || t.ends_with("nan");
    if floaty {
        return parse_float(t)
            .map(|_| SyntaxKind::FLOAT)
            .map_err(|e| format!("{e} in {t:?}"));
    }
    parse_integer(t)
        .map(|_| SyntaxKind::INTEGER)
        .map_err(|e| format!("{e} in {t:?}"))
}

pub(crate) fn decode_key_part(token: &crate::syntax::SyntaxToken) -> String {
    match decode_key_text(token.kind(), token.text()) {
        Ok(k) => k,
        Err(_) => {
            debug_assert!(
                false,
                "a key token of a tree does not decode: {:?}",
                token.text()
            );
            token.text().to_string()
        }
    }
}

pub(crate) fn decode_key_text(kind: SyntaxKind, text: &str) -> Result<String, ScalarError> {
    match kind {
        SyntaxKind::BARE_KEY => Ok(text.to_string()),
        k => decode_string(k, text),
    }
}

pub(crate) fn key_path(key: &crate::ast::Key) -> Vec<String> {
    key.parts().map(|t| decode_key_part(&t)).collect()
}
