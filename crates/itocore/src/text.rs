pub const BOM: &str = "\u{FEFF}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineBreakPolicy {
    LfAndCrLf,

    LfCrLfAndCr,
}

pub fn bom_len(text: &str) -> usize {
    if text.starts_with(BOM) { BOM.len() } else { 0 }
}

pub fn line_break_len_at(text: &str, at: usize, policy: LineBreakPolicy) -> Option<usize> {
    let bytes = text.as_bytes();
    match *bytes.get(at)? {
        b'\n' => Some(1),
        b'\r' if bytes.get(at + 1) == Some(&b'\n') => Some(2),
        b'\r' if matches!(policy, LineBreakPolicy::LfCrLfAndCr) => Some(1),
        _ => None,
    }
}

pub fn line_break_len(text: &str, policy: LineBreakPolicy) -> Option<usize> {
    line_break_len_at(text, 0, policy)
}

pub fn line_end(text: &str, at: usize, policy: LineBreakPolicy) -> usize {
    let bytes = text.as_bytes();
    let mut i = at.min(bytes.len());
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => return i,
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => return i,
            b'\r' if matches!(policy, LineBreakPolicy::LfCrLfAndCr) => return i,
            _ => i += 1,
        }
    }
    bytes.len()
}

pub fn after_line(text: &str, at: usize, policy: LineBreakPolicy) -> usize {
    let end = line_end(text, at, policy);
    end + line_break_len_at(text, end, policy).unwrap_or(0)
}

pub fn line_start(text: &str, at: usize, policy: LineBreakPolicy) -> usize {
    let bytes = text.as_bytes();
    let mut i = at.min(bytes.len());
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'\n' => return i + 1,
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                if matches!(policy, LineBreakPolicy::LfCrLfAndCr) {
                    return i + 1;
                }
            }
            b'\r' if matches!(policy, LineBreakPolicy::LfCrLfAndCr) => return i + 1,
            _ => {}
        }
    }
    0
}

pub fn lines_with_breaks(
    text: &str,
    policy: LineBreakPolicy,
) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = line_end(rest, 0, policy);
        let len = line_break_len_at(rest, end, policy).unwrap_or(0);
        let (line, tail) = rest.split_at(end);
        let (brk, after) = tail.split_at(len);
        rest = after;
        Some((line, brk))
    })
}

pub fn split_lines(text: &str, policy: LineBreakPolicy) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = line_end(rest, 0, policy);
        let len = line_break_len_at(rest, end, policy).unwrap_or(0);
        out.push(rest[..end].to_string());
        rest = &rest[end + len..];
        if len == 0 {
            break;
        }
    }
    out
}

pub fn ends_with_line_break(text: &str, policy: LineBreakPolicy) -> bool {
    text.ends_with('\n') || (matches!(policy, LineBreakPolicy::LfCrLfAndCr) && text.ends_with('\r'))
}

pub fn split_lines_exact(text: &str, policy: LineBreakPolicy) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = split_lines(text, policy);
    if ends_with_line_break(text, policy) {
        out.push(String::new());
    }
    out
}

pub fn line_ending(text: &str, policy: LineBreakPolicy) -> &'static str {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\n' => return "\n",
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => return "\r\n",
            b'\r' if matches!(policy, LineBreakPolicy::LfCrLfAndCr) => return "\r",
            _ => {}
        }
    }
    "\n"
}

pub fn indent_at(text: &str, at: usize, policy: LineBreakPolicy) -> &str {
    indent_at_line_start(text, line_start(text, at, policy))
}

pub fn indent_at_line_start(text: &str, line_start: usize) -> &str {
    let rest = &text[line_start.min(text.len())..];
    let len = rest
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    &rest[..len]
}

pub fn column(text: &str, at: usize, policy: LineBreakPolicy) -> usize {
    column_from_line_start(text, line_start(text, at, policy), at)
}

pub fn column_from_line_start(text: &str, line_start: usize, at: usize) -> usize {
    let end = at.min(text.len());
    text[line_start.min(end)..end].chars().count()
}

