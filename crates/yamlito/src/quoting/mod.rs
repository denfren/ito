mod decode;

pub use decode::{DecodeError, ScalarStyle, decoded_text};
pub(crate) use decode::{ScalarText, escape_len};

use crate::schema::{Plain, infer_plain, out_of_range_number};

fn needs_escape(c: char) -> bool {
    matches!(
        c as u32,
        0x00..=0x1F | 0x7F..=0x9F | 0x2028 | 0x2029 | 0xFEFF | 0xFFFE | 0xFFFF
    )
}

fn starts_with_document_marker(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("---").or_else(|| s.strip_prefix("...")) else {
        return false;
    };
    matches!(
        rest.as_bytes().first(),
        None | Some(b' ' | b'\t' | b'\n' | b'\r')
    )
}

pub fn is_yaml_1_1_hazard(s: &str) -> bool {
    if matches!(s, "" | "~" | "<<" | "=") {
        return true;
    }
    if s.len() <= 5 {
        let lower = s.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "y" | "n" | "yes" | "no" | "on" | "off" | "true" | "false" | "null"
        ) {
            return true;
        }
    }
    is_yaml_1_1_number(s) || is_yaml_1_1_timestamp(s)
}

pub fn as_yaml_1_1_bool(s: &str) -> Option<bool> {
    match s {
        "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Some(true),
        "no" | "No" | "NO" | "off" | "Off" | "OFF" => Some(false),
        _ => None,
    }
}

pub fn is_yaml_1_1_octal(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'0' {
        return false;
    }
    bytes[1..].iter().all(|b| matches!(b, b'0'..=b'7'))
}

pub fn is_yaml_1_1_sexagesimal(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (head, tail_ok) = match body.split_once('.') {
        Some((h, t)) => (h, !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())),
        None => (body, true),
    };
    if !tail_ok {
        return false;
    }
    let mut segments = head.split(':');
    let first = match segments.next() {
        Some(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s,
        _ => return false,
    };
    let _ = first;
    let mut had_colon = false;
    for seg in segments {
        had_colon = true;
        if seg.is_empty() || seg.len() > 2 || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let n: u32 = seg.parse().unwrap();
        if n > 59 {
            return false;
        }
    }
    had_colon
}

fn is_yaml_1_1_number(s: &str) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), ".inf" | ".nan") {
        return true;
    }
    let all = |rest: &str, ok: fn(u8) -> bool| !rest.is_empty() && rest.bytes().all(ok);
    if let Some(rest) = lower.strip_prefix("0b") {
        return all(rest, |b| matches!(b, b'0' | b'1' | b'_'));
    }
    if let Some(rest) = lower.strip_prefix("0x") {
        return all(rest, |b| b.is_ascii_hexdigit() || b == b'_');
    }
    if let Some(rest) = lower.strip_prefix("0o") {
        return all(rest, |b| matches!(b, b'0'..=b'7' | b'_'));
    }

    let b = lower.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, underscore: bool| {
        let start = *i;
        while *i < b.len() && (b[*i].is_ascii_digit() || (underscore && b[*i] == b'_')) {
            *i += 1;
        }
        *i - start
    };
    let has_int = b.first().is_some_and(u8::is_ascii_digit);
    if has_int {
        digits(&mut i, true);
        while i < b.len() && b[i] == b':' {
            i += 1;
            let n = digits(&mut i, false);
            if n == 0 || n > 2 || (n == 2 && b[i - 2] > b'5') {
                return false;
            }
        }
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if !has_int && !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        digits(&mut i, true);
    } else if !has_int {
        return false;
    }
    if i < b.len() && b[i] == b'e' {
        i += 1;
        if i < b.len() && matches!(b[i], b'-' | b'+') {
            i += 1;
        }
        if digits(&mut i, false) == 0 {
            return false;
        }
    }
    i == b.len()
}

fn is_yaml_1_1_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;

    let digits = |i: &mut usize, min: usize, max: usize| {
        let start = *i;
        while *i < b.len() && *i - start < max && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start >= min
    };
    let byte = |i: &mut usize, want: &[u8]| {
        let hit = b.get(*i).is_some_and(|c| want.contains(c));
        if hit {
            *i += 1;
        }
        hit
    };
    let blanks = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && matches!(b[*i], b' ' | b'\t') {
            *i += 1;
        }
        *i > start
    };

    if !(digits(&mut i, 4, 4)
        && byte(&mut i, b"-")
        && digits(&mut i, 1, 2)
        && byte(&mut i, b"-")
        && digits(&mut i, 1, 2))
    {
        return false;
    }
    if i == b.len() {
        return true;
    }
    if !(byte(&mut i, b"tT") || blanks(&mut i)) {
        return false;
    }
    if !(digits(&mut i, 1, 2)
        && byte(&mut i, b":")
        && digits(&mut i, 2, 2)
        && byte(&mut i, b":")
        && digits(&mut i, 2, 2))
    {
        return false;
    }
    if byte(&mut i, b".") {
        digits(&mut i, 0, usize::MAX);
    }
    if i == b.len() {
        return true;
    }
    blanks(&mut i);
    if byte(&mut i, b"Z") {
        return i == b.len();
    }
    if !(byte(&mut i, b"+-") && digits(&mut i, 1, 2)) {
        return false;
    }
    if byte(&mut i, b":") && !digits(&mut i, 2, 2) {
        return false;
    }
    i == b.len()
}

