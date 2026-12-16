use crate::scripting::args::Methods;
use std::rc::Rc;

use mlua::Value as LuaValue;
use mlua::{AnyUserData, Lua, Table, UserData, UserDataMethods};
use yamlito::ast::{self, Node, ScalarStyle};
use yamlito::edit::{self, CollectionStyle, EditError, SortOrder, ValuePlacement};
use yamlito::{KeyBuf, LayoutOptions, PlainDups, Seg, SegBuf, SyntaxTree};

use super::value::{self, ParseOpts};
use super::{EDIT, LAYOUT, layout_opts, parse_opts, rt};
use crate::scripting::codec;
use crate::scripting::cursor::{self, Comparator, Order, ReadCore};
use crate::scripting::datum::{self, Cx};
use crate::scripting::fmtpath::{self, AsPiece, Ctx, Piece};
use crate::scripting::opts::Opts;
use crate::scripting::select;
use crate::scripting::trivia;
use crate::scripting::views::{self, View, ViewCore};
use yamlito::Children;

const FMT: fmtpath::Format = fmtpath::Format::Yaml;

pub struct Core {
    pub(super) tree: SyntaxTree,

    pub(super) layout: LayoutOptions,
    conv: ParseOpts,
}

pub type Cursor = View<Core>;

impl select::Fields for Core {
    fn field(&self, element: &[SegBuf], name: &str) -> select::Field {
        let mut p = element.to_vec();
        p.push(select::key(name));
        match read_at(&self.tree, &Path(p), self.conv.duplicate_keys) {
            Ok(None) => select::Field::Absent,
            Ok(Some(node)) => yamlito::Value::from_node_with(&node, &self.conv.decode())
                .ok()
                .and_then(|y| value::from_yaml(&y, &self.conv).ok())
                .map_or(select::Field::Other, select::Field::Value),
            Err(_) => select::Field::Other,
        }
    }
}

impl ViewCore for Core {
    const WHO: &'static str = "yaml.edit";
    const FMT: fmtpath::Format = FMT;

    fn exists(&self, path: &[SegBuf]) -> mlua::Result<bool> {
        if let [SegBuf::Document(k)] = path {
            return Ok(*k < ast::documents(&self.tree).count());
        }
        Ok(ast::get(&self.tree, &yamlito::path::segs(path))
            .map_err(path_err)?
            .is_some())
    }

    fn children(&self, path: &[SegBuf]) -> mlua::Result<Children> {
        if self.empty_document(path).is_some() {
            return Ok(Children::Paths(Vec::new()));
        }

        if path.is_empty() {
            if ast::documents(&self.tree).next().is_none() {
                return Ok(Children::Paths(Vec::new()));
            }
            return ast::children(&self.tree, &yamlito::path::segs(&[SegBuf::Document(0)]))
                .map_err(path_err);
        }
        ast::children(&self.tree, &yamlito::path::segs(path)).map_err(path_err)
    }

    fn path_value(&self, lua: &Lua, path: &[SegBuf]) -> mlua::Result<mlua::Table> {
        let inner = match path.first() {
            Some(SegBuf::Document(_)) => &path[1..],
            _ => path,
        };
        fmtpath::path_value(lua, inner)
    }

    fn missing_hint(&self, path: &[SegBuf]) -> Option<String> {
        self.mistake(path).or_else(|| self.merged_in(path))
    }

    fn blocked(&self, path: &[SegBuf]) -> Option<String> {
        self.alias_on_the_way(path)
    }
}

impl Core {
    fn mistake(&self, path: &[SegBuf]) -> Option<String> {
        self.alias_on_the_way(path)
            .or_else(|| self.in_another_document(path))
    }

    fn merged_in(&self, path: &[SegBuf]) -> Option<String> {
        let (last, parent) = path.split_last()?;
        if !matches!(last, SegBuf::Key(_)) {
            return None;
        }
        let parent_segs: Vec<SegBuf> = if parent.is_empty() {
            vec![SegBuf::Document(0)]
        } else {
            parent.to_vec()
        };
        let Ok(itocore::Children::Paths(kids)) =
            ast::children(&self.tree, &yamlito::path::segs(&parent_segs))
        else {
            return None;
        };
        let merge = kids.iter().any(
            |k| matches!(k.last(), Some(SegBuf::Key(itocore::KeyBuf::String(s))) if s == "<<"),
        );
        merge.then(|| {
            let shown = if parent.is_empty() {
                "the document".to_string()
            } else {
                fmtpath::render(parent)
            };
            format!(
                "; {shown} has a merge key <<, and a path does not go into what a merge key \
                 brings in: `c:parse` of {shown} with yaml.edit(text, {{merge_keys = \"on\"}}) \
                 reads the merged value"
            )
        })
    }

    fn empty_document(&self, path: &[SegBuf]) -> Option<usize> {
        let k = match path {
            [] => 0,
            [SegBuf::Document(k)] => *k,
            _ => return None,
        };
        let docs = ast::documents(&self.tree).count();
        (k < docs
            && matches!(
                ast::get(&self.tree, &yamlito::path::segs(&[SegBuf::Document(k)])),
                Ok(None)
            ))
        .then_some(k + 1)
    }

    pub(super) fn edit_fail(&self, e: EditError, path: &Path) -> mlua::Error {
        self.edit_fail_with(e, path, Ctx::default())
    }

    pub(super) fn edit_fail_with(&self, e: EditError, path: &Path, extra: Ctx<'_>) -> mlua::Error {
        if let EditError::NotFound(_) = e
            && let Some(hint) = self.alias_on_the_way(&path.0)
        {
            return rt(format!("yaml.edit: nothing at {}{hint}", path.render()));
        }
        edit_err_with(e, path, extra)
    }

    fn alias_on_the_way(&self, path: &[SegBuf]) -> Option<String> {
        for n in (1..=path.len()).rev() {
            let prefix = &path[..n];
            if let Ok(Some(node)) = ast::get(&self.tree, &yamlito::path::segs(prefix)) {
                let Node::Alias(a) = node else {
                    return None;
                };
                let name = a.name().unwrap_or_default();
                return Some(format!(
                    "; {} is an alias (*{name}): a path does not go through an alias; read or \
                     edit the node anchored &{name} (`c:parse` of the alias place reads its value \
                     whole)",
                    fmtpath::render(prefix)
                ));
            }
        }
        None
    }

    fn in_another_document(&self, path: &[SegBuf]) -> Option<String> {
        if matches!(path.first(), Some(SegBuf::Document(_))) || path.is_empty() {
            return None;
        }
        let count = ast::documents(&self.tree).count();
        (1..count).find_map(|k| {
            let mut p = vec![SegBuf::Document(k)];
            p.extend_from_slice(path);
            matches!(ast::get(&self.tree, &yamlito::path::segs(&p)), Ok(Some(_))).then(|| {
                format!(
                    "; a path stays in its document, and this one is in document {}: use \
                     c:document({}) for that document",
                    k + 1,
                    k + 1
                )
            })
        })
    }
}

