use std::cmp::Ordering;
use std::ops::Range;

use rowan::{NodeOrToken, TextSize};

use itocore::{Fragment, RemoveOptions};

use crate::ParseOptions;
use crate::ast::get::{Fail, key_error, resolve_at};
use crate::ast::*;
use crate::error::{NodeKind, node_kind};
use crate::layout::LayoutOptions;
use crate::lexer::is_ident;
use crate::path::Seg;
use crate::quoting::{format_key, quote_string};
use crate::syntax::{SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxToken, SyntaxTree};
use crate::value::Value;

use super::comment::ends_in_heredoc;
use super::{EditError, Options, SortOrder, TextEdit};

pub use super::comment::{
    remove_key_comment, remove_leading_comment, remove_trailing_comment, set_key_comment,
    set_leading_comment, set_trailing_comment,
};

const VALUE: &[NodeKind] = &[NodeKind::Entry, NodeKind::Expression];
const CONTAINER: &[NodeKind] = &[NodeKind::Body, NodeKind::Mapping, NodeKind::Sequence];
const MEMBERS: &[NodeKind] = &[NodeKind::Body, NodeKind::Mapping];
const TUPLE: &[NodeKind] = &[NodeKind::Sequence];
const BODY_K: &[NodeKind] = &[NodeKind::Body];
const ITEM: &[NodeKind] = &[NodeKind::Entry, NodeKind::Block];
const ENTRY: &[NodeKind] = &[NodeKind::Entry];
const LISTED: &[NodeKind] = &[NodeKind::Entry, NodeKind::Block, NodeKind::Expression];

pub type Plan = Result<Vec<TextEdit>, EditError>;

pub(super) struct Lay {
    pub nl: &'static str,

    unit: String,
    explicit_indent: bool,

    pub align: Option<bool>,

    one_line_bodies: Vec<Range<usize>>,
}

impl Lay {
    pub(super) fn new(text: &str, tree: &SyntaxTree, o: &Options) -> Result<Lay, EditError> {
        o.layout.check()?;
        let explicit_indent = o.layout.indent.is_some();
        let unit = match o.layout.indent {
            Some(n) => " ".repeat(n),
            None => doc_unit(text, tree).unwrap_or_else(|| "  ".to_string()),
        };
        Ok(Lay {
            nl: o.layout.newline_str().unwrap_or_else(|| nl_of(text)),
            unit,
            explicit_indent,
            align: o.layout.align_equals,
            one_line_bodies: one_line_bodies(tree),
        })
    }

    pub(super) fn heredoc_tail(
        &self,
        text: &str,
        at: usize,
        f: &Piece,
        operation: &'static str,
    ) -> Result<&'static str, EditError> {
        if !f.heredoc_end {
            return Ok("");
        }
        let rest = text[at..].trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return Ok(self.nl);
        }
        if rest.starts_with('\n') || rest.starts_with("\r\n") {
            return Ok("");
        }
        if rest.starts_with(['#']) || rest.starts_with("//") || rest.starts_with("/*") {
            return Err(EditError::unplaceable(
                operation,
                "a comment follows on the line, and a heredoc has to end its line",
            ));
        }
        if self
            .one_line_bodies
            .iter()
            .any(|r| r.start <= at && at <= r.end)
        {
            return Err(EditError::unplaceable(
                operation,
                "a heredoc needs line breaks, and a one-line block has none",
            ));
        }
        Ok(self.nl)
    }

    pub(super) fn deeper(&self, base: &str) -> String {
        if !self.explicit_indent && base.contains('\t') {
            format!("{base}\t")
        } else {
            format!("{base}{}", self.unit)
        }
    }
}

fn one_line_bodies(tree: &SyntaxTree) -> Vec<Range<usize>> {
    tree.root()
        .descendants()
        .filter(|n| {
            n.kind() == BODY
                && n.parent().is_some_and(|p| p.kind() == BLOCK)
                && !n.children_with_tokens().any(|e| e.kind() == NEWLINE)
        })
        .map(|n| start_of(&n, 0)..end_of(&n, 0))
        .collect()
}

fn doc_unit(text: &str, tree: &SyntaxTree) -> Option<String> {
    for b in tree.root().descendants().filter(|n| n.kind() == BLOCK) {
        let Some(body) = b.children().find(|n| n.kind() == BODY) else {
            continue;
        };
        if !body.children_with_tokens().any(|e| e.kind() == NEWLINE) {
            continue;
        }
        if let Some(item) = body
            .children()
            .find(|n| matches!(n.kind(), ATTRIBUTE | BLOCK))
        {
            let outer = indent_at(text, start_of(&b, 0));
            let inner = indent_at(text, start_of(&item, 0));
            if let Some(unit) = inner.strip_prefix(&outer)
                && !unit.is_empty()
            {
                return Some(unit.to_string());
            }
        }
    }
    None
}

pub(super) fn start_of(n: &SyntaxNode, base: usize) -> usize {
    base + usize::from(n.text_range().start())
}

pub(super) fn end_of(n: &SyntaxNode, base: usize) -> usize {
    base + usize::from(n.text_range().end())
}

pub(super) fn tok_start(t: &SyntaxToken, base: usize) -> usize {
    base + usize::from(t.text_range().start())
}

pub(super) fn tok_end(t: &SyntaxToken, base: usize) -> usize {
    base + usize::from(t.text_range().end())
}

pub(super) fn line_start(s: &str, off: usize) -> usize {
    let bom = itocore::text::bom_len(s);
    if off <= bom {
        return if off == bom { bom } else { 0 };
    }
    itocore::text::line_start(s, off, itocore::text::LineBreakPolicy::LfAndCrLf).max(bom)
}

pub(super) fn after_line(s: &str, off: usize) -> usize {
    itocore::text::after_line(s, off, itocore::text::LineBreakPolicy::LfAndCrLf)
}

pub(super) fn after_item_line(s: &str, mut off: usize) -> usize {
    let mut comma = true;
    loop {
        let t = s[off..].trim_start_matches([' ', '\t']);
        let at = s.len() - t.len();
        if comma && t.starts_with(',') {
            comma = false;
            off = at + 1;
        } else if let Some(inner) = t.strip_prefix("/*") {
            off = inner.find("*/").map_or(s.len(), |i| at + 2 + i + 2);
        } else {
            return after_line(s, at);
        }
    }
}

pub(super) fn indent_at(s: &str, off: usize) -> String {
    itocore::text::indent_at_line_start(s, line_start(s, off)).to_string()
}

pub(super) fn only_ws_before(s: &str, off: usize) -> bool {
    s[line_start(s, off)..off]
        .chars()
        .all(|c| matches!(c, ' ' | '\t'))
}

