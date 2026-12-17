use std::ops::Range;
use std::rc::Rc;

use itocore::commit::{self, ErrorKey};
use itocore::{
    AmbiguousKey, Fragment, IndexOutOfRange, InvalidInput, KeyExists, NodeKind, NotFound,
    Occurrence, RemoveOptions, WrongKind, describe_buf,
};

use crate::ast::{self, AstNode};
use crate::build::section_text;
use crate::error::{EditError, ParseErrorKind};
use crate::layout::{LayoutOptions, Newline};
use crate::outline::{IKind, Item, P, bufs, entry_keys, outline, to_p};
use crate::parser::{ParseOptions, parse_uncapped, parse_with};
use crate::path::Seg;
use crate::scalar::format_key;
use crate::syntax::SyntaxKind::*;
use crate::syntax::{SyntaxElement, SyntaxNode, SyntaxTree};
use crate::value::{Table, Value};
use rowan::TextRange;

mod comments;
pub use comments::{
    remove_key_comment, remove_leading_comment, remove_trailing_comment, set_key_comment,
    set_leading_comment, set_trailing_comment,
};
pub mod trivia;
pub(crate) use trivia::{Side, read_trivia};
pub use trivia::{set_trivia_after, set_trivia_before, set_trivia_inside};
mod moves;
pub use moves::{SortOrder, move_element, move_member, rename_key, sort_members, sort_members_by};
mod restyle;
pub use restyle::restyle;

pub fn set<'a>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'a, Value>>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let p = to_p(path)?;
    let checked = Checked::new(tree, value.into())?;
    let Some((_, parent)) = p.split_last() else {
        return Err(WrongKind::new(vec![], VALUE_KINDS, NodeKind::Document).into());
    };
    check_depth(tree, parent.len(), checked.value())?;
    set_new(tree, &p, checked.as_new(), layout)
}

struct Checked<'a> {
    text: Option<&'a str>,
    value: ValueRef<'a>,
}

enum ValueRef<'a> {
    Borrowed(&'a Value),
    Owned(Value),
}

impl<'a> Checked<'a> {
    fn new(tree: &SyntaxTree, fragment: Fragment<'a, Value>) -> Result<Self, EditError> {
        Ok(match fragment {
            Fragment::Text(text) => Checked {
                text: Some(text),
                value: ValueRef::Owned(check_value_text(text, tree.options())?),
            },
            Fragment::Value(v) => Checked {
                text: None,
                value: ValueRef::Borrowed(v),
            },
        })
    }

    fn value(&self) -> &Value {
        match &self.value {
            ValueRef::Borrowed(v) => v,
            ValueRef::Owned(v) => v,
        }
    }

    fn as_new(&self) -> New<'_> {
        match self.text {
            Some(t) => New::Text(t, self.value()),
            None => New::Val(self.value()),
        }
    }
}

const VALUE_KINDS: &[NodeKind] = &[NodeKind::Scalar, NodeKind::Sequence, NodeKind::Mapping];

fn check_depth(tree: &SyntaxTree, landing: usize, value: &Value) -> Result<(), EditError> {
    let max = tree.options().max_depth;
    let too_deep = landing > max || value.nests_deeper_than(max - landing);
    if too_deep {
        return Err(EditError::invalid_value(format!(
            "the value nests deeper than the tree's limit of {max} levels \
             (ParseOptions::max_depth) where it lands, {landing} levels down"
        )));
    }
    Ok(())
}

fn check_tree(tree: &SyntaxTree) -> Result<(), EditError> {
    if tree.is_too_large() {
        return Err(EditError::InvalidInput(InvalidInput::new(
            itocore::InputKind::Value,
            "the tree is of a source larger than 4 GiB and holds none of it; it cannot be edited",
        )));
    }
    Ok(())
}

fn set_new(
    tree: &mut SyntaxTree,
    p: &[P],
    new: New<'_>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let doc = Doc::new(tree, layout)?;
    if let Some(replace) = doc.replace_position(p, new)? {
        let layout = doc.pinned(layout);
        let (last, parent) = p.split_last().expect("a table path is not empty");
        let backup = tree.clone();
        let r = match *last {
            P::Key(_) => {
                let new = match new {
                    New::Val(v) if replace.dotted && v.is_table() => {
                        New::Styled(v, TableStyle::Dotted)
                    }
                    n => n,
                };
                remove_p(tree, p).and_then(|()| {
                    let doc = Doc::new(tree, &layout)?;
                    doc.upsert(p, new, replace.at)
                        .and_then(|splices| doc.commit(tree, splices))
                })
            }
            P::Index(i) => {
                if new.aot_table().is_none() {
                    return Err(aot_needs_table());
                }
                let mut old = p.to_vec();
                *old.last_mut().expect("a table path is not empty") = P::Index(i + 1);
                insert_new_element(tree, parent, Some(i), new, &layout)
                    .and_then(|()| remove_p(tree, &old))
            }
        };
        if r.is_err() {
            *tree = backup;
        }
        return r;
    }
    let splices = doc.set(p, new)?;
    doc.commit(tree, splices)
}

fn aot_needs_table() -> EditError {
    EditError::invalid_value("an array of tables holds table values")
}

pub fn insert_member<'a>(
    tree: &mut SyntaxTree,
    parent: &[Seg<'_>],
    key: &str,
    value: impl Into<Fragment<'a, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let pp = to_p(parent)?;
    let checked = Checked::new(tree, value.into())?;
    check_depth(tree, pp.len(), checked.value())?;
    let doc = Doc::new(tree, layout)?;
    let splices = doc.insert_member(&pp, key, checked.as_new(), at)?;
    doc.commit(tree, splices)
}

pub fn insert_element<'a>(
    tree: &mut SyntaxTree,
    array: &[Seg<'_>],
    value: impl Into<Fragment<'a, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    layout.check()?;
    let ap = to_p(array)?;
    let checked = Checked::new(tree, value.into())?;
    check_depth(tree, ap.len(), checked.value())?;
    insert_new_element(tree, &ap, at, checked.as_new(), layout)
}

fn insert_new_element(
    tree: &mut SyntaxTree,
    array: &[P],
    at: Option<usize>,
    new: New<'_>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let doc = Doc::new(tree, layout)?;
    let splices = doc.insert_element_at(array, at, new)?;
    doc.commit(tree, splices)
}

pub fn remove(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    remove_with(tree, path, &RemoveOptions::default())
}

pub fn remove_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    options: &RemoveOptions,
) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.remove(p, Some(options))
    })
}

fn apply(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    layout: &LayoutOptions,
    f: impl FnOnce(&Doc, &[P]) -> Result<Vec<Splice>, EditError>,
) -> Result<(), EditError> {
    let p = to_p(path)?;
    let doc = Doc::new(tree, layout)?;
    let splices = f(&doc, &p)?;
    doc.commit(tree, splices)
}

fn remove_p(tree: &mut SyntaxTree, p: &[P]) -> Result<(), EditError> {
    let doc = Doc::new(tree, &LayoutOptions::default())?;
    let splices = doc.remove(p, None)?;
    doc.commit(tree, splices)
}

