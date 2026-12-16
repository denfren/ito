use std::cmp::Ordering;

use itocore::commit::Splice;
use itocore::{Fragment, RemoveOptions};
use rowan::{GreenNode, NodeOrToken};

use crate::error::{
    CommentSlot, EditError, Internal, InvalidInput, KeyExists, NodeKind, WrongKind, node_kind,
};
use crate::layout::LayoutOptions;
use crate::parser::{ParseOptions, parse_with};
use crate::path::{
    self, FORMAT, Seg, document_of, find_member, key_matches, key_token, members, to_bufs,
    value_node,
};
use crate::quoting::{decode_string, quote_string};
use crate::splice::*;
use crate::syntax::SyntaxKind::{self, *};
use crate::syntax::{SyntaxElement, SyntaxNode, SyntaxTree};
use crate::trivia::Slot as TriviaSlot;
use crate::value::Value;

struct NewVal<'a> {
    value: Option<(&'a Value, LayoutOptions)>,
    checked: Option<Green>,
}

impl<'a> NewVal<'a> {
    fn new(
        tree: &SyntaxTree,
        fragment: Fragment<'a, Value>,
        layout: &LayoutOptions,
    ) -> Result<Self, EditError> {
        layout.check()?;
        let max_depth = tree.parse_options().max_depth;
        match fragment {
            Fragment::Text(t) => Self::text(t, layout, max_depth),
            Fragment::Value(v) => {
                if v.exceeds_depth(max_depth) {
                    return Err(InvalidInput::value(format!(
                        "the value nests deeper than the document's limit of {max_depth} levels"
                    ))
                    .into());
                }
                Ok(NewVal {
                    value: Some((v, layout.clone())),
                    checked: None,
                })
            }
        }
    }

    fn text(t: &str, layout: &LayoutOptions, max_depth: usize) -> Result<Self, EditError> {
        let mut checked = value_green(t, max_depth)?;
        if let Some(nl) = layout.newline {
            let node = SyntaxNode::new_root(checked.into_node().expect("a value is a node"));
            let mut text = String::new();
            for tok in node
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                text.push_str(if tok.kind() == NEWLINE {
                    nl.as_str()
                } else {
                    tok.text()
                });
            }
            checked = value_green(&text, max_depth)?;
        }
        Ok(NewVal {
            value: None,
            checked: Some(checked),
        })
    }

    fn green(&self, land: &Land, max_depth: usize) -> Result<Green, EditError> {
        if let Some(g) = &self.checked {
            return Ok(g.clone());
        }
        let (v, layout) = self.value.as_ref().expect("a value is text or a Value");
        let text = if land.multiline {
            let unit = layout
                .indent
                .map_or_else(|| land.unit.clone(), |n| " ".repeat(n));
            let nl = layout.newline.map_or(land.nl.as_str(), |n| n.as_str());
            v.to_pretty_at(&unit, &land.indent, nl)
        } else {
            v.to_compact()
        };

        value_green(&text, max_depth).map_err(|e| {
            Internal::new(format!("a written value does not parse ({e}): {text:?}")).into()
        })
    }
}

struct Land {
    multiline: bool,

    indent: String,

    unit: String,
    nl: String,
}

impl Land {
    fn compact() -> Land {
        Land {
            multiline: false,
            indent: String::new(),
            unit: String::new(),
            nl: "\n".into(),
        }
    }
}

pub fn set<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let new = NewVal::new(tree, value.into(), layout)?;
    path::validate(path)?;
    let root = tree.root().clone();
    let (doc, skipped) = document_of(&root, path)?;
    if path.len() == skipped {
        let target = value_node(&doc).ok_or_else(|| crate::NotFound::new(to_bufs(path)))?;
        return replace(tree, &target, &new);
    }
    let at = path.len() - 1;
    let parent_path = &path[..at];
    let parent = path::resolve(&root, parent_path)?.value;
    match (path[at], parent.kind()) {
        (Seg::Key(k), OBJECT) => {
            let k = k.require_string(FORMAT)?;
            match find_member(&parent, k, parent_path)? {
                Some(_) => {
                    let target = path::resolve(&root, path)?.value;
                    replace(tree, &target, &new)
                }
                None => insert_item(tree, parent_path, &parent, Some(k), &new, None),
            }
        }
        (Seg::Index(i), ARRAY) if i == path::elements(&parent).count() => {
            insert_item(tree, parent_path, &parent, None, &new, None)
        }
        _ => {
            let target = path::resolve(&root, path)?.value;
            replace(tree, &target, &new)
        }
    }
}

