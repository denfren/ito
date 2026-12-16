pub use itocore::{Newline, TooWide};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayoutOptions {
    pub indent: Option<usize>,

    pub newline: Option<Newline>,

    pub blank_lines: Option<bool>,
}

impl LayoutOptions {
    pub fn with_indent(mut self, indent: usize) -> Self {
        self.indent = Some(indent);
        self
    }

    pub fn with_newline(mut self, newline: Newline) -> Self {
        self.newline = Some(newline);
        self
    }

    pub fn with_blank_lines(mut self, blank_lines: bool) -> Self {
        self.blank_lines = Some(blank_lines);
        self
    }
}

impl LayoutOptions {
    pub const MAX_WIDTH: usize = 32;

    pub fn check(&self) -> Result<(), LayoutError> {
        if let Some(width) = self.indent {
            TooWide::check("indent", width, Self::MAX_WIDTH)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    #[error(transparent)]
    TooWide(#[from] TooWide),
}

impl itocore::Classify for LayoutError {
    fn class(&self) -> itocore::ErrorClass {
        itocore::ErrorClass::InvalidInput
    }
}
