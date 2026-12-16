use crate::error::LayoutError;

pub use itocore::Newline;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct LayoutOptions {
    pub indent: Option<usize>,

    pub newline: Option<Newline>,

    pub trailing_newline: bool,
}

impl LayoutOptions {
    pub const MAX_WIDTH: usize = 16;

    pub fn with_indent(mut self, indent: usize) -> Self {
        self.indent = Some(indent);
        self
    }

    pub fn with_newline(mut self, newline: Newline) -> Self {
        self.newline = Some(newline);
        self
    }

    pub fn with_trailing_newline(mut self, trailing_newline: bool) -> Self {
        self.trailing_newline = trailing_newline;
        self
    }

    pub fn check(&self) -> Result<(), LayoutError> {
        if let Some(width) = self.indent {
            itocore::TooWide::check("indent", width, Self::MAX_WIDTH)?;
        }
        Ok(())
    }
}