pub fn insert_member<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    key: &str,
    value: impl Into<Fragment<'v, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let new = NewVal::new(tree, value.into(), layout)?;
    let parent = resolve_kind(tree, path, OBJECT)?;

    if !matches!(find_member(&parent, key, path), Ok(None)) {
        return Err(KeyExists::new(to_bufs(path), key).into());
    }
    insert_item(tree, path, &parent, Some(key), &new, at)
}

pub fn insert_element<'v>(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    at: Option<usize>,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let new = NewVal::new(tree, value.into(), layout)?;
    let parent = resolve_kind(tree, path, ARRAY)?;
    insert_item(tree, path, &parent, None, &new, at)
}

fn container_item(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    root_error: EditError,
) -> Result<(SyntaxNode, SyntaxNode), EditError> {
    path::validate(path)?;
    let (_, skipped) = document_of(tree.root(), path)?;
    if path.len() == skipped {
        return Err(root_error);
    }
    let item = path::resolve(tree.root(), path)?.item;
    let container = item
        .parent()
        .ok_or_else(|| Internal::new("an item has no container"))?;
    Ok((item, container))
}

pub fn remove(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    remove_with(tree, path, &RemoveOptions::default())
}

pub fn remove_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    opts: &RemoveOptions,
) -> Result<(), EditError> {
    let (item, container) = container_item(tree, path, EditError::RemoveRoot)?;
    let it = Items::of(&container);
    let i = it.index_of(&item)?;
    let ops = remove_ops(&it, i, opts)?;
    install(tree, &container, rebuild(&container, ops), "remove")
}

pub fn rename_key(tree: &mut SyntaxTree, path: &[Seg<'_>], new_key: &str) -> Result<(), EditError> {
    let resolved = path::resolve(tree.root(), path)?;
    let member = resolved.item;
    if member.kind() != MEMBER {
        return Err(
            WrongKind::new(to_bufs(path), &[NodeKind::Entry], node_kind(member.kind())).into(),
        );
    }
    if key_matches(&member, new_key) {
        return Ok(());
    }
    let object = member
        .parent()
        .ok_or_else(|| Internal::new("a member has no object"))?;
    let object_path = &path[..path.len() - 1];
    if !matches!(find_member(&object, new_key, object_path), Ok(None)) {
        return Err(KeyExists::new(to_bufs(object_path), new_key).into());
    }
    let idx = member
        .children_with_tokens()
        .position(|e| e.kind() == STRING)
        .ok_or_else(|| crate::NotFound::new(to_bufs(path)))?;
    let rebuilt = rebuild(
        &member,
        vec![
            Op::Delete(idx..idx + 1),
            Op::Insert(idx, vec![mk_tok(STRING, &quote_string(new_key))]),
        ],
    );
    install(tree, &member, rebuilt, "rename_key")
}

pub fn move_member(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    move_in(tree, path, to, OBJECT)
}

pub fn move_element(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    move_in(tree, path, to, ARRAY)
}

fn expect_kind(node: &SyntaxNode, path: &[Seg<'_>], kind: SyntaxKind) -> Result<(), EditError> {
    if node.kind() == kind {
        return Ok(());
    }
    let expected: &'static [NodeKind] = if kind == OBJECT {
        &[NodeKind::Mapping]
    } else {
        &[NodeKind::Sequence]
    };
    Err(WrongKind::new(to_bufs(path), expected, node_kind(node.kind())).into())
}

fn resolve_kind(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    kind: SyntaxKind,
) -> Result<SyntaxNode, EditError> {
    let node = path::resolve(tree.root(), path)?.value;
    expect_kind(&node, path, kind)?;
    Ok(node)
}

fn move_in(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    to: usize,
    kind: crate::SyntaxKind,
) -> Result<(), EditError> {
    let (item, container) = container_item(tree, path, EditError::MoveRoot)?;
    let container_path = &path[..path.len() - 1];
    expect_kind(&container, container_path, kind)?;
    let it = Items::of(&container);
    let from = it.index_of(&item)?;
    let n = it.items.len();
    if to >= n {
        return Err(crate::IndexOutOfRange::new(to_bufs(container_path), to, n).into());
    }
    let mut order: Vec<usize> = (0..n).collect();
    let moved = order.remove(from);
    order.insert(to, moved);
    permute(tree, &container, &order)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SortOrder {
    #[default]
    Ascending,

    Descending,
}

pub fn sort_members(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    order: SortOrder,
) -> Result<(), EditError> {
    match order {
        SortOrder::Descending => sort_members_by(tree, path, |a, b| b.cmp(a)),
        _ => sort_members_by(tree, path, |a, b| a.cmp(b)),
    }
}

pub fn sort_members_by(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    mut compare: impl FnMut(&str, &str) -> Ordering,
) -> Result<(), EditError> {
    let container = resolve_kind(tree, path, OBJECT)?;
    let keys: Vec<String> = members(&container)
        .map(|m| {
            key_token(&m).map_or_else(String::new, |t| {
                decode_string(t.text()).unwrap_or_else(|| t.text().to_string())
            })
        })
        .collect();
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(|&a, &b| compare(&keys[a], &keys[b]));
    permute(tree, &container, &order)
}

pub fn set_leading_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Leading, Some(text))
}