pub(super) fn nl_of(s: &str) -> &'static str {
    if s.contains("\r\n") { "\r\n" } else { "\n" }
}

fn root_of(n: &SyntaxNode) -> SyntaxNode {
    n.ancestors().last().expect("a node is its own ancestor")
}

fn attached_start(text: &str, root: &SyntaxNode, base: usize, item_start: usize) -> usize {
    let mut ls = line_start(text, item_start);
    while ls > 0 {
        let prev = line_start(text, ls - 1);
        if is_comment_line(text, root, base, prev) {
            ls = prev;
        } else {
            break;
        }
    }
    ls
}

fn is_comment_line(text: &str, root: &SyntaxNode, base: usize, ls: usize) -> bool {
    let off = ls
        + text[ls..]
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .count();
    let line_end = text[off..].find('\n').map_or(text.len(), |i| off + i);
    let line = text[off..line_end].trim_end_matches('\r');
    if line.is_empty() || off >= text.len() || off < base {
        return false;
    }
    let Some(tok) = root
        .token_at_offset(TextSize::new((off - base) as u32))
        .right_biased()
    else {
        return false;
    };
    tok.kind() == COMMENT
        && tok_start(&tok, base) == off
        && tok_end(&tok, base) == off + line.len()
        && tok
            .parent()
            .is_some_and(|p| matches!(p.kind(), BODY | TUPLE_EXPR | OBJECT_EXPR))
}

pub(super) struct Piece {
    pub text: String,

    pub verbatim: bool,

    pub heredoc_end: bool,
}

pub(super) fn raw_ends_in_heredoc(src: &str) -> bool {
    ExprTree::parse(src)
        .tree()
        .root()
        .last_token()
        .is_some_and(|t| t.kind() == HEREDOC)
}

fn contains_heredoc(text: &str) -> bool {
    text.match_indices("<<")
        .any(|(i, _)| crate::lexer::heredoc_open(&text[i..]).is_some())
}

pub(super) fn expr_fragment(src: &str, o: &ParseOptions) -> Result<Piece, EditError> {
    let t = src.trim();
    if t.is_empty() {
        return Err(EditError::fragment("empty expression"));
    }
    let et = ExprTree::parse_with(t, o);
    let errs = crate::diag::expr_diagnostics(&et);
    if let Some(e) = errs.into_iter().next() {
        return Err(EditError::fragment_parse(e));
    }

    if let Some(tok) = et.tree().root().last_token()
        && tok.kind() == COMMENT
        && !tok.text().starts_with("/*")
    {
        return Err(EditError::fragment(
            "an inline expression cannot end with a line comment",
        ));
    }
    Ok(Piece {
        verbatim: contains_heredoc(t),
        heredoc_end: raw_ends_in_heredoc(t),
        text: t.to_string(),
    })
}

fn item_fragment(src: &str, o: &ParseOptions) -> Result<Piece, EditError> {
    let t = src.trim();

    let (tree, _) = crate::parse_recover_with(&format!("{t}\n"), o);
    if let Some(e) = crate::diag::diagnostics(&tree).into_iter().next() {
        return Err(EditError::fragment_parse(e));
    }
    let n = Root::new(&tree).body().items().count();
    if n != 1 {
        return Err(EditError::fragment(format!(
            "expected exactly one attribute or block, found {n}"
        )));
    }

    let heredoc_end = Root::new(&tree)
        .body()
        .attributes()
        .next()
        .and_then(|a| a.value())
        .is_some_and(|v| raw_ends_in_heredoc(v.text()));
    Ok(Piece {
        verbatim: contains_heredoc(t),
        heredoc_end,
        text: t.to_string(),
    })
}

fn value_fragment(v: &Value, o: &Options, lay: &Lay) -> Result<Piece, EditError> {
    let l = crate::LayoutOptions::default();
    let text = crate::value::write::write_expr_unit(v, &l, &lay.unit).map_err(|e| match e {
        crate::BuildError::Layout(l) => EditError::Layout(l),
        crate::BuildError::Internal(i) => EditError::Internal(i),
        other => EditError::fragment(other.to_string()),
    })?;
    expr_fragment(&text, &o.parse)
}

fn piece_of(f: Fragment<'_, Value>, o: &Options, lay: &Lay) -> Result<Piece, EditError> {
    match f {
        Fragment::Text(t) => expr_fragment(t, &o.parse),
        Fragment::Value(v) => value_fragment(v, o, lay),
    }
}

fn render(f: &Piece, indent: &str, nl: &str) -> String {
    let norm = f.text.replace("\r\n", "\n");
    if f.verbatim {
        return norm.replace('\n', nl);
    }
    let mut out = String::new();
    for (i, line) in norm.split('\n').enumerate() {
        if i > 0 {
            out.push_str(nl);
            if !line.is_empty() {
                out.push_str(indent);
            }
        }
        out.push_str(line);
    }
    out
}

