pub use text_size::{TextLen, TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LineCol {
    pub line: u32,

    pub column: u32,

    pub char_column: u32,

    pub utf16_column: u32,
}

impl LineCol {
    pub fn of(offset: TextSize, source: &str) -> Self {
        let off = clamp(offset, source);
        let start = line_start(off, source);
        let line_text = &source[start.1..off];
        LineCol {
            line: start.0,
            column: (off - start.1) as u32,
            char_column: line_text.chars().count() as u32,
            utf16_column: line_text.chars().map(char::len_utf16).sum::<usize>() as u32,
        }
    }
}

pub fn line_col(offset: TextSize, source: &str) -> (u32, u32) {
    let off = clamp(offset, source);
    let (line, start) = line_start(off, source);
    (line, (off - start) as u32)
}

fn line_start(off: usize, source: &str) -> (u32, usize) {
    let bytes = source.as_bytes();
    let (mut line, mut start) = (1u32, 0usize);
    for (i, &b) in bytes[..off].iter().enumerate() {
        match b {
            b'\n' => {
                line += 1;
                start = i + 1;
            }

            b'\r' if bytes.get(i + 1) != Some(&b'\n') => {
                line += 1;
                start = i + 1;
            }
            _ => {}
        }
    }
    (line, start)
}

pub fn clamp(offset: TextSize, source: &str) -> usize {
    let mut at = usize::from(offset).min(source.len());
    while !source.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn text_size(pos: usize) -> TextSize {
    TextSize::try_from(pos).unwrap_or(TextSize::new(u32::MAX))
}

pub fn text_range(range: std::ops::Range<usize>) -> TextRange {
    TextRange::new(
        text_size(range.start),
        text_size(range.end.max(range.start)),
    )
}

pub fn word_range(offset: TextSize, source: &str) -> TextRange {
    let start = clamp(offset, source);
    let mut len = 0;
    for (i, c) in source[start..].char_indices() {
        if i > 0 && c.is_whitespace() {
            break;
        }
        len = i + c.len_utf8();
        if c.is_whitespace() {
            break;
        }
    }
    TextRange::at(text_size(start), text_size(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lc(off: u32, src: &str) -> (u32, u32) {
        line_col(TextSize::from(off), src)
    }

    #[test]
    fn every_kind_of_line_break() {
        let src = "a\nb\r\nc\rd";
        assert_eq!(lc(2, src), (2, 0));
        assert_eq!(lc(5, src), (3, 0));
        assert_eq!(lc(7, src), (4, 0));

        assert_eq!(lc(4, src), (2, 2));
    }

    #[test]
    fn inside_a_character_counts_as_its_start() {
        let src = "é";
        assert_eq!(lc(1, src), (1, 0));
        assert_eq!(LineCol::of(TextSize::from(2), src).char_column, 1);
    }

    #[test]
    fn columns_differ_for_wide_text() {
        let src = "😀x";
        let at = LineCol::of(TextSize::from(4), src);
        assert_eq!((at.column, at.char_column, at.utf16_column), (4, 1, 2));
    }

    #[test]
    fn ranges_saturate() {
        assert_eq!(text_size(usize::MAX), TextSize::new(u32::MAX));
        let (hi, lo) = (3, 1);
        let r = text_range(hi..lo);
        assert!(r.is_empty());
    }
}
