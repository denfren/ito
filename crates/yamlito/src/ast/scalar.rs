use crate::ast::nodes::{AstNode, NodeProperties};
use crate::syntax::tree_utils::prev_token;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

pub use crate::quoting::ScalarStyle;

#[repr(transparent)]
#[derive(Debug, Clone)]
pub struct Scalar(pub(crate) SyntaxNode);

impl AstNode for Scalar {
    fn cast(n: SyntaxNode) -> Option<Self> {
        matches!(n.kind(), SyntaxKind::SCALAR | SyntaxKind::NULL_SCALAR).then_some(Self(n))
    }
    fn syntax(&self) -> &SyntaxNode {
        &self.0
    }
}

impl Scalar {
    pub fn is_null(&self) -> bool {
        self.0.kind() == SyntaxKind::NULL_SCALAR
    }

    pub fn token(&self) -> Option<SyntaxToken> {
        self.scalar_tokens().last()
    }

    fn scalar_tokens(&self) -> impl Iterator<Item = SyntaxToken> + use<> {
        self.0.children_with_tokens().filter_map(|el| {
            el.into_token().filter(|t| {
                matches!(
                    t.kind(),
                    SyntaxKind::PLAIN_SCALAR
                        | SyntaxKind::SINGLE_QUOTED_SCALAR
                        | SyntaxKind::DOUBLE_QUOTED_SCALAR
                        | SyntaxKind::LITERAL_SCALAR
                        | SyntaxKind::FOLDED_SCALAR
                )
            })
        })
    }

    pub fn style(&self) -> Option<ScalarStyle> {
        self.token().map(|t| match t.kind() {
            SyntaxKind::PLAIN_SCALAR => ScalarStyle::Plain,
            SyntaxKind::SINGLE_QUOTED_SCALAR => ScalarStyle::SingleQuoted,
            SyntaxKind::DOUBLE_QUOTED_SCALAR => ScalarStyle::DoubleQuoted,
            SyntaxKind::LITERAL_SCALAR => ScalarStyle::Literal,
            SyntaxKind::FOLDED_SCALAR => ScalarStyle::Folded,
            _ => unreachable!(),
        })
    }

    pub fn text(&self) -> Option<String> {
        let mut tokens = self.scalar_tokens();
        let mut raw = tokens.next()?.text().to_string();
        for token in tokens {
            raw.push_str(token.text());
        }
        Some(raw)
    }

    pub(crate) fn block_parent_indent(&self) -> usize {
        let mut cur = self.0.parent();
        while let Some(node) = cur {
            if matches!(
                node.kind(),
                SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
            ) {
                return collection_column(&node);
            }
            cur = node.parent();
        }
        0
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }
}

pub(crate) fn preceding_properties(n: &SyntaxNode) -> Option<NodeProperties> {
    let mut cur = n.prev_sibling_or_token();
    while let Some(el) = cur {
        match el {
            rowan::NodeOrToken::Token(t) if t.kind().is_trivia() => {
                cur = t.prev_sibling_or_token();
            }
            rowan::NodeOrToken::Node(node) if node.kind() == SyntaxKind::NODE_PROPERTIES => {
                return NodeProperties::cast(node);
            }
            _ => return None,
        }
    }
    None
}

fn collection_column(node: &crate::SyntaxNode) -> usize {
    let first = node
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| !t.kind().is_trivia());
    let mut column = 0;

    let mut prev = first.and_then(|t| prev_token(&t));
    while let Some(token) = prev {
        let text = token.text();
        if let Some(at) = text.rfind('\n') {
            return column + text[at + 1..].chars().count();
        }
        column += text.chars().count();
        prev = prev_token(&token);
    }
    column
}
