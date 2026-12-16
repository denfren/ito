mod anchor;
mod collections;
mod comment;
mod duplicates;
mod gap;
mod nodes;
mod path;
mod scalar;
mod tag;

pub use anchor::Anchor;
pub(crate) use anchor::{anchor_of, anchor_of_properties_alone, bindings, document_of};
pub use collections::{Entry, Mapping, Sequence};
pub use comment::{CommentError, CommentErrorKind, CommentSlot};
pub(crate) use comment::{leading_span, read_key, read_leading, read_trailing, trailing_span};
pub use duplicates::{Duplicate, duplicates};
pub(crate) use gap::{Gap, GapSlot, Line as GapLine, Resolve, gap_of, resolve as resolve_gap};
pub use gap::{trivia_after, trivia_before, trivia_inside};
pub(crate) use nodes::entry_pair;
pub use nodes::{
    AliasNode, AstNode, BlockMapping, BlockMappingEntry, BlockSequence, BlockSequenceEntry,
    Directives, Document, FlowMapping, FlowMappingEntry, FlowSequence, FlowSequenceEntry, Node,
    NodeProperties, Stream, Tag, documents, root, stream,
};
pub(crate) use path::{Located, Missing, entries, is_mapping, is_sequence, locate};
pub use path::{PathError, children, get, key_comment, leading_comment, trailing_comment};
pub use scalar::{Scalar, ScalarStyle};
pub(crate) use tag::{
    CORE_PREFIX, TagError, TagHandles, tag_of, tag_of_properties_alone, tag_text,
};