pub fn remove_leading_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Leading, None)
}

pub fn set_key_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Key, Some(text))
}

pub fn remove_key_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Key, None)
}

pub fn set_trailing_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Trailing, Some(text))
}

pub fn remove_trailing_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    write_comment(tree, path, CommentSlot::Trailing, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TriviaOptions {
    pub comments: bool,
}

impl TriviaOptions {
    pub fn with_comments(mut self, comments: bool) -> Self {
        self.comments = comments;
        self
    }
}

impl Default for TriviaOptions {
    fn default() -> Self {
        Self { comments: true }
    }
}

pub fn set_trivia_before(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia_before_with(tree, path, lines, &TriviaOptions::default())
}

pub fn set_trivia_before_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    write_trivia(tree, path, TriviaSlot::Before, lines, opts)
}

pub fn set_trivia_after(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia_after_with(tree, path, lines, &TriviaOptions::default())
}

pub fn set_trivia_after_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    write_trivia(tree, path, TriviaSlot::After, lines, opts)
}

pub fn set_trivia_inside(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia_inside_with(tree, path, lines, &TriviaOptions::default())
}

pub fn set_trivia_inside_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    write_trivia(tree, path, TriviaSlot::Inside, lines, opts)
}

pub fn set_trivia_comma(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
) -> Result<(), EditError> {
    set_trivia_comma_with(tree, path, lines, &TriviaOptions::default())
}

pub fn set_trivia_comma_with(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    write_trivia(tree, path, TriviaSlot::Comma, lines, opts)
}

fn write_trivia(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    slot: TriviaSlot,
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    itocore::check_trivia_lines(lines)?;
    let r = path::resolve(tree.root(), path)?;
    let node = if slot == TriviaSlot::Inside {
        r.value
    } else {
        r.item
    };
    crate::trivia::write(tree, &node, slot, lines, opts)
}

fn write_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
    text: Option<&str>,
) -> Result<(), EditError> {
    if let Some(t) = text {
        itocore::check_comment_text(slot, t)?;
    }
    let item = path::resolve(tree.root(), path)?.item;
    crate::comment::write(tree, &item, slot, text).map_err(|e| match e.kind {
        crate::CommentErrorKind::Rejected => Internal::new(e.message).into(),
        _ => EditError::Comment(e),
    })
}