pub fn is_plain_safe(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();

    if matches!(bytes[0], b' ' | b'\t') {
        return false;
    }
    if matches!(bytes[bytes.len() - 1], b' ' | b'\t') {
        return false;
    }

    match bytes[0] {
        b'\'' | b'"' | b'|' | b'>' | b'&' | b'*' | b'!' | b'{' | b'}' | b'[' | b']' | b','
        | b'@' | b'`' | b'#' | b'%' => return false,

        b'-' | b'?'
            if bytes.len() == 1
                || matches!(
                    bytes[1],
                    b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}'
                ) =>
        {
            return false;
        }
        b':' => return false,
        _ => {}
    }

    if starts_with_document_marker(s) {
        return false;
    }

    if !matches!(infer_plain(s), Plain::String(_)) {
        return false;
    }

    if out_of_range_number(s).is_some() {
        return false;
    }

    if is_yaml_1_1_hazard(s) {
        return false;
    }

    if s.chars().any(needs_escape) {
        return false;
    }

    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b',' | b'}' | b']' => return false,
            b':' if matches!(bytes.get(i + 1), None | Some(b' ' | b'\t' | b'\n' | b'\r')) => {
                return false;
            }
            b'#' if i > 0 && matches!(bytes[i - 1], b' ' | b'\t') => return false,
            _ if b < 0x20 || b == 0x7F => return false,
            _ => {}
        }
    }
    true
}

pub fn as_plain_scalar(s: &str) -> Option<&str> {
    is_plain_safe(s).then_some(s)
}

pub fn single_quotable(s: &str) -> bool {
    !s.chars().any(needs_escape)
}

pub fn as_single_quoted(s: &str) -> Option<String> {
    single_quotable(s).then(|| single_quote(s))
}

fn single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push('\'');
        }
        out.push(c);
    }
    out.push('\'');
    out
}

