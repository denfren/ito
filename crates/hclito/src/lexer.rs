use crate::syntax::SyntaxKind::{self, *};

pub fn is_ident_start(c: char) -> bool {
    c == '_' || unicode_id_start::is_id_start(c)
}

pub fn is_ident_continue(c: char) -> bool {
    c == '_' || c == '-' || unicode_id_start::is_id_continue(c)
}

pub fn is_ident(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if is_ident_start(c)) && it.all(is_ident_continue)
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

pub(crate) fn trivia_token(src: &str, p: usize, skip_nl: bool) -> Option<(SyntaxKind, usize)> {
    let rest = &src[p..];
    let c = rest.chars().next()?;

    if is_ws(c) {
        let n = rest.find(|c| !is_ws(c)).unwrap_or(rest.len());
        return Some((WHITESPACE, p + n));
    }
    match c {
        '\n' => skip_nl.then_some((NEWLINE, p + 1)),
        '\r' if rest.starts_with("\r\n") => skip_nl.then_some((NEWLINE, p + 2)),
        '#' => Some((COMMENT, p + line_len(rest))),
        '/' if rest.starts_with("//") => Some((COMMENT, p + line_len(rest))),
        '/' if rest.starts_with("/*") => {
            let end = rest[2..].find("*/").map_or(rest.len(), |i| 2 + i + 2);
            Some((COMMENT, p + end))
        }
        _ => None,
    }
}

fn line_len(rest: &str) -> usize {
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\n' || (b[i] == b'\r' && b.get(i + 1) == Some(&b'\n')) {
            break;
        }
        i += 1;
    }
    i
}

fn digits(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    i
}

pub(crate) fn code_token(src: &str, p: usize) -> (SyntaxKind, usize) {
    let rest = &src[p..];
    let Some(c) = rest.chars().next() else {
        return (EOF, p);
    };
    let b = rest.as_bytes();
    let two = |s: &str| rest.starts_with(s);
    match c {
        '\n' => (NEWLINE, p + 1),
        '\r' if two("\r\n") => (NEWLINE, p + 2),
        '"' => (QUOTE, p + 1),
        '{' => (L_BRACE, p + 1),
        '}' => (R_BRACE, p + 1),
        '[' => (L_BRACKET, p + 1),
        ']' => (R_BRACKET, p + 1),
        '(' => (L_PAREN, p + 1),
        ')' => (R_PAREN, p + 1),
        ',' => (COMMA, p + 1),
        '?' => (QUESTION, p + 1),
        '+' => (PLUS, p + 1),
        '-' => (MINUS, p + 1),
        '*' => (STAR, p + 1),
        '/' => (SLASH, p + 1),
        '%' => (PERCENT, p + 1),
        '~' => (TILDE, p + 1),
        '.' if two("...") => (ELLIPSIS, p + 3),
        '.' => (DOT, p + 1),
        ':' if two("::") => (COLON_COLON, p + 2),
        ':' => (COLON, p + 1),
        '=' if two("==") => (EQ_EQ, p + 2),
        '=' if two("=>") => (FAT_ARROW, p + 2),
        '=' => (EQ, p + 1),
        '!' if two("!=") => (BANG_EQ, p + 2),
        '!' => (BANG, p + 1),
        '<' => match heredoc_open(rest) {
            Some(n) => (HEREDOC_OPEN, p + n),
            None if two("<=") => (LT_EQ, p + 2),
            None => (LT, p + 1),
        },
        '>' if two(">=") => (GT_EQ, p + 2),
        '>' => (GT, p + 1),
        '&' if two("&&") => (AMP_AMP, p + 2),
        '|' if two("||") => (PIPE_PIPE, p + 2),
        '0'..='9' => {
            let mut i = digits(b, 0);
            if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i = digits(b, i + 1);
            }
            if matches!(b.get(i), Some(b'e' | b'E')) {
                let mut j = i + 1;
                if matches!(b.get(j), Some(b'+' | b'-')) {
                    j += 1;
                }
                if b.get(j).is_some_and(u8::is_ascii_digit) {
                    i = digits(b, j);
                }
            }
            (NUMBER, p + i)
        }
        c if is_ident_start(c) => {
            let n = rest
                .char_indices()
                .find(|&(_, c)| !is_ident_continue(c))
                .map_or(rest.len(), |(i, _)| i);
            (IDENT, p + n)
        }
        c => (ERROR, p + c.len_utf8()),
    }
}

pub(crate) fn heredoc_open(rest: &str) -> Option<usize> {
    let r = rest.strip_prefix("<<")?;
    let r = r.strip_prefix('-').unwrap_or(r);
    let id = r
        .char_indices()
        .find(|&(_, c)| !is_ident_continue(c))
        .map_or(r.len(), |(i, _)| i);
    if id == 0 || !is_ident_start(r.chars().next()?) {
        return None;
    }
    let after = &r[id..];
    let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
    let nl = if after[ws..].starts_with("\r\n") {
        2
    } else if after[ws..].starts_with('\n') {
        1
    } else {
        return None;
    };
    Some(rest.len() - after.len() + ws + nl)
}

pub(crate) fn heredoc_marker(open: &str) -> &str {
    open.trim_start_matches('<')
        .trim_start_matches('-')
        .trim_end_matches(['\n', '\r', ' ', '\t'])
}

pub(crate) fn heredoc_close(line: &str, marker: &str) -> Option<(usize, usize)> {
    let ws = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = line[ws..].strip_prefix(marker)?;

    match rest.trim_start_matches([' ', '\t']).chars().next() {
        None | Some('\n') | Some('\r') => Some((ws, ws + marker.len())),
        _ => None,
    }
}

pub(crate) fn escape_len(rest: &str) -> Result<usize, usize> {
    let mut it = rest.chars();
    it.next();
    match it.next() {
        Some('n' | 'r' | 't' | '"' | '\\') => Ok(2),
        Some(h @ ('u' | 'U')) => {
            let n = if h == 'u' { 4 } else { 8 };
            let hex = &rest[2..];
            if hex.len() >= n && hex.as_bytes()[..n].iter().all(u8::is_ascii_hexdigit) {
                match u32::from_str_radix(&hex[..n], 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    Some(_) => Ok(2 + n),
                    None => Err(2 + n),
                }
            } else {
                Err(2)
            }
        }
        Some('\n' | '\r') | None => Err(1),
        Some(c) => Err(1 + c.len_utf8()),
    }
}
