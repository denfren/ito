#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Allow,

    Reject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BareKeys {
    Reject,

    Allow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqSpacing {
    Strict,

    Trim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineComment {
    AfterSpace,

    Never,

    FirstHash,
}

impl InlineComment {
    pub(crate) fn starts_after_quote(self, has_space: bool) -> bool {
        match self {
            InlineComment::AfterSpace => has_space,
            InlineComment::Never => false,
            InlineComment::FirstHash => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quotes {
    pub single: bool,
    pub double: bool,
    pub backtick: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escapes {
    Standard,

    Posix,

    None,

    Node,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Multiline {
    Off,

    DoubleQuoted,

    AnyQuoted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Continuation {
    Off,

    Backslash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expansion {
    Off,

    Names,

    Operators,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DollarEscape {
    pub backslash: bool,

    pub doubled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyChars {
    Portable,

    Loose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bom {
    Strip,

    Reject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialect {
    pub export: Export,
    pub bare_keys: BareKeys,
    pub eq_spacing: EqSpacing,
    pub inline_comment: InlineComment,
    pub quotes: Quotes,
    pub escapes: Escapes,
    pub multiline: Multiline,
    pub continuation: Continuation,
    pub expansion: Expansion,
    pub dollar_escape: DollarEscape,
    pub key_chars: KeyChars,
    pub bom: Bom,
}

impl Default for Dialect {
    fn default() -> Self {
        Self::strict()
    }
}

impl Dialect {
    pub fn strict() -> Self {
        Dialect {
            export: Export::Allow,
            bare_keys: BareKeys::Reject,
            eq_spacing: EqSpacing::Strict,
            inline_comment: InlineComment::AfterSpace,
            quotes: Quotes {
                single: true,
                double: true,
                backtick: false,
            },
            escapes: Escapes::Standard,
            multiline: Multiline::DoubleQuoted,
            continuation: Continuation::Off,
            expansion: Expansion::Operators,
            dollar_escape: DollarEscape {
                backslash: true,
                doubled: false,
            },
            key_chars: KeyChars::Portable,
            bom: Bom::Strip,
        }
    }

    pub fn compose() -> Self {
        Dialect {
            bare_keys: BareKeys::Allow,
            eq_spacing: EqSpacing::Trim,
            dollar_escape: DollarEscape {
                backslash: true,
                doubled: true,
            },
            key_chars: KeyChars::Loose,
            ..Self::strict()
        }
    }

    pub fn node() -> Self {
        Dialect {
            eq_spacing: EqSpacing::Trim,
            inline_comment: InlineComment::FirstHash,
            quotes: Quotes {
                single: true,
                double: true,
                backtick: true,
            },
            escapes: Escapes::Node,
            multiline: Multiline::AnyQuoted,
            expansion: Expansion::Off,
            dollar_escape: DollarEscape {
                backslash: false,
                doubled: false,
            },
            key_chars: KeyChars::Loose,
            ..Self::strict()
        }
    }

    pub fn systemd() -> Self {
        Dialect {
            export: Export::Reject,
            inline_comment: InlineComment::Never,
            escapes: Escapes::Posix,
            multiline: Multiline::AnyQuoted,
            continuation: Continuation::Backslash,
            expansion: Expansion::Off,
            dollar_escape: DollarEscape {
                backslash: false,
                doubled: false,
            },
            ..Self::strict()
        }
    }

    pub fn posix() -> Self {
        Dialect {
            escapes: Escapes::Posix,
            multiline: Multiline::AnyQuoted,
            ..Self::strict()
        }
    }
}