pub fn shorten(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

pub fn excerpt(text: &str, max_chars: usize) -> String {
    shorten(text.trim_end(), max_chars)
}

#[cfg(test)]
mod tests {
    use super::LineBreakPolicy::{LfAndCrLf, LfCrLfAndCr};
    use super::*;

    #[test]
    fn line_end_stops_at_every_break_kind() {
        assert_eq!(line_end("ab\ncd", 0, LfCrLfAndCr), 2);
        assert_eq!(line_end("ab\r\ncd", 0, LfCrLfAndCr), 2);
        assert_eq!(line_end("ab\rcd", 0, LfCrLfAndCr), 2);
        assert_eq!(line_end("ab\rcd", 3, LfCrLfAndCr), 5);
        assert_eq!(line_end("ab\rcd", 0, LfAndCrLf), 5);
        assert_eq!(line_end("ab\r\ncd", 0, LfAndCrLf), 2);
    }

    #[test]
    fn lines_with_breaks_concatenate_back() {
        let text = "a\nb\r\nc\rd\n\ne";
        let parts: Vec<_> = lines_with_breaks(text, LfCrLfAndCr).collect();
        assert_eq!(
            parts,
            [
                ("a", "\n"),
                ("b", "\r\n"),
                ("c", "\r"),
                ("d", "\n"),
                ("", "\n"),
                ("e", "")
            ]
        );
        let joined: String = parts.iter().flat_map(|(l, b)| [*l, *b]).collect();
        assert_eq!(joined, text);
        assert_eq!(lines_with_breaks("", LfCrLfAndCr).count(), 0);
    }

    #[test]
    fn split_lines_handles_trailing_and_lone_cr() {
        assert_eq!(
            split_lines("a\nb\r\nc\rd", LfCrLfAndCr),
            ["a", "b", "c", "d"]
        );
        assert_eq!(split_lines("a\n", LfCrLfAndCr), ["a"]);
        assert_eq!(split_lines("a\n\n", LfCrLfAndCr), ["a", ""]);
        assert_eq!(split_lines("", LfCrLfAndCr), Vec::<String>::new());
        assert_eq!(split_lines("a\rb", LfAndCrLf), ["a\rb"]);
        assert_eq!(split_lines_exact("a\n", LfCrLfAndCr), ["a", ""]);
        assert_eq!(split_lines_exact("", LfCrLfAndCr), Vec::<String>::new());
    }

    #[test]
    fn line_bounds_and_columns() {
        let text = "one\n  two\r\nthree\rfour";
        assert_eq!(line_start(text, 5, LfCrLfAndCr), 4);
        assert_eq!(after_line(text, 1, LfCrLfAndCr), 4);
        assert_eq!(indent_at(text, 6, LfCrLfAndCr), "  ");
        assert_eq!(column(text, 8, LfCrLfAndCr), 4);
        assert_eq!(line_start(text, 12, LfCrLfAndCr), 11);
        assert_eq!(line_start(text, 18, LfCrLfAndCr), 17);
        assert_eq!(line_start(text, 18, LfAndCrLf), 11);
        assert_eq!(line_start(text, 10, LfCrLfAndCr), 10);
        assert_eq!(line_start(text, 10, LfAndCrLf), 4);
        assert_eq!(line_ending(text, LfCrLfAndCr), "\n");
        assert_eq!(line_ending("a\r\nb", LfCrLfAndCr), "\r\n");
        assert_eq!(line_ending("a\rb", LfCrLfAndCr), "\r");
        assert_eq!(line_ending("a\rb", LfAndCrLf), "\n");
    }

    #[test]
    fn bom_and_shortening() {
        assert_eq!(bom_len("\u{FEFF}x"), 3);
        assert_eq!(bom_len("x"), 0);
        assert_eq!(shorten("abcdef", 3), "abc…");
        assert_eq!(shorten("abc", 3), "abc");
        assert_eq!(excerpt("abc  \n", 10), "abc");
        assert_eq!(excerpt("abcdef  ", 4), "abcd…");
    }
}
