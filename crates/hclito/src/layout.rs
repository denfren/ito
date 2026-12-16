pub use itocore::Newline;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    #[error(transparent)]
    TooWide(#[from] itocore::TooWide),
}

impl itocore::Classify for LayoutError {
    fn class(&self) -> itocore::ErrorClass {
        itocore::ErrorClass::InvalidInput
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayoutOptions {
    pub indent: Option<usize>,

    pub newline: Option<Newline>,

    pub align_equals: Option<bool>,
}

impl LayoutOptions {
    pub const MAX_WIDTH: usize = 16;

    #[must_use]
    pub fn with_indent(mut self, indent: usize) -> Self {
        self.indent = Some(indent);
        self
    }

    #[must_use]
    pub fn with_newline(mut self, newline: Newline) -> Self {
        self.newline = Some(newline);
        self
    }

    #[must_use]
    pub fn with_align_equals(mut self, align: bool) -> Self {
        self.align_equals = Some(align);
        self
    }

    pub fn check(&self) -> Result<(), LayoutError> {
        if let Some(width) = self.indent {
            itocore::TooWide::check("indent", width, Self::MAX_WIDTH)?;
        }
        Ok(())
    }

    pub(crate) fn newline_str(&self) -> Option<&'static str> {
        self.newline.map(Newline::as_str)
    }
}