fn value_green(text: &str, max_depth: usize) -> Result<Green, EditError> {
    let opts = ParseOptions::default().with_max_depth(max_depth);
    let tree =
        parse_with(text, &opts).map_err(|e| InvalidInput::value(e.message.clone()).at(e.offset))?;
    let doc = tree
        .root()
        .children()
        .next()
        .ok_or_else(|| Internal::new("a parsed tree has no document"))?;
    for el in doc.children_with_tokens() {
        if let NodeOrToken::Token(t) = el {
            if t.kind().is_comment() {
                return Err(InvalidInput::value(
                    "comments around the value are not accepted; put them inside it",
                )
                .at(t.text_range().start())
                .into());
            }
            if t.kind() == BOM {
                return Err(InvalidInput::value("a byte-order mark is not a value").into());
            }
        }
    }
    let v = value_node(&doc).ok_or_else(|| Internal::new("a parsed document has no value"))?;
    Ok(NodeOrToken::Node(v.green().to_owned()))
}

fn replace(tree: &mut SyntaxTree, target: &SyntaxNode, new: &NewVal<'_>) -> Result<(), EditError> {
    let parent = target
        .parent()
        .ok_or_else(|| Internal::new("a value has no parent"))?;
    let i = target.index();
    let max_depth = tree.parse_options().max_depth;
    let new = new.green(&replace_land(target, tree.root()), max_depth)?;
    let rebuilt = rebuild(
        &parent,
        vec![Op::Delete(i..i + 1), Op::Insert(i, vec![new])],
    );
    install(tree, &parent, rebuilt, "set")
}

fn land_at(container: &SyntaxNode, ch: &[SyntaxElement], idx: usize, root: &SyntaxNode) -> Land {
    if !own_line(ch, idx) {
        return Land::compact();
    }
    let indent = ws_before(ch, idx);
    let unit = indent
        .strip_prefix(base_indent(container).as_str())
        .filter(|u| !u.is_empty())
        .map_or_else(|| doc_unit(root), str::to_string);
    Land {
        multiline: true,
        indent,
        unit,
        nl: newline_before(ch, idx),
    }
}

fn insert_land(container: &SyntaxNode, it: &Items, at: usize, root: &SyntaxNode) -> Land {
    let n = it.items.len();
    if n > 0 {
        return land_at(container, &it.ch, it.items[at.min(n - 1)], root);
    }
    let has_newline = (1..it.close).any(|i| kind(&it.ch, i) == Some(NEWLINE));
    if !(has_newline || doc_is_pretty(root)) {
        return Land::compact();
    }
    let unit = doc_unit(root);
    Land {
        multiline: true,
        indent: format!("{}{unit}", base_indent(container)),
        unit,
        nl: doc_newline(root),
    }
}

fn lone_sep(container: &SyntaxNode, root: &SyntaxNode) -> String {
    let sample = |same_kind: bool| {
        root.descendants()
            .filter(|c| matches!(c.kind(), OBJECT | ARRAY))
            .filter(|c| !same_kind || c.kind() == container.kind())
            .find_map(|c| {
                let it = Items::of(&c);
                (it.items.len() >= 2 && !own_line(&it.ch, it.items[1]))
                    .then(|| ws_before(&it.ch, it.items[1]))
            })
    };
    if let Some(s) = sample(true).or_else(|| sample(false)) {
        return s;
    }
    if container.kind() == OBJECT {
        let it = Items::of(container);
        if let Some(NodeOrToken::Node(m)) = it.ch.get(it.items[0])
            && colon_ws(m).is_empty()
        {
            return String::new();
        }
    }
    " ".to_string()
}

fn replace_land(target: &SyntaxNode, root: &SyntaxNode) -> Land {
    let item = match target.parent() {
        Some(p) if p.kind() == MEMBER => p,
        _ => target.clone(),
    };
    match item.parent() {
        Some(c) if matches!(c.kind(), OBJECT | ARRAY) => {
            let ch: Vec<SyntaxElement> = c.children_with_tokens().collect();
            land_at(&c, &ch, item.index(), root)
        }

        _ if doc_is_pretty(root) => Land {
            multiline: true,
            indent: String::new(),
            unit: doc_unit(root),
            nl: doc_newline(root),
        },
        _ => Land::compact(),
    }
}

