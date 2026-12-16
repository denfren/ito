pub fn decode_string(token: &str) -> Option<String> {
    let inner = token.strip_prefix('"')?.strip_suffix('"')?;
    if !inner.contains('\\') {
        return Some(inner.to_string());
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let hi = hex4(&mut chars)?;
                match hi {
                    0xD800..=0xDBFF => {
                        if chars.next()? != '\\' || chars.next()? != 'u' {
                            return None;
                        }
                        let lo = hex4(&mut chars)?;
                        if !(0xDC00..=0xDFFF).contains(&lo) {
                            return None;
                        }
                        out.push(char::from_u32(
                            0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00),
                        )?);
                    }
                    0xDC00..=0xDFFF => return None,
                    _ => out.push(char::from_u32(hi)?),
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

fn hex4(chars: &mut std::str::Chars<'_>) -> Option<u32> {
    let mut v = 0;
    for _ in 0..4 {
        v = v * 16 + chars.next()?.to_digit(16)?;
    }
    Some(v)
}

pub fn quote_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_basic_and_escapes() {
        assert_eq!(decode_string(r#""abc""#).unwrap(), "abc");
        assert_eq!(decode_string(r#""a\n\t\"\\\/b""#).unwrap(), "a\n\t\"\\/b");
        assert_eq!(decode_string(r#""é""#).unwrap(), "é");
        assert_eq!(decode_string(r#""🎉""#).unwrap(), "🎉");
        assert_eq!(decode_string(r#""""#).unwrap(), "");
    }

    #[test]
    fn decode_lone_surrogates_is_none() {
        assert_eq!(decode_string(r#""\ud800""#), None);
        assert_eq!(decode_string(r#""\udc00""#), None);
        assert_eq!(decode_string(r#""\ud800x""#), None);
        assert_eq!(decode_string(r#""\ud800A""#), None);
    }

    #[test]
    fn quote_round_trips() {
        for s in [
            "",
            "plain",
            "q\"uote",
            "back\\slash",
            "nl\n",
            "tab\t",
            "\u{1}\u{1f}",
            "é🎉/",
            "\u{7f}",
        ] {
            let q = quote_string(s);
            assert_eq!(decode_string(&q).as_deref(), Some(s), "{s:?} -> {q}");
            assert!(crate::parse(&q).is_ok(), "{q}");
        }
    }
}
