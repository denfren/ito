use crate::SyntaxTree;
use crate::edit::{EditError, index_path, node_at_path};
use crate::syntax::{SyntaxKind, SyntaxNode};

pub(crate) fn live(tree: &SyntaxTree, node: &SyntaxNode) -> Result<SyntaxNode, EditError> {
    let root = node.ancestors().last().unwrap_or_else(|| node.clone());
    if &root == tree.root() {
        return Ok(node.clone());
    }
    node_at_path(tree.root(), &index_path(node))
        .filter(|live| live.kind() == node.kind())
        .ok_or(EditError::StaleTarget)
}

fn children(node: &SyntaxNode, skip_props: bool) -> impl Iterator<Item = SyntaxNode> {
    node.children()
        .filter(move |c| !(skip_props && c.kind() == SyntaxKind::NODE_PROPERTIES))
}

pub(crate) fn node_path(node: &SyntaxNode, skip_props: bool) -> Vec<usize> {
    let mut path = Vec::new();
    let mut cur = node.clone();
    while let Some(parent) = cur.parent() {
        path.push(
            children(&parent, skip_props)
                .take_while(|c| c != &cur)
                .count(),
        );
        cur = parent;
    }
    path.reverse();
    path
}

pub(crate) fn node_at_node_path(
    root: &SyntaxNode,
    path: &[usize],
    skip_props: bool,
) -> Option<SyntaxNode> {
    path.iter()
        .try_fold(root.clone(), |node, &i| children(&node, skip_props).nth(i))
}

pub(crate) fn relocate(
    new: &SyntaxNode,
    path: &[usize],
    skip_props: bool,
    pred: impl FnOnce(&SyntaxNode) -> bool,
    what: &str,
) -> Result<SyntaxNode, String> {
    node_at_node_path(new, path, skip_props)
        .filter(pred)
        .ok_or_else(|| format!("{what} is not where it was"))
}
