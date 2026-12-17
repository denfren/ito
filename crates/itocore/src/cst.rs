#[macro_export]
macro_rules! rowan_language {
    ($lang:ident, $kind:ty) => {
        impl ::rowan::Language for $lang {
            type Kind = $kind;

            fn kind_from_raw(raw: ::rowan::SyntaxKind) -> $kind {
                <$kind as ::core::convert::TryFrom<u16>>::try_from(raw.0)
                    .expect("invalid SyntaxKind raw value")
            }

            fn kind_to_raw(kind: $kind) -> ::rowan::SyntaxKind {
                ::rowan::SyntaxKind(kind as u16)
            }
        }
    };
}

#[macro_export]
macro_rules! emit_tokens {
    ($node:expr) => {{
        let mut out = String::with_capacity(usize::from($node.text_range().len()));
        for ev in $node.preorder_with_tokens() {
            if let ::rowan::WalkEvent::Enter(::rowan::NodeOrToken::Token(t)) = ev {
                out.push_str(t.text());
            }
        }
        out
    }};
}

#[macro_export]
macro_rules! syntax_kind_split {
    ($first_node:ident) => {
        pub fn is_token(self) -> bool {
            (self as u16) < (Self::$first_node as u16)
        }

        pub fn is_node(self) -> bool {
            !self.is_token() && self != Self::__LAST
        }
    };
}

#[macro_export]
macro_rules! ast_node_trait {
    () => {
        pub trait AstNode: Sized {
            fn cast(node: SyntaxNode) -> Option<Self>;

            fn syntax(&self) -> &SyntaxNode;

            fn text_range(&self) -> ::rowan::TextRange {
                self.syntax().text_range()
            }
        }
    };
}

#[macro_export]
macro_rules! ast_node {
    ($(#[$m:meta])* $name:ident, $($kind:ident)|+) => {
        $(#[$m])*
        pub struct $name(pub(crate) SyntaxNode);

        impl AstNode for $name {
            fn cast(node: SyntaxNode) -> Option<Self> {
                matches!(node.kind(), $(SyntaxKind::$kind)|+).then_some(Self(node))
            }

            fn syntax(&self) -> &SyntaxNode {
                &self.0
            }
        }
    };
}
