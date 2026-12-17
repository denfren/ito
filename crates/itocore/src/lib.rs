pub mod comment;
pub mod commit;
mod cst;
pub mod error;
pub mod fragment;
pub mod key;
pub mod layout;
pub mod limits;
pub mod path;
pub mod pos;
pub mod text;
pub mod trivia;

pub use comment::{CommentError, CommentErrorKind, CommentHint, CommentSlot, check_comment_text};
pub use commit::TextEdit;
pub use error::{
    AmbiguousKey, Classify, ErrorClass, IndexOutOfRange, InputKind, Internal, InvalidInput,
    KeyExists, KeyTypeMismatch, Located, NodeKind, NotFound, Occurrence, Unrepresentable,
    WrongKind,
};
pub use fragment::Fragment;
pub use key::{Key, KeyBuf, KeyKind, UnsupportedKey};
pub use layout::{Newline, TooWide};
pub use limits::{DEFAULT_MAX_DEPTH, MAX_ERRORS, depth, exceeds_depth};
pub use path::{Children, DisplayPath, Seg, SegBuf, describe, describe_buf, segs, to_bufs};
pub use pos::{LineCol, TextLen, TextRange, TextSize, line_col, text_range, text_size, word_range};
pub use trivia::{
    BlankPolicy, RemoveOptions, TriviaError, TriviaErrorKind, check_trivia_lines,
    check_trivia_lines_with, not_trivia_in_lines, trivia_line_col,
};
