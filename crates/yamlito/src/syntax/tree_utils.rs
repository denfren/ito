use rowan::NodeOrToken;

use crate::syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};

pub(crate) fn first_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    let mut child = node.first_child_or_token();
    while let Some(el) = child {
        let found = match &el {
            NodeOrToken::Token(t) => Some(t.clone()),
            NodeOrToken::Node(n) => first_token(n),
        };
        if found.is_some() {
            return found;
        }
        child = el.next_sibling_or_token();
    }
    None
}

pub(crate) fn last_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    let mut child = node.last_child_or_token();
    while let Some(el) = child {
        let found = match &el {
            NodeOrToken::Token(t) => Some(t.clone()),
            NodeOrToken::Node(n) => last_token(n),
        };
        if found.is_some() {
            return found;
        }
        child = el.prev_sibling_or_token();
    }
    None
}

pub(crate) fn next_token(token: &SyntaxToken) -> Option<SyntaxToken> {
    let mut el = SyntaxElement::from(token.clone());
    loop {
        let mut next = el.next_sibling_or_token();
        while next.is_none() {
            el = el.parent()?.into();
            next = el.next_sibling_or_token();
        }
        el = next?;
        let found = match &el {
            NodeOrToken::Token(t) => Some(t.clone()),
            NodeOrToken::Node(n) => first_token(n),
        };
        if found.is_some() {
            return found;
        }
    }
}

pub(crate) fn prev_token(token: &SyntaxToken) -> Option<SyntaxToken> {
    let mut el = SyntaxElement::from(token.clone());
    loop {
        let mut prev = el.prev_sibling_or_token();
        while prev.is_none() {
            el = el.parent()?.into();
            prev = el.prev_sibling_or_token();
        }
        el = prev?;
        let found = match &el {
            NodeOrToken::Token(t) => Some(t.clone()),
            NodeOrToken::Node(n) => last_token(n),
        };
        if found.is_some() {
            return found;
        }
    }
}

pub(crate) fn is_key_position(scalar: &SyntaxNode) -> bool {
    let Some(parent) = scalar.parent() else {
        return false;
    };
    if !matches!(
        parent.kind(),
        SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY
    ) {
        return false;
    }
    parent
        .children()
        .find(|n| n.kind() != SyntaxKind::NODE_PROPERTIES)
        .is_some_and(|first| first == *scalar)
}

pub(crate) fn contains_block_scalar(node: &SyntaxNode) -> bool {
    for ev in node.preorder_with_tokens() {
        let rowan::WalkEvent::Enter(NodeOrToken::Token(t)) = ev else {
            continue;
        };
        if matches!(
            t.kind(),
            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
        ) {
            return true;
        }
    }
    false
}

pub(crate) fn is_block_entry(n: &SyntaxNode) -> bool {
    matches!(
        n.kind(),
        SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::BLOCK_SEQUENCE_ENTRY
    )
}

pub(crate) fn first_content(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| !t.kind().is_trivia())
}

pub(crate) fn last_content(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
        .last()
}

pub(crate) fn line_start(src: &str, offset: usize) -> usize {
    let start = itocore::text::line_start(src, offset, crate::shared::LINE_BREAKS);
    let bom = itocore::text::bom_len(&src[start..]);
    if bom > 0 && offset >= start + bom {
        start + bom
    } else {
        start
    }
}