pub fn new_cursor(text: &str, opts: Option<LuaValue>) -> mlua::Result<Cursor> {
    let o = Opts::read("yaml.edit", opts, EDIT)?;
    let (popts, conv) = parse_opts(&o);
    let tree = yamlito::parse_with(text, &popts).map_err(|e| {
        rt(format!(
            "yaml.edit: {}",
            value::parse_refusal(&e).render(text)
        ))
    })?;
    Ok(View::root(Core {
        tree,
        layout: LayoutOptions::default(),
        conv,
    }))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Path(pub(crate) Vec<SegBuf>);

impl Path {
    pub(super) fn segs(&self) -> Vec<Seg<'_>> {
        yamlito::path::segs(&self.0)
    }

    pub(super) fn render(&self) -> String {
        fmtpath::render(&self.0)
    }

    fn parent(&self) -> Option<Path> {
        let mut p = self.0.clone();
        p.pop()?;
        Some(Path(p))
    }
}

enum MoveTarget {
    Path(Path),
    InDocument {
        doc: usize,
        steps: Vec<select::Step>,
    },
}

impl MoveTarget {
    fn resolve(&self, c: &Core) -> mlua::Result<Path> {
        match self {
            MoveTarget::Path(p) => Ok(p.clone()),
            MoveTarget::InDocument { doc, steps } => {
                let base = vec![SegBuf::Document(*doc)];
                if steps.is_empty() {
                    return Ok(Path(base));
                }
                match select::resolve_read(c, &base, steps)? {
                    select::Located::At(p) => Ok(Path(p)),
                    select::Located::Missing(shown) => {
                        Err(rt(format!("yaml.edit: nothing at {shown}")))
                    }
                    select::Located::Ambiguous(m) | select::Located::Blocked(m) => Err(rt(m)),
                }
            }
        }
    }
}