fn insert_item(
    tree: &mut SyntaxTree,
    container_path: &[Seg<'_>],
    container: &SyntaxNode,
    key: Option<&str>,
    value: &NewVal<'_>,
    at: Option<usize>,
) -> Result<(), EditError> {
    let it = Items::of(container);
    let ch = &it.ch;
    let n = it.items.len();
    let at = at.unwrap_or(n);
    if at > n {
        return Err(crate::IndexOutOfRange::new(to_bufs(container_path), at, n).into());
    }
    let root = tree.root().clone();
    let land = insert_land(container, &it, at, &root);
    let value = value.green(&land, tree.parse_options().max_depth)?;

    let reference_ws =
        (container.kind() == OBJECT && n > 0).then(|| match &ch[it.items[at.min(n - 1)]] {
            NodeOrToken::Node(m) => colon_ws(m),
            _ => String::new(),
        });
    let item = match key {
        Some(key) => {
            let mut kids = vec![mk_tok(STRING, &quote_string(key)), mk_tok(COLON, ":")];
            kids.extend(mk_ws(reference_ws.as_deref().unwrap_or(" ")));
            kids.push(value);
            NodeOrToken::Node(GreenNode::new(
                <crate::JsonLang as rowan::Language>::kind_to_raw(MEMBER),
                kids,
            ))
        }
        None => value,
    };

    let ops = if n == 0 {
        let interior = 1..it.close;
        let has_newline = interior.clone().any(|i| kind(ch, i) == Some(NEWLINE));
        let last_comment = interior
            .clone()
            .rev()
            .find(|&i| kind(ch, i).is_some_and(SyntaxKind::is_comment));
        if let Some(ci) = last_comment {
            let end = ci + 1;
            if land.multiline {
                let mut ops = Vec::new();
                if end < it.close {
                    ops.push(Op::Delete(end..it.close));
                }
                let mut els = vec![mk_tok(NEWLINE, &land.nl)];
                els.extend(mk_ws(&land.indent));
                els.push(item);
                els.push(mk_tok(NEWLINE, &land.nl));
                els.extend(mk_ws(&base_indent(container)));
                ops.push(Op::Insert(end, els));
                ops
            } else {
                vec![Op::Insert(end, vec![item])]
            }
        } else if land.multiline {
            let mut els = vec![mk_tok(NEWLINE, &land.nl)];
            els.extend(mk_ws(&land.indent));
            els.push(item);
            let mut ops = Vec::new();
            if !has_newline {
                els.push(mk_tok(NEWLINE, &land.nl));
                els.extend(mk_ws(&base_indent(container)));
                if interior.clone().all(|i| kind(ch, i) == Some(WHITESPACE)) {
                    ops.push(Op::Delete(interior));
                }
            }
            ops.push(Op::Insert(1, els));
            ops
        } else {
            if it.close > 1 && interior.clone().all(|i| kind(ch, i) == Some(WHITESPACE)) {
                let pad = text(ch, 1);
                let mut els = mk_ws(&pad);
                els.push(item);
                els.extend(mk_ws(&pad));
                vec![Op::Delete(interior), Op::Insert(1, els)]
            } else {
                vec![Op::Insert(1, vec![item])]
            }
        }
    } else if at < n {
        let r = it.items[at];
        if own_line(ch, r) {
            let s = attached_start(ch, r, false);
            let mut els = mk_ws(&ws_before(ch, r));
            els.extend([
                item,
                mk_tok(COMMA, ","),
                mk_tok(NEWLINE, &newline_before(ch, r)),
            ]);
            vec![Op::Insert(s, els)]
        } else {
            let sep = if at == 0 && n >= 2 {
                ws_before(ch, it.items[1])
            } else if at == 0 {
                lone_sep(container, &root)
            } else {
                ws_before(ch, r)
            };
            let mut els = vec![item, mk_tok(COMMA, ",")];
            els.extend(mk_ws(&sep));
            vec![Op::Insert(r, els)]
        }
    } else {
        let last = it.items[n - 1];
        let trailing_comment_nl = |from: usize| -> bool {
            let (end, nl) = scan_trailing(ch, from);
            nl.is_some() && (from..end).any(|k| kind(ch, k).is_some_and(SyntaxKind::is_comment))
        };

        let trailing = comma_after(ch, last, false);
        if let Some(tc) = trailing {
            if own_line(ch, last) {
                let (end, _) = scan_trailing(ch, tc + 1);
                let mut els = vec![mk_tok(NEWLINE, &newline_before(ch, last))];
                els.extend(mk_ws(&ws_before(ch, last)));
                els.extend([item, mk_tok(COMMA, ",")]);
                vec![Op::Insert(end, els)]
            } else if trailing_comment_nl(tc + 1) {
                vec![Op::Insert(it.close, vec![item, mk_tok(COMMA, ",")])]
            } else {
                let sep = if n >= 2 {
                    ws_before(ch, last)
                } else {
                    lone_sep(container, &root)
                };
                let mut els = mk_ws(&sep);
                els.extend([item, mk_tok(COMMA, ",")]);
                vec![Op::Insert(tc + 1, els)]
            }
        } else if own_line(ch, last) {
            let (end, _) = scan_trailing(ch, last + 1);
            let mut els = vec![mk_tok(NEWLINE, &newline_before(ch, last))];
            els.extend(mk_ws(&ws_before(ch, last)));
            els.push(item);
            vec![
                Op::Insert(last + 1, vec![mk_tok(COMMA, ",")]),
                Op::Insert(end, els),
            ]
        } else if trailing_comment_nl(last + 1) {
            vec![
                Op::Insert(last + 1, vec![mk_tok(COMMA, ",")]),
                Op::Insert(it.close, vec![item]),
            ]
        } else {
            let sep = if n >= 2 {
                ws_before(ch, last)
            } else {
                lone_sep(container, &root)
            };
            let mut els = vec![mk_tok(COMMA, ",")];
            els.extend(mk_ws(&sep));
            els.push(item);
            vec![Op::Insert(last + 1, els)]
        }
    };
    let op = if key.is_some() {
        "insert_member"
    } else {
        "insert_element"
    };
    install(tree, container, rebuild(container, ops), op)
}

fn token_lines(ch: &[SyntaxElement], start: usize, end: usize) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, e) in ch.iter().enumerate().take(end).skip(start) {
        if e.kind() == NEWLINE {
            out.push((std::mem::take(&mut cur), i + 1));
        } else {
            cur.push_str(&text(ch, i));
        }
    }
    out
}