pub fn as_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\u{07}' => out.push_str("\\a"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0B}' => out.push_str("\\v"),
            '\u{0C}' => out.push_str("\\f"),
            '\u{1B}' => out.push_str("\\e"),
            '\u{85}' => out.push_str("\\N"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),

            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                out.push_str(&format!("\\x{:02X}", c as u32));
            }

            c if needs_escape(c) => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn as_block_literal(s: &str, indent: usize, indicator: bool) -> Option<String> {
    let body = s.trim_end_matches('\n');
    let trailing = s.len() - body.len();
    if body.is_empty() || !s.contains('\n') || indent == 0 {
        return None;
    }
    for line in body.split('\n') {
        if line.starts_with('\t')
            || line.ends_with([' ', '\t'])
            || line.chars().any(|c| c != '\t' && needs_escape(c))
        {
            return None;
        }
    }
    let first = body.split('\n').find(|l| !l.is_empty())?;
    let needs_indicator = first.starts_with(' ');
    if needs_indicator && !indicator {
        return None;
    }

    let mut out = String::with_capacity(s.len() + 8);
    out.push('|');
    if needs_indicator {
        out.push('2');
    }
    match trailing {
        0 => out.push('-'),
        1 => {}
        _ => out.push('+'),
    }
    for line in body.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            out.extend(std::iter::repeat_n(' ', indent));
            out.push_str(line);
        }
    }

    for _ in 1..trailing {
        out.push('\n');
    }
    Some(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStyle {
    Literal,

    Folded,
}

pub fn as_block_scalar(
    s: &str,
    style: BlockStyle,
    indent: usize,
    indicator: Option<usize>,
) -> Option<String> {
    let body = s.trim_end_matches('\n');
    let trailing = s.len() - body.len();
    if body.is_empty() {
        return None;
    }
    for line in body.split('\n') {
        if line.starts_with('\t')
            || line.ends_with([' ', '\t'])
            || line.chars().any(|c| c != '\t' && needs_escape(c))
        {
            return None;
        }
        if style == BlockStyle::Folded && line.starts_with(' ') {
            return None;
        }
    }
    let first = body.split('\n').find(|l| !l.is_empty())?;
    let needs_indicator = first.starts_with(' ');

    let mut out = String::with_capacity(s.len() + 8);
    out.push(match style {
        BlockStyle::Literal => '|',
        BlockStyle::Folded => '>',
    });
    if needs_indicator {
        let digit = indicator.filter(|n| (1..=9).contains(n))?;
        out.push_str(&digit.to_string());
    }
    match trailing {
        0 => out.push('-'),
        1 => {}
        _ => out.push('+'),
    }
    let mut previous_empty = true;
    for line in body.split('\n') {
        out.push('\n');

        if style == BlockStyle::Folded && !previous_empty {
            out.push('\n');
        }
        if !line.is_empty() {
            out.extend(std::iter::repeat_n(' ', indent));
            out.push_str(line);
        }
        previous_empty = line.is_empty();
    }

    for _ in 1..trailing {
        out.push('\n');
    }
    Some(out)
}

fn quote_with(s: &str, plain_ok: bool) -> String {
    let padded = s.starts_with(' ') || s.ends_with(' ');
    if plain_ok {
        s.to_string()
    } else if single_quotable(s) && !padded {
        single_quote(s)
    } else {
        as_double_quoted(s)
    }
}

pub fn quote_scalar_block(s: &str) -> String {
    quote_with(s, is_plain_safe(s))
}

pub fn quote_scalar_flow(s: &str) -> String {
    quote_with(
        s,
        is_plain_safe(s) && !s.contains(['[', ']', '{', '}', ',']),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{AstNode, Node, Stream};
    use crate::parse;
    use crate::quoting::ScalarText;

    #[test]
    fn indicator_then_flow_indicator_is_quoted() {
        for s in [
            "-[", "-[!", "-]", "-,", "-{", "-}", "?[", "?,", "a[b", "x{", "[a",
        ] {
            assert_ne!(quote_scalar_flow(s), s, "{s:?} in flow");
            let key = crate::Value::Array(vec![s.into()]);
            for value in [
                crate::Value::Object(vec![(key.clone(), crate::Value::Null)]),
                crate::Value::Array(vec![key.clone()]),
                crate::Value::from(s),
            ] {
                let text = value.to_yaml_string().unwrap();
                let back = crate::Value::parse(&text)
                    .unwrap_or_else(|e| panic!("{s:?}: {text:?} does not parse: {e}"));
                assert_eq!(back, value, "{text:?}");
            }
        }

        for text in ["? [-[]\n: null\n", "? [-[!]\n: -3028\n"] {
            assert!(parse(text).is_err(), "{text:?}");
        }
        assert!(!is_plain_safe("-["));
        assert!(is_plain_safe("-a") && is_plain_safe("?x"));
    }

    fn block_round_trip(s: &str) {
        let text = format!("{}\n", quote_scalar_block(s));
        let tree = parse(&text).unwrap_or_else(|e| panic!("parse {text:?}: {e:?}"));
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let node = doc.root_node().expect("scalar node");
        let Node::Scalar(scalar) = node else {
            panic!("expected scalar for {s:?}, got {node:?}");
        };
        let decoded = scalar
            .decoded_text()
            .unwrap_or_else(|e| panic!("decode {s:?}: {e:?}"));
        assert_eq!(decoded, s, "round-trip via {text:?}");
    }

    fn flow_round_trip(s: &str) {
        let text = format!("[{}]\n", quote_scalar_flow(s));
        let tree = parse(&text).unwrap_or_else(|e| panic!("parse {text:?}: {e:?}"));
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().expect("seq node");
        let seq = root.as_sequence().expect("sequence");
        let item = seq.iter().next().expect("one item");
        let Node::Scalar(scalar) = item else {
            panic!("expected scalar item for {s:?}");
        };
        let decoded = scalar
            .decoded_text()
            .unwrap_or_else(|e| panic!("decode {s:?}: {e:?}"));
        assert_eq!(decoded, s, "flow round-trip via {text:?}");
    }

    fn hostile_strings() -> Vec<String> {
        let mut v: Vec<String> = Vec::new();

        for s in [
            "a,b", "a]b", "a}b", "a[b", "a{b", "a:b", "a: b", "a #c", "a#b", "a b", " a", "a ",
            "\ta", "a\t", ":", "::", "-", "- ", "?", "? ", "[", "]", "{", "}", ",", "#", "&a",
            "*a", "!a", "|", ">", "%", "@", "`", "'", "\"", "''", "\"\"", "", "a'b", "a\"b",
            "a\\b",
        ] {
            v.push(s.to_string());
        }

        for s in [
            "a\nb",
            "line1\nline2",
            "a\tb",
            "a\rb",
            "\n",
            "\t",
            "\r",
            "\x00",
            "\x7f",
            "a\x01b",
        ] {
            v.push(s.to_string());
        }

        for s in [
            "null", "Null", "NULL", "~", "true", "True", "false", "False", "yes", "Yes", "YES",
            "no", "No", "on", "On", "ON", "off", "Off", "OFF", "010", "0o17", "1:30", "12:34:56",
            "42", "-7", "1.5", ".inf", ".nan", "1e3",
        ] {
            v.push(s.to_string());
        }

        for s in [
            "hello", "it's", "a/b/c", "http://x", "a#b", "key_name", "v1.2.3",
        ] {
            v.push(s.to_string());
        }
        v
    }

    #[test]
    fn block_round_trips_hostile_alphabet() {
        for s in hostile_strings() {
            block_round_trip(&s);
        }
    }

    #[test]
    fn flow_round_trips_hostile_alphabet() {
        for s in hostile_strings() {
            flow_round_trip(&s);
        }
    }

    #[test]
    fn newline_uses_double_quotes_not_single() {
        let out = quote_scalar_block("a\nb");
        assert!(
            out.starts_with('"'),
            "newline string must double-quote: {out:?}"
        );
        assert_eq!(out, "\"a\\nb\"");
    }

    #[test]
    fn control_chars_hex_escaped() {
        assert_eq!(quote_scalar_block("\x01"), "\"\\x01\"");
        assert_eq!(quote_scalar_block("\x7f"), "\"\\x7F\"");
        assert_eq!(quote_scalar_block("\0"), "\"\\0\"");
    }

    #[test]
    fn yaml_1_1_hazards_quoted() {
        assert_eq!(quote_scalar_block("yes"), "'yes'");
        assert_eq!(quote_scalar_block("on"), "'on'");
        assert_eq!(quote_scalar_block("010"), "'010'");
        assert_eq!(quote_scalar_block("1:30"), "'1:30'");
    }

    #[test]
    fn flow_terminators_quoted() {
        assert_eq!(quote_scalar_flow("a,b"), "'a,b'");
        assert_eq!(quote_scalar_flow("a]b"), "'a]b'");
        assert_eq!(quote_scalar_flow("a}b"), "'a}b'");
    }

    #[test]
    fn single_quotes_hold_a_space_at_either_end() {
        use crate::SyntaxKind;
        for s in [
            " a ", " a", "a ", " ", "   ", " 'a' ", "' '", " # c", " - a", ": ", " a: b ", "a  b",
            "", "a",
        ] {
            assert!(single_quotable(s), "{s:?}");
            let quoted = as_single_quoted(s).unwrap();
            assert_eq!(quoted, format!("'{}'", s.replace('\'', "''")));

            for text in [
                format!("{quoted}\n"),
                format!("k: {quoted}\n"),
                format!("{quoted}: {quoted}\n"),
                format!("- {quoted}\n- {quoted}: {quoted}\n"),
                format!("[{quoted}, {quoted}: {quoted}]\n"),
                format!("{{{quoted}: {quoted}, k: {quoted}}}\n"),
                format!("? {quoted}\n: {quoted}\n"),
            ] {
                let tree = parse(&text).unwrap_or_else(|e| panic!("parse {text:?}: {e:?}"));
                let scalars: Vec<String> = tree
                    .root()
                    .descendants()
                    .filter_map(crate::ast::Scalar::cast)
                    .filter(|sc| {
                        sc.token()
                            .is_some_and(|t| t.kind() == SyntaxKind::SINGLE_QUOTED_SCALAR)
                    })
                    .map(|sc| sc.decoded_text().unwrap())
                    .collect();
                assert_eq!(
                    scalars.len(),
                    text.matches(&quoted).count().max(1),
                    "{text:?}"
                );
                assert!(scalars.iter().all(|d| d == s), "{text:?}: {scalars:?}");
            }
        }

        for s in [
            "a\nb",
            " a\n",
            "\n a",
            "a\rb",
            "\ta",
            "a\t",
            "a\tb",
            "\u{85}",
            "\u{FEFF}a",
        ] {
            assert!(!single_quotable(s), "{s:?}");
            assert_eq!(as_single_quoted(s), None, "{s:?}");
        }
    }

    #[test]
    fn the_ladder_double_quotes_a_space_at_either_end() {
        for (s, out) in [
            (" pad ", "\" pad \""),
            (" a", "\" a\""),
            ("a ", "\"a \""),
            (" ", "\" \""),
            (" it's ", "\" it's \""),
        ] {
            assert_eq!(quote_scalar_block(s), out);
            assert_eq!(quote_scalar_flow(s), out);
        }

        assert_eq!(quote_scalar_block("a: b"), "'a: b'");
    }

    #[test]
    fn plain_strings_stay_plain() {
        assert_eq!(quote_scalar_block("hello"), "hello");
        assert_eq!(quote_scalar_block("it's"), "it's");
        assert_eq!(quote_scalar_flow("hello"), "hello");
    }
}