fn move_target(lua: &Lua, ud: &AnyUserData, v: &LuaValue) -> mlua::Result<MoveTarget> {
    if let LuaValue::Table(t) = v {
        let len = t.raw_len();
        if len >= 1 {
            let first: LuaValue = t.raw_get(1)?;
            let is_document = match &first {
                LuaValue::Table(m) => {
                    let mut pairs = m.pairs::<LuaValue, LuaValue>();
                    match (pairs.next(), pairs.next()) {
                        (Some(Ok((LuaValue::String(k), _))), None) => {
                            k.to_str().map(|s| &*s == "document").unwrap_or(false)
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if is_document {
                let seg = fmtpath::element(lua, &first, 1, true, FMT).map_err(|why| {
                    rt(format!(
                        "yaml.edit: move_to: bad path ({why}); a path is an array of strings, \
                         integers >= 1, typed keys (yaml.int(200)), match steps \
                         {{where = {{...}}, nth = k, ...}}, `any` and, first, {{document = n}}"
                    ))
                })?;
                let SegBuf::Document(doc) = seg else {
                    unreachable!("a document step parses to Document")
                };
                let rest = lua.create_table_with_capacity(len - 1, 0)?;
                for i in 2..=len {
                    let item: LuaValue = t.raw_get(i)?;
                    rest.raw_set(i - 1, item)?;
                }
                let steps = select::parse(lua, &LuaValue::Table(rest), FMT).map_err(|why| {
                    rt(format!(
                        "yaml.edit: move_to: bad path ({why}); a path is an array of strings, \
                         integers >= 1, typed keys (yaml.int(200)), match steps \
                         {{where = {{...}}, nth = k, ...}} and `any`"
                    ))
                })?;
                return Ok(MoveTarget::InDocument { doc, steps });
            }
        }
    }
    Ok(MoveTarget::Path(path_arg(lua, ud, "move_to", v)?))
}

pub(super) fn path_arg(lua: &Lua, ud: &AnyUserData, who: &str, v: &LuaValue) -> mlua::Result<Path> {
    Ok(Path(select::path::<Core>(lua, ud, who, v)?))
}

fn read_arg(lua: &Lua, ud: &AnyUserData, who: &str, v: &LuaValue) -> mlua::Result<Option<Path>> {
    Ok(cursor::read_path::<Core>(lua, ud, who, v)?.map(Path))
}

fn no_anchor_on_alias(c: &Core, method: &str, path: &Path) -> mlua::Result<()> {
    if let Ok(Some(Node::Alias(a))) = ast::get(&c.tree, &path.segs()) {
        let target = a.name().unwrap_or_default();
        return Err(rt(format!(
            "yaml.edit: {method}: {} is an alias (*{target}) and has no anchor of its own; \
             anchor the node it stands for (&{target}), or replace the alias with `c:set`",
            path.render()
        )));
    }
    Ok(())
}

fn set_call(path: &[SegBuf], rest: &str) -> String {
    match path.split_first() {
        Some((SegBuf::Document(0), inner)) => format!("c:set({}{rest})", fmtpath::lua_path(inner)),
        Some((SegBuf::Document(k), inner)) => {
            format!(
                "c:document({}):set({}{rest})",
                k + 1,
                fmtpath::lua_path(inner)
            )
        }
        _ => format!("c:set({}{rest})", fmtpath::lua_path(path)),
    }
}

impl AsPiece for EditError {
    fn piece(&self) -> Option<Piece<'_>> {
        Some(match self {
            EditError::NotFound(x) => Piece::NotFound(x),
            EditError::IndexOutOfRange(x) => Piece::IndexOutOfRange(x),
            EditError::WrongKind(x) => Piece::WrongKind(x),
            EditError::KeyTypeMismatch(x) => Piece::KeyTypeMismatch(x),
            EditError::AmbiguousKey(x) => ambiguous_piece(x),
            EditError::KeyExists(x) => Piece::KeyExists(x),
            EditError::InvalidInput(x) => Piece::InvalidInput(x),
            EditError::Unrepresentable(x) => Piece::Unrepresentable(x),
            EditError::Comment(x) => Piece::Comment(x),
            EditError::Trivia(x) => Piece::Trivia(x),
            EditError::Internal(_) => Piece::Internal,
            _ => return None,
        })
    }
}

impl AsPiece for ast::PathError {
    fn piece(&self) -> Option<Piece<'_>> {
        Some(match self {
            ast::PathError::KeyTypeMismatch(x) => Piece::KeyTypeMismatch(x),
            ast::PathError::AmbiguousKey(x) => fmtpath::ambiguous_piece(x),
            ast::PathError::InvalidInput(x) => Piece::InvalidInput(x),
            _ => return None,
        })
    }
}

fn ambiguous_piece(x: &yamlito::AmbiguousKey) -> Piece<'_> {
    fmtpath::ambiguous_with_key(x, key_text(&x.key))
}

pub(super) fn layout_message(e: &yamlito::LayoutError) -> String {
    match e {
        yamlito::LayoutError::IndentZero => format!(
            "indent 0 cannot be written: a block mapping has to be indented below its key (give \
             1 to {}, or no indent to follow the document; `seq_indent = 0` puts the `- ` items \
             at the column of their key)",
            yamlito::LayoutOptions::MAX_WIDTH
        ),
        yamlito::LayoutError::TooWide(x) => {
            fmtpath::message(FMT, Piece::TooWide(x), fmtpath::Ctx::default())
        }
        _ => fmtpath::UNHANDLED.to_string(),
    }
}

pub(super) fn edit_err(e: EditError, path: &Path) -> mlua::Error {
    edit_err_with(e, path, Ctx::default())
}

pub(super) fn edit_err_with(e: EditError, path: &Path, extra: Ctx<'_>) -> mlua::Error {
    let e = match e {
        EditError::WrongKind(mut x) if x.path.len() <= path.0.len() => {
            x.path = path.0[..x.path.len()].to_vec();
            EditError::WrongKind(x)
        }
        other => other,
    };
    let cx = Ctx {
        at: Some(&path.0),
        ..extra
    };
    let msg = match &e {
        EditError::WrongKind(x)
            if x.found == itocore::NodeKind::Alias
                && matches!(x.path.last(), Some(SegBuf::Key(k)) if k.as_key().as_str() == Some("<<"))
                && path.0.len() > x.path.len() =>
        {
            let mut over = path.0.clone();
            over.remove(x.path.len() - 1);
            format!(
                "{}; an edit does not go through a merge key: to override the merged value, set \
                 it in the mapping itself (`{}`), or edit the node the alias's anchor marks",
                fmtpath::message(FMT, Piece::WrongKind(x), cx),
                set_call(&over, ", ...")
            )
        }
        EditError::WrongKind(x) if x.found == itocore::NodeKind::Alias => format!(
            "{}; an edit does not go through an alias (what `get` reads there is the anchored \
             node): edit the node its anchor marks, or replace the alias itself with `{}`",
            fmtpath::message(FMT, Piece::WrongKind(x), cx),
            set_call(&x.path, "")
        ),
        EditError::ComplexKeyExists { path: at, key } => format!(
            "key {} already exists at {}",
            key_text(key),
            fmtpath::render(at)
        ),
        EditError::Layout(l) => layout_message(l),
        EditError::StaleTarget => fmtpath::at(
            "the node is no longer part of the document (an earlier edit replaced it)",
            &path.0,
        ),
        EditError::RemoveRoot => fmtpath::at(
            "the root of a document cannot be removed; remove the document",
            &path.0,
        ),

        EditError::Comment(c) if c.hint == Some(itocore::CommentHint::ValueOnNextLine) => {
            format!(
                "{}; or move the value to the next line first (`c:set_placement(path, \"next\")`), \
                 which gives the entry a key comment",
                fmtpath::message(FMT, Piece::Comment(c), cx)
            )
        }
        e => fmtpath::render_error(FMT, e, cx),
    };
    rt(format!("yaml.edit: {msg}"))
}

pub(super) fn path_err(e: ast::PathError) -> mlua::Error {
    rt(format!(
        "yaml.edit: {}",
        fmtpath::render_error(FMT, &e, Ctx::default())
    ))
}

fn key_text(key: &yamlito::Value) -> String {
    use yamlito::Value as Y;
    let typed = match key {
        Y::String(s) => KeyBuf::String(s.clone()),
        Y::Integer(n) => KeyBuf::Integer(*n),
        Y::Float(x) => KeyBuf::Float(*x),
        Y::Bool(b) => KeyBuf::Bool(*b),
        Y::Null => KeyBuf::Null,
        other => return other.to_string(),
    };
    fmtpath::lua_key(&typed)
}

fn plain_err(e: impl std::fmt::Display) -> mlua::Error {
    rt(format!("yaml.edit: {e}"))
}

#[derive(Default)]
struct Extras {
    holes: Vec<value::Hole>,
    styles: Vec<(Vec<SegBuf>, crate::scripting::value::Style)>,
}

fn data_holes(lua: &Lua, v: &LuaValue, base: &[SegBuf]) -> mlua::Result<(yamlito::Value, Extras)> {
    let built = value::to_yaml_holes_at(&codec::to_data_for(lua, v, "yaml")?, base).map_err(rt)?;
    Ok((
        built.value,
        Extras {
            holes: built.holes,
            styles: built.styles,
        },
    ))
}

fn block_scalar_text(s: &str, folded: bool) -> Result<String, String> {
    let name = if folded { "folded" } else { "literal" };
    if let Some(c) = s.chars().find(|c| {
        (*c < ' ' && *c != '\t' && *c != '\n')
            || "\u{7f}\u{85}\u{2028}\u{2029}\u{feff}".contains(*c)
    }) {
        return Err(format!(
            "the string has the character U+{:04X}, which a {name} block cannot hold (use double)",
            c as u32
        ));
    }
    let body = s.trim_end_matches('\n');
    let trailing = s.len() - body.len();
    if body.is_empty() {
        return Err(format!(
            "an empty or newline-only string cannot be a {name} block (use double)"
        ));
    }
    if body.starts_with([' ', '\n']) {
        return Err(format!(
            "the string starts with a space or an empty line, which a {name} block cannot show (use double)"
        ));
    }
    let chomp = match trailing {
        0 => "-",
        1 => "",
        _ => "+",
    };
    let mut out = format!("{}{chomp}\n", if folded { ">" } else { "|" });
    let normal = |l: &str| !l.is_empty() && !l.starts_with([' ', '\t']);
    let lines: Vec<&str> = body.split('\n').collect();
    for (i, l) in lines.iter().enumerate() {
        if folded && i > 0 {
            let prev = lines[i - 1];

            if (normal(prev) && normal(l)) || (normal(prev) && l.is_empty()) {
                out.push('\n');
            }
        }
        if l.is_empty() {
            out.push('\n');
        } else {
            out.push_str("  ");
            out.push_str(l);
            out.push('\n');
        }
    }
    for _ in 1..trailing {
        out.push('\n');
    }
    Ok(out)
}

pub(super) fn refusal(e: EditError) -> String {
    match &e {
        EditError::Unrepresentable(x) => x.reason.clone(),
        EditError::InvalidInput(x) => x.reason.clone(),
        e => fmtpath::render_error(FMT, e, Ctx::default()),
    }
}

fn set_block_scalar(
    tree: &mut SyntaxTree,
    segs: &[Seg<'_>],
    layout: &LayoutOptions,
    folded: bool,
) -> Result<(), String> {
    let name = if folded { "folded" } else { "literal" };
    let node = ast::get(tree, segs)
        .map_err(|e| fmtpath::render_error(FMT, &e, Ctx::default()))?
        .ok_or("nothing there")?;
    let text = match yamlito::Value::from_node(&node) {
        Ok(yamlito::Value::String(t)) => t,
        _ => return Err(format!("only a string can be written {name}")),
    };
    let src = block_scalar_text(&text, folded)?;
    edit::set(tree, segs, src.as_str(), layout).map_err(refusal)?;
    let back = ast::get(tree, segs)
        .ok()
        .flatten()
        .and_then(|n| yamlito::Value::from_node(&n).ok());
    if back != Some(yamlito::Value::String(text)) {
        return Err(format!(
            "the string would not read back as {name} (use double)"
        ));
    }
    Ok(())
}

pub(super) fn apply_styles(
    tree: &mut SyntaxTree,
    layout: &LayoutOptions,
    base: &[SegBuf],
    styles: &[(Vec<SegBuf>, crate::scripting::value::Style)],
) -> Result<(), String> {
    use crate::scripting::value::Style;
    for (rel, style) in styles {
        let mut at = base.to_vec();
        at.extend(rel.iter().cloned());
        let segs = yamlito::path::segs(&at);
        let r = match style {
            Style::Plain => edit::set_scalar_style(tree, &segs, ScalarStyle::Plain),
            Style::Single => edit::set_scalar_style(tree, &segs, ScalarStyle::SingleQuoted),
            Style::Double => edit::set_scalar_style(tree, &segs, ScalarStyle::DoubleQuoted),
            Style::Literal | Style::Folded => {
                if let Err(m) = set_block_scalar(tree, &segs, layout, *style == Style::Folded) {
                    return Err(format!(
                        "{} cannot be written {} ({m})",
                        fmtpath::render(&at),
                        style.name()
                    ));
                }
                continue;
            }
            Style::Block => edit::set_collection_style(tree, &segs, CollectionStyle::Block, layout),
            Style::Flow => edit::set_collection_style(tree, &segs, CollectionStyle::Flow, layout),
        };
        if let Err(e) = r {
            let e = refusal(e);
            return Err(format!(
                "{} cannot be written {} ({e})",
                fmtpath::render(&at),
                style.name()
            ));
        }
    }
    Ok(())
}

fn fill_holes(
    c: &mut Core,
    before: SyntaxTree,
    base: &[SegBuf],
    extras: &Extras,
    place: &Path,
) -> mlua::Result<()> {
    for h in &extras.holes {
        let mut at = base.to_vec();
        at.extend(h.path.iter().cloned());
        let segs = yamlito::path::segs(&at);
        if let Err(e) = edit::set(&mut c.tree, &segs, h.spelling.as_str(), &c.layout) {
            c.tree = before;
            return Err(c.edit_fail(e, place));
        }
    }
    if let Err(m) = apply_styles(&mut c.tree, &c.layout, base, &extras.styles) {
        c.tree = before;
        return Err(rt(format!("yaml.edit: {m}")));
    }
    Ok(())
}

fn document_data(lua: &Lua, v: &LuaValue) -> mlua::Result<(yamlito::Value, Extras)> {
    let (y, extras) = data_holes(lua, v, &[])?;
    if let Some(h) = extras.holes.first() {
        return Err(rt(format!(
            "yaml serialize error: the number {} cannot be written as a document (set it \
             with c:set inside a document)",
            h.spelling
        )));
    }
    Ok((y, extras))
}

fn document_styles(
    c: &mut Core,
    before: SyntaxTree,
    index: usize,
    extras: &Extras,
) -> mlua::Result<()> {
    if let Err(m) = apply_styles(
        &mut c.tree,
        &c.layout,
        &[SegBuf::Document(index)],
        &extras.styles,
    ) {
        c.tree = before;
        return Err(rt(format!("yaml.edit: {m}")));
    }
    Ok(())
}

fn position(who: &str, what: &str, n: i64) -> mlua::Result<usize> {
    cursor::position(Core::WHO, who, what, n)
}

pub(super) fn with<R>(
    ud: &AnyUserData,
    f: impl FnOnce(&mut Core) -> mlua::Result<R>,
) -> mlua::Result<R> {
    views::write::<Core, _>(ud, f)
}

pub(super) fn peek<R>(
    ud: &AnyUserData,
    f: impl FnOnce(&Core) -> mlua::Result<R>,
) -> mlua::Result<R> {
    views::read::<Core, _>(ud, f)
}

fn is_mapping(node: &Node) -> bool {
    matches!(node, Node::BlockMapping(_) | Node::FlowMapping(_))
}

fn node_at(tree: &SyntaxTree, path: &Path) -> mlua::Result<Option<Node>> {
    ast::get(tree, &path.segs()).map_err(path_err)
}

fn read_at(tree: &SyntaxTree, path: &Path, dups: PlainDups) -> mlua::Result<Option<Node>> {
    let mut segs = path.segs();

    for _ in 0..=segs.len() {
        match ast::get(tree, &segs) {
            Err(ast::PathError::AmbiguousKey(x))
                if dups != PlainDups::Error && x.path.len() < segs.len() =>
            {
                let Some(i) = pick_duplicate(tree, &x, dups) else {
                    return Err(path_err(ast::PathError::AmbiguousKey(x)));
                };
                let at = x.path.len();
                segs[at] = Seg::Index(i);
            }
            other => return other.map_err(path_err),
        }
    }
    node_at(tree, path)
}

fn pick_duplicate(tree: &SyntaxTree, x: &itocore::AmbiguousKey, dups: PlainDups) -> Option<usize> {
    let first = x.first.index?;
    let map = ast::get(tree, &yamlito::path::segs(&x.path)).ok()??;
    let keys: Vec<Option<yamlito::Value>> = match &map {
        Node::BlockMapping(m) => m.entries().map(|e| e.key()).map(node_key_value).collect(),
        Node::FlowMapping(m) => m.entries().map(|e| e.key()).map(node_key_value).collect(),
        _ => return None,
    };
    let want = keys.get(first)?.as_ref()?;
    let mut hits = keys
        .iter()
        .enumerate()
        .filter(|(_, k)| k.as_ref().is_some_and(|k| k.key_eq(want)))
        .map(|(i, _)| i);
    match dups {
        PlainDups::FirstWins => hits.next(),
        _ => hits.next_back(),
    }
}

fn node_key_value(k: Option<Node>) -> Option<yamlito::Value> {
    yamlito::Value::from_node(&k?).ok()
}

fn empty_document_root(tree: &SyntaxTree, doc: usize) -> mlua::Result<bool> {
    let path = [SegBuf::Document(doc)];
    let segs = yamlito::path::segs(&path);
    Ok(match ast::get(tree, &segs).map_err(path_err)? {
        Some(Node::BlockMapping(m)) => m.entries().next().is_none(),
        Some(Node::FlowMapping(m)) => m.entries().next().is_none(),
        Some(Node::BlockSequence(s)) => s.entries().next().is_none(),
        Some(Node::FlowSequence(s)) => s.entries().next().is_none(),
        _ => false,
    })
}

fn entry_count(node: &Node) -> usize {
    match node {
        Node::BlockMapping(m) => m.entries().count(),
        Node::FlowMapping(m) => m.entries().count(),
        Node::BlockSequence(s) => s.entries().count(),
        Node::FlowSequence(s) => s.entries().count(),
        _ => 0,
    }
}

fn scalar_style_name(s: ScalarStyle) -> &'static str {
    match s {
        ScalarStyle::Plain => "plain",
        ScalarStyle::SingleQuoted => "single",
        ScalarStyle::DoubleQuoted => "double",
        ScalarStyle::Literal => "literal",
        ScalarStyle::Folded => "folded",
    }
}

fn less(
    lua: &Lua,
    f: &mlua::Function,
    a: &edit::SortItem,
    b: &edit::SortItem,
) -> mlua::Result<bool> {
    match f.call::<LuaValue>((sort_arg(lua, a)?, sort_arg(lua, b)?))? {
        LuaValue::Boolean(b) => Ok(b),
        LuaValue::Nil => Ok(false),
        other => Err(rt(format!(
            "yaml.edit: sort: the comparator must return a boolean, got {}",
            other.type_name()
        ))),
    }
}

fn sort_arg(lua: &Lua, item: &edit::SortItem) -> mlua::Result<LuaValue> {
    let v = item.key.as_ref().unwrap_or(&item.value);
    let plain = v
        .to_plain(&yamlito::PlainOptions::lenient())
        .ok()
        .and_then(|(p, _)| value::from_yaml(&p, &ParseOpts::default()).ok());
    match plain {
        Some(p) => codec::to_lua(lua, &p),
        None => Ok(LuaValue::String(lua.create_string(v.to_string())?)),
    }
}

fn read_datum(lua: &Lua, ud: &AnyUserData, path: &LuaValue) -> mlua::Result<Option<AnyUserData>> {
    let Some(path) = read_arg(lua, ud, "get", path)? else {
        return Ok(None);
    };
    peek(ud, |this| {
        let Some(node) = read_at(&this.tree, &path, this.conv.duplicate_keys)? else {
            if let Some(hint) = this.mistake(&path.0) {
                return Err(rt(format!("yaml.edit: nothing at {}{hint}", path.render())));
            }
            if path.0.is_empty() && ast::documents(&this.tree).next().is_none() {
                return Err(rt(
                    "yaml.edit: get: the text holds no document (only comments or blank \
                     lines); `has` is false and `items` is empty for it",
                ));
            }
            if let Some(n) = this.empty_document(&path.0) {
                return Err(rt(format!(
                    "yaml.edit: get: document {n} is empty (it holds no node, only `---` \
                     or comments); `has` is false and `items` is empty for it"
                )));
            }
            return Ok(None);
        };
        let cx = Rc::new(Cx {
            origin: datum::Fmt::Yaml,
            who: "yaml.edit".to_string(),
            conv: this.conv.conv(),
        });
        let at = if path.0.is_empty() {
            String::new()
        } else {
            path.render()
        };
        let fail = |r: value::Refusal| {
            rt(format!(
                "yaml.edit: parse {}: {}",
                path.render(),
                r.render(&this.tree.emit())
            ))
        };
        let read = yamlito::Value::from_node_with(&node, &this.conv.decode_typed())
            .map_err(|e| fail(value::decode_refusal(&e)))
            .and_then(|y| value::from_yaml_typed(&y, &this.conv).map_err(fail));
        match read {
            Ok(v) => datum::make(lua, v, cx, &at).map(Some),
            Err(e) => datum::refused_err(lua, e, cx).map(Some),
        }
    })
}

impl ReadCore for Core {
    fn emit(&self) -> String {
        self.tree.emit()
    }

    fn read_datum(
        lua: &Lua,
        ud: &AnyUserData,
        path: &LuaValue,
    ) -> mlua::Result<Option<AnyUserData>> {
        read_datum(lua, ud, path)
    }
}

impl UserData for Cursor {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(mlua::MetaMethod::Type, "Cursor");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "c");
        cursor::register_reads::<Core, _>(methods);
        views::register::<Core, _>(methods, select::place::<Core>);
        select::register::<Core, _>(methods);

        methods.add_function("get_raw", |lua, (ud, path): (AnyUserData, LuaValue)| {
            let Some(path) = read_arg(lua, &ud, "get_raw", &path)? else {
                return Ok(None);
            };
            peek(&ud, |this| {
                match read_at(&this.tree, &path, this.conv.duplicate_keys)? {
                    Some(n) => Ok(Some(n.syntax().text().to_string())),
                    None => match this.mistake(&path.0) {
                        Some(hint) => Err(rt(format!(
                            "yaml.edit: get_raw: nothing at {}{hint}",
                            path.render()
                        ))),
                        None => Ok(None),
                    },
                }
            })
        });

        methods.add_function("has", |lua, (ud, path): (AnyUserData, LuaValue)| {
            cursor::has_path::<Core>(lua, &ud, &path, |this, p| {
                Ok(read_at(&this.tree, &Path(p.to_vec()), this.conv.duplicate_keys)?.is_some())
            })
        });

        methods.add_function(
            "set",
            |lua, (ud, path, v): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "set", &path)?;
                codec::check_not_nil("yaml.edit", "set", &v, true)?;
                let (y, holes) = data_holes(lua, &v, &path.0)?;
                views::edit::<Core>(ud, |c| {
                    let before = c.tree.clone();
                    edit::set(&mut c.tree, &path.segs(), &y, &c.layout)
                        .map_err(|e| c.edit_fail(e, &path))?;
                    fill_holes(c, before, &path.0, &holes, &path)
                })
            },
        );

        methods.add_function(
            "set_raw",
            |lua, (ud, path, text): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "set_raw", &path)?;
                let text = codec::string_arg("yaml.edit", "set_raw", "the text", text)?;
                views::edit::<Core>(ud, |c| {
                    edit::set(&mut c.tree, &path.segs(), text.as_str(), &c.layout)
                        .map_err(|e| c.edit_fail_with(e, &path, Ctx::default().and_input(&text)))
                })
            },
        );

        methods.add_function(
            "insert",
            |lua, (ud, path, key, v, at): (AnyUserData, LuaValue, LuaValue, LuaValue, Option<i64>)| {
                let path = path_arg(lua, &ud, "insert", &path)?;
                codec::check_not_nil("yaml.edit", "insert", &v, true)?;
                let (y, holes) = data_holes(lua, &v, &path.0)?;
                insert(lua, &ud, &path, key, at, Item::Value(y, holes))?;
                Ok(ud)
            },
        );

        methods.add_function(
            "insert_raw",
            |lua,
             (ud, path, key, text, at): (
                AnyUserData,
                LuaValue,
                LuaValue,
                LuaValue,
                Option<i64>,
            )| {
                let path = path_arg(lua, &ud, "insert_raw", &path)?;
                let text = codec::string_arg("yaml.edit", "insert_raw", "the text", text)?;
                insert(lua, &ud, &path, key, at, Item::Raw(text))?;
                Ok(ud)
            },
        );

        methods.add_function(
            "remove",
            |lua, (ud, path, opts): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let path = path_arg(lua, &ud, "remove", &path)?;
                let o = crate::scripting::trivia::remove_options("yaml.edit: remove", opts)?;
                views::edit::<Core>(ud, |c| {
                    edit::remove_with(&mut c.tree, &path.segs(), &o)
                        .map_err(|e| c.edit_fail(e, &path))
                })
            },
        );

        methods.add_function(
            "rename_key",
            |lua, (ud, path, new): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "rename_key", &path)?;
                let base = views::absolute::<Core>(&ud, "rename_key", Vec::new())?;

                let new_key = match fmtpath::key_arg(lua, &new) {
                    Some(k) => k.map_err(|why| plain_err(format!("rename_key: {why}")))?,
                    None if new.is_nil() => {
                        return Err(plain_err("rename_key: the new key is missing"));
                    }
                    None => {
                        return Err(plain_err(format!(
                            "rename_key: the new key must be a string or a typed scalar, got {}",
                            new.type_name()
                        )));
                    }
                };
                let new = key_value(new_key.clone());
                with(&ud, |c| {
                    edit::rename_key(&mut c.tree, &path.segs(), new)
                        .map_err(|e| c.edit_fail(e, &path))
                })?;

                cursor::rebase_renamed::<Core>(&ud, &base, &path.0, new_key)?;
                Ok(ud)
            },
        );

        methods.add_function(
            "move",
            |lua, (ud, path, to): (AnyUserData, LuaValue, LuaValue)| {
                let path = path_arg(lua, &ud, "move", &path)?;
                let to = cursor::move_target(Core::WHO, to)?;
                views::edit::<Core>(ud, |c| {
                    let parent = path
                        .parent()
                        .ok_or_else(|| plain_err("move: the root has no position to move"))?;
                    let in_mapping = node_at(&c.tree, &parent)?.is_some_and(|n| is_mapping(&n));
                    let r = if in_mapping {
                        edit::move_member(&mut c.tree, &path.segs(), to)
                    } else {
                        edit::move_element(&mut c.tree, &path.segs(), to)
                    };
                    r.map_err(|e| c.edit_fail(e, &path))
                })
            },
        );

        methods.add_function(
            "sort",
            |lua, (ud, path, order): (AnyUserData, LuaValue, Option<LuaValue>)| {
                let path = path_arg(lua, &ud, "sort", &path)?;
                views::edit::<Core>(ud, |c| {
                    let r = match cursor::order_arg(Core::WHO, order.as_ref())? {
                        Order::Asc => {
                            edit::sort_members(&mut c.tree, &path.segs(), SortOrder::Ascending)
                        }
                        Order::Desc => {
                            edit::sort_members(&mut c.tree, &path.segs(), SortOrder::Descending)
                        }
                        Order::By(f) => {
                            let before = c.tree.clone();
                            let by = Comparator::new(|a: &edit::SortItem, b: &edit::SortItem| {
                                less(lua, f, a, b)
                            });
                            let r = edit::sort_members_by(&mut c.tree, &path.segs(), |a, b| {
                                by.cmp(a, b)
                            });
                            by.finish(|| c.tree = before)?;
                            r
                        }
                    };
                    r.map_err(|e| c.edit_fail(e, &path))
                })
            },
        );

        methods.add_function(
            "layout",
            |_, (ud, opts): (AnyUserData, Option<LuaValue>)| {
                let o = Opts::read("yaml.edit: layout", opts, LAYOUT)?;
                let layout = layout_opts("yaml.edit: layout", &o)?;
                views::edit::<Core>(ud, |c| {
                    c.layout = layout;
                    Ok(())
                })
            },
        );

        trivia::register::<Core, _>(methods);
        yaml_extras(methods);
    }
}