fn remove_ops(it: &Items, i: usize, opts: &RemoveOptions) -> Result<Vec<Op>, EditError> {
    use crate::trivia::{GapKind, Slot, find};
    use itocore::trivia::tidy_after_removal;
    use std::ops::Range;
    let ch = &it.ch;
    let n = it.items.len();
    let c = it.items[i];
    let own = own_line(ch, c);

    let comma_after = comma_after(ch, c, false);
    let (tend, nl) = scan_trailing(ch, comma_after.map_or(c + 1, |j| j + 1));
    let ends_line = nl.is_some() || tend == it.close;
    let comma_before = comma_before(ch, c);

    let mut ops: Vec<Op> = Vec::new();
    let mut removed: Range<usize>;
    let mut inserted: Vec<String> = Vec::new();
    let gaps = if own && ends_line {
        let item = SyntaxNode::clone(&ch[c].as_node().cloned().expect("an item is a node"));
        let before = find(&item, Slot::Before, "remove");
        let after = find(&item, Slot::After, "remove");
        match (before, after) {
            (Ok(b), Ok(a)) if b.kind == GapKind::Lines => Some((b, a)),
            _ => None,
        }
    } else {
        None
    };
    if let Some((b, a)) = gaps {
        let ls = line_start(ch, c);
        let e = nl.map_or(tend, |x| x + 1);
        let a_end = if a.kind == GapKind::Lines && a.start == e {
            a.end
        } else {
            e
        };
        let mut before = token_lines(ch, b.start, b.end);
        let real_before = before.len();
        let after = token_lines(ch, e, a_end);
        let att_start = attached_start(ch, c, false).max(b.start);
        let attached = token_lines(ch, att_start, ls).len();
        if !opts.comment {
            let tail: String = (comma_after.map_or(c + 1, |j| j + 1)..tend)
                .filter(|&k| kind(ch, k).is_some_and(SyntaxKind::is_comment))
                .map(|k| text(ch, k))
                .collect::<Vec<_>>()
                .join(" ");
            if !tail.is_empty() {
                before.push((format!("{}{tail}", ws_before(ch, c)), 0));
            }
        }
        let b_lines: Vec<String> = before.iter().map(|(l, _)| l.clone()).collect();
        let a_lines: Vec<String> = after.iter().map(|(l, _)| l.clone()).collect();
        let out = tidy_after_removal(&b_lines, attached, &a_lines, i == 0, i + 1 == n, opts);

        let max_p = real_before.min(out.len());
        let p = (0..max_p).take_while(|&k| out[k] == b_lines[k]).count();
        let max_q = a_lines.len().min(out.len() - p);
        let q = (0..max_q)
            .take_while(|&k| out[out.len() - 1 - k] == a_lines[a_lines.len() - 1 - k])
            .count();
        let from = if p == 0 { b.start } else { before[p - 1].1 };
        let to = if q == 0 {
            a_end
        } else if q == a_lines.len() {
            e
        } else {
            after[a_lines.len() - q - 1].1
        };
        removed = from..to;
        inserted = out[p..out.len() - q].to_vec();
        ops.push(Op::Delete(removed.clone()));
        if !inserted.is_empty() {
            let eol = newline_before(ch, c);
            let text: String = inserted.iter().map(|l| format!("{l}{eol}")).collect();
            let mut greens: Vec<Green> = Vec::new();
            let mut pos = 0;
            while pos < text.len() {
                let Ok(Some((k, end))) = crate::lexer::lex(&text, pos) else {
                    return Err(Internal::new("a kept trivia line does not lex").into());
                };
                greens.push(mk_tok(k, &text[pos..end]));
                pos = end;
            }
            ops.push(Op::Insert(to, greens));
        }
        if comma_after.is_none()
            && n > 1
            && let Some(pc) = comma_before
        {
            ops.push(Op::Delete(pc..pc + 1));
        }
    } else if own && ends_line {
        let s = if opts.comment {
            attached_start(ch, c, false)
        } else {
            line_start(ch, c)
        };
        let e = nl.map_or(tend, |x| x + 1);
        removed = s..e;
        ops.push(Op::Delete(s..e));
        if comma_after.is_none()
            && n > 1
            && let Some(pc) = comma_before
        {
            ops.push(Op::Delete(pc..pc + 1));
        }
    } else if comma_after.is_none() && n > 1 && comma_before.is_some() {
        let pc = comma_before.expect("checked");
        removed = pc..c + 1;
        ops.push(Op::Delete(removed.clone()));
    } else {
        let mut e = comma_after.map_or(c + 1, |j| j + 1);
        if comma_after.is_some() && kind(ch, e) == Some(WHITESPACE) {
            e += 1;
        }
        removed = c..e;

        let ls = line_start(ch, c);
        if own && opts.comment && attached_start(ch, c, false) < ls {
            let att = attached_start(ch, c, false);
            ops.push(Op::Delete(att..ls));
            removed = att..e;
        }
        ops.push(Op::Delete(c..e));
    }

    if n == 1 {
        let interior_left = (1..it.close).filter(|k| !removed.contains(k));
        if interior_left
            .clone()
            .all(|k| matches!(kind(ch, k), Some(WHITESPACE | NEWLINE)))
            && inserted.iter().all(|l| l.trim().is_empty())
        {
            ops = vec![Op::Delete(1..it.close)];
        }
    }
    Ok(ops)
}

