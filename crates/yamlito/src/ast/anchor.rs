use std::collections::HashMap;

use rowan::{NodeOrToken, TextRange, WalkEvent};

use crate::ast::nodes::{AliasNode, AstNode, Document, Node};
use crate::ast::tag::{property_alone, property_before};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Anchor(SyntaxToken);

impl Anchor {
    pub(crate) fn from_token(token: SyntaxToken) -> Option<Self> {
        (token.kind() == SyntaxKind::ANCHOR).then_some(Self(token))
    }

    pub fn name(&self) -> &str {
        self.0.text().trim_start_matches('&')
    }

    pub fn token(&self) -> &SyntaxToken {
        &self.0
    }

    pub fn text_range(&self) -> TextRange {
        self.0.text_range()
    }

    pub fn node(&self) -> Option<Node> {
        let properties = self.0.parent()?;
        let mut next = properties.next_sibling_or_token();
        while let Some(el) = next {
            match el {
                NodeOrToken::Token(t) if t.kind().is_trivia() => next = t.next_sibling_or_token(),

                NodeOrToken::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => {
                    next = n.next_sibling_or_token();
                }
                NodeOrToken::Node(n) => return Node::cast(n),
                NodeOrToken::Token(_) => return None,
            }
        }
        None
    }
}

pub(crate) fn anchor_of(node: &SyntaxNode) -> Option<Anchor> {
    property_before(node, SyntaxKind::ANCHOR).and_then(Anchor::from_token)
}

pub(crate) fn anchor_of_properties_alone(parent: &SyntaxNode) -> Option<Anchor> {
    property_alone(parent, SyntaxKind::ANCHOR).and_then(Anchor::from_token)
}

pub(crate) fn bindings(scope: &SyntaxNode) -> Vec<(SyntaxToken, Option<Anchor>)> {
    let mut latest: HashMap<String, Anchor> = HashMap::new();
    let mut out = Vec::new();
    for event in scope.preorder_with_tokens() {
        match event {
            WalkEvent::Enter(NodeOrToken::Node(n)) if n.kind() == SyntaxKind::DOCUMENT => {
                latest.clear();
            }
            WalkEvent::Enter(NodeOrToken::Token(t)) => match t.kind() {
                SyntaxKind::ANCHOR => {
                    let anchor = Anchor(t);
                    latest.insert(anchor.name().to_string(), anchor);
                }
                SyntaxKind::ALIAS => {
                    let target = latest.get(t.text().trim_start_matches('*')).cloned();
                    out.push((t, target));
                }
                _ => {}
            },
            WalkEvent::Enter(NodeOrToken::Node(_)) | WalkEvent::Leave(_) => {}
        }
    }
    out
}

pub(crate) fn document_of(node: &SyntaxNode) -> SyntaxNode {
    let mut last = node.clone();
    for ancestor in node.ancestors() {
        if ancestor.kind() == SyntaxKind::DOCUMENT {
            return ancestor;
        }
        last = ancestor;
    }
    last
}

impl Node {
    pub fn anchor(&self) -> Option<Anchor> {
        match self {
            Node::Alias(_) => None,
            Node::BlockMapping(_)
            | Node::BlockSequence(_)
            | Node::FlowMapping(_)
            | Node::FlowSequence(_)
            | Node::Scalar(_) => anchor_of(self.syntax()),
        }
    }
}

impl Document {
    pub fn anchors(&self) -> Vec<Anchor> {
        self.syntax()
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .filter_map(Anchor::from_token)
            .collect()
    }
}

impl AliasNode {
    pub fn resolve(&self) -> Option<Anchor> {
        let token = self.alias_token()?;
        let name = token.text().trim_start_matches('*');
        let before = token.text_range().start();
        document_of(self.syntax())
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .take_while(|t| t.text_range().start() < before)
            .filter_map(Anchor::from_token)
            .filter(|a| a.name() == name)
            .last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Stream;

    fn documents(src: &str) -> Vec<Document> {
        let tree = crate::parse(src).expect("parse");
        Stream::cast(tree.root().clone())
            .unwrap()
            .documents()
            .collect()
    }

    fn aliases(doc: &Document) -> Vec<AliasNode> {
        doc.syntax()
            .descendants()
            .filter_map(AliasNode::cast)
            .collect()
    }

    #[test]
    fn anchors_are_listed_in_source_order_with_their_nodes() {
        let doc = &documents("a: &x 1\n&k b: &y [c, &z d]\ne: &x\n")[0];
        let anchors = doc.anchors();
        let names: Vec<&str> = anchors.iter().map(Anchor::name).collect();
        assert_eq!(names, ["x", "k", "y", "z", "x"]);
        let texts: Vec<String> = anchors
            .iter()
            .map(|a| a.node().unwrap().syntax().text().to_string())
            .collect();
        assert_eq!(texts, ["1", "b", "[c, &z d]", "d", ""]);
        assert_eq!(u32::from(anchors[1].text_range().start()), 8);
    }

    #[test]
    fn an_anchor_reaches_its_node_across_a_tag_line() {
        let doc = &documents("key: &anchor\n !!map\n  a: b\n")[0];
        let anchor = &doc.anchors()[0];
        let node = anchor.node().unwrap();
        assert!(matches!(node, Node::BlockMapping(_)));
        assert_eq!(anchor_of(node.syntax()).as_ref(), Some(anchor));
        assert_eq!(node.anchor().as_ref(), Some(anchor));

        assert!(node.properties().unwrap().anchor().is_none());
    }

    #[test]
    fn an_anchor_on_an_empty_document_is_on_a_null_node() {
        let doc = &documents("--- &a\n...\n")[0];
        assert_eq!(doc.anchors().len(), 1);
        let node = doc.anchors()[0].node().unwrap();
        assert!(matches!(&node, Node::Scalar(s) if s.is_null()));
        assert_eq!(anchor_of(node.syntax()), Some(doc.anchors()[0].clone()));
        assert_eq!(
            anchor_of_properties_alone(doc.syntax()),
            Some(doc.anchors()[0].clone())
        );
    }

    #[test]
    fn an_alias_binds_to_the_most_recent_anchor_of_its_name() {
        let doc = &documents("- &a 1\n- *a\n- &a 2\n- *a\n- *b\n")[0];
        let found: Vec<Option<u32>> = aliases(doc)
            .iter()
            .map(|a| a.resolve().map(|x| x.text_range().start().into()))
            .collect();
        assert_eq!(found, [Some(2), Some(14), None]);
        let bound: Vec<Option<u32>> = bindings(doc.syntax())
            .iter()
            .map(|(_, a)| a.as_ref().map(|x| x.text_range().start().into()))
            .collect();
        assert_eq!(bound, found);
    }

    #[test]
    fn anchors_do_not_reach_across_documents() {
        let docs = documents("a: &x 1\n---\nb: *x\n");
        assert!(aliases(&docs[1])[0].resolve().is_none());
        let tree_root = docs[0].syntax().parent().unwrap();
        assert!(bindings(&tree_root)[0].1.is_none());
    }

    #[test]
    fn a_recursive_alias_resolves_to_the_anchor_around_it() {
        let doc = &documents("&a [*a]\n")[0];
        let alias = &aliases(doc)[0];
        let anchor = alias.resolve().unwrap();
        let node = anchor.node().unwrap();
        assert!(
            node.syntax()
                .text_range()
                .contains_range(alias.syntax().text_range())
        );
    }
}
