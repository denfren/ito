use crate::ast::comment::CommentError;
use rowan::TextRange;

use crate::ast::nodes::{
    AstNode, BlockMapping, BlockMappingEntry, BlockSequence, BlockSequenceEntry, FlowMapping,
    FlowMappingEntry, FlowSequence, FlowSequenceEntry, Node,
};
use crate::{SyntaxNode, SyntaxTree};

pub trait Entry {
    fn key(&self) -> Option<Node>;

    fn value(&self) -> Option<Node>;

    fn leading_comment(&self) -> Option<String>;

    fn set_leading_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError>;

    fn remove_leading_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError>;

    fn key_comment(&self) -> Option<String>;

    fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError>;

    fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError>;

    fn trailing_comment(&self) -> Option<String>;

    fn set_trailing_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError>;

    fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError>;
}

macro_rules! impl_entry {
    ($ty:ty, key = $key:expr) => {
        impl Entry for $ty {
            fn key(&self) -> Option<Node> {
                #[allow(clippy::redundant_closure_call)]
                $key(self)
            }
            fn value(&self) -> Option<Node> {
                <$ty>::value(self)
            }
            fn leading_comment(&self) -> Option<String> {
                <$ty>::leading_comment(self)
            }
            fn set_leading_comment(
                &self,
                tree: &mut SyntaxTree,
                text: &str,
            ) -> Result<(), CommentError> {
                <$ty>::set_leading_comment(self, tree, text)
            }
            fn remove_leading_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
                <$ty>::remove_leading_comment(self, tree)
            }
            fn key_comment(&self) -> Option<String> {
                <$ty>::key_comment(self)
            }
            fn set_key_comment(
                &self,
                tree: &mut SyntaxTree,
                text: &str,
            ) -> Result<(), CommentError> {
                <$ty>::set_key_comment(self, tree, text)
            }
            fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
                <$ty>::remove_key_comment(self, tree)
            }
            fn trailing_comment(&self) -> Option<String> {
                <$ty>::trailing_comment(self)
            }
            fn set_trailing_comment(
                &self,
                tree: &mut SyntaxTree,
                text: &str,
            ) -> Result<(), CommentError> {
                <$ty>::set_trailing_comment(self, tree, text)
            }
            fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
                <$ty>::remove_trailing_comment(self, tree)
            }
        }
    };
}

impl_entry!(BlockMappingEntry, key = |e: &BlockMappingEntry| e.key());
impl_entry!(FlowMappingEntry, key = |e: &FlowMappingEntry| e.key());
impl_entry!(BlockSequenceEntry, key = |_: &BlockSequenceEntry| None);
impl_entry!(FlowSequenceEntry, key = |_: &FlowSequenceEntry| None);

pub trait Mapping {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn pairs(&self) -> Box<dyn Iterator<Item = (Option<Node>, Option<Node>)> + '_>;

    fn entry_ranges(&self) -> Box<dyn Iterator<Item = TextRange> + '_>;

    fn values(&self) -> Box<dyn Iterator<Item = Node> + '_> {
        Box::new(self.pairs().filter_map(|(_, v)| v))
    }
}

pub trait Sequence {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn iter(&self) -> Box<dyn Iterator<Item = Node> + '_>;
}

fn pair_of(entry: &SyntaxNode) -> (Option<Node>, Option<Node>) {
    crate::ast::nodes::entry_pair(entry)
}

impl Mapping for BlockMapping {
    fn len(&self) -> usize {
        self.entries().count()
    }
    fn pairs(&self) -> Box<dyn Iterator<Item = (Option<Node>, Option<Node>)> + '_> {
        Box::new(self.entries().map(|e| pair_of(e.syntax())))
    }
    fn entry_ranges(&self) -> Box<dyn Iterator<Item = TextRange> + '_> {
        Box::new(self.entries().map(|e| e.text_range()))
    }
}

impl Mapping for FlowMapping {
    fn len(&self) -> usize {
        self.entries().count()
    }
    fn pairs(&self) -> Box<dyn Iterator<Item = (Option<Node>, Option<Node>)> + '_> {
        Box::new(self.entries().map(|e| pair_of(e.syntax())))
    }
    fn entry_ranges(&self) -> Box<dyn Iterator<Item = TextRange> + '_> {
        Box::new(self.entries().map(|e| e.text_range()))
    }
}

impl Sequence for BlockSequence {
    fn len(&self) -> usize {
        self.entries().count()
    }
    fn iter(&self) -> Box<dyn Iterator<Item = Node> + '_> {
        Box::new(self.entries().filter_map(|e| e.value()))
    }
}

impl Sequence for FlowSequence {
    fn len(&self) -> usize {
        self.entries().count()
    }
    fn iter(&self) -> Box<dyn Iterator<Item = Node> + '_> {
        Box::new(self.entries().filter_map(|e| e.value()))
    }
}
