use rowan::NodeOrToken;

use crate::syntax::{SyntaxKind, SyntaxNode};

mod anchor;
mod collection;
mod convert;
mod document;
mod entry;
mod flow;
pub(crate) mod handle;
pub(crate) mod paths;
mod placement;
mod reorder;
pub(crate) mod reparse;
mod replace;
mod restyle;
mod seq;
mod style;
mod transfer;
mod trivia;
mod units;
mod written;

pub use convert::CollectionStyle;
pub use document::{
    insert_document, move_document, push_document, remove_document, reorder_documents,
    set_document_root,
};
pub use paths::{
    insert_element, insert_member, move_element, move_entry_to, move_member, remove, remove_anchor,
    remove_key_comment, remove_leading_comment, remove_trailing_comment, remove_with, rename_key,
    reorder_entries, set, set_anchor, set_collection_style, set_key_comment, set_leading_comment,
    set_scalar_style, set_trailing_comment, set_value_placement, sort_members, sort_members_by,
    value_placement,
};
pub use placement::ValuePlacement;
pub use reorder::{SortItem, SortOrder};
pub use transfer::MovedEntry;
pub use trivia::{set_trivia_after, set_trivia_before, set_trivia_inside};

pub mod node {
    pub use super::anchor::{remove_anchor, set_anchor};
    pub use super::convert::set_collection_style;
    pub use super::entry::{
        insert_member, push_member, remove_member, remove_member_if_present, remove_member_with,
    };
    pub use super::placement::{set_value_placement, value_placement};
    pub use super::reorder::{
        move_entry, reorder_entries, sort_items, sort_members, sort_members_by,
    };
    pub use super::replace::{rename_key, rename_key_at, replace_value};
    pub use super::restyle::set_scalar_style;
    pub use super::seq::{
        insert_element, push_element, remove_element, remove_element_if_present,
        remove_element_with,
    };
    pub use super::transfer::move_entry_to;
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EditError {
    #[error(transparent)]
    NotFound(#[from] itocore::NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] itocore::IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] itocore::WrongKind),

    #[error(transparent)]
    KeyTypeMismatch(#[from] itocore::KeyTypeMismatch),

    #[error(transparent)]
    AmbiguousKey(Box<crate::AmbiguousKey>),

    #[error(transparent)]
    KeyExists(#[from] itocore::KeyExists),

    #[error("key {key} already exists at {}", crate::path::describe_buf(path))]
    ComplexKeyExists {
        path: Vec<crate::SegBuf>,

        key: crate::Value,
    },

    #[error(transparent)]
    InvalidInput(#[from] itocore::InvalidInput),

    #[error(transparent)]
    Unrepresentable(#[from] itocore::Unrepresentable),

    #[error(transparent)]
    Comment(#[from] crate::ast::CommentError),

    #[error(transparent)]
    Trivia(#[from] itocore::TriviaError),

    #[error(transparent)]
    Layout(#[from] crate::LayoutError),

    #[error(
        "the edit target is not part of the tree (it predates an earlier edit); take it from the tree again"
    )]
    StaleTarget,

    #[error("the root of a document cannot be removed (remove_document removes the document)")]
    RemoveRoot,

    #[error(transparent)]
    Internal(#[from] itocore::Internal),
}

impl EditError {
    pub(crate) fn internal(message: impl Into<String>) -> Self {
        EditError::Internal(itocore::Internal::new(message))
    }

    pub(crate) fn unrepresentable(operation: &'static str, reason: impl Into<String>) -> Self {
        EditError::Unrepresentable(itocore::Unrepresentable::new(operation, reason))
    }

    pub(crate) fn layout(operation: &'static str, what: &str) -> Self {
        Self::unrepresentable(operation, format!("unsupported layout ({what})"))
    }

    pub(crate) fn wrong_kind(node: &SyntaxNode, expected: &'static [itocore::NodeKind]) -> Self {
        EditError::WrongKind(itocore::WrongKind::new(
            path_of(node),
            expected,
            crate::shared::node_kind(node.kind()),
        ))
    }

    pub(crate) fn out_of_range(collection: &SyntaxNode, index: usize, len: usize) -> Self {
        EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
            path_of(collection),
            index,
            len,
        ))
    }

    pub(crate) fn key_exists(mapping: &SyntaxNode, key: &crate::Value) -> Self {
        let path = path_of(mapping);
        match crate::keymatch::value_key(key) {
            Some(k) => EditError::KeyExists(itocore::KeyExists::new(path, k.to_buf())),
            None => EditError::ComplexKeyExists {
                path,
                key: key.clone(),
            },
        }
    }
}

impl From<crate::AmbiguousKey> for EditError {
    fn from(e: crate::AmbiguousKey) -> Self {
        EditError::AmbiguousKey(Box::new(e))
    }
}

impl From<crate::BuildError> for EditError {
    fn from(e: crate::BuildError) -> Self {
        use crate::BuildError;
        match e {
            BuildError::InvalidAnchorName { name } => {
                EditError::InvalidInput(itocore::InvalidInput::name(
                    name,
                    "an anchor or alias name must not be empty and must not contain white \
                     space, a control character or one of `,[]{}`",
                ))
            }
            BuildError::Layout(e) => EditError::Layout(e),
            BuildError::Unparseable(e) => EditError::internal(format!(
                "the text written for the value does not parse: {e}"
            )),
            other => EditError::InvalidInput(itocore::InvalidInput::value(other.to_string())),
        }
    }
}

itocore::delegate_classify!(EditError {
    NotFound, IndexOutOfRange, WrongKind, KeyTypeMismatch, AmbiguousKey, KeyExists, InvalidInput, Unrepresentable, Comment, Trivia, Layout, Internal;
    Self::ComplexKeyExists { .. } => itocore::ErrorClass::Conflict,
    Self::StaleTarget | Self::RemoveRoot => itocore::ErrorClass::InvalidInput,
});

pub(crate) fn path_of(node: &SyntaxNode) -> Vec<crate::SegBuf> {
    use crate::SegBuf;
    let mut steps = Vec::new();
    let mut document = None;
    for ancestor in node.ancestors() {
        match ancestor.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY
            | SyntaxKind::FLOW_MAPPING_ENTRY
            | SyntaxKind::BLOCK_SEQUENCE_ENTRY
            | SyntaxKind::FLOW_SEQUENCE_ENTRY => {
                if let Some(parent) = ancestor.parent() {
                    let index = crate::ast::entries(&parent)
                        .position(|e| e == ancestor)
                        .unwrap_or(0);
                    steps.push(SegBuf::Index(index));
                }
            }
            SyntaxKind::DOCUMENT => {
                if let Some(stream) = ancestor.parent() {
                    document = stream
                        .children()
                        .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
                        .position(|d| d == ancestor);
                }
            }
            _ => {}
        }
    }
    if let Some(i) = document.filter(|&i| i > 0) {
        steps.push(SegBuf::Document(i));
    }
    steps.reverse();
    steps
}

pub(crate) fn index_path(node: &SyntaxNode) -> Vec<usize> {
    let mut path = Vec::new();
    let mut cur = node.clone();
    while let Some(parent) = cur.parent() {
        path.push(cur.index());
        cur = parent;
    }
    path.reverse();
    path
}

pub(crate) fn node_at_path(root: &SyntaxNode, path: &[usize]) -> Option<SyntaxNode> {
    let mut cur = root.clone();
    for &i in path {
        cur = match cur.children_with_tokens().nth(i) {
            Some(NodeOrToken::Node(n)) => n,
            _ => return None,
        };
    }
    Some(cur)
}
