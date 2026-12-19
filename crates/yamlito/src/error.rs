use rowan::TextSize;

use crate::value::ValueError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Parse(#[from] ParseError),

    #[error(transparent)]
    Value(#[from] ValueError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at byte {}", u32::from(*.offset))]
#[non_exhaustive]
pub struct ParseError {
    pub kind: ParseErrorKind,

    pub offset: TextSize,

    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    Syntax,

    TabIndent,

    InvalidEscape,

    UnsupportedVersion,

    Unterminated,

    DepthLimit { max_depth: usize },

    TooManyErrors,
}

impl ParseError {
    pub(crate) fn new(offset: TextSize, message: impl Into<String>) -> Self {
        Self::of(ParseErrorKind::Syntax, offset, message)
    }

    pub(crate) fn of(kind: ParseErrorKind, offset: TextSize, message: impl Into<String>) -> Self {
        Self {
            kind,
            offset,
            message: message.into(),
        }
    }

    pub fn text_range(&self, source: &str) -> rowan::TextRange {
        <Self as itocore::Located>::text_range(self, source)
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        <Self as itocore::Located>::line_col(self, source)
    }

    pub fn position(&self, source: &str) -> crate::LineCol {
        <Self as itocore::Located>::position(self, source)
    }
}

impl itocore::Located for ParseError {
    fn offset(&self) -> TextSize {
        self.offset
    }
}

pub use itocore::line_col;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_basic() {
        let src = "ab\ncd\nef";
        assert_eq!(ParseError::new(0u32.into(), "x").line_col(src), (1, 0));
        assert_eq!(ParseError::new(2u32.into(), "x").line_col(src), (1, 2));
        assert_eq!(ParseError::new(3u32.into(), "x").line_col(src), (2, 0));
        assert_eq!(ParseError::new(5u32.into(), "x").line_col(src), (2, 2));
        assert_eq!(ParseError::new(6u32.into(), "x").line_col(src), (3, 0));
    }

    #[test]
    fn line_col_counts_every_kind_of_line_break() {
        let at = |src: &str, off: u32| ParseError::new(off.into(), "x").line_col(src);
        let src = "a: 1\rb: 2\r- x\r";
        assert_eq!(at(src, 10), (3, 0));
        assert_eq!(at(src, 12), (3, 2));
        let src = "a\r\nb\r\nc";
        assert_eq!(at(src, 1), (1, 1));
        assert_eq!(at(src, 3), (2, 0));
        assert_eq!(at(src, 6), (3, 0));
        assert_eq!(at("a\nb\rc\r\nd", 7), (4, 0));

        assert_eq!(at("é: 1\n", 1), (1, 0));
        let e = ParseError::new(1u32.into(), "x");
        assert_eq!(e.text_range("é: 1\n").start(), 0u32.into());
    }

    #[test]
    fn line_col_past_end_clamps() {
        let src = "abc";
        assert_eq!(ParseError::new(999u32.into(), "x").line_col(src), (1, 3));
    }

    #[test]
    fn display_is_message_at_byte_offset() {
        let e = ParseError::new(7u32.into(), "unexpected thing");
        assert_eq!(e.to_string(), "unexpected thing at byte 7");
    }
}
