use crate::style::Style;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayoutOptions {
    pub newline: Option<Newline>,

    pub indent: Option<usize>,

    pub seq_indent: Option<usize>,
}

pub use itocore::Newline;

impl LayoutOptions {
    pub fn with_newline(mut self, newline: Newline) -> Self {
        self.newline = Some(newline);
        self
    }

    pub const MAX_WIDTH: usize = 9;

    pub fn with_indent(mut self, indent: usize) -> Self {
        self.indent = Some(indent);
        self
    }

    pub fn with_seq_indent(mut self, seq_indent: usize) -> Self {
        self.seq_indent = Some(seq_indent);
        self
    }

    pub fn check(&self) -> Result<(), LayoutError> {
        self.checked().map(|_| ())
    }

    pub(crate) fn checked(&self) -> Result<Widths, LayoutError> {
        let too_wide = |option: &'static str, width: usize| {
            itocore::TooWide::check(option, width, Self::MAX_WIDTH)
                .err()
                .map(LayoutError::TooWide)
        };
        if self.indent == Some(0) {
            return Err(LayoutError::IndentZero);
        }
        if let Some(e) = self.indent.and_then(|n| too_wide("indent", n)) {
            return Err(e);
        }
        if let Some(e) = self.seq_indent.and_then(|n| too_wide("seq_indent", n)) {
            return Err(e);
        }
        Ok(Widths {
            indent: self.indent,
            seq_indent: self.seq_indent,
            newline: self.newline.map(Newline::as_str),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayoutError {
    IndentZero,

    TooWide(itocore::TooWide),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let max = LayoutOptions::MAX_WIDTH;
        match self {
            LayoutError::IndentZero => write!(
                f,
                "indent 0 cannot be written: a block mapping has to be indented below its key \
                 (give 1 to {max}, or no indent to follow the document; seq_indent 0 is the \
                 option for `key:` with its `- ` items at the same column)"
            ),
            LayoutError::TooWide(e) => write!(
                f,
                "{e}, the widest indentation a block scalar can state (`|{max}`)"
            ),
        }
    }
}

impl std::error::Error for LayoutError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LayoutError::TooWide(e) => Some(e),
            LayoutError::IndentZero => None,
        }
    }
}

impl itocore::Classify for LayoutError {
    fn class(&self) -> itocore::ErrorClass {
        itocore::ErrorClass::InvalidInput
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Widths {
    pub(crate) indent: Option<usize>,
    pub(crate) seq_indent: Option<usize>,
    pub(crate) newline: Option<&'static str>,
}

impl Widths {
    pub(crate) const SAMPLED: Widths = Widths {
        indent: None,
        seq_indent: None,
        newline: None,
    };

    pub(crate) fn nl(self, sampled: &'static str) -> &'static str {
        self.newline.unwrap_or(sampled)
    }

    pub(crate) fn seq_indent(self) -> Option<usize> {
        self.seq_indent.or(self.indent)
    }

    pub(crate) fn over(self, base: Style) -> Style {
        Style {
            indent: self.indent.unwrap_or(base.indent),
            seq_indent: self.seq_indent().unwrap_or(base.seq_indent),
            newline: self.newline,
            ..base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_given_is_the_base() {
        let base = Style {
            indent: 4,
            seq_indent: 0,
            ..Style::DEFAULT
        };
        assert_eq!(Widths::SAMPLED.over(base), base);
        assert_eq!(Widths::SAMPLED.over(Style::DEFAULT), Style::DEFAULT);
    }

    #[test]
    fn an_option_wins_over_the_base() {
        let base = Style {
            indent: 4,
            seq_indent: 0,
            ..Style::DEFAULT
        };
        let resolve = |options: LayoutOptions| {
            let style = options.checked().unwrap().over(base);
            (style.indent, style.seq_indent)
        };

        assert_eq!(resolve(LayoutOptions::default().with_indent(3)), (3, 3));

        assert_eq!(resolve(LayoutOptions::default().with_seq_indent(2)), (4, 2));
        assert_eq!(
            resolve(LayoutOptions::default().with_indent(3).with_seq_indent(0)),
            (3, 0)
        );

        let style = LayoutOptions::default()
            .with_indent(3)
            .checked()
            .unwrap()
            .over(base);
        assert_eq!(
            Style {
                indent: 4,
                seq_indent: 0,
                ..style
            },
            base
        );
    }

    #[test]
    fn widths_that_cannot_be_written() {
        let check = |options: LayoutOptions| options.check();
        assert_eq!(
            check(LayoutOptions::default().with_indent(0)),
            Err(LayoutError::IndentZero)
        );
        assert_eq!(check(LayoutOptions::default().with_seq_indent(0)), Ok(()));
        assert_eq!(
            check(LayoutOptions::default().with_indent(9).with_seq_indent(9)),
            Ok(())
        );
        assert_eq!(
            check(LayoutOptions::default().with_indent(10)),
            Err(LayoutError::TooWide(
                itocore::TooWide::check("indent", 10, 9).unwrap_err()
            ))
        );
        assert_eq!(
            check(LayoutOptions::default().with_seq_indent(10)),
            Err(LayoutError::TooWide(
                itocore::TooWide::check("seq_indent", 10, 9).unwrap_err()
            ))
        );
        assert_eq!(check(LayoutOptions::default()), Ok(()));
        let text = LayoutError::IndentZero.to_string();
        assert!(
            text.contains("indent 0") && text.contains("seq_indent 0"),
            "{text}"
        );
        let text = LayoutError::TooWide(itocore::TooWide::check("seq_indent", 12, 9).unwrap_err())
            .to_string();
        assert!(
            text.contains("seq_indent 12") && text.contains("limit is 9"),
            "{text}"
        );
    }
}