enum Item {
    Value(yamlito::Value, Extras),
    Raw(String),
}

fn insert(
    lua: &Lua,
    ud: &AnyUserData,
    path: &Path,
    key: LuaValue,
    at: Option<i64>,
    item: Item,
) -> mlua::Result<()> {
    let who = if matches!(item, Item::Raw(_)) {
        "insert_raw"
    } else {
        "insert"
    };
    let at = at.map(|n| position(who, "`at`", n)).transpose()?;
    let given = match &item {
        Item::Raw(t) => Some(t.clone()),
        Item::Value(..) => None,
    };
    let extra = || match &given {
        Some(t) => Ctx::default().and_input(t),
        None => Ctx::default(),
    };
    if let Some(k) = fmtpath::key_arg(lua, &key) {
        let typed = k.map_err(|why| plain_err(format!("{who}: {why}")))?;
        let k = key_value(typed.clone());
        return with(ud, |c| {
            let segs = path.segs();
            let before = c.tree.clone();
            let mut holes = Extras::default();
            match item {
                Item::Value(v, h) => {
                    holes = h;
                    edit::insert_member(&mut c.tree, &segs, k, &v, at, &c.layout)
                }
                Item::Raw(t) => {
                    edit::insert_member(&mut c.tree, &segs, k, t.as_str(), at, &c.layout)
                }
            }
            .map_err(|e| match e {
                EditError::KeyExists(mut x) => {
                    x.path = path.0.clone();
                    edit_err(EditError::KeyExists(x), path)
                }
                e => edit_err_with(e, path, extra()),
            })?;
            let mut base = path.0.clone();
            base.push(SegBuf::Key(typed));
            fill_holes(c, before, &base, &holes, path)
        });
    }
    let index = match key {
        LuaValue::Nil => None,
        LuaValue::Integer(n) => Some(position(who, "the position", n)?),
        LuaValue::Number(n) if n.fract() == 0.0 => Some(position(who, "the position", n as i64)?),
        LuaValue::Number(_) => {
            return Err(plain_err(format!("{who}: the position must be an integer")));
        }
        other => {
            return Err(plain_err(format!(
                "{who}: the key must be a string or a typed scalar (mapping) or an integer \
                 position (sequence), got {}",
                other.type_name()
            )));
        }
    };
    if at.is_some() {
        return Err(plain_err(format!(
            "{who}: `at` is for mapping keys; give the position as the second argument"
        )));
    }
    with(ud, |c| {
        let segs = path.segs();
        let before = c.tree.clone();

        let landed = match index {
            Some(i) => i,
            None => match c.children(&path.0)? {
                Children::Paths(kids) => kids.len(),
                _ => 0,
            },
        };
        let mut holes = Extras::default();
        match item {
            Item::Value(v, h) => {
                holes = h;
                edit::insert_element(&mut c.tree, &segs, &v, index, &c.layout)
            }
            Item::Raw(t) => edit::insert_element(&mut c.tree, &segs, t.as_str(), index, &c.layout),
        }
        .map_err(|e| edit_err_with(e, path, extra()))?;
        let mut base = path.0.clone();
        base.push(SegBuf::Index(landed));
        fill_holes(c, before, &base, &holes, path)
    })
}

