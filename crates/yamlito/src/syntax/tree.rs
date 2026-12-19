use crate::syntax::SyntaxNode;

#[derive(Debug, Clone)]
pub struct SyntaxTree {
    root: SyntaxNode,
}

impl SyntaxTree {
    pub(crate) fn new(root: SyntaxNode) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &SyntaxNode {
        &self.root
    }

    pub(crate) fn set_root(&mut self, root: SyntaxNode) {
        self.root = root;
    }

    pub fn emit(&self) -> String {
        itocore::emit_tokens!(&self.root)
    }
}