fn fail(f: Fail, path: &[Seg<'_>], at: usize) -> EditError {
    key_error(f, path, at).into()
}

pub(super) fn target(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Node, EditError> {
    resolve_at(tree, path).map_err(|(at, f)| fail(f, path, at))
}

enum Container {
    Body(Body),
    Tuple(TupleExpr),
    Object(ObjectExpr),
}

impl Container {
    fn syntax(&self) -> &SyntaxNode {
        match self {
            Container::Body(b) => b.syntax(),
            Container::Tuple(t) => t.syntax(),
            Container::Object(o) => o.syntax(),
        }
    }

    fn base(&self) -> usize {
        match self {
            Container::Body(b) => b.ctx().base,
            Container::Tuple(t) => t.ctx().base,
            Container::Object(o) => o.ctx().base,
        }
    }
}

fn wrong_node(path: &[Seg<'_>], expected: &'static [NodeKind], node: &SyntaxNode) -> EditError {
    EditError::wrong_kind(path, expected, node_kind(node.kind()))
}

fn expr_container(e: Expr, path: &[Seg<'_>]) -> Result<Container, EditError> {
    match e {
        Expr::Tuple(t) => Ok(Container::Tuple(t)),
        Expr::Object(o) => Ok(Container::Object(o)),
        Expr::Paren(p) => match p.inner() {
            Some(i) => expr_container(i, path),
            None => Err(wrong_node(path, CONTAINER, p.syntax())),
        },
        other => Err(wrong_node(path, CONTAINER, other.syntax())),
    }
}

fn attr_expr(a: &Attribute, o: &Options, path: &[Seg<'_>]) -> Result<Expr, EditError> {
    let raw = a.value().ok_or_else(|| EditError::not_found(path))?;
    let et = raw.parse_with(&o.parse);
    if let Some(e) = et.errors().first() {
        return Err(EditError::UnparsableValue { source: e.clone() });
    }
    et.expr().ok_or_else(|| EditError::not_found(path))
}

fn container(tree: &SyntaxTree, path: &[Seg<'_>], o: &Options) -> Result<Container, EditError> {
    match target(tree, path)? {
        Node::Body(b) => Ok(Container::Body(b)),
        Node::Block(b) => b
            .body()
            .map(Container::Body)
            .ok_or_else(|| EditError::not_found(path)),
        Node::Attribute(a) => expr_container(attr_expr(&a, o, path)?, path),
        Node::ObjectItem(e) => match e.value() {
            Some(v) => expr_container(v, path),
            None => Err(EditError::not_found(path)),
        },
        Node::Expr(x) => expr_container(x, path),
    }
}

fn splice(text: &str, range: Range<usize>, f: &Piece, lay: &Lay) -> Plan {
    let indent = indent_at(text, range.start);
    let tail = lay.heredoc_tail(text, range.end, f, "set")?;
    Ok(vec![TextEdit::replace(
        range.start,
        range.end,
        format!("{}{tail}", render(f, &indent, lay.nl)),
    )])
}

pub fn set<'v>(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Plan {
    let o = &Options::of(tree, layout);
    let lay = Lay::new(text, tree, o)?;
    let f = piece_of(value.into(), o, &lay)?;
    set_fragment(text, tree, path, f, o, &lay)
}

fn set_fragment(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    f: Piece,
    o: &Options,
    lay: &Lay,
) -> Plan {
    if path.is_empty() {
        return Err(EditError::wrong_kind(path, VALUE, node_kind(ROOT)));
    }
    match resolve_at(tree, path) {
        Ok(Node::Attribute(a)) => match a.value() {
            Some(v) => splice(text, v.range(), &f, lay),
            None => Err(EditError::not_found(path)),
        },
        Ok(Node::ObjectItem(e)) => match e.value() {
            Some(v) => {
                let mut r = v.range();
                if f.heredoc_end {
                    let rest = text[r.end..].trim_start_matches([' ', '\t']);
                    if let Some(after) = rest.strip_prefix(',') {
                        r.end = text.len() - after.trim_start_matches([' ', '\t']).len();
                    }
                }
                splice(text, r, &f, lay)
            }
            None => Err(EditError::not_found(path)),
        },
        Ok(Node::Expr(x)) => splice(text, x.range(), &f, lay),
        Ok(t @ (Node::Body(_) | Node::Block(_))) => {
            Err(EditError::wrong_kind(path, VALUE, t.kind()))
        }
        Err((at, Fail::NotFound | Fail::IndexOutOfRange { .. })) if at + 1 == path.len() => {
            let (parent, last) = path.split_at(path.len() - 1);
            match crate::path::step(last[0]) {
                Err(_) => Err(fail(Fail::NotFound, path, at)),
                Ok(crate::path::Step::Key(k)) => {
                    insert_member_fragment(text, tree, parent, k, f, None, o, lay)
                }
                Ok(crate::path::Step::Index(i)) => {
                    insert_element_fragment(text, tree, parent, f, Some(i), o, lay)
                }
            }
        }
        Err((at, f)) => Err(fail(f, path, at)),
    }
}

fn check_index(path: &[Seg<'_>], index: Option<usize>, len: usize) -> Result<usize, EditError> {
    match index {
        None => Ok(len),
        Some(i) if i <= len => Ok(i),
        Some(i) => Err(EditError::index_out_of_range(path, i, len)),
    }
}

pub fn insert_member<'v>(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    key: &str,
    value: impl Into<Fragment<'v, Value>>,
    index: Option<usize>,
    layout: &LayoutOptions,
) -> Plan {
    let o = &Options::of(tree, layout);
    let lay = Lay::new(text, tree, o)?;
    let f = piece_of(value.into(), o, &lay)?;
    insert_member_fragment(text, tree, parent, key, f, index, o, &lay)
}

#[allow(clippy::too_many_arguments)]
fn insert_member_fragment(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    key: &str,
    f: Piece,
    index: Option<usize>,
    o: &Options,
    lay: &Lay,
) -> Plan {
    match container(tree, parent, o)? {
        Container::Body(body) => {
            if !is_ident(key) {
                return Err(EditError::invalid_name(key));
            }
            let taken = body.items().any(|i| match i {
                Item::Attribute(a) => a.name() == key,
                Item::Block(b) => b.ident() == key,
            });
            if taken {
                return Err(EditError::key_exists(parent, key));
            }
            let n = body.items().count();
            let i = check_index(parent, index, n)?;
            let piece = attribute_text(text, &body, i, key, &f.text, lay);
            insert_item_at(
                text,
                &body,
                i,
                &Piece {
                    text: piece,
                    verbatim: f.verbatim,
                    heredoc_end: f.heredoc_end,
                },
                lay,
            )
        }
        Container::Object(obj) => {
            if !find_entries(&obj, key).is_empty() {
                return Err(EditError::key_exists(parent, key));
            }
            let n = obj.items().count();
            let i = check_index(parent, index, n)?;
            let entry = entry_text(&object_style(text, &obj), key, &f);
            list_for(text, obj.syntax(), obj.ctx().base, false, lay).insert(i, &entry)
        }
        Container::Tuple(t) => Err(wrong_node(parent, MEMBERS, t.syntax())),
    }
}

fn attribute_text(
    text: &str,
    body: &Body,
    index: usize,
    name: &str,
    value: &str,
    lay: &Lay,
) -> String {
    let items: Vec<Item> = body.items().collect();
    let neighbour = items
        .get(index.wrapping_sub(1))
        .filter(|_| index > 0)
        .and_then(|i| match i {
            Item::Attribute(a) => Some(a.clone()),
            _ => None,
        })
        .or_else(|| {
            items.get(index).and_then(|i| match i {
                Item::Attribute(a) => Some(a.clone()),
                _ => None,
            })
        });
    let mut pad = 1;
    if let Some(n) = neighbour
        && !body.is_one_line()
    {
        let name_tok = n.name_token();
        let eq = n
            .syntax()
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == EQ);
        if let Some(eq) = eq {
            let ns = usize::from(name_tok.text_range().start());
            let ne = usize::from(name_tok.text_range().end());
            let es = usize::from(eq.text_range().start());
            let spaces = es - ne;
            let aligned = lay.align.unwrap_or(spaces > 1);
            if aligned {
                let col = |off: usize| text[line_start(text, off)..off].chars().count();
                let eq_col = col(es);
                let indent = indent_at(text, ns).chars().count();
                if eq_col > indent + name.chars().count() {
                    pad = eq_col - indent - name.chars().count();
                }
            }
        }
    }
    format!("{name}{}= {value}", " ".repeat(pad))
}

pub fn insert_element<'v>(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    value: impl Into<Fragment<'v, Value>>,
    index: Option<usize>,
    layout: &LayoutOptions,
) -> Plan {
    let o = &Options::of(tree, layout);
    let lay = Lay::new(text, tree, o)?;
    let f = piece_of(value.into(), o, &lay)?;
    insert_element_fragment(text, tree, parent, f, index, o, &lay)
}

fn insert_element_fragment(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    f: Piece,
    index: Option<usize>,
    o: &Options,
    lay: &Lay,
) -> Plan {
    match container(tree, parent, o)? {
        Container::Tuple(t) => {
            let i = check_index(parent, index, t.elements().count())?;
            list_for(text, t.syntax(), t.ctx().base, true, lay).insert(i, &f)
        }
        other => Err(wrong_node(parent, TUPLE, other.syntax())),
    }
}

pub fn insert_item(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    item: &str,
    index: Option<usize>,
    layout: &LayoutOptions,
) -> Plan {
    let o = &Options::of(tree, layout);
    let lay = Lay::new(text, tree, o)?;
    let f = item_fragment(item, &o.parse)?;
    match container(tree, parent, o)? {
        Container::Body(body) => {
            let i = check_index(parent, index, body.items().count())?;
            insert_item_at(text, &body, i, &f, &lay)
        }
        other => Err(wrong_node(parent, BODY_K, other.syntax())),
    }
}

fn insert_item_at(text: &str, body: &Body, index: usize, f: &Piece, lay: &Lay) -> Plan {
    let items: Vec<Item> = body.items().collect();
    let root = root_of(body.syntax());
    let nl = lay.nl;
    let block = body.syntax().parent().filter(|p| p.kind() == BLOCK);
    let block_indent = block.as_ref().map(|b| indent_at(text, start_of(b, 0)));

    let sibling = items
        .get(index.min(items.len().saturating_sub(1)))
        .filter(|_| !body.is_one_line());
    let indent = match (sibling, &block_indent) {
        (Some(it), _) => indent_at(text, it.range().start),
        (None, Some(bi)) => lay.deeper(bi),
        (None, None) => String::new(),
    };
    let piece = format!("{indent}{}", render(f, &indent, nl));
    let (bs, be) = (body.range().start, body.range().end);

    if body.is_one_line() {
        let old = text[bs..be].trim();
        let bi = block_indent.unwrap_or_default();
        let old_piece = format!("{indent}{old}");
        let new = match (old.is_empty(), index) {
            (true, _) => piece,
            (false, 0) => format!("{piece}{nl}{old_piece}"),
            (false, _) => format!("{old_piece}{nl}{piece}"),
        };
        return Ok(vec![TextEdit::replace(
            bs,
            be,
            format!("{nl}{new}{nl}{bi}"),
        )]);
    }

    if let Some(it) = items.get(index) {
        let s = it.range().start;
        if !only_ws_before(text, s) {
            return Err(EditError::unplaceable(
                "insert_item",
                "the item at this position shares its line with other code",
            ));
        }
        return Ok(vec![TextEdit::insert(
            attached_start(text, &root, 0, s),
            format!("{piece}{nl}"),
        )]);
    }

    let ls = line_start(text, be);
    if text[ls..be].chars().all(|c| matches!(c, ' ' | '\t')) {
        Ok(vec![TextEdit::insert(ls, format!("{piece}{nl}"))])
    } else {
        let tail = lay.heredoc_tail(text, be, f, "insert_item")?;
        Ok(vec![TextEdit::insert(be, format!("{nl}{piece}{tail}"))])
    }
}

pub fn remove(text: &str, tree: &SyntaxTree, path: &[Seg<'_>]) -> Plan {
    remove_with(text, tree, path, &RemoveOptions::default())
}

pub fn remove_with(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], opts: &RemoveOptions) -> Plan {
    remove_impl(
        text,
        tree,
        path,
        &Options::of(tree, &LayoutOptions::default()),
        opts,
    )
}

fn remove_impl(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    o: &Options,
    opts: &RemoveOptions,
) -> Plan {
    let keep = !opts.comment;
    if path.is_empty() {
        return Err(EditError::RemoveRoot);
    }
    let lay = Lay::new(text, tree, o)?;
    match target(tree, path)? {
        Node::Attribute(a) => remove_body_item(text, path, a.syntax(), a.ctx(), opts, lay.nl),
        Node::Block(b) => remove_body_item(text, path, b.syntax(), b.ctx(), opts, lay.nl),
        Node::ObjectItem(e) => {
            let obj = e
                .syntax()
                .parent()
                .and_then(|p| ObjectExpr::cast(p, e.ctx()))
                .ok_or_else(|| wrong_node(path, ENTRY, e.syntax()))?;
            let i = obj
                .items()
                .position(|x| x.syntax() == e.syntax())
                .expect("an entry is in its object");
            list_for(text, obj.syntax(), obj.ctx().base, false, &lay).remove(i, keep)
        }
        Node::Expr(x) => {
            let t = x
                .syntax()
                .parent()
                .and_then(|p| TupleExpr::cast(p, x.ctx()))
                .ok_or_else(|| wrong_node(path, LISTED, x.syntax()))?;
            let i = t
                .elements()
                .position(|e| e.syntax() == x.syntax())
                .expect("an element is in its tuple");
            list_for(text, t.syntax(), t.ctx().base, true, &lay).remove(i, keep)
        }
        Node::Body(_) => Err(EditError::RemoveRoot),
    }
}

fn remove_body_item(
    text: &str,
    path: &[Seg<'_>],
    node: &SyntaxNode,
    ctx: &Ctx,
    opts: &RemoveOptions,
    nl: &str,
) -> Plan {
    let keep_comments = !opts.comment;
    let parent = node
        .parent()
        .and_then(|n| Body::cast(n, ctx))
        .ok_or_else(|| wrong_node(path, ITEM, node))?;
    let range = node_range(node, ctx);
    let (s, e) = (range.start, range.end);
    if parent.is_one_line() {
        let tail = text[e..].len() - text[e..].trim_start_matches([' ', '\t']).len();
        return Ok(vec![TextEdit::delete(s, e + tail)]);
    }
    if let Some(edit) = tidy_removal(text, node, ctx, opts, nl) {
        return Ok(vec![edit]);
    }
    let root = root_of(node);

    let ls = line_start(text, s);
    let in_comment = root
        .token_at_offset(TextSize::new(ls as u32))
        .right_biased()
        .is_some_and(|t| t.kind() == COMMENT && tok_start(&t, 0) < ls);
    let from = if in_comment {
        s
    } else if keep_comments {
        line_start(text, s)
    } else {
        attached_start(text, &root, 0, s)
    };
    Ok(vec![TextEdit::delete(from, after_item_line(text, e))])
}

fn tidy_removal(
    text: &str,
    node: &SyntaxNode,
    ctx: &Ctx,
    opts: &RemoveOptions,
    nl: &str,
) -> Option<TextEdit> {
    use crate::ast::trivia::gap_between;
    let body = node.parent()?;
    let (left, right) = (node.prev_sibling(), node.next_sibling());
    let is_item = |n: &SyntaxNode| matches!(n.kind(), ATTRIBUTE | BLOCK);
    if left.as_ref().is_some_and(|n| !is_item(n)) || right.as_ref().is_some_and(|n| !is_item(n)) {
        return None;
    }
    let before = gap_between(&body, left.as_ref(), Some(node))?;
    let after = gap_between(&body, Some(node), right.as_ref())?;
    let range = node_range(node, ctx);
    if before.end + ctx.base != line_start(text, range.start)
        || after.start + ctx.base != after_item_line(text, range.end)
    {
        return None;
    }
    let attached = super::trivia::attached_len(&before.lines);
    let merged = itocore::trivia::tidy_after_removal(
        &before.lines,
        attached,
        &after.lines,
        left.is_none(),
        right.is_none(),
        opts,
    );
    let mut out = String::new();
    for l in &merged {
        out.push_str(l);
        out.push_str(nl);
    }

    let end = after.end + ctx.base;
    if end == text.len()
        && !text.ends_with('\n')
        && let Some(last) = after.lines.last()
        && merged.last() == Some(last)
    {
        out.truncate(out.len() - nl.len());
    }
    Some(TextEdit::replace(before.start + ctx.base, end, out))
}

fn node_range(node: &SyntaxNode, ctx: &Ctx) -> Range<usize> {
    ctx.base + usize::from(node.text_range().start())
        ..ctx.base + usize::from(node.text_range().end())
}

pub fn rename_key(_text: &str, tree: &SyntaxTree, path: &[Seg<'_>], new_name: &str) -> Plan {
    match target(tree, path)? {
        Node::Attribute(a) => {
            let body = a
                .syntax()
                .parent()
                .and_then(|p| Body::cast(p, a.ctx()))
                .ok_or_else(|| wrong_node(path, ENTRY, a.syntax()))?;
            if !is_ident(new_name) {
                return Err(EditError::invalid_name(new_name));
            }
            if a.name() != new_name && body_names(&body).any(|n| n == new_name) {
                return Err(EditError::key_exists(&path[..path.len() - 1], new_name));
            }
            rename_token(&a.name_token(), new_name)
        }
        Node::Block(b) => {
            let body = b
                .syntax()
                .parent()
                .and_then(|p| Body::cast(p, b.ctx()))
                .ok_or_else(|| wrong_node(path, &[NodeKind::Block], b.syntax()))?;
            if !is_ident(new_name) {
                return Err(EditError::invalid_name(new_name));
            }
            if body.attributes().any(|a| a.name() == new_name) {
                return Err(EditError::key_exists(&path[..path.len() - 1], new_name));
            }
            rename_token(&b.ident_token(), new_name)
        }
        Node::ObjectItem(e) => {
            let obj = e
                .syntax()
                .parent()
                .and_then(|p| ObjectExpr::cast(p, e.ctx()))
                .ok_or_else(|| wrong_node(path, ENTRY, e.syntax()))?;
            if e.key_string().as_deref() != Some(new_name)
                && !find_entries(&obj, new_name).is_empty()
            {
                return Err(EditError::key_exists(&path[..path.len() - 1], new_name));
            }
            let key = e.key().ok_or_else(|| EditError::not_found(path))?;
            let text_for = match key {
                Expr::String(_) => quote_string(new_name),
                _ => format_key(new_name),
            };
            let r = key.range();
            Ok(vec![TextEdit::replace(r.start, r.end, text_for)])
        }
        other => Err(EditError::wrong_kind(path, ITEM, other.kind())),
    }
}

fn body_names(body: &Body) -> impl Iterator<Item = String> + '_ {
    body.items().map(|i| match i {
        Item::Attribute(a) => a.name(),
        Item::Block(b) => b.ident(),
    })
}

fn rename_token(token: &SyntaxToken, new_name: &str) -> Plan {
    let r = token.text_range();
    Ok(vec![TextEdit::replace(
        usize::from(r.start()),
        usize::from(r.end()),
        new_name,
    )])
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Moved {
    Member,
    Element,
}

impl Moved {
    fn expected(self) -> &'static [NodeKind] {
        match self {
            Moved::Member => ITEM,
            Moved::Element => &[NodeKind::Expression],
        }
    }
}

pub fn move_member(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    to: usize,
    layout: &LayoutOptions,
) -> Plan {
    move_impl(
        text,
        tree,
        path,
        to,
        &Options::of(tree, layout),
        Moved::Member,
    )
}

pub fn move_element(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    to: usize,
    layout: &LayoutOptions,
) -> Plan {
    move_impl(
        text,
        tree,
        path,
        to,
        &Options::of(tree, layout),
        Moved::Element,
    )
}

fn move_impl(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    to: usize,
    o: &Options,
    what: Moved,
) -> Plan {
    let lay = Lay::new(text, tree, o)?;
    match (target(tree, path)?, what) {
        (Node::Attribute(a), Moved::Member) => {
            move_in_body(text, path, a.syntax(), a.ctx(), to, &lay)
        }
        (Node::Block(b), Moved::Member) => move_in_body(text, path, b.syntax(), b.ctx(), to, &lay),
        (Node::ObjectItem(_), Moved::Member) | (Node::Expr(_), Moved::Element) => {
            move_in_list(text, tree, path, to, o, &lay)
        }
        (t, _) => Err(EditError::wrong_kind(path, what.expected(), t.kind())),
    }
}

pub fn sort_members(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    order: SortOrder,
    layout: &LayoutOptions,
) -> Plan {
    sort_members_by(
        text,
        tree,
        parent,
        |a, b| match order {
            SortOrder::Ascending => a.cmp(b),
            SortOrder::Descending => b.cmp(a),
        },
        layout,
    )
}

pub fn sort_members_by(
    text: &str,
    tree: &SyntaxTree,
    parent: &[Seg<'_>],
    mut compare: impl FnMut(&str, &str) -> Ordering,
    layout: &LayoutOptions,
) -> Plan {
    let o = &Options::of(tree, layout);
    const OP: &str = "sort_members";
    let cont = container(tree, parent, o)?;
    let keys: Vec<String> = match &cont {
        Container::Body(b) => body_names(b).collect(),
        Container::Object(ob) => ob
            .items()
            .map(|i| {
                i.key_string()
                    .or_else(|| i.key().map(|k| text[k.range()].to_string()))
                    .unwrap_or_default()
            })
            .collect(),
        Container::Tuple(t) => {
            return Err(wrong_node(parent, MEMBERS, t.syntax()));
        }
    };
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(|&a, &b| compare(&keys[a], &keys[b]));
    match &cont {
        Container::Body(body) => {
            return sort_body(
                text,
                body,
                &order,
                o.layout.newline_str().unwrap_or_else(|| nl_of(text)),
            );
        }
        Container::Object(ob) => {
            let lay = Lay::new(text, tree, o)?;
            let list = list_for(text, ob.syntax(), ob.ctx().base, false, &lay);
            if let Some(plan) = sort_list_lines(&list, &order) {
                return plan;
            }
        }
        Container::Tuple(_) => unreachable!("refused above"),
    }

    let mut current: Vec<usize> = (0..keys.len()).collect();
    let mut scratch = text.to_string();
    for (i, &want) in order.iter().enumerate() {
        let from = current
            .iter()
            .position(|&x| x == want)
            .expect("every key is somewhere");
        if from == i {
            continue;
        }
        let mut path = parent.to_vec();
        path.push(Seg::Index(from));
        let (tree2, _) = crate::parse_recover_with(&scratch, &o.parse);
        let moved =
            move_impl(&scratch, &tree2, &path, i, o, Moved::Member).map_err(|e| match e {
                EditError::Unrepresentable(u) => {
                    EditError::Unrepresentable(itocore::Unrepresentable::new(OP, u.reason))
                }
                other => other,
            })?;
        scratch = apply_plain(&scratch, &moved);
        current.remove(from);
        current.insert(i, want);
    }
    Ok(diff_edit(text, &scratch))
}

fn sort_body(text: &str, body: &Body, order: &[usize], nl: &str) -> Plan {
    let items: Vec<Item> = body.items().collect();
    if items.len() < 2 {
        return Ok(vec![]);
    }
    if body.is_one_line() || !items.iter().all(|i| only_ws_before(text, i.range().start)) {
        return Err(EditError::unplaceable(
            "sort_members",
            "the items do not each have a line of their own",
        ));
    }
    let root = root_of(body.syntax());

    let spans: Vec<(usize, usize)> = items
        .iter()
        .map(|i| {
            let r = i.range();
            (
                attached_start(text, &root, 0, r.start),
                line_end_before_break(text, r.end),
            )
        })
        .collect();
    let mut out = reordered(text, &spans, order);

    let last = &items[order[order.len() - 1]];
    if !out.ends_with('\n') && ends_in_heredoc(last.syntax()) {
        out.push_str(nl);
    }
    Ok(diff_edit(text, &out))
}

fn sort_list_lines(list: &List<'_>, order: &[usize]) -> Option<Plan> {
    let text = list.text;
    if list.elems.len() < 2 {
        return Some(Ok(vec![]));
    }
    if !list.multi_line()
        || !list
            .elems
            .iter()
            .all(|e| list.own_line(e) && list.clean_line_end(e) && !ends_in_heredoc(e))
    {
        return None;
    }
    let spans: Vec<(usize, usize)> = list
        .elems
        .iter()
        .map(|e| {
            let start = match crate::ast::comment::leading(e) {
                Some(l) => list.base + l.block_start(),
                None => line_start(text, start_of(e, list.base)),
            };
            (start, line_end_before_break(text, end_of(e, list.base)))
        })
        .collect();
    Some(Ok(diff_edit(text, &reordered(text, &spans, order))))
}

fn line_end_before_break(text: &str, item_end: usize) -> usize {
    let mut end = after_item_line(text, item_end);
    for br in ["\n", "\r"] {
        if text[..end].ends_with(br) {
            end -= 1;
        }
    }
    end
}

fn reordered(text: &str, spans: &[(usize, usize)], order: &[usize]) -> String {
    let mut out = text[..spans[0].0].to_string();
    for (k, &i) in order.iter().enumerate() {
        out.push_str(&text[spans[i].0..spans[i].1]);
        if let Some(next) = spans.get(k + 1) {
            out.push_str(&text[spans[k].1..next.0]);
        }
    }
    out.push_str(&text[spans[spans.len() - 1].1..]);
    out
}

fn diff_edit(old: &str, new: &str) -> Vec<TextEdit> {
    if old == new {
        return vec![];
    }
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let max_tail = old.len().min(new.len()) - start;
    let mut tail = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max_tail)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
        tail -= 1;
    }
    vec![TextEdit::replace(
        start,
        old.len() - tail,
        &new[start..new.len() - tail],
    )]
}

fn move_in_body(
    text: &str,
    path: &[Seg<'_>],
    node: &SyntaxNode,
    ctx: &Ctx,
    to: usize,
    lay: &Lay,
) -> Plan {
    let body = node
        .parent()
        .and_then(|n| Body::cast(n, ctx))
        .ok_or_else(|| wrong_node(path, ITEM, node))?;
    let items: Vec<Item> = body.items().collect();
    let from = items
        .iter()
        .position(|i| i.syntax() == node)
        .expect("an item is in its body");
    if to >= items.len() {
        return Err(EditError::index_out_of_range(
            &path[..path.len() - 1],
            to,
            items.len(),
        ));
    }
    if from == to {
        return Ok(vec![]);
    }
    let root = root_of(node);
    let own_line = |i: &Item| only_ws_before(text, i.range().start);
    if body.is_one_line() || !items.iter().all(own_line) {
        return Err(EditError::unplaceable(
            "move_member",
            "the items do not each have a line of their own",
        ));
    }
    let block_of = |i: &Item| {
        let r = i.range();
        (
            attached_start(text, &root, 0, r.start),
            after_item_line(text, r.end),
        )
    };
    let (a, b) = block_of(&items[from]);
    let mut moved = text[a..b].to_string();
    let (at, prefix) = if to < from {
        (block_of(&items[to]).0, "")
    } else {
        let end = block_of(&items[to]).1;

        (
            end,
            if end == text.len() && !text.ends_with('\n') {
                lay.nl
            } else {
                ""
            },
        )
    };
    if !moved.ends_with('\n') {
        moved.push_str(lay.nl);
    }
    if !prefix.is_empty() {
        moved = format!("{prefix}{}", moved.trim_end_matches(['\r', '\n']));

        if ends_in_heredoc(items[from].syntax()) {
            moved.push_str(lay.nl);
        }
    }

    let unterminated_last = b == text.len()
        && !text.ends_with('\n')
        && to < from
        && !ends_in_heredoc(items[from - 1].syntax());
    let cut = if unterminated_last {
        a - if text[..a].ends_with("\r\n") { 2 } else { 1 }
    } else {
        a
    };
    Ok(vec![TextEdit::delete(cut, b), TextEdit::insert(at, moved)])
}

fn move_in_list(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    to: usize,
    o: &Options,
    lay: &Lay,
) -> Plan {
    let (parent_path, _) = path.split_at(path.len() - 1);
    let cont_expr = container(tree, parent_path, o)?;
    if let Container::Body(b) = &cont_expr {
        return Err(wrong_node(
            path,
            &[NodeKind::Entry, NodeKind::Expression],
            b.syntax(),
        ));
    }
    let tuple = matches!(cont_expr, Container::Tuple(_));
    let cont = cont_expr.syntax().clone();
    let base = cont_expr.base();
    let list = list_for(text, &cont, base, tuple, lay);
    let n = list.elems.len();

    let at = |n: &SyntaxNode| start_of(n, base);
    let found = target(tree, path)?;
    let found_kind = found.kind();
    let from = match found {
        Node::ObjectItem(e) => list.elems.iter().position(|x| at(x) == at(e.syntax())),
        Node::Expr(x) => list.elems.iter().position(|e| at(e) == at(x.syntax())),
        _ => None,
    }
    .ok_or_else(|| {
        EditError::wrong_kind(path, &[NodeKind::Entry, NodeKind::Expression], found_kind)
    })?;
    if to >= n {
        return Err(EditError::index_out_of_range(parent_path, to, n));
    }
    if from == to {
        return Ok(vec![]);
    }

    let e = &list.elems[from];
    let root = root_of(&cont);
    let es = start_of(e, base);
    let from_text = if list.own_line(e) {
        let at = attached_start(text, &root, base, es);
        let first = text[at..].trim_start_matches([' ', '\t']);
        let first_off = text.len() - first.len();
        first_off.min(es)
    } else {
        es
    };
    let indent = indent_at(text, es);
    let raw = &text[from_text..end_of(e, base)];
    let mut frag = String::new();
    for (i, line) in raw.replace("\r\n", "\n").split('\n').enumerate() {
        if i > 0 {
            frag.push('\n');
            frag.push_str(
                line.strip_prefix(indent.as_str())
                    .unwrap_or(line.trim_start_matches([' ', '\t'])),
            );
        } else {
            frag.push_str(line);
        }
    }
    let fragment = Piece {
        verbatim: contains_heredoc(&frag),
        heredoc_end: raw_ends_in_heredoc(&frag),
        text: frag,
    };

    let removal = list.remove(from, false)?;
    let scratch = apply_plain(text, &removal);
    let (tree2, _) = crate::parse_recover_with(&scratch, &o.parse);
    let cont2 = container(&tree2, parent_path, o)?;
    let list2 = list_for(&scratch, cont2.syntax(), cont2.base(), tuple, lay);
    let insertion = list2.insert(to, &fragment)?;
    let done = apply_plain(&scratch, &insertion);
    let (cs, ce) = (start_of(&cont, base), end_of(&cont, base));
    let tail = text.len() - ce;
    Ok(vec![TextEdit::replace(
        cs,
        ce,
        done[cs..done.len() - tail].to_string(),
    )])
}

fn apply_plain(text: &str, edits: &[TextEdit]) -> String {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.start, e.end));
    let mut out = text.to_string();
    for e in sorted.iter().rev() {
        out.replace_range(e.start..e.end, &e.text);
    }
    out
}

pub(super) struct List<'a> {
    pub text: &'a str,

    pub base: usize,
    pub root: SyntaxNode,
    pub container: &'a SyntaxNode,
    pub elems: Vec<SyntaxNode>,
    close: SyntaxKind,

    tuple: bool,
    lay: &'a Lay,
}

impl List<'_> {
    pub(super) fn multi_line(&self) -> bool {
        self.container
            .children_with_tokens()
            .any(|e| e.kind() == NEWLINE)
    }

    fn uses_commas(&self) -> bool {
        self.tuple
            || self
                .container
                .children_with_tokens()
                .any(|e| e.kind() == COMMA)
    }

    fn comma_after(&self, elem: &SyntaxNode) -> Option<SyntaxToken> {
        let mut cur = elem.next_sibling_or_token();
        while let Some(e) = cur {
            match &e {
                NodeOrToken::Token(t) if t.kind().is_trivia() => cur = e.next_sibling_or_token(),
                NodeOrToken::Token(t) if t.kind() == COMMA => return Some(t.clone()),
                _ => return None,
            }
        }
        None
    }

    pub fn own_line(&self, elem: &SyntaxNode) -> bool {
        only_ws_before(self.text, start_of(elem, self.base))
    }

    pub(super) fn clean_line_end(&self, elem: &SyntaxNode) -> bool {
        let mut commas = 0;
        let mut cur = elem.next_sibling_or_token();
        while let Some(e) = cur {
            match &e {
                NodeOrToken::Token(t) if t.kind() == NEWLINE => return true,
                NodeOrToken::Token(t) if matches!(t.kind(), WHITESPACE | COMMENT) => {}
                NodeOrToken::Token(t) if t.kind() == COMMA && commas == 0 => commas += 1,
                _ => return false,
            }
            cur = e.next_sibling_or_token();
        }
        false
    }

    pub fn insert(&self, index: usize, elem_text: &Piece) -> Plan {
        let n = self.elems.len();
        if index > n {
            return Err(EditError::internal(format!(
                "insert at {index} in a list of {n}"
            )));
        }
        let nl = self.lay.nl;
        let close_tok = self
            .container
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == self.close)
            .ok_or(EditError::unplaceable(
                "insert",
                "the container is not closed",
            ))?;
        let close_start = tok_start(&close_tok, self.base);
        let inline = |indent: &str| render(elem_text, indent, nl);

        let line = |indent: &str, comma: bool| {
            let body = inline(indent);
            match (elem_text.heredoc_end, comma) {
                (false, true) => format!("{indent}{body},{nl}"),
                (true, true) if self.tuple => format!("{indent}{body}{nl}{indent},{nl}"),
                _ => format!("{indent}{body}{nl}"),
            }
        };

        if n == 0 {
            let open_end = self
                .container
                .first_token()
                .map(|t| tok_end(&t, self.base))
                .ok_or(EditError::unplaceable(
                    "insert",
                    "the container has no opening bracket",
                ))?;
            let inner = &self.text[open_end..close_start];
            let base = indent_at(self.text, start_of(self.container, self.base));
            if !self.multi_line() {
                let tail = self
                    .lay
                    .heredoc_tail(self.text, close_start, elem_text, "insert")?;
                let body = format!("{}{tail}", inline(&base));
                return Ok(vec![if inner.trim().is_empty() {
                    TextEdit::replace(open_end, close_start, body)
                } else {
                    TextEdit::insert(close_start, body)
                }]);
            }
            let indent = self.lay.deeper(&base);
            let line = line(&indent, self.uses_commas());
            return Ok(vec![if only_ws_before(self.text, close_start) {
                TextEdit::insert(line_start(self.text, close_start), line)
            } else {
                TextEdit::insert(close_start, format!("{nl}{line}"))
            }]);
        }

        if self.multi_line() {
            if index < n && self.own_line(&self.elems[index]) {
                let at = attached_start(
                    self.text,
                    &self.root,
                    self.base,
                    start_of(&self.elems[index], self.base),
                );
                let indent = indent_at(self.text, start_of(&self.elems[index], self.base));
                return Ok(vec![TextEdit::insert(
                    at,
                    line(&indent, self.uses_commas()),
                )]);
            }
            let last = &self.elems[n - 1];
            if index == n && self.own_line(last) && self.clean_line_end(last) {
                let need = self.uses_commas();
                let trailing = self.comma_after(last).is_some();
                let mut edits = Vec::new();
                if need && !trailing {
                    edits.push(TextEdit::insert(end_of(last, self.base), ","));
                }
                let indent = indent_at(self.text, start_of(last, self.base));
                edits.push(TextEdit::insert(
                    after_item_line(self.text, end_of(last, self.base)),
                    line(&indent, need && trailing),
                ));
                return Ok(edits);
            }
        }

        let indent = indent_at(self.text, start_of(&self.elems[0], self.base));
        let body = inline(&indent);
        let heredoc = elem_text.heredoc_end;
        Ok(vec![if index < n {
            let sep = match (heredoc, self.tuple) {
                (false, _) => ", ".to_string(),
                (true, true) => format!("{nl}, "),
                (true, false) => nl.to_string(),
            };
            TextEdit::insert(
                start_of(&self.elems[index], self.base),
                format!("{body}{sep}"),
            )
        } else if let (true, false, Some(comma)) =
            (heredoc, self.tuple, self.comma_after(&self.elems[n - 1]))
        {
            let at = tok_end(&comma, self.base);
            let tail = self.lay.heredoc_tail(self.text, at, elem_text, "insert")?;
            TextEdit::insert(at, format!(" {body}{tail}"))
        } else {
            let at = end_of(&self.elems[n - 1], self.base);
            let tail = self.lay.heredoc_tail(self.text, at, elem_text, "insert")?;
            TextEdit::insert(at, format!(", {body}{tail}"))
        }])
    }

    pub fn remove(&self, index: usize, keep_comments: bool) -> Plan {
        let n = self.elems.len();
        if index >= n {
            return Err(EditError::internal(format!(
                "remove {index} from a list of {n}"
            )));
        }
        let e = &self.elems[index];
        let start_line = |s: usize| {
            if keep_comments {
                line_start(self.text, s)
            } else {
                attached_start(self.text, &self.root, self.base, s)
            }
        };
        if self.multi_line() && self.own_line(e) && self.clean_line_end(e) {
            let from = start_line(start_of(e, self.base));
            return Ok(vec![TextEdit::delete(
                from,
                after_item_line(self.text, end_of(e, self.base)),
            )]);
        }
        let comma = self.comma_after(e);
        if index + 1 < n || n == 1 {
            let mut end = comma
                .as_ref()
                .map_or(end_of(e, self.base), |c| tok_end(c, self.base));
            end += self.text[end..].len() - self.text[end..].trim_start_matches([' ', '\t']).len();
            return Ok(vec![TextEdit::delete(start_of(e, self.base), end)]);
        }

        let Some(prev_comma) = self.comma_after(&self.elems[index - 1]) else {
            if self.own_line(e) {
                let from = start_line(start_of(e, self.base));
                let mut end = end_of(e, self.base);
                end +=
                    self.text[end..].len() - self.text[end..].trim_start_matches([' ', '\t']).len();
                return Ok(vec![TextEdit::delete(from, end)]);
            }
            return Err(EditError::unplaceable(
                "remove",
                "cannot tell where the separator before this entry is",
            ));
        };
        Ok(vec![TextEdit::delete(
            tok_start(&prev_comma, self.base),
            end_of(e, self.base),
        )])
    }
}