fn key_value(k: KeyBuf) -> yamlito::Value {
    match k {
        KeyBuf::String(s) => yamlito::Value::String(s),
        KeyBuf::Integer(n) => yamlito::Value::Integer(n),
        KeyBuf::Float(x) => yamlito::Value::Float(x),
        KeyBuf::Bool(b) => yamlito::Value::Bool(b),
        _ => yamlito::Value::Null,
    }
}

fn yaml_extras<M: UserDataMethods<Cursor>>(methods: &mut Methods<'_, M>) {
    methods.add_function("anchor", |lua, (ud, path): (AnyUserData, LuaValue)| {
        let path = path_arg(lua, &ud, "anchor", &path)?;
        peek(&ud, |c| {
            Ok(node_at(&c.tree, &path)?
                .and_then(|n| n.anchor())
                .map(|a| a.name().to_string()))
        })
    });
    methods.add_function(
        "set_anchor",
        |lua, (ud, path, name): (AnyUserData, LuaValue, LuaValue)| {
            let path = path_arg(lua, &ud, "set_anchor", &path)?;
            let name = match name {
                LuaValue::String(s) => s.to_str()?.to_string(),
                LuaValue::Nil => {
                    return Err(plain_err(
                        "set_anchor: expected (path, name): the name is missing (to remove the \
                         anchor use remove_anchor)",
                    ));
                }
                other => {
                    return Err(plain_err(format!(
                        "set_anchor: the name must be a string, got {}",
                        other.type_name()
                    )));
                }
            };
            views::edit::<Core>(ud, |c| {
                no_anchor_on_alias(c, "set_anchor", &path)?;
                edit::set_anchor(&mut c.tree, &path.segs(), &name)
                    .map_err(|e| c.edit_fail(e, &path))
            })
        },
    );
    methods.add_function(
        "remove_anchor",
        |lua, (ud, path): (AnyUserData, LuaValue)| {
            let path = path_arg(lua, &ud, "remove_anchor", &path)?;
            views::edit::<Core>(ud, |c| {
                no_anchor_on_alias(c, "remove_anchor", &path)?;
                edit::remove_anchor(&mut c.tree, &path.segs()).map_err(|e| c.edit_fail(e, &path))
            })
        },
    );

    methods.add_function("style", |lua, (ud, path): (AnyUserData, LuaValue)| {
        let path = path_arg(lua, &ud, "style", &path)?;
        peek(&ud, |c| {
            Ok(node_at(&c.tree, &path)?.and_then(|n| match n {
                Node::Scalar(s) => s.style().map(scalar_style_name),
                Node::BlockMapping(_) | Node::BlockSequence(_) => Some("block"),
                Node::FlowMapping(_) | Node::FlowSequence(_) => Some("flow"),
                Node::Alias(_) => Some("alias"),
            }))
        })
    });
    methods.add_function(
        "set_style",
        |lua, (ud, path, style): (AnyUserData, LuaValue, LuaValue)| {
            let path = path_arg(lua, &ud, "set_style", &path)?;
            let LuaValue::String(style) = style else {
                return Err(plain_err("set_style: the style must be a string"));
            };
            let style = style.to_str()?.to_string();
            views::edit::<Core>(ud, |c| {
                let segs = path.segs();
                let r = match style.as_str() {
                    "plain" => edit::set_scalar_style(&mut c.tree, &segs, ScalarStyle::Plain),
                    "single" => {
                        edit::set_scalar_style(&mut c.tree, &segs, ScalarStyle::SingleQuoted)
                    }
                    "double" => {
                        edit::set_scalar_style(&mut c.tree, &segs, ScalarStyle::DoubleQuoted)
                    }
                    "literal" | "folded" => {
                        set_block_scalar(&mut c.tree, &segs, &c.layout, style == "folded")
                            .map_err(|m| {
                                plain_err(format!("set_style: {m} (editing {})", path.render()))
                            })?;
                        return Ok(());
                    }
                    "block" => edit::set_collection_style(
                        &mut c.tree,
                        &segs,
                        CollectionStyle::Block,
                        &c.layout,
                    ),
                    "flow" => edit::set_collection_style(
                        &mut c.tree,
                        &segs,
                        CollectionStyle::Flow,
                        &c.layout,
                    ),
                    other => {
                        return Err(plain_err(format!(
                            "set_style: unknown style `{other}` (expected \"plain\", \"single\", \
                             \"double\", \"literal\", \"folded\", \"block\" or \"flow\")"
                        )));
                    }
                };
                r.map_err(|e| c.edit_fail(e, &path))
            })
        },
    );

    methods.add_function("placement", |lua, (ud, path): (AnyUserData, LuaValue)| {
        let path = path_arg(lua, &ud, "placement", &path)?;
        peek(&ud, |c| {
            let p =
                edit::value_placement(&c.tree, &path.segs()).map_err(|e| c.edit_fail(e, &path))?;
            Ok(p.map(|p| match p {
                ValuePlacement::SameLine => "same",
                _ => "next",
            }))
        })
    });
    methods.add_function(
        "set_placement",
        |lua, (ud, path, p): (AnyUserData, LuaValue, LuaValue)| {
            let path = path_arg(lua, &ud, "set_placement", &path)?;
            let p = match &p {
                LuaValue::String(s) => match &*s.to_str()? {
                    "same" => ValuePlacement::SameLine,
                    "next" => ValuePlacement::NextLine,
                    other => {
                        return Err(plain_err(format!(
                            "set_placement: unknown placement `{other}` (expected \"same\" or \
                             \"next\")"
                        )));
                    }
                },
                _ => {
                    return Err(plain_err(
                        "set_placement: the placement must be \"same\" or \"next\"",
                    ));
                }
            };
            views::edit::<Core>(ud, |c| {
                edit::set_value_placement(&mut c.tree, &path.segs(), p, &c.layout)
                    .map_err(|e| c.edit_fail(e, &path))
            })
        },
    );

    methods.add_function(
        "insert_document",
        |lua, (ud, index, v): (AnyUserData, i64, LuaValue)| {
            let index = position("insert_document", "the index", index)?;
            let (y, extras) = document_data(lua, &v)?;
            views::edit::<Core>(ud, |c| {
                let before = c.tree.clone();
                edit::insert_document(&mut c.tree, index, &y, &c.layout)
                    .map(drop)
                    .map_err(|e| edit_err(e, &Path::default()))?;
                document_styles(c, before, index, &extras)
            })
        },
    );

    methods.add_function("document", |lua, (ud, n): (AnyUserData, i64)| {
        let i = position("document", "the document number", n)?;
        let count = peek(&ud, |c| Ok(ast::documents(&c.tree).count()))?;
        if i >= count {
            return Err(plain_err(format!(
                "document: there is no document {n}; the stream has {count}"
            )));
        }
        views::view_list::<Core>(lua, &ud, vec![vec![SegBuf::Document(i)]])?.raw_get::<LuaValue>(1)
    });
    methods.add_function("documents", |lua, ud: AnyUserData| {
        let count = peek(&ud, |c| Ok(ast::documents(&c.tree).count()))?;
        views::view_list::<Core>(
            lua,
            &ud,
            (0..count).map(|i| vec![SegBuf::Document(i)]).collect(),
        )
    });

    methods.add_function("document_number", |_, ud: AnyUserData| {
        let base = views::absolute::<Core>(&ud, "document_number", Vec::new())?;
        Ok(match base.first() {
            Some(SegBuf::Document(i)) => *i as i64 + 1,
            _ => 1,
        })
    });
    methods.add_function("push_document", |lua, (ud, v): (AnyUserData, LuaValue)| {
        let (y, extras) = document_data(lua, &v)?;
        views::edit::<Core>(ud, |c| {
            let before = c.tree.clone();
            let index = ast::documents(&c.tree).count();
            edit::push_document(&mut c.tree, &y, &c.layout)
                .map(drop)
                .map_err(|e| edit_err(e, &Path::default()))?;
            document_styles(c, before, index, &extras)
        })
    });
    methods.add_function("remove_document", |_, (ud, index): (AnyUserData, i64)| {
        let index = position("remove_document", "the index", index)?;
        views::edit::<Core>(ud, |c| {
            edit::remove_document(&mut c.tree, index).map_err(|e| edit_err(e, &Path::default()))
        })
    });
    methods.add_function(
        "move_document",
        |_, (ud, from, to): (AnyUserData, i64, i64)| {
            let from = position("move_document", "the index", from)?;
            let to = position("move_document", "the target position", to)?;
            views::edit::<Core>(ud, |c| {
                edit::move_document(&mut c.tree, from, to)
                    .map(drop)
                    .map_err(|e| edit_err(e, &Path::default()))
            })
        },
    );
    methods.add_function(
        "reorder_documents",
        |_, (ud, order): (AnyUserData, Vec<i64>)| {
            let order = order
                .into_iter()
                .map(|n| position("reorder_documents", "an order entry", n))
                .collect::<mlua::Result<Vec<_>>>()?;
            views::edit::<Core>(ud, |c| {
                edit::reorder_documents(&mut c.tree, &order)
                    .map_err(|e| edit_err(e, &Path::default()))
            })
        },
    );

    methods.add_function(
        "reorder",
        |lua, (ud, path, order): (AnyUserData, LuaValue, Vec<i64>)| {
            let path = path_arg(lua, &ud, "reorder", &path)?;
            let order = order
                .into_iter()
                .map(|n| position("reorder", "an order entry", n))
                .collect::<mlua::Result<Vec<_>>>()?;
            views::edit::<Core>(ud, |c| {
                edit::reorder_entries(&mut c.tree, &path.segs(), &order)
                    .map_err(|e| c.edit_fail(e, &path))
            })
        },
    );

    methods.add_function(
        "move_to",
        |lua, (ud, path, target, at): (AnyUserData, LuaValue, LuaValue, Option<i64>)| {
            let path = path_arg(lua, &ud, "move_to", &path)?;
            let target = move_target(lua, &ud, &target)?;
            let at = at.map(|n| position("move_to", "`at`", n)).transpose()?;
            views::edit::<Core>(ud, |c| {
                let target = target.resolve(c)?;
                let to = match at {
                    Some(at) => at,
                    None => node_at(&c.tree, &target)?
                        .map(|n| entry_count(&n))
                        .unwrap_or(0),
                };
                edit::move_entry_to(&mut c.tree, &path.segs(), &target.segs(), to, &c.layout)
                    .map_err(|e| c.edit_fail(e, &path))?;
                let source_doc = match path.0.as_slice() {
                    [SegBuf::Document(k), _] => Some(*k),
                    [_] => Some(0),
                    _ => None,
                };
                let target_doc = match target.0.first() {
                    Some(SegBuf::Document(k)) => *k,
                    _ => 0,
                };
                if let Some(source_doc) = source_doc
                    && source_doc != target_doc
                    && empty_document_root(&c.tree, source_doc)?
                {
                    edit::remove_document(&mut c.tree, source_doc)
                        .map_err(|e| c.edit_fail(e, &path))?;
                }
                Ok(())
            })
        },
    );

    methods.add_function(
        "reindent",
        |_, (ud, opts): (AnyUserData, Option<LuaValue>)| {
            let o = Opts::read("yaml.edit: reindent", opts, LAYOUT)?;
            let given = layout_opts("yaml.edit: reindent", &o)?;
            views::edit::<Core>(ud, |c| {
                let layout = if o.is_empty() {
                    c.layout.clone()
                } else {
                    given
                };
                yamlito::fixers::reindent_with(&mut c.tree, &layout)
                    .map(drop)
                    .map_err(|e| plain_err(format!("reindent: {}", layout_message(&e))))
            })
        },
    );

    methods.add_function("fix", |lua, (ud, name): (AnyUserData, String)| {
        use yamlito::fixers as f;
        let report = with(&ud, |this| {
            Ok(match name.as_str() {
                "yaml11_bool_to_yaml12" => f::yaml11_bool_to_yaml12(&mut this.tree),
                "yaml11_octal_to_quoted" => f::yaml11_octal_to_quoted(&mut this.tree),
                "yaml11_sexagesimal_to_quoted" => f::yaml11_sexagesimal_to_quoted(&mut this.tree),
                "quote_yaml11_bool" => f::yaml11_bool_to_quoted(&mut this.tree),
                "quote_yaml11_hazards" => f::yaml11_hazards_to_quoted(&mut this.tree),
                "trim_trailing_whitespace" => f::trim_trailing_whitespace(&mut this.tree),
                "unquote_scalars" => f::unquote_scalars(&mut this.tree),
                "prefer_single_quotes" => f::prefer_single_quotes(&mut this.tree),
                other => {
                    return Err(plain_err(format!(
                        "fix: unknown fixer `{other}` (the fixers are yaml11_bool_to_yaml12, \
                     yaml11_octal_to_quoted, yaml11_sexagesimal_to_quoted, quote_yaml11_bool, \
                     quote_yaml11_hazards, trim_trailing_whitespace, unquote_scalars, \
                     prefer_single_quotes; `reindent` is a method)"
                    )));
                }
            })
        })?;
        let out: Table = lua.create_table()?;
        out.set("changed", report.changed)?;
        let skipped = lua.create_table()?;
        for (i, s) in report.skipped.iter().enumerate() {
            let row = lua.create_table()?;
            row.set("start", s.range.start + 1)?;
            row.set("stop", s.range.end)?;
            row.set("reason", s.reason.to_string())?;
            skipped.raw_set(i + 1, row)?;
        }
        out.set("skipped", crate::scripting::codec::array(lua, skipped))?;
        Ok(out)
    });
}