pub(crate) fn comment_node(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<SyntaxNode>, ast::KeyError> {
    read_with(tree, path, None, read_error, |doc, p| doc.comment_node(p))
}

fn read_with<T>(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    empty: T,
    policy: impl Fn(EditError) -> Result<T, ast::KeyError>,
    f: impl FnOnce(&Doc, &[P]) -> Result<T, EditError>,
) -> Result<T, ast::KeyError> {
    let p = match to_p(path) {
        Ok(p) => p,
        Err(e) => return policy(e),
    };
    let Ok(doc) = Doc::new(tree, &LayoutOptions::default()) else {
        return Ok(empty);
    };
    f(&doc, &p).or_else(policy)
}

fn lenient<T>(e: EditError, empty: T) -> Result<T, ast::KeyError> {
    match e {
        EditError::UnsupportedKey(e) => Err(e.into()),
        EditError::InvalidInput(e) => Err(e.into()),
        EditError::AmbiguousKey(e) => Err(e.into()),
        _ => Ok(empty),
    }
}

pub(crate) fn read_error<T>(e: EditError) -> Result<Option<T>, ast::KeyError> {
    match e {
        EditError::NotFound(e) => Err(e.into()),
        EditError::IndexOutOfRange(e) => Err(e.into()),
        EditError::WrongKind(e) => Err(e.into()),
        EditError::AmbiguousKey(e) => Err(e.into()),
        EditError::UnsupportedKey(e) => Err(e.into()),
        EditError::InvalidInput(e) => Err(e.into()),
        _ => Ok(None),
    }
}

pub(crate) fn get_node(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<ast::Node>, ast::KeyError> {
    read_with(
        tree,
        path,
        None,
        |e| lenient(e, None),
        |doc, p| Ok(doc.resolve(p)?.value_node()),
    )
}

pub(crate) fn children_of(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<itocore::Children, ast::KeyError> {
    use itocore::Children;
    read_with(
        tree,
        path,
        Children::Missing,
        |e| lenient(e, Children::Missing),
        |doc, p| children_at(doc, p, doc.resolve(p)?),
    )
}

fn children_at(doc: &Doc, p: &[P], loc: Loc) -> Result<itocore::Children, EditError> {
    use itocore::{Children, SegBuf};
    use std::collections::HashSet;
    let key = |k: &str| vec![SegBuf::from(k)];

    fn next_keys(all: Vec<Vec<String>>, prefix: &[String]) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for keys in all {
            if keys.len() > prefix.len()
                && keys.starts_with(prefix)
                && seen.insert(keys[prefix.len()].clone())
            {
                out.push(keys[prefix.len()].clone());
            }
        }
        out
    }
    let of_value = |v: Option<ast::Node>| match v {
        None => Children::Missing,
        Some(ast::Node::Scalar(_)) => Children::Leaf(itocore::NodeKind::Scalar),
        Some(ast::Node::Array(a)) => Children::Paths(
            (0..a.elements().count())
                .map(|i| vec![SegBuf::Index(i)])
                .collect(),
        ),
        Some(ast::Node::InlineTable(t)) => {
            let all = t.entries().map(|e| entry_keys(e.syntax())).collect();
            Children::Paths(next_keys(all, &[]).iter().map(|k| key(k)).collect())
        }
    };
    Ok(match loc {
        Loc::Root | Loc::Section(_) | Loc::Virtual => {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for item in &doc.items {
                if item.path.len() > p.len()
                    && item.path.starts_with(p)
                    && seen.insert(item.path[p.len()].clone())
                {
                    out.push(vec![item.path[p.len()].to_buf()]);
                }
            }
            Children::Paths(out)
        }
        Loc::Aot(n) => Children::Paths((0..n).map(|i| vec![SegBuf::Index(i)]).collect()),
        Loc::Member(e) => of_value(ast::Entry(e).value()),
        Loc::Element(n) => of_value(ast::Node::cast(n)),
        Loc::InlineVirtual(t, prefix) => {
            let all = ast::InlineTable(t)
                .entries()
                .map(|e| entry_keys(e.syntax()))
                .collect();
            Children::Paths(next_keys(all, &prefix).iter().map(|k| key(k)).collect())
        }
    })
}

type Splice = itocore::TextEdit;

fn splice(range: Range<usize>, text: impl Into<String>) -> Splice {
    Splice::replace_range(range, text)
}

fn describe(path: &[P]) -> String {
    describe_buf(&bufs(path))
}

fn not_found(path: &[P]) -> EditError {
    NotFound::new(bufs(path)).into()
}

fn out_of_range(path: &[P], index: usize, len: usize) -> EditError {
    IndexOutOfRange::new(bufs(path), index, len).into()
}

#[derive(Debug, Default)]
pub(crate) struct Diagnostics {
    keys: Vec<ErrorKey<Diag>>,

    messages: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Diag {
    Parse(ParseErrorKind),

    Clash,
}

fn diagnose(src: &str, options: &ParseOptions) -> (SyntaxTree, Diagnostics) {
    let (tree, errors) = parse_uncapped(src, options);
    let mut d = Diagnostics::default();
    let decoded = if errors.is_empty() {
        Value::from_tree(&tree).err()
    } else {
        None
    };
    if errors.is_empty() && decoded.is_none() {
        return (tree, d);
    }
    for e in errors {
        d.keys.push(ErrorKey::new(Diag::Parse(e.kind), e.offset));
        d.messages.push(e.to_string());
    }
    for def in ast::duplicates(&tree) {
        let Some(at) = def.ranges.last() else {
            continue;
        };
        d.keys.push(ErrorKey::new(Diag::Clash, at.start()));
        d.messages.push(format!(
            "{} is defined more than once",
            describe_buf(&def.path)
        ));
    }
    if let Some(e) = decoded
        && d.keys.is_empty()
    {
        d.keys.push(ErrorKey::new(Diag::Clash, e.offset));
        d.messages.push(e.to_string());
    }
    (tree, d)
}

#[derive(Clone, Copy)]
enum New<'a> {
    Text(&'a str, &'a Value),
    Val(&'a Value),

    Styled(&'a Value, TableStyle),
}

impl New<'_> {
    fn inline(&self) -> String {
        match self {
            New::Text(t, _) => t.to_string(),
            New::Val(v) | New::Styled(v, _) => v.to_inline_string(),
        }
    }

    fn table(&self) -> Option<&Table> {
        match self {
            New::Val(Value::Table(t)) | New::Styled(Value::Table(t), TableStyle::Section) => {
                Some(t)
            }
            _ => None,
        }
    }

    fn aot_table(&self) -> Option<&Table> {
        match self {
            New::Text(_, Value::Table(t)) => Some(t),
            _ => self.table(),
        }
    }

    fn leaves(&self) -> Vec<(String, String)> {
        fn walk(t: &Table, prefix: &str, out: &mut Vec<(String, String)>) {
            for (k, v) in t.iter() {
                let key = format!("{prefix}.{}", format_key(k));
                match v {
                    Value::Table(sub) if !sub.is_empty() => walk(sub, &key, out),
                    _ => out.push((key, v.to_inline_string())),
                }
            }
        }
        match self {
            New::Styled(Value::Table(t), TableStyle::Dotted) if !t.is_empty() => {
                let mut out = Vec::new();
                walk(t, "", &mut out);
                out
            }
            _ => vec![(String::new(), self.inline())],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableStyle {
    Section,

    Inline,

    Dotted,
}

fn check_value_text(text: &str, options: &ParseOptions) -> Result<Value, EditError> {
    let bad = |m: String| EditError::InvalidInput(InvalidInput::value(m));
    if text.trim() != text || text.is_empty() {
        return Err(bad("a value has no leading or trailing whitespace".into()));
    }
    let src = format!("k = {text}");

    let tree = parse_with(&src, options).map_err(|e| {
        let at = u32::from(e.offset).saturating_sub(4);
        EditError::InvalidInput(InvalidInput::value(e.message).at(at.into()))
    })?;
    let entries: Vec<_> = tree.root().children().collect();
    let value = (entries.len() == 1 && entries[0].kind() == ENTRY)
        .then(|| ast::Entry(entries[0].clone()).value())
        .flatten()
        .filter(|v| usize::from(v.syntax().text_range().end()) == src.len());
    let Some(value) = value else {
        return Err(bad(format!("{text:?} is not exactly one value")));
    };
    Value::from_node(&value).map_err(|e| bad(e.to_string()))
}

fn ambiguous_at(at: &[P], first: TextRange, second: TextRange) -> EditError {
    let (parent, key) = match at.split_last() {
        Some((P::Key(k), parent)) => (parent, k.clone()),
        Some((P::Index(i), parent)) => (parent, i.to_string()),
        None => (at, String::new()),
    };
    AmbiguousKey::new(
        bufs(parent),
        key,
        Occurrence::range(first),
        Occurrence::range(second),
    )
    .into()
}

fn rng(n: &SyntaxNode) -> Range<usize> {
    byte_range(n.text_range())
}

fn erng(e: &SyntaxElement) -> Range<usize> {
    byte_range(e.text_range())
}

fn byte_range(r: TextRange) -> Range<usize> {
    usize::from(r.start())..usize::from(r.end())
}

fn key_names(p: &[P]) -> Vec<String> {
    p.iter()
        .filter_map(|s| match s {
            P::Key(k) => Some(k.clone()),
            P::Index(_) => None,
        })
        .collect()
}

fn line_start(src: &str, at: usize) -> usize {
    itocore::text::line_start(src, at, itocore::text::LineBreakPolicy::LfAndCrLf)
}

fn line_end(src: &str, at: usize) -> usize {
    itocore::text::after_line(src, at, itocore::text::LineBreakPolicy::LfAndCrLf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Entry,
    Section,
}

struct Run {
    key: String,
    nodes: Vec<SyntaxNode>,

    range: Range<usize>,
}

#[derive(Debug)]
enum Loc {
    Root,

    Section(usize),

    Virtual,

    InlineVirtual(SyntaxNode, Vec<String>),

    Aot(usize),

    Member(SyntaxNode),

    Element(SyntaxNode),
}

impl Loc {
    fn value_node(&self) -> Option<ast::Node> {
        match self {
            Loc::Member(e) => ast::Entry(e.clone()).value(),
            Loc::Element(n) => ast::Node::cast(n.clone()),
            _ => None,
        }
    }

    fn inline_table(&self) -> Option<ast::InlineTable> {
        match self.value_node() {
            Some(ast::Node::InlineTable(t)) => Some(t),
            _ => None,
        }
    }

    fn array(&self) -> Option<ast::Array> {
        match self.value_node() {
            Some(ast::Node::Array(a)) => Some(a),
            _ => None,
        }
    }
}

struct Replace {
    at: Option<usize>,
    dotted: bool,
}

struct Broken {
    path: Vec<P>,

    range: Range<usize>,

    value_at: usize,
}

struct Doc {
    src: String,
    root: SyntaxNode,
    items: Vec<Item>,
    broken: Vec<Broken>,
    nl: &'static str,
    blank_style: bool,

    indent: Option<usize>,
}

impl Doc {
    fn new(tree: &SyntaxTree, layout: &LayoutOptions) -> Result<Doc, EditError> {
        check_tree(tree)?;
        let root = tree.root().clone();
        let src = tree.emit();
        let items = outline(&root);
        let nl = root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == NEWLINE)
            .map_or("\n", |t| if t.text() == "\r\n" { "\r\n" } else { "\n" });
        let nl = layout.newline.map_or(nl, Newline::as_str);

        let tables: Vec<_> = items
            .iter()
            .filter_map(|i| match &i.kind {
                IKind::Table { node } => Some(rng(node).start),
                _ => None,
            })
            .collect();

        let bom = itocore::text::bom_len(&src);
        let blank_style = if tables.len() > 1 || tables.first().is_some_and(|&s| s > bom) {
            tables
                .iter()
                .any(|&s| s > bom && ends_with_blank_line(&src[..s]))
        } else {
            true
        };
        let blank_style = layout.blank_lines.unwrap_or(blank_style);
        let broken = broken_entries(&root, &items, &src);
        Ok(Doc {
            src,
            root,
            items,
            broken,
            nl,
            blank_style,
            indent: layout.indent,
        })
    }

    fn pinned(&self, layout: &LayoutOptions) -> LayoutOptions {
        let mut layout = layout.clone();
        layout.newline.get_or_insert(if self.nl == "\r\n" {
            Newline::CrLf
        } else {
            Newline::Lf
        });
        layout.blank_lines.get_or_insert(self.blank_style);
        layout
    }

    fn commit(&self, tree: &mut SyntaxTree, splices: Vec<Splice>) -> Result<(), EditError> {
        let options = tree.options().clone();
        let old = tree.diagnostics(|| diagnose(&self.src, &options).1);
        let (new, map) = commit::apply_edits(&self.src, &splices)
            .map_err(|e| EditError::internal(format!("the edit's ranges do not fit: {e}")))?;
        let (nt, diag) = diagnose(&new, &options);
        let check = commit::check(&old.keys, &diag.keys, &map);
        if let Some(i) = check.first_new() {
            let what = &diag.messages[i];
            return Err(if old.keys.is_empty() {
                EditError::internal(format!(
                    "the edit would leave invalid TOML ({what}): {new:?}"
                ))
            } else {
                EditError::unrepresentable(
                    "edit",
                    format!(
                        "the edit would add an error to a document that already has errors ({what})"
                    ),
                )
            });
        }
        tree.set_root(nt.root().clone(), Rc::new(diag));
        Ok(())
    }

    fn resolve(&self, p: &[P]) -> Result<Loc, EditError> {
        if p.is_empty() {
            return Ok(Loc::Root);
        }
        let exact: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].path == p)
            .collect();
        match exact.len() {
            0 => {}
            1 => {
                return Ok(match &self.items[exact[0]].kind {
                    IKind::Table { .. } => Loc::Section(exact[0]),
                    IKind::Entry { node, .. } => Loc::Member(node.clone()),
                });
            }
            _ => return Err(self.ambiguous(p)),
        }
        let mut holders: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| {
                matches!(i.kind, IKind::Entry { .. })
                    && i.path.len() < p.len()
                    && p.starts_with(&i.path)
            })
            .collect();
        match holders.len() {
            0 => {}
            1 => {
                let IKind::Entry { node, .. } = &holders[0].kind else {
                    unreachable!()
                };
                let Some(v) = ast::Entry(node.clone()).value() else {
                    return Err(not_found(&holders[0].path));
                };
                return self.resolve_in(v, &p[holders[0].path.len()..], p);
            }
            _ => {
                holders.sort_by_key(|i| i.path.len());
                return Err(self.ambiguous(&holders[0].path));
            }
        }
        let below: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| i.path.len() > p.len() && i.path.starts_with(p))
            .collect();
        if below.is_empty() {
            return Err(self.miss(p));
        }
        if let P::Index(_) = below[0].path[p.len()] {
            let count = below
                .iter()
                .filter_map(|i| match i.path[p.len()] {
                    P::Index(n) => Some(n + 1),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            return Ok(Loc::Aot(count));
        }
        Ok(Loc::Virtual)
    }

    fn miss(&self, p: &[P]) -> EditError {
        let (last, parent) = p.split_last().expect("the root always resolves");
        let loc = match self.resolve(parent) {
            Ok(loc) => loc,
            Err(e) => return e,
        };
        match (last, &loc) {
            (P::Index(_), Loc::Root | Loc::Section(_) | Loc::Virtual | Loc::InlineVirtual(..)) => {
                WrongKind::new(bufs(parent), &[NodeKind::Sequence], NodeKind::Mapping).into()
            }
            (P::Key(_), Loc::Aot(_)) => {
                WrongKind::new(bufs(parent), &[NodeKind::Mapping], NodeKind::Sequence).into()
            }
            (P::Index(i), Loc::Aot(count)) => out_of_range(parent, *i, *count),
            _ => not_found(p),
        }
    }

    fn resolve_in(&self, v: ast::Node, rest: &[P], whole: &[P]) -> Result<Loc, EditError> {
        let here = &whole[..whole.len() - rest.len()];
        match v {
            ast::Node::InlineTable(t) => {
                let P::Key(_) = rest[0] else {
                    return Err(WrongKind::new(
                        bufs(here),
                        &[NodeKind::Sequence],
                        NodeKind::Mapping,
                    )
                    .into());
                };
                let mut exact = Vec::new();
                let mut deeper = Vec::new();
                let mut virt = false;
                for e in t.entries() {
                    let keys = entry_keys(e.syntax());
                    let n = keys.len().min(rest.len());
                    let same = (0..n).all(|i| rest[i] == P::Key(keys[i].clone()));
                    if !same {
                        continue;
                    }
                    match keys.len().cmp(&rest.len()) {
                        std::cmp::Ordering::Equal => exact.push(e),
                        std::cmp::Ordering::Less => deeper.push((e, keys.len())),
                        std::cmp::Ordering::Greater => virt = true,
                    }
                }
                if exact.len() + deeper.len() > 1 {
                    let mut claims: Vec<(usize, &ast::Entry)> = exact
                        .iter()
                        .map(|e| (rest.len(), e))
                        .chain(deeper.iter().map(|(e, k)| (*k, e)))
                        .collect();
                    claims.sort_by_key(|(k, e)| (*k, e.text_range().start()));
                    let at = &whole[..here.len() + claims[0].0];
                    let range = |e: &ast::Entry| e.key().map_or(e.text_range(), |k| k.text_range());
                    let mut ranges: Vec<TextRange> = claims.iter().map(|(_, e)| range(e)).collect();
                    ranges.sort_by_key(|r| r.start());
                    return Err(ambiguous_at(at, ranges[0], ranges[1]));
                }
                if let Some(e) = exact.pop() {
                    return Ok(Loc::Member(e.0));
                }
                if let Some((e, k)) = deeper.pop() {
                    let Some(v) = e.value() else {
                        return Err(not_found(&whole[..here.len() + k]));
                    };
                    return self.resolve_in(v, &rest[k..], whole);
                }
                if virt {
                    let prefix = key_names(rest);
                    Ok(Loc::InlineVirtual(t.syntax().clone(), prefix))
                } else {
                    Err(not_found(&whole[..here.len() + 1]))
                }
            }
            ast::Node::Array(a) => {
                let P::Index(i) = rest[0] else {
                    return Err(WrongKind::new(
                        bufs(here),
                        &[NodeKind::Mapping],
                        NodeKind::Sequence,
                    )
                    .into());
                };
                let Some(el) = a.elements().nth(i) else {
                    return Err(out_of_range(here, i, a.elements().count()));
                };
                if rest.len() == 1 {
                    Ok(Loc::Element(el.syntax().clone()))
                } else {
                    self.resolve_in(el, &rest[1..], whole)
                }
            }
            ast::Node::Scalar(_) => {
                let expected: &'static [NodeKind] = match rest[0] {
                    P::Key(_) => &[NodeKind::Mapping],
                    P::Index(_) => &[NodeKind::Sequence],
                };
                Err(WrongKind::new(bufs(here), expected, NodeKind::Scalar).into())
            }
        }
    }

    fn kind_of(loc: &Loc) -> NodeKind {
        let of_value = |v: Option<ast::Node>| match v {
            Some(ast::Node::Array(_)) => NodeKind::Sequence,
            Some(ast::Node::InlineTable(_)) => NodeKind::Mapping,
            Some(ast::Node::Scalar(_)) => NodeKind::Scalar,
            None => NodeKind::Error,
        };
        match loc {
            Loc::Root => NodeKind::Document,
            Loc::Section(_) | Loc::Virtual | Loc::InlineVirtual(..) => NodeKind::Mapping,
            Loc::Aot(_) => NodeKind::Sequence,
            Loc::Member(_) | Loc::Element(_) => of_value(loc.value_node()),
        }
    }

    fn wrong_kind(p: &[P], loc: &Loc, expected: &'static [NodeKind]) -> EditError {
        WrongKind::new(bufs(p), expected, Self::kind_of(loc)).into()
    }

    fn ambiguous(&self, p: &[P]) -> EditError {
        let (first, second) = self.ambiguous_ranges(p);
        ambiguous_at(p, first, second)
    }

    fn ambiguous_ranges(&self, p: &[P]) -> (TextRange, TextRange) {
        let key_range = |node: &SyntaxNode| -> Option<TextRange> {
            node.children()
                .find(|n| n.kind() == KEY)
                .map(|k| k.text_range())
        };
        let mut found: Vec<TextRange> = self
            .items
            .iter()
            .filter(|i| i.path == p)
            .filter_map(|i| match &i.kind {
                IKind::Table { node } | IKind::Entry { node, .. } => key_range(node),
            })
            .collect();
        if found.len() < 2 {
            found = self
                .items
                .iter()
                .filter(|i| matches!(i.kind, IKind::Entry { .. }) && p.starts_with(&i.path))
                .filter_map(|i| match &i.kind {
                    IKind::Entry { node, .. } => key_range(node),
                    _ => None,
                })
                .collect();
        }
        found.sort_by_key(|r| r.start());
        let whole = self.root.text_range();
        let at = |n: usize| found.get(n).copied().unwrap_or(whole);
        (at(0), at(1))
    }

    fn deepest_parent(&self, path: &[P]) -> Result<(usize, Loc), EditError> {
        for j in (0..path.len()).rev() {
            match self.resolve(&path[..j]) {
                Ok(loc) => return Ok((j, loc)),
                Err(EditError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok((0, Loc::Root))
    }

    fn set(&self, p: &[P], new: New<'_>) -> Result<Vec<Splice>, EditError> {
        match self.resolve(p) {
            Ok(Loc::Member(e)) => {
                let Some(v) = ast::Entry(e).value() else {
                    return Err(EditError::internal("entry without a value"));
                };
                Ok(vec![splice(rng(v.syntax()), new.inline())])
            }
            Ok(Loc::Element(n)) => Ok(vec![splice(rng(&n), new.inline())]),
            Ok(
                loc @ (Loc::Root
                | Loc::Section(_)
                | Loc::Virtual
                | Loc::InlineVirtual(..)
                | Loc::Aot(_)),
            ) => Err(Self::wrong_kind(p, &loc, VALUE_KINDS)),

            Err(EditError::NotFound(_) | EditError::IndexOutOfRange(_)) => {
                match self.broken_at(p) {
                    Some(b) => Ok(vec![splice(b.value_at..b.range.end, new.inline())]),
                    None => self.upsert(p, new, None),
                }
            }
            Err(e) => Err(e),
        }
    }

    fn broken_at(&self, p: &[P]) -> Option<&Broken> {
        self.broken.iter().find(|b| b.path == p)
    }

    fn upsert(&self, p: &[P], new: New<'_>, at: Option<usize>) -> Result<Vec<Splice>, EditError> {
        let Some((last, parent)) = p.split_last() else {
            return Err(Self::wrong_kind(p, &Loc::Root, VALUE_KINDS));
        };
        let nf = || not_found(p);
        match last {
            P::Index(i) => match self.resolve(parent)? {
                Loc::Aot(_) | Loc::Member(_) | Loc::Element(_) => {
                    self.insert_element_at(parent, Some(*i), new)
                }
                loc => Err(Self::wrong_kind(parent, &loc, &[NodeKind::Sequence])),
            },
            P::Key(k) => {
                let (depth, loc) = self.deepest_parent(p)?;
                let mut missing = Vec::new();
                for seg in &p[depth..p.len() - 1] {
                    match seg {
                        P::Key(m) => missing.push(m.clone()),
                        P::Index(_) => return Err(nf()),
                    }
                }
                self.add_member(loc, &p[..depth], &missing, k, new, at)
            }
        }
    }

    fn insert_member(
        &self,
        pp: &[P],
        key: &str,
        new: New<'_>,
        at: Option<usize>,
    ) -> Result<Vec<Splice>, EditError> {
        let loc = self.resolve(pp)?;
        let mut full = pp.to_vec();
        full.push(P::Key(key.to_string()));
        let exists = || KeyExists::new(bufs(pp), key).into();
        match self.resolve(&full) {
            Ok(_) => return Err(exists()),
            Err(EditError::NotFound(_)) if self.broken_at(&full).is_some() => {
                return Err(exists());
            }
            Err(EditError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        self.add_member(loc, pp, &[], key, new, at)
    }

    fn add_member(
        &self,
        loc: Loc,
        base: &[P],
        missing: &[String],
        key: &str,
        new: New<'_>,
        at: Option<usize>,
    ) -> Result<Vec<Splice>, EditError> {
        match loc {
            Loc::Member(_) | Loc::Element(_) => {
                let Some(t) = loc.inline_table() else {
                    return Err(Self::wrong_kind(base, &loc, &[NodeKind::Mapping]));
                };
                self.inline_insert(&t, base, missing, key, new, at)
            }
            Loc::Aot(_) => Err(Self::wrong_kind(base, &loc, &[NodeKind::Mapping])),
            Loc::InlineVirtual(table, prefix) => {
                self.inline_insert_dotted(&table, &prefix, missing, key, new)
            }
            Loc::Root | Loc::Section(_) | Loc::Virtual => {
                let virt_entries =
                    matches!(loc, Loc::Virtual) && self.virtual_anchor(base).is_some();
                let as_section = !missing.is_empty()
                    || (new.table().is_some() && !virt_entries)
                    || (matches!(loc, Loc::Virtual) && !virt_entries);
                if !as_section {
                    return self.entry_in(&loc, base, key, new, at);
                }

                let mut path = key_names(base);
                path.extend(missing.iter().cloned());
                let indent = self.section_indent();
                let body = match new.table() {
                    Some(t) => {
                        let mut sub = path.clone();
                        sub.push(key.to_string());
                        section_text(&sub, t, false, false, &indent)
                    }
                    None => {
                        let header = section_text(&path, &Table::new(), false, false, "");
                        let lines: String = new
                            .leaves()
                            .iter()
                            .map(|(suffix, value)| {
                                format!("{indent}{}{suffix} = {value}\n", format_key(key))
                            })
                            .collect();
                        format!("{header}{lines}")
                    }
                };

                let runs = self.runs(base, Class::Section);
                if missing.is_empty() {
                    self.check_position(base, at, runs.len())?;
                }
                let before_run = at
                    .filter(|_| missing.is_empty())
                    .and_then(|i| runs.into_iter().nth(i));
                let offset = match (&loc, before_run) {
                    (_, Some(run)) => run.range.start,
                    (Loc::Virtual, _)
                        if !virt_entries && self.has_below(base) && missing.is_empty() =>
                    {
                        self.first_table_below(base).unwrap_or(self.src.len())
                    }
                    _ => self.end_of_subtree(base),
                };
                Ok(vec![self.place_section(offset, &body)])
            }
        }
    }

    fn check_position(&self, base: &[P], at: Option<usize>, len: usize) -> Result<(), EditError> {
        match at {
            Some(index) if index > len => Err(out_of_range(base, index, len)),
            _ => Ok(()),
        }
    }

    fn virtual_anchor(&self, base: &[P]) -> Option<&Item> {
        self.items.iter().rev().find(|i| match &i.kind {
            IKind::Entry { section, .. } => {
                i.path.starts_with(base)
                    && i.path.len() > base.len()
                    && section.is_none_or(|s| self.items[s].path.len() <= base.len())
            }
            _ => false,
        })
    }

    fn has_below(&self, base: &[P]) -> bool {
        self.items.iter().any(|i| i.path.starts_with(base))
    }

    fn first_table_below(&self, base: &[P]) -> Option<usize> {
        self.items.iter().find_map(|i| match &i.kind {
            IKind::Table { node } if i.path.starts_with(base) => Some(rng(node).start),
            _ => None,
        })
    }

    fn end_of_subtree(&self, base: &[P]) -> usize {
        let Some(last) = self.items.iter().rev().find(|i| i.path.starts_with(base)) else {
            return self.src.len();
        };
        match &last.kind {
            IKind::Table { node } => self.content_end(node),
            IKind::Entry {
                section: Some(s), ..
            } => match &self.items[*s].kind {
                IKind::Table { node } => self.content_end(node),
                _ => unreachable!(),
            },
            IKind::Entry {
                section: None,
                node,
            } => line_end_after(node).0,
        }
    }

    fn content_end(&self, table: &SyntaxNode) -> usize {
        let last = table
            .children()
            .filter(|n| matches!(n.kind(), ENTRY | HEADER))
            .last()
            .expect("a TABLE has a header");
        line_end_after(&last).0
    }

    fn place_section(&self, offset: usize, body: &str) -> Splice {
        let before = without_bom(&self.src[..offset]);
        let after = &self.src[offset..];
        let nl = self.nl;
        let mut text = String::new();
        if !before.is_empty() && !before.ends_with('\n') {
            text.push_str(nl);
        }
        if self.blank_style && !before.is_empty() && !ends_with_blank_line(before) {
            text.push_str(nl);
        }
        text.push_str(&body.replace('\n', nl));
        if self.blank_style && !after.is_empty() && !starts_blank_line(after) {
            text.push_str(nl);
        }
        splice(offset..offset, text)
    }

    fn entry_in(
        &self,
        loc: &Loc,
        base: &[P],
        key: &str,
        new: New<'_>,
        at: Option<usize>,
    ) -> Result<Vec<Splice>, EditError> {
        let nl = self.nl;
        let leaves = new.leaves();

        let virtual_key = |section: Option<usize>| -> Result<String, EditError> {
            let sec_len = section.map_or(0, |s| self.items[s].path.len());
            let mut parts: Vec<String> = Vec::new();
            for seg in &base[sec_len..] {
                match seg {
                    P::Key(k) => parts.push(format_key(k)),
                    P::Index(_) => return Err(not_found(base)),
                }
            }
            parts.push(format_key(key));
            Ok(parts.join("."))
        };
        let (mut anchor, mut offset, mut key_text, mut trail_blank): (
            Option<SyntaxNode>,
            usize,
            String,
            bool,
        ) = match loc {
            Loc::Section(i) => {
                let IKind::Table { node } = &self.items[*i].kind else {
                    unreachable!()
                };
                let anchor = node.children().filter(|n| n.kind() == ENTRY).last();
                let off = match &anchor {
                    Some(a) => line_end_after(a).0,
                    None => {
                        line_end_after(&node.children().find(|n| n.kind() == HEADER).unwrap()).0
                    }
                };
                (anchor, off, format_key(key), false)
            }
            Loc::Root => {
                let anchor = self.root.children().filter(|n| n.kind() == ENTRY).last();
                match &anchor {
                    Some(a) => (anchor.clone(), line_end_after(a).0, format_key(key), false),
                    None => match self.root.children().find(|n| n.kind() == TABLE) {
                        Some(t) => (None, rng(&t).start, format_key(key), true),
                        None => (None, self.src.len(), format_key(key), false),
                    },
                }
            }
            Loc::Virtual => {
                let last = self
                    .virtual_anchor(base)
                    .expect("virtual table with entries");
                let IKind::Entry { node, section } = &last.kind else {
                    unreachable!()
                };
                (
                    Some(node.clone()),
                    line_end_after(node).0,
                    virtual_key(*section)?,
                    false,
                )
            }
            _ => unreachable!(),
        };

        let runs = self.runs(base, Class::Entry);
        self.check_position(base, at, runs.len())?;
        if let Some(run) = at.and_then(|i| runs.into_iter().nth(i)) {
            let first = run.nodes[0].clone();
            offset = self.line_range(&first).start;
            if matches!(loc, Loc::Virtual) {
                let section = self.items.iter().find_map(|i| match &i.kind {
                    IKind::Entry { node, section } if *node == first => Some(*section),
                    _ => None,
                });
                key_text = virtual_key(section.flatten())?;
            }
            anchor = Some(first);
            trail_blank = false;
        }
        let (mut indent, eq) = match &anchor {
            Some(a) => (entry_indent(a), entry_eq(a)),
            None => (self.sibling_style().0, self.sibling_style().1),
        };
        if let Some(n) = self.indent {
            indent = " ".repeat(n);
        }
        let before = without_bom(&self.src[..offset]);
        let lines: Vec<String> = leaves
            .iter()
            .map(|(suffix, value)| format!("{indent}{key_text}{suffix}{eq}{value}"))
            .collect();
        let mut text = String::new();
        if !before.is_empty() && !before.ends_with('\n') {
            text.push_str(nl);
        }
        text.push_str(&lines.join(nl));
        text.push_str(nl);
        if trail_blank && self.blank_style {
            text.push_str(nl);
        }

        if offset == self.src.len() && !before.is_empty() && !before.ends_with('\n') {
            text = format!("{nl}{}", lines.join(nl));
        }
        Ok(vec![splice(offset..offset, text)])
    }

    fn sibling_style(&self) -> (String, String) {
        for i in &self.items {
            if let IKind::Entry {
                node,
                section: Some(_),
            } = &i.kind
            {
                return (entry_indent(node), entry_eq(node));
            }
        }
        for i in &self.items {
            if let IKind::Entry { node, .. } = &i.kind {
                return (entry_indent(node), entry_eq(node));
            }
        }
        (String::new(), " = ".to_string())
    }

    fn section_indent(&self) -> String {
        match self.indent {
            Some(n) => " ".repeat(n),
            None => self.sibling_style().0,
        }
    }

    fn inline_insert(
        &self,
        table: &ast::InlineTable,
        base: &[P],
        missing: &[String],
        key: &str,
        new: New<'_>,
        at: Option<usize>,
    ) -> Result<Vec<Splice>, EditError> {
        let mut value = new.inline();
        let mut key_text = format_key(key);
        if let Some((first, rest)) = missing.split_first() {
            let mut v = format!("{{ {key_text} = {value} }}");
            for m in rest.iter().rev() {
                v = format!("{{ {} = {v} }}", format_key(m));
            }
            value = v;
            key_text = format_key(first);
        }
        let node = table.syntax();
        let entries: Vec<SyntaxNode> = node.children().filter(|n| n.kind() == ENTRY).collect();
        let eq = entries.last().map_or(" = ".to_string(), entry_eq);
        let entry = format!("{key_text}{eq}{value}");
        let index = at.unwrap_or(entries.len());
        if index > entries.len() {
            return Err(out_of_range(base, index, entries.len()));
        }
        if !entries.is_empty() {
            return Ok(self.list_insert(node, &entries, index, &entry));
        }
        let open = node.first_token().expect("brace");
        let close = node.last_token().expect("brace");
        let inner = usize::from(open.text_range().end())..usize::from(close.text_range().start());
        if self.src[inner.clone()].trim().is_empty() && !self.src[inner.clone()].contains('\n') {
            Ok(vec![splice(inner, format!(" {entry} "))])
        } else {
            Ok(vec![splice(inner.end..inner.end, format!("{entry} "))])
        }
    }

    fn inline_insert_dotted(
        &self,
        table: &SyntaxNode,
        prefix: &[String],
        missing: &[String],
        key: &str,
        new: New<'_>,
    ) -> Result<Vec<Splice>, EditError> {
        let entries: Vec<SyntaxNode> = table.children().filter(|n| n.kind() == ENTRY).collect();
        let last = entries
            .iter()
            .rposition(|e| entry_keys(e).starts_with(prefix))
            .expect("an entry under the prefix");
        let parts: Vec<String> = prefix
            .iter()
            .chain(missing)
            .map(|k| format_key(k))
            .chain([format_key(key)])
            .collect();
        let entry = format!(
            "{}{}{}",
            parts.join("."),
            entry_eq(&entries[last]),
            new.inline()
        );
        Ok(self.list_append(table, &entries, last, &entry))
    }

    fn list_sep(&self, container: &SyntaxNode, items: &[SyntaxNode]) -> String {
        if items.len() >= 2 {
            let a = rng(&items[items.len() - 2]).end;
            let b = rng(&items[items.len() - 1]).start;
            let mut sep = String::new();
            for el in container.children_with_tokens() {
                let r = erng(&el);
                if r.start >= a && r.end <= b {
                    match el.kind() {
                        COMMA | WHITESPACE | NEWLINE => sep.push_str(&self.src[r]),
                        _ => {}
                    }
                }
            }
            if sep.contains(',') {
                return sep;
            }
        }

        let multiline = container
            .children_with_tokens()
            .take_while(|e| !e.kind().is_node())
            .any(|e| e.kind() == NEWLINE);
        if multiline {
            let indent = items.first().map(entry_indent).unwrap_or_default();
            format!(",{}{indent}", self.nl)
        } else {
            ", ".to_string()
        }
    }

    fn insert_element_at(
        &self,
        array: &[P],
        at: Option<usize>,
        new: New<'_>,
    ) -> Result<Vec<Splice>, EditError> {
        match self.resolve(array)? {
            Loc::Aot(count) => {
                let Some(t) = new.aot_table() else {
                    return Err(aot_needs_table());
                };
                let index = at.unwrap_or(count);
                if index > count {
                    return Err(out_of_range(array, index, count));
                }
                let keys = key_names(array);
                let body = section_text(&keys, t, true, false, "");
                let offset = if index == count {
                    self.end_of_subtree(array)
                } else {
                    let mut at = array.to_vec();
                    at.push(P::Index(index));
                    self.items
                        .iter()
                        .find_map(|i| match &i.kind {
                            IKind::Table { node } if i.path == at => Some(rng(node).start),
                            _ => None,
                        })
                        .ok_or_else(|| not_found(&at))?
                };
                Ok(vec![self.place_section(offset, &body)])
            }
            loc @ (Loc::Member(_) | Loc::Element(_)) => {
                let Some(a) = loc.array() else {
                    return Err(Self::wrong_kind(array, &loc, &[NodeKind::Sequence]));
                };
                self.array_insert(&a, array, at, &new.inline())
            }
            loc => Err(Self::wrong_kind(array, &loc, &[NodeKind::Sequence])),
        }
    }

    fn array_insert(
        &self,
        a: &ast::Array,
        path: &[P],
        at: Option<usize>,
        text: &str,
    ) -> Result<Vec<Splice>, EditError> {
        let node = a.syntax();
        let els: Vec<SyntaxNode> = node.children().filter(|n| n.kind().is_value()).collect();
        let index = at.unwrap_or(els.len());
        if index > els.len() {
            return Err(out_of_range(path, index, els.len()));
        }
        if els.is_empty() {
            let open = node.first_token().expect("bracket");
            let at = usize::from(open.text_range().end());
            return Ok(vec![splice(at..at, text.to_string())]);
        }
        Ok(self.list_insert(node, &els, index, text))
    }

    fn list_insert(
        &self,
        container: &SyntaxNode,
        items: &[SyntaxNode],
        index: usize,
        text: &str,
    ) -> Vec<Splice> {
        let sep = self.list_sep(container, items);
        if index < items.len() {
            let at = comment_start(&items[index]);
            return vec![splice(at..at, format!("{text}{sep}"))];
        }
        self.list_append(container, items, items.len() - 1, text)
    }

    fn list_append(
        &self,
        container: &SyntaxNode,
        items: &[SyntaxNode],
        after: usize,
        text: &str,
    ) -> Vec<Splice> {
        let item = &items[after];
        let end = rng(item).end;
        let Some(comment) = crate::comments::trail(item).comment else {
            let sep = self.list_sep(container, items);
            return vec![splice(end..end, format!("{sep}{text}"))];
        };

        let mut next = item.next_sibling_or_token();
        while let Some(e) = &next
            && e.kind() == WHITESPACE
        {
            next = e.next_sibling_or_token();
        }
        let has_comma = next.is_some_and(|e| e.kind() == COMMA);
        let indent: String = self.src[line_start(&self.src, end)..]
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect();
        let at = usize::from(comment.text_range().end());
        let comma = if has_comma { "," } else { "" };
        let mut out = Vec::new();
        if !has_comma {
            out.push(splice(end..end, ",".to_string()));
        }
        out.push(splice(at..at, format!("{}{indent}{text}{comma}", self.nl)));
        out
    }

    fn runs(&self, base: &[P], class: Class) -> Vec<Run> {
        let mut out: Vec<Run> = Vec::new();
        for item in &self.items {
            if !item.path.starts_with(base) || item.path.len() <= base.len() {
                continue;
            }
            let (node, range) = match (&item.kind, class) {
                (IKind::Entry { node, section }, Class::Entry) => {
                    if section.is_some_and(|s| self.items[s].path.len() > base.len()) {
                        continue;
                    }
                    (node.clone(), self.line_range(node))
                }
                (IKind::Table { node }, Class::Section) => (node.clone(), rng(node)),
                _ => continue,
            };
            let P::Key(head) = &item.path[base.len()] else {
                continue;
            };
            match out.last_mut() {
                Some(last)
                    if last.key == *head
                        && range.start >= last.range.end
                        && self.src[last.range.end..range.start].trim().is_empty() =>
                {
                    last.nodes.push(node);
                    last.range.end = range.end;
                }
                _ => out.push(Run {
                    key: head.clone(),
                    nodes: vec![node],
                    range,
                }),
            }
        }
        out
    }

    fn replace_position(&self, p: &[P], new: New<'_>) -> Result<Option<Replace>, EditError> {
        let loc = match self.resolve(p) {
            Ok(loc) => loc,
            Err(EditError::NotFound(_) | EditError::IndexOutOfRange(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut dotted = false;
        let old_class = match loc {
            Loc::Root => {
                return Err(Self::wrong_kind(p, &loc, VALUE_KINDS));
            }
            Loc::InlineVirtual(..) => {
                return Err(EditError::unrepresentable(
                    "set",
                    "the table is written as dotted keys inside an inline table; \
                     its keys are set one by one",
                ));
            }
            Loc::Member(_) | Loc::Element(_) => return Ok(None),
            Loc::Aot(_) => Class::Section,
            Loc::Section(_) | Loc::Virtual => {
                let has_section = self
                    .items
                    .iter()
                    .any(|i| matches!(i.kind, IKind::Table { .. }) && i.path.starts_with(p));
                if has_section || matches!(p.last(), Some(P::Index(_))) {
                    Class::Section
                } else {
                    dotted = true;
                    Class::Entry
                }
            }
        };
        let replace = |at| Replace { at, dotted };
        if !matches!(p.last(), Some(P::Key(_))) {
            return Ok(Some(replace(None)));
        }
        let new_class = if new.table().is_some() && !dotted {
            Class::Section
        } else {
            Class::Entry
        };
        if new_class != old_class {
            return Ok(Some(replace(None)));
        }
        Ok(Some(replace(self.run_index(p, old_class))))
    }

    fn run_index(&self, p: &[P], class: Class) -> Option<usize> {
        let (P::Key(last), parent) = (p.last()?, &p[..p.len() - 1]) else {
            return None;
        };
        match self.resolve(parent) {
            Ok(Loc::Root | Loc::Section(_) | Loc::Virtual) => {
                self.runs(parent, class).iter().position(|r| r.key == *last)
            }
            _ => None,
        }
    }

    fn remove(&self, p: &[P], opts: Option<&RemoveOptions>) -> Result<Vec<Splice>, EditError> {
        let loc = match self.resolve(p) {
            Err(EditError::NotFound(_)) if self.broken_at(p).is_some() => {
                let b = self.broken_at(p).expect("checked");
                let start = line_start(&self.src, b.range.start);
                let blank_before = self.src[start..b.range.start].trim().is_empty();
                let end = line_end(&self.src, b.range.end);
                let start = if blank_before { start } else { b.range.start };
                return Ok(vec![splice(start..end, String::new())]);
            }
            other => other?,
        };
        match loc {
            Loc::Root => Err(EditError::RemoveRoot),
            Loc::Element(n) => Ok(self.remove_in_list(&n, opts)),
            Loc::Member(e) => {
                if e.parent().is_some_and(|p| p.kind() == INLINE_TABLE) {
                    Ok(self.remove_in_list(&e, opts))
                } else {
                    Ok(self.remove_prefix(p, opts))
                }
            }
            Loc::InlineVirtual(..) => Err(EditError::unrepresentable(
                "remove",
                "the table is written as dotted keys inside an inline table; \
                 its keys are removed one by one",
            )),
            Loc::Section(_) | Loc::Virtual | Loc::Aot(_) => Ok(self.remove_prefix(p, opts)),
        }
    }

    fn remove_prefix(&self, p: &[P], opts: Option<&RemoveOptions>) -> Vec<Splice> {
        match opts {
            Some(o) => self.remove_prefix_tidy(p, o),
            None => self.remove_prefix_plain(p),
        }
    }

    fn remove_prefix_tidy(&self, p: &[P], o: &RemoveOptions) -> Vec<Splice> {
        let flat = self.flat();
        let hit: Vec<bool> = self.items.iter().map(|i| i.path.starts_with(p)).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < hit.len() {
            if !hit[i] {
                i += 1;
                continue;
            }
            let a = i;
            while i + 1 < hit.len() && hit[i + 1] {
                i += 1;
            }
            let b = i;
            i += 1;
            let is_table = |k: usize| matches!(self.items[k].kind, IKind::Table { .. });
            let has_table = (a..=b).any(is_table);
            let at_start = a == 0 || (!has_table && is_table(a - 1));
            let at_end = b + 1 == hit.len() || (!has_table && is_table(b + 1));
            let gaps = self
                .gap((a > 0).then(|| flat[a - 1].end), Some(flat[a].start))
                .and_then(|gb| {
                    self.gap(Some(flat[b].end), flat.get(b + 1).map(|f| f.start))
                        .map(|ga| (gb, ga))
                })
                .ok()
                .filter(|(gb, ga)| !gb.same_line && !ga.same_line);
            let Some((gb, ga)) = gaps else {
                let start = line_start(&self.src, flat[a].start);
                let end = line_end(&self.src, flat[b].end);
                out.push(splice(start..end, String::new()));
                continue;
            };
            let attached = itocore::trivia::attached_run_len(&gb.lines);
            let lines = itocore::trivia::tidy_after_removal(
                &gb.lines, attached, &ga.lines, at_start, at_end, o,
            );
            let text = self.lines_text(&lines, ga.unterminated);
            out.push(splice(gb.range.start..ga.range.end, text));
        }
        out
    }

    fn remove_prefix_plain(&self, p: &[P]) -> Vec<Splice> {
        let mut out = Vec::new();
        let mut removed_tables: Vec<usize> = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            if !item.path.starts_with(p) {
                continue;
            }
            match &item.kind {
                IKind::Table { node } => {
                    removed_tables.push(i);
                    out.push(splice(self.table_range(node), String::new()));
                }
                IKind::Entry { node, section } => {
                    if section.is_some_and(|s| removed_tables.contains(&s)) {
                        continue;
                    }
                    out.push(splice(self.line_range(node), String::new()));
                }
            }
        }

        out.sort_by_key(|s| s.start);
        let mut merged: Vec<Splice> = Vec::new();
        for edit in out {
            match merged.last_mut() {
                Some(m) if edit.start <= m.end => m.end = m.end.max(edit.end),
                _ => merged.push(edit),
            }
        }
        merged
    }

    pub(crate) fn lines_text(&self, lines: &[String], unterminated: bool) -> String {
        let mut text: String = lines.iter().map(|l| format!("{l}{}", self.nl)).collect();
        if unterminated && !text.is_empty() {
            text.truncate(text.len() - self.nl.len());
        }
        text
    }

    fn table_range(&self, node: &SyntaxNode) -> Range<usize> {
        let mut r = rng(node);
        if r.end == self.src.len() {
            let b = self.src.as_bytes();
            loop {
                if r.start == 0 || b[r.start - 1] != b'\n' {
                    break;
                }
                let line_end = r.start - 1;
                let mut s = line_end;
                if s > 0 && b[s - 1] == b'\r' {
                    s -= 1;
                }
                let mut ls = s;
                while ls > 0 && matches!(b[ls - 1], b' ' | b'\t') {
                    ls -= 1;
                }
                if ls > 0 && b[ls - 1] != b'\n' {
                    break;
                }
                if ls == 0 && s == 0 && line_end == 0 {
                    r.start = 0;
                    break;
                }
                r.start = ls;
            }
        }
        r
    }

    fn line_range(&self, node: &SyntaxNode) -> Range<usize> {
        crate::comments::lead(node).range.start..line_end_after(node).0
    }

    fn tidy_list_removal(
        &self,
        parent: &SyntaxNode,
        siblings: &[SyntaxNode],
        me: usize,
        end: usize,
        o: &RemoveOptions,
    ) -> Option<Splice> {
        let first = parent.first_token()?;
        let last = parent.last_token()?;
        let prev = if me == 0 {
            usize::from(first.text_range().end())
        } else {
            trivia::with_comma(&siblings[me - 1])
        };
        let next = siblings
            .get(me + 1)
            .map_or_else(|| usize::from(last.text_range().start()), |n| rng(n).start);
        let gb = self.gap(Some(prev), Some(rng(&siblings[me]).start)).ok()?;
        let ga = self.gap(Some(end), Some(next)).ok()?;
        if gb.same_line || ga.same_line {
            return None;
        }
        let attached = itocore::trivia::attached_run_len(&gb.lines);
        let lines = itocore::trivia::tidy_after_removal(
            &gb.lines,
            attached,
            &ga.lines,
            me == 0,
            me + 1 == siblings.len(),
            o,
        );
        let text = self.lines_text(&lines, false);
        Some(splice(gb.range.start..ga.range.end, text))
    }

    fn remove_in_list(&self, node: &SyntaxNode, opts: Option<&RemoveOptions>) -> Vec<Splice> {
        let parent = node.parent().expect("list item has a parent");
        let siblings: Vec<SyntaxNode> = parent
            .children()
            .filter(|n| n.kind().is_value() || n.kind() == ENTRY)
            .collect();
        let me = siblings
            .iter()
            .position(|n| n == node)
            .expect("item in its list");
        let nr = rng(node);

        if siblings.len() == 1
            && let (Some(open), Some(close)) = (parent.first_token(), parent.last_token())
        {
            let inner =
                usize::from(open.text_range().end())..usize::from(close.text_range().start());
            let rest = format!(
                "{}{}",
                &self.src[inner.start..nr.start],
                &self.src[nr.end..inner.end]
            );
            if rest.chars().all(|c| c.is_whitespace() || c == ',') {
                return vec![splice(inner, String::new())];
            }
        }

        let mut end = nr.end;
        let mut cur = node.next_sibling_or_token();
        let mut comma = false;
        while let Some(e) = &cur {
            match e.kind() {
                WHITESPACE => {
                    end = erng(e).end;
                    cur = e.next_sibling_or_token();
                }
                COMMA => {
                    end = erng(e).end;
                    comma = true;
                    cur = e.next_sibling_or_token();
                    while let Some(w) = &cur {
                        if w.kind() != WHITESPACE {
                            break;
                        }
                        end = erng(w).end;
                        cur = w.next_sibling_or_token();
                    }
                    break;
                }
                _ => break,
            }
        }
        if !comma {
            end = nr.end;
            cur = node.next_sibling_or_token();
        }

        let mut after = end;
        let mut c2 = cur.clone();
        let mut seen_comment_or_ws = true;
        let mut ends_line = false;
        while let Some(e) = &c2 {
            match e.kind() {
                WHITESPACE | COMMENT => {
                    after = erng(e).end;
                    c2 = e.next_sibling_or_token();
                }
                NEWLINE => {
                    after = erng(e).end;
                    ends_line = true;
                    break;
                }
                _ => {
                    seen_comment_or_ws = false;
                    break;
                }
            }
        }
        let mut line_start = nr.start;
        let mut p = node.prev_sibling_or_token();
        if let Some(e) = &p
            && e.kind() == WHITESPACE
        {
            line_start = erng(e).start;
            p = e.prev_sibling_or_token();
        }
        let starts_line = matches!(&p, Some(e) if e.kind() == NEWLINE);
        if ends_line && seen_comment_or_ws && starts_line && (comma || me + 1 == siblings.len()) {
            if let Some(o) = opts
                && let Some(s) = self.tidy_list_removal(&parent, &siblings, me, end, o)
            {
                return vec![s];
            }
            return vec![splice(line_start..after, String::new())];
        }
        if comma {
            return vec![splice(nr.start..end, String::new())];
        }

        let mut far = node.next_sibling_or_token();
        while let Some(e) = &far {
            match e.kind() {
                WHITESPACE | COMMENT | NEWLINE => far = e.next_sibling_or_token(),
                _ => break,
            }
        }
        if let Some(c) = far.filter(|e| e.kind() == COMMA) {
            let mut cend = erng(&c).end;
            let mut w = c.next_sibling_or_token();
            while let Some(x) = &w {
                if x.kind() != WHITESPACE {
                    break;
                }
                cend = erng(x).end;
                w = x.next_sibling_or_token();
            }
            return vec![
                splice(nr.clone(), String::new()),
                splice(erng(&c).start..cend, String::new()),
            ];
        }

        if me > 0 {
            let prev_end = rng(&siblings[me - 1]).end;
            let between = &self.src[prev_end..nr.start];
            let has_comment = parent.children_with_tokens().any(|e| {
                e.kind() == COMMENT && erng(&e).start >= prev_end && erng(&e).end <= nr.start
            });
            if !has_comment && between.contains(',') {
                return vec![splice(prev_end..nr.end, String::new())];
            }
        }
        vec![splice(nr, String::new())]
    }
}

fn comment_start(node: &SyntaxNode) -> usize {
    match crate::comments::lead(node).comments.first() {
        Some(c) => usize::from(c.text_range().start()),
        None => rng(node).start,
    }
}

fn line_end_after(node: &SyntaxNode) -> (usize, bool) {
    let mut end = rng(node).end;
    let mut cur = node.next_sibling_or_token();
    while let Some(e) = cur {
        match e.kind() {
            WHITESPACE | COMMENT => {
                end = erng(&e).end;
                cur = e.next_sibling_or_token();
            }
            NEWLINE => return (erng(&e).end, false),
            _ => return (end, true),
        }
    }
    (end, true)
}

fn entry_indent(entry: &SyntaxNode) -> String {
    match entry.prev_sibling_or_token() {
        Some(e) if e.kind() == WHITESPACE => {
            let before = e.prev_sibling_or_token();
            if before.is_none_or(|b| b.kind() == NEWLINE) {
                e.as_token()
                    .map(|t| t.text().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn entry_eq(entry: &SyntaxNode) -> String {
    let key_end = entry
        .children()
        .find(|n| n.kind() == KEY)
        .map(|k| rng(&k).end);
    let val_start = entry
        .children()
        .find(|n| n.kind().is_value())
        .map(|v| rng(&v).start);
    match (key_end, val_start) {
        (Some(a), Some(b)) => {
            let text: String = entry
                .children_with_tokens()
                .filter(|e| {
                    let r = erng(e);
                    r.start >= a && r.end <= b
                })
                .filter_map(|e| e.into_token())
                .filter(|t| matches!(t.kind(), WHITESPACE | EQ))
                .map(|t| t.text().to_string())
                .collect();
            if text.contains('=') {
                text
            } else {
                " = ".to_string()
            }
        }
        _ => " = ".to_string(),
    }
}

fn broken_entries(root: &SyntaxNode, items: &[Item], src: &str) -> Vec<Broken> {
    let mut out = Vec::new();
    let mut scan = |parent: &SyntaxNode, section: &[P]| {
        for t in parent.children_with_tokens().filter_map(|e| e.into_token()) {
            if t.kind() != ERROR {
                continue;
            }
            let r = erng(&t.clone().into());
            let Some((keys, value_at)) = broken_key(&src[r.clone()]) else {
                continue;
            };
            let mut path = section.to_vec();
            path.extend(keys.into_iter().map(P::Key));
            out.push(Broken {
                path,
                value_at: r.start + value_at,
                range: r,
            });
        }
    };
    scan(root, &[]);
    for item in items {
        if let IKind::Table { node } = &item.kind {
            scan(node, &item.path);
        }
    }
    out.sort_by_key(|b| b.range.start);
    out
}

fn broken_key(text: &str) -> Option<(Vec<String>, usize)> {
    use crate::lexer::{key_part, ws_end};
    let mut keys = Vec::new();
    let mut pos = 0;
    loop {
        let (kind, end) = key_part(text, pos).ok()?;
        keys.push(crate::scalar::decode_key_text(kind, &text[pos..end]).ok()?);
        pos = ws_end(text, end);
        if text.as_bytes().get(pos) == Some(&b'.') {
            pos = ws_end(text, pos + 1);
        } else {
            break;
        }
    }
    if text.as_bytes().get(pos) != Some(&b'=') {
        return None;
    }
    Some((keys, ws_end(text, pos + 1)))
}

fn without_bom(before: &str) -> &str {
    if before == "\u{feff}" { "" } else { before }
}

fn ends_with_blank_line(text: &str) -> bool {
    let t = text.trim_end_matches([' ', '\t']);
    t.ends_with("\n\n") || t.ends_with("\n\r\n") || t.is_empty()
}

fn starts_blank_line(text: &str) -> bool {
    let t = text.trim_start_matches([' ', '\t']);
    t.starts_with('\n') || t.starts_with("\r\n")
}