pub(super) fn list_for<'a>(
    text: &'a str,
    container: &'a SyntaxNode,
    base: usize,
    tuple: bool,
    lay: &'a Lay,
) -> List<'a> {
    let elems = if tuple {
        container
            .children()
            .filter(|n| n.kind().is_expr())
            .collect()
    } else {
        container
            .children()
            .filter(|n| n.kind() == OBJECT_ITEM)
            .collect()
    };
    List {
        text,
        base,
        root: root_of(container),
        container,
        elems,
        close: if tuple { R_BRACKET } else { R_BRACE },
        tuple,
        lay,
    }
}

struct Style {
    quote_keys: bool,

    sep: String,
}

fn object_style(text: &str, obj: &ObjectExpr) -> Style {
    if let Some(item) = obj.items().next()
        && let (Some(k), Some(v)) = (item.key(), item.value())
    {
        return Style {
            quote_keys: matches!(k, Expr::String(_)),
            sep: text[k.range().end..v.range().start].to_string(),
        };
    }
    Style {
        quote_keys: false,
        sep: " = ".into(),
    }
}

fn entry_text(style: &Style, key: &str, value: &Piece) -> Piece {
    let k = if style.quote_keys {
        quote_string(key)
    } else {
        format_key(key)
    };
    Piece {
        text: format!("{k}{}{}", style.sep, value.text),
        verbatim: value.verbatim,
        heredoc_end: value.heredoc_end,
    }
}

fn find_entries(obj: &ObjectExpr, key: &str) -> Vec<(usize, ObjectItem)> {
    obj.items()
        .enumerate()
        .filter(|(_, i)| i.key_string().as_deref() == Some(key))
        .collect()
}
