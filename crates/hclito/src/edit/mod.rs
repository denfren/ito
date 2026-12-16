use std::hash::{Hash, Hasher};

use itocore::commit::{ErrorKey, SpliceMap, check};
use itocore::{
    AmbiguousKey, Fragment, IndexOutOfRange, Internal, InvalidInput, KeyExists, NodeKind, NotFound,
    Unrepresentable, UnsupportedKey, WrongKind,
};

use crate::ParseOptions;
use crate::diag;
use crate::error::{CommentError, KeyError, ParseError, TriviaError};
use crate::layout::{LayoutError, LayoutOptions};
use crate::path::{Seg, to_bufs};
use crate::syntax::{DiagKey, SyntaxTree};
use crate::value::Value;

mod comment;
pub mod plan;
mod trivia;
pub use itocore::{BlankPolicy, RemoveOptions};
pub use trivia::{set_trivia_after, set_trivia_before, set_trivia_inside};

impl<'a> From<&'a Value> for Fragment<'a, Value> {
    fn from(v: &'a Value) -> Self {
        Fragment::Value(v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: usize,

    pub end: usize,

    pub text: String,
}

impl TextEdit {
    pub(crate) fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::replace(at, at, text)
    }

    pub(crate) fn replace(start: usize, end: usize, text: impl Into<String>) -> Self {
        Self {
            start,
            end,
            text: text.into(),
        }
    }

    pub(crate) fn delete(start: usize, end: usize) -> Self {
        Self::replace(start, end, "")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EditError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    AmbiguousKey(#[from] AmbiguousKey),

    #[error(transparent)]
    KeyExists(#[from] KeyExists),

    #[error(transparent)]
    UnsupportedKey(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidInput(#[from] InvalidInput),

    #[error("invalid layout: {0}")]
    Layout(#[from] LayoutError),

    #[error(transparent)]
    Unrepresentable(#[from] Unrepresentable),

    #[error(transparent)]
    Comment(#[from] CommentError),

    #[error(transparent)]
    Trivia(#[from] TriviaError),

    #[error("the document itself cannot be removed")]
    RemoveRoot,

    #[error("the path runs through a value that does not parse: {source}")]
    UnparsableValue { source: ParseError },

    #[error("invalid text edits: {reason}")]
    InvalidEdits { reason: String },

    #[error("the edit would produce invalid HCL: {source}")]
    WouldBreak { source: ParseError },

    #[error(transparent)]
    Internal(#[from] Internal),
}

itocore::delegate_classify!(EditError {
    NotFound, IndexOutOfRange, WrongKind, AmbiguousKey, KeyExists, UnsupportedKey, InvalidInput, Layout, Unrepresentable, Comment, Trivia, Internal;
    Self::UnparsableValue { .. } => itocore::ErrorClass::Address,
    Self::RemoveRoot | Self::InvalidEdits { .. } | Self::WouldBreak { .. } => itocore::ErrorClass::InvalidInput,
});

impl From<KeyError> for EditError {
    fn from(e: KeyError) -> Self {
        match e {
            KeyError::NotFound(e) => e.into(),
            KeyError::IndexOutOfRange(e) => e.into(),
            KeyError::WrongKind(e) => e.into(),
            KeyError::Ambiguous(e) => e.into(),
            KeyError::Unsupported(e) => e.into(),
            KeyError::InvalidPath(e) => e.into(),
            KeyError::UnparsableValue { source } => EditError::UnparsableValue { source },
        }
    }
}

impl EditError {
    pub(crate) fn not_found(path: &[Seg<'_>]) -> Self {
        NotFound::new(to_bufs(path)).into()
    }

    pub(crate) fn key_exists(path: &[Seg<'_>], key: &str) -> Self {
        KeyExists::new(to_bufs(path), key).into()
    }

    pub(crate) fn invalid_name(name: &str) -> Self {
        InvalidInput::name(name, "a name here must be an identifier").into()
    }

    pub(crate) fn index_out_of_range(path: &[Seg<'_>], index: usize, len: usize) -> Self {
        IndexOutOfRange::new(to_bufs(path), index, len).into()
    }

    pub(crate) fn wrong_kind(
        path: &[Seg<'_>],
        expected: &'static [NodeKind],
        found: NodeKind,
    ) -> Self {
        WrongKind::new(to_bufs(path), expected, found).into()
    }

    pub(crate) fn fragment(reason: impl Into<String>) -> Self {
        InvalidInput::value(reason).into()
    }

    pub(crate) fn fragment_parse(e: ParseError) -> Self {
        InvalidInput::value(e.message).at(e.offset).into()
    }

    pub(crate) fn unplaceable(operation: &'static str, reason: impl Into<String>) -> Self {
        Unrepresentable::new(operation, reason).into()
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Internal::new(message).into()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub layout: LayoutOptions,
    pub parse: ParseOptions,
}

impl Options {
    pub(crate) fn of(tree: &SyntaxTree, layout: &LayoutOptions) -> Self {
        Self {
            layout: layout.clone(),
            parse: *tree.parse_options(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Planned,
    Caller,
}

fn key_of(e: &ParseError) -> DiagKey {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    e.message.hash(&mut h);
    ErrorKey::new((e.kind, h.finish()), e.offset)
}

fn keys_of(tree: &SyntaxTree, text: &str) -> std::rc::Rc<[DiagKey]> {
    tree.diag_keys
        .get_or_init(|| diag::uncapped(tree, text).iter().map(key_of).collect())
        .clone()
}

pub(crate) fn apply_checked(
    text: &str,
    tree: &SyntaxTree,
    edits: Vec<TextEdit>,
    origin: Origin,
) -> Result<SyntaxTree, EditError> {
    if tree.is_too_large() {
        return Err(InvalidInput::new(
            itocore::InputKind::Value,
            "the document is larger than 4 GiB and was not read, so it cannot be edited",
        )
        .into());
    }
    let (out, map) = itocore::commit::apply_splices(
        text,
        edits.iter().map(|e| (e.start..e.end, e.text.as_str())),
    )
    .map_err(|e| EditError::InvalidEdits {
        reason: e.to_string(),
    })?;
    check_result(text, tree, out, &map, origin, &edits)
}

fn check_result(
    text: &str,
    tree: &SyntaxTree,
    out: String,
    map: &SpliceMap,
    origin: Origin,
    edits: &[TextEdit],
) -> Result<SyntaxTree, EditError> {
    let o = tree.parse_options();
    let before = keys_of(tree, text);
    let (next, _) = crate::structure::parse(&out, o, crate::ParseOptions::MAX_ERRORS);
    let after_errors = diag::uncapped(&next, &out);
    let after: std::rc::Rc<[DiagKey]> = after_errors.iter().map(key_of).collect();
    let result = check(&before, &after, map);
    if let Some(i) = result.first_new() {
        let culprit = after_errors[i].clone();

        return Err(match origin {
            Origin::Planned if before.is_empty() => EditError::internal(format!(
                "a planned edit would add an error ({culprit}); edits: {edits:?}"
            )),
            Origin::Planned => EditError::unplaceable(
                "edit",
                format!("the document has errors, and the result would have a new one: {culprit}"),
            ),
            Origin::Caller => EditError::WouldBreak { source: culprit },
        });
    }
    let _ = next.diag_keys.set(after);
    Ok(next)
}

pub fn apply(tree: &mut SyntaxTree, edits: Vec<TextEdit>) -> Result<(), EditError> {
    let text = tree.emit();
    *tree = apply_checked(&text, tree, edits, Origin::Caller)?;
    Ok(())
}

fn run(
    tree: &mut SyntaxTree,
    f: impl FnOnce(&str, &SyntaxTree) -> plan::Plan,
) -> Result<(), EditError> {
    let text = tree.emit();
    let edits = f(&text, tree)?;
    *tree = apply_checked(&text, tree, edits, Origin::Planned)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SortOrder {
    #[default]
    Ascending,

    Descending,
}

macro_rules! free_fns {
    ($($(#[$m:meta])* fn $name:ident $(<$lt:lifetime>)? ($($arg:ident: $ty:ty),*) => ($($call:expr),*);)*) => {$(
        $(#[$m])*
        pub fn $name $(<$lt>)? (tree: &mut SyntaxTree, $($arg: $ty),*) -> Result<(), EditError> {
            run(tree, |t, tr| plan::$name(t, tr, $($call),*))
        }
    )*};
}

macro_rules! edit_ops {
    ($emit:ident) => {
        $emit! {

            fn set<'v>(path: &[Seg<'_>], value: impl Into<Fragment<'v, Value>>, layout: &LayoutOptions)
                => (path, value.into(), layout);

            fn insert_member<'v>(
                parent: &[Seg<'_>],
                key: &str,
                value: impl Into<Fragment<'v, Value>>,
                index: Option<usize>,
                layout: &LayoutOptions
            ) => (parent, key, value.into(), index, layout);

            fn insert_element<'v>(
                parent: &[Seg<'_>],
                value: impl Into<Fragment<'v, Value>>,
                index: Option<usize>,
                layout: &LayoutOptions
            ) => (parent, value.into(), index, layout);

            fn insert_item(
                parent: &[Seg<'_>],
                item: &str,
                index: Option<usize>,
                layout: &LayoutOptions
            ) => (parent, item, index, layout);

            fn remove(path: &[Seg<'_>]) => (path);

            fn remove_with(path: &[Seg<'_>], opts: &RemoveOptions) => (path, opts);

            fn rename_key(path: &[Seg<'_>], new_name: &str) => (path, new_name);

            fn move_member(path: &[Seg<'_>], to: usize, layout: &LayoutOptions)
                => (path, to, layout);

            fn move_element(path: &[Seg<'_>], to: usize, layout: &LayoutOptions)
                => (path, to, layout);

            fn sort_members(parent: &[Seg<'_>], order: SortOrder, layout: &LayoutOptions)
                => (parent, order, layout);

            fn sort_members_by(
                parent: &[Seg<'_>],
                compare: impl FnMut(&str, &str) -> std::cmp::Ordering,
                layout: &LayoutOptions
            ) => (parent, compare, layout);

            fn set_leading_comment(path: &[Seg<'_>], comment: &str) => (path, comment);

            fn remove_leading_comment(path: &[Seg<'_>]) => (path);

            fn set_trailing_comment(path: &[Seg<'_>], comment: &str) => (path, comment);

            fn remove_trailing_comment(path: &[Seg<'_>]) => (path);

            fn set_key_comment(path: &[Seg<'_>], comment: &str) => (path, comment);

            fn remove_key_comment(path: &[Seg<'_>]) => (path);
        }
    };
}

pub(crate) use edit_ops;

edit_ops!(free_fns);
