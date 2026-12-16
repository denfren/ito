#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ParseOptions {
    pub max_depth: usize,

    pub multiline_strings: bool,
}

impl ParseOptions {
    pub const DEFAULT_MAX_DEPTH: usize = itocore::DEFAULT_MAX_DEPTH;

    pub const HARD_MAX_DEPTH: usize = 512;

    pub const MAX_ERRORS: usize = itocore::MAX_ERRORS;

    #[must_use]
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    #[must_use]
    pub fn with_multiline_strings(mut self, on: bool) -> Self {
        self.multiline_strings = on;
        self
    }

    pub fn effective_max_depth(&self) -> usize {
        self.max_depth.min(Self::HARD_MAX_DEPTH)
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
            multiline_strings: false,
        }
    }
}