fn permute(
    tree: &mut SyntaxTree,
    container: &SyntaxNode,
    order: &[usize],
) -> Result<(), EditError> {
    let it = Items::of(container);
    let ch = &it.ch;
    let n = it.items.len();
    debug_assert_eq!(order.len(), n);
    if n < 2 || order.iter().enumerate().all(|(p, &k)| p == k) {
        return Ok(());
    }

    struct Slot {
        lead: std::ops::Range<usize>,

        indent: std::ops::Range<usize>,

        prefix: std::ops::Range<usize>,
        item: usize,

        pre: std::ops::Range<usize>,
        comma: Option<usize>,

        tail: std::ops::Range<usize>,

        rest: std::ops::Range<usize>,
    }

    let heads: Vec<Option<usize>> = it.items.iter().map(|&c| line_head(ch, c)).collect();
    let starts: Vec<usize> = it
        .items
        .iter()
        .zip(&heads)
        .map(|(&c, head)| head.map_or(c, |h| attached_start_from(ch, h, false)))
        .collect();
    let slots: Vec<Slot> = (0..n)
        .map(|k| {
            let c = it.items[k];
            let (lead, indent, prefix) = match heads[k] {
                Some(h) => {
                    let ind_end = if kind(ch, h) == Some(WHITESPACE) {
                        h + 1
                    } else {
                        h
                    };
                    (starts[k]..h, h..ind_end, ind_end..c)
                }
                None => (c..c, c..c, c..c),
            };
            let end = starts.get(k + 1).copied().unwrap_or(it.close);
            let (pre, comma, after) =
                if let Some(j) = comma_after(ch, c, false).filter(|&j| j < end) {
                    (c + 1..j, Some(j), j + 1..end)
                } else {
                    (c + 1..c + 1, None, c + 1..end)
                };
            let nl = (after.start..after.end).find(|&x| kind(ch, x) == Some(NEWLINE));
            let (tail, rest) = match nl {
                Some(x) => (after.start..x, x..after.end),
                None => (after.start..after.start, after.clone()),
            };
            Slot {
                lead,
                indent,
                prefix,
                item: c,
                pre,
                comma,
                tail,
                rest,
            }
        })
        .collect();

    let newline = (0..ch.len())
        .find(|&i| kind(ch, i) == Some(NEWLINE))
        .map_or_else(|| "\n".to_string(), |i| text(ch, i));
    let mut out: Vec<Green> = (0..starts[0]).map(|i| to_green(&ch[i])).collect();
    for (p, &k) in order.iter().enumerate() {
        let (slot, moved) = (&slots[p], &slots[k]);
        for r in [&moved.lead, &slot.indent, &moved.prefix] {
            out.extend(r.clone().map(|i| to_green(&ch[i])));
        }
        out.push(to_green(&ch[moved.item]));
        out.extend(slot.pre.clone().map(|i| to_green(&ch[i])));
        if let Some(c) = slot.comma {
            out.push(to_green(&ch[c]));
        }
        out.extend(moved.tail.clone().map(|i| to_green(&ch[i])));

        let comment_moved = moved
            .tail
            .clone()
            .any(|i| kind(ch, i) == Some(LINE_COMMENT));
        if comment_moved && (slot.rest.is_empty() || kind(ch, slot.rest.start) != Some(NEWLINE)) {
            out.push(mk_tok(NEWLINE, &newline));
        }
        out.extend(slot.rest.clone().map(|i| to_green(&ch[i])));
    }
    out.extend((it.close..ch.len()).map(|i| to_green(&ch[i])));
    let green = GreenNode::new(
        <crate::JsonLang as rowan::Language>::kind_to_raw(container.kind()),
        out,
    );

    let start = usize::from(ch[starts[0]].text_range().start());
    let end = ch.get(it.close).map_or_else(
        || usize::from(container.text_range().end()),
        |e| usize::from(e.text_range().start()),
    );
    let delta =
        i64::from(u32::from(green.text_len())) - i64::from(u32::from(container.text_range().len()));
    let new_len = usize::try_from((end - start) as i64 + delta)
        .map_err(|_| Internal::new("a reorder changed the length inconsistently"))?;
    let splice = Splice::new(itocore::text_range(start..end), itocore::text_size(new_len));
    install(tree, container, (green, vec![splice]), "reorder")
}
