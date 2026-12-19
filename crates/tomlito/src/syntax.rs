use num_enum::TryFromPrimitive;
use std::cell::OnceCell;
use std::rc::Rc;

use crate::edit::Diagnostics;
use crate::parser::ParseOptions;

#[allow(non_camel_case_types)]
#[repr(u16)]
#[allow(clippy::manual_non_exhaustive)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, TryFromPrimitive)]
pub enum SyntaxKind {
    WHITESPACE,

    NEWLINE,

    COMMENT,

    BOM,

    BARE_KEY,

    BASIC_STRING,

    LITERAL_STRING,

    ML_BASIC_STRING,

    ML_LITERAL_STRING,

    INTEGER,

    FLOAT,

    BOOL,

    DATETIME,

    EQ,

    DOT,

    COMMA,

    L_BRACKET,

    R_BRACKET,

    L_BRACE,

    R_BRACE,

    ERROR,

    DOCUMENT,

    TABLE,

    HEADER,

    ENTRY,

    KEY,

    SCALAR,

    ARRAY,

    INLINE_TABLE,

    #[doc(hidden)]
    __LAST,
}

impl SyntaxKind {
    pub fn is_trivia(self) -> bool {
        matches!(self, Self::WHITESPACE | Self::NEWLINE | Self::COMMENT)
    }

    itocore::syntax_kind_split!(DOCUMENT);

    pub fn is_value(self) -> bool {
        matches!(self, Self::ARRAY | Self::INLINE_TABLE | Self::SCALAR)
    }

    pub fn is_key_part(self) -> bool {
        matches!(
            self,
            Self::BARE_KEY | Self::BASIC_STRING | Self::LITERAL_STRING
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TomlLang {}

itocore::rowan_language!(TomlLang, SyntaxKind);

pub type SyntaxNode = rowan::SyntaxNode<TomlLang>;

pub type SyntaxToken = rowan::SyntaxToken<TomlLang>;

pub type SyntaxElement = rowan::SyntaxElement<TomlLang>;

#[derive(Debug, Clone)]
pub struct SyntaxTree {
    root: SyntaxNode,
    options: ParseOptions,

    too_large: bool,

    diagnostics: OnceCell<Rc<Diagnostics>>,
}

impl SyntaxTree {
    pub(crate) fn new(root: SyntaxNode, options: ParseOptions) -> Self {
        Self {
            root,
            options,
            too_large: false,
            diagnostics: OnceCell::new(),
        }
    }

    pub(crate) fn new_too_large(root: SyntaxNode, options: ParseOptions) -> Self {
        Self {
            too_large: true,
            ..Self::new(root, options)
        }
    }

    pub fn root(&self) -> &SyntaxNode {
        &self.root
    }

    pub fn options(&self) -> &ParseOptions {
        &self.options
    }

    pub fn is_too_large(&self) -> bool {
        self.too_large
    }

    pub(crate) fn set_root(&mut self, root: SyntaxNode, diagnostics: Rc<Diagnostics>) {
        self.root = root;
        self.diagnostics = OnceCell::new();
        let _ = self.diagnostics.set(diagnostics);
    }

    pub(crate) fn diagnostics(&self, compute: impl FnOnce() -> Diagnostics) -> Rc<Diagnostics> {
        self.diagnostics.get_or_init(|| Rc::new(compute())).clone()
    }

    pub fn emit(&self) -> String {
        itocore::emit_tokens!(&self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::SyntaxKind::*;
    use super::*;

    #[test]
    fn token_vs_node_split() {
        assert!(WHITESPACE.is_token());
        assert!(ERROR.is_token());
        assert!(DOCUMENT.is_node());
        assert!(INLINE_TABLE.is_node());
        assert!(!__LAST.is_node());
    }

    #[test]
    fn raw_round_trip() {
        use rowan::Language;
        for k in [WHITESPACE, BARE_KEY, COMMA, DOCUMENT, SCALAR] {
            assert_eq!(TomlLang::kind_from_raw(TomlLang::kind_to_raw(k)), k);
        }
    }
}
