use itocore::{Children, KeyBuf, SegBuf};
use mlua::{AnyUserData, Lua, Table, UserData, UserDataMethods, Value as LuaValue};

use crate::scripting::args::Methods;
use crate::scripting::codec;
use crate::scripting::fmtpath;
use crate::scripting::value::Value;
use crate::scripting::views::{self, View, ViewCore};

#[derive(Clone, Copy)]
pub struct Any;

impl UserData for Any {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "any");
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, _, ()| Ok("any"));
    }
}

pub fn any(lua: &Lua) -> mlua::Result<AnyUserData> {
    const KEY: &str = "ito.any";
    if let Ok(ud) = lua.named_registry_value::<AnyUserData>(KEY) {
        return Ok(ud);
    }
    let ud = lua.create_userdata(Any)?;
    lua.set_named_registry_value(KEY, ud.clone())?;
    Ok(ud)
}

pub fn is_any(v: &LuaValue) -> bool {
    matches!(v, LuaValue::UserData(ud) if ud.borrow::<Any>().is_ok())
}

pub enum Field {
    Absent,
    Value(Value),

    Other,
}

pub trait Fields: ViewCore {
    fn field(&self, element: &[SegBuf], name: &str) -> Field;
}

pub enum Step {
    Seg(SegBuf),
    Match(Sel),

    Any,
}

#[derive(Debug, Clone)]
pub struct Filters<M> {
    pub where_: Vec<(String, M)>,
    pub where_not: Vec<(String, M)>,
    pub has: Vec<String>,
    pub has_not: Vec<String>,
    pub nth: Option<usize>,
}

impl<M> Default for Filters<M> {
    fn default() -> Self {
        Filters {
            where_: Vec::new(),
            where_not: Vec::new(),
            has: Vec::new(),
            has_not: Vec::new(),
            nth: None,
        }
    }
}

impl<M> Filters<M> {
    pub fn show_opts(&self, shown: impl Fn(&M) -> String) -> Vec<String> {
        let mut opts = Vec::new();
        for (k, v) in &self.where_ {
            opts.push(format!("where {k} = {}", shown(v)));
        }
        for (k, v) in &self.where_not {
            opts.push(format!("where_not {k} = {}", shown(v)));
        }
        if !self.has.is_empty() {
            opts.push(format!("has {}", self.has.join(", ")));
        }
        if !self.has_not.is_empty() {
            opts.push(format!("has_not {}", self.has_not.join(", ")));
        }
        if let Some(n) = self.nth {
            opts.push(format!("nth = {n}"));
        }
        opts
    }

    pub fn set_option(
        &mut self,
        key: &str,
        v: &LuaValue,
        noun: &str,
        matches: impl Fn(&LuaValue) -> Result<Vec<(String, M)>, String>,
    ) -> Result<bool, String> {
        match key {
            "nth" => match crate::scripting::opts::int_of(v) {
                Some(n) if n >= 1 => self.nth = Some(n as usize),
                _ => return Err("`nth` must be an integer >= 1".into()),
            },
            "where" => self.where_ = matches(v).map_err(|m| format!("`where`: {m}"))?,
            "where_not" => self.where_not = matches(v).map_err(|m| format!("`where_not`: {m}"))?,
            "has" => self.has = names(v, noun).map_err(|m| format!("`has`: {m}"))?,
            "has_not" => self.has_not = names(v, noun).map_err(|m| format!("`has_not`: {m}"))?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

pub type Sel = Filters<Value>;

const OPTIONS: [&str; 5] = ["where", "where_not", "has", "has_not", "nth"];

impl Sel {
    pub fn show(&self) -> String {
        format!("[{}]", self.show_opts(show_value).join(", "))
    }
}

pub fn show_value(v: &Value) -> String {
    match v {
        Value::Str(s) => format!("{s:?}"),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        Value::Typed(t) => format!("{} {}", t.type_name(), t.plain()),
        _ => "<table>".into(),
    }
}

pub fn value_eq(a: &Value, b: &Value) -> bool {
    let (a, b) = (a.unhinted(), b.unhinted());
    match (a, b) {
        (Value::Typed(t), Value::Str(s)) => t.plain() == *s,
        (Value::Int(x), Value::Float(y)) | (Value::Float(y), Value::Int(x)) => (*x as f64) == *y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| value_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && value_eq(v, v2)))
        }
        _ => a == b,
    }
}

fn is_match(t: &Table) -> bool {
    if t.raw_len() > 0 {
        return false;
    }
    let fields: Vec<String> = t
        .pairs::<LuaValue, LuaValue>()
        .filter_map(|p| match p {
            Ok((LuaValue::String(k), _)) => Some(k.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    !(fields == ["key"] || fields == ["document"])
}

pub fn parse(lua: &Lua, v: &LuaValue, format: fmtpath::Format) -> Result<Vec<Step>, String> {
    let LuaValue::Table(t) = v else {
        if v.is_nil() {
            return Err("got nil; the path is required: `{}` is the cursor or view itself".into());
        }
        return Err(format!("got {}", crate::scripting::opts::type_name(v)));
    };
    let len = t.raw_len();
    if t.pairs::<LuaValue, LuaValue>().count() != len {
        return Err("the table has keys that are not 1..n".to_string());
    }
    let mut out = Vec::with_capacity(len);
    for i in 1..=len {
        let item: LuaValue = t.raw_get(i).map_err(|e| e.to_string())?;
        out.push(match &item {
            LuaValue::Table(m) if m.raw_len() == 0 && m.pairs::<LuaValue, LuaValue>().next().is_none() => {
                return Err(format!(
                    "element {i} is an empty table; a match step is {{where = {{...}}, nth = k, ...}}, a typed key is a value, yaml.int(200)"
                ));
            }
            LuaValue::Table(m)
                if m.raw_len() == 0 && m.contains_key("document").unwrap_or(false) =>
            {
                return Err(format!(
                    "element {i} is {{document = n}}, which is not a path step: a cursor stays in \
                     one document; use c:document(n) for another"
                ));
            }
            LuaValue::Table(m) if is_match(m) => Step::Match(sel(lua, m, i)?),
            other if is_any(other) => Step::Any,
            other => Step::Seg(fmtpath::element(lua, other, i, false, format)?),
        });
    }
    Ok(out)
}

fn sel(lua: &Lua, t: &Table, pos: usize) -> Result<Sel, String> {
    let at = |m: String| format!("element {pos} (a match step): {m}");
    let mut s = Sel::default();
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let k = match k {
            LuaValue::String(s) => s.to_string_lossy().to_string(),
            other => {
                return Err(at(format!(
                    "unexpected key {}; the options are {}",
                    crate::scripting::opts::type_name(&other),
                    OPTIONS.join(", ")
                )));
            }
        };
        if !s
            .set_option(&k, &v, "field", |v| values(lua, v))
            .map_err(&at)?
        {
            return Err(at(format!(
                "unknown option `{k}`; the options are {} (a typed key is a value, yaml.int(200))",
                OPTIONS.join(", ")
            )));
        }
    }
    Ok(s)
}

fn values(lua: &Lua, v: &LuaValue) -> Result<Vec<(String, Value)>, String> {
    let LuaValue::Table(t) = v else {
        return Err("expected a table {field = value}".into());
    };
    let mut out = Vec::new();
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let LuaValue::String(k) = k else {
            return Err("the keys are field names (strings)".into());
        };
        let v = codec::to_data(lua, &v, "where").map_err(|e| e.to_string())?;
        out.push((k.to_string_lossy().to_string(), v));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn names(v: &LuaValue, noun: &str) -> Result<Vec<String>, String> {
    let LuaValue::Table(t) = v else {
        return Err(format!("expected a list of {noun} names"));
    };
    t.sequence_values::<LuaValue>()
        .map(|v| match v {
            Ok(LuaValue::String(s)) => Ok(s.to_string_lossy().to_string()),
            _ => Err(format!("expected a list of {noun} names (strings)")),
        })
        .collect()
}

pub enum Located {
    At(Vec<SegBuf>),

    Missing(String),

    Ambiguous(String),

    Blocked(String),
}

fn matches<C: Fields>(c: &C, element: &[SegBuf], s: &Sel) -> bool {
    let field = |k: &str| c.field(element, k);
    s.where_
        .iter()
        .all(|(k, v)| matches!(field(k), Field::Value(x) if value_eq(&x, v)))
        && s.where_not
            .iter()
            .all(|(k, v)| !matches!(field(k), Field::Value(x) if value_eq(&x, v)))
        && s.has.iter().all(|k| !matches!(field(k), Field::Absent))
        && s.has_not.iter().all(|k| matches!(field(k), Field::Absent))
}

fn children_of<C: ViewCore>(
    c: &C,
    cur: &[SegBuf],
) -> mlua::Result<Result<Vec<Vec<SegBuf>>, itocore::NodeKind>> {
    Ok(match c.children(cur)? {
        Children::Paths(kids) => Ok(kids
            .into_iter()
            .map(|k| {
                let mut p = cur.to_vec();
                p.extend(k);
                p
            })
            .collect()),
        Children::Leaf(kind) => Err(kind),
        _ => Ok(Vec::new()),
    })
}

fn picked<C: Fields>(
    c: &C,
    cur: &[SegBuf],
    step: &Step,
) -> mlua::Result<Result<Vec<Vec<SegBuf>>, itocore::NodeKind>> {
    let kids = match children_of(c, cur)? {
        Ok(k) => k,
        Err(kind) => return Ok(Err(kind)),
    };
    let Step::Match(s) = step else {
        return Ok(Ok(kids));
    };
    let found: Vec<Vec<SegBuf>> = kids
        .into_iter()
        .filter(|p| {
            matches!(c.children(p), Ok(Children::Paths(ks))
                if ks.iter().all(|k| matches!(k.as_slice(), [SegBuf::Key(_)])))
        })
        .filter(|p| matches(c, p, s))
        .collect();
    Ok(Ok(match s.nth {
        Some(n) => found.into_iter().nth(n - 1).into_iter().collect(),
        None => found,
    }))
}

fn step_name(step: &Step) -> String {
    match step {
        Step::Match(s) => format!("the match step {}", s.show()),
        _ => "`any`".to_string(),
    }
}

fn leaf_error<C: ViewCore>(c: &C, cur: &[SegBuf], step: &Step, kind: itocore::NodeKind) -> String {
    if kind == itocore::NodeKind::Alias {
        format!(
            "{}: {} picks a key or an element, but {} is an alias: a path does not go through \
             an alias; to change what it stands for, edit the node its anchor marks",
            C::WHO,
            step_name(step),
            c.render(cur)
        )
    } else {
        format!(
            "{}: {} picks a key or an element, but {} is neither a mapping nor a list",
            C::WHO,
            step_name(step),
            c.render(cur)
        )
    }
}

fn show_steps<C: ViewCore>(c: &C, base: &[SegBuf], steps: &[Step]) -> String {
    let mut out = if base.is_empty() {
        String::new()
    } else {
        c.render(base)
    };
    for s in steps {
        let part = match s {
            Step::Match(m) => m.show(),
            Step::Any => "[any]".to_string(),
            Step::Seg(seg) => fmtpath::render(std::slice::from_ref(seg)),
        };
        if !out.is_empty() && !part.starts_with('[') {
            out.push('.');
        }
        out.push_str(&part);
    }
    if out.is_empty() {
        "the root".into()
    } else {
        out
    }
}

fn expand<C: Fields>(
    c: &C,
    base: &[SegBuf],
    steps: &[Step],
) -> mlua::Result<(Vec<Vec<SegBuf>>, Option<String>)> {
    let mut paths = vec![base.to_vec()];
    let mut alias = None;
    for s in steps {
        let mut next = Vec::new();
        for cur in paths {
            match s {
                Step::Seg(seg) => {
                    let mut p = cur;
                    p.push(seg.clone());
                    next.push(p);
                }
                _ => match picked(c, &cur, s)? {
                    Ok(found) => {
                        if alias.is_none()
                            && let Step::Match(_) = s
                            && let Ok(Ok(kids)) = children_of(c, &cur)
                            && let Some(a) = kids.iter().find(|k| {
                                matches!(
                                    c.children(k),
                                    Ok(Children::Leaf(itocore::NodeKind::Alias))
                                )
                            })
                        {
                            alias = Some(
                                match c.blocked(&[a.clone(), vec![SegBuf::Index(0)]].concat()) {
                                    Some(m) => format!(
                                        "{}: {} cannot test {}{m}",
                                        C::WHO,
                                        step_name(s),
                                        c.render(a)
                                    ),
                                    None => leaf_error(c, a, s, itocore::NodeKind::Alias),
                                },
                            );
                        }

                        if found.is_empty()
                            && alias.is_none()
                            && let Some(m) = c.blocked(&cur)
                        {
                            alias = Some(format!("{}: nothing at {}{m}", C::WHO, c.render(&cur)));
                        }
                        next.extend(found)
                    }
                    Err(itocore::NodeKind::Alias) => {
                        alias.get_or_insert_with(|| {
                            leaf_error(c, &cur, s, itocore::NodeKind::Alias)
                        });
                    }
                    Err(_) => {}
                },
            }
        }
        paths = next;
    }
    let mut out = Vec::new();
    for p in paths {
        if c.exists(&p)? {
            out.push(p);
        } else if alias.is_none()
            && let Some(m) = c.blocked(&p)
        {
            alias = Some(format!("{}: nothing at {}{m}", C::WHO, c.render(&p)));
        }
    }
    Ok((out, alias))
}

pub fn resolve_read<C: Fields>(c: &C, base: &[SegBuf], steps: &[Step]) -> mlua::Result<Located> {
    let (mut places, alias) = expand(c, base, steps)?;

    if let Some(m) = alias {
        return Ok(Located::Blocked(m));
    }
    Ok(match places.len() {
        0 => Located::Missing(show_steps(c, base, steps)),
        1 => Located::At(places.remove(0)),
        n => {
            let shown: Vec<String> = places.iter().take(5).map(|p| c.render(p)).collect();
            Located::Ambiguous(format!(
                "{}: {} names {n} places ({}{}); narrow it (a key, a position, nth or a filter), \
                 or list them with c:select",
                C::WHO,
                show_steps(c, base, steps),
                shown.join(", "),
                if n > 5 { ", ..." } else { "" }
            ))
        }
    })
}

pub fn resolve_all<C: Fields>(
    c: &C,
    base: &[SegBuf],
    steps: &[Step],
) -> mlua::Result<Vec<Vec<SegBuf>>> {
    Ok(expand(c, base, steps)?.0)
}

fn steps<C: ViewCore>(lua: &Lua, who: &str, v: &LuaValue) -> mlua::Result<Vec<Step>> {
    parse(lua, v, C::FMT).map_err(|why| {
        let method = if who == "path" {
            String::new()
        } else {
            format!("{who}: ")
        };
        mlua::Error::runtime(format!(
            "{}: {method}bad path ({why}); a path is an array of strings, integers >= 1, \
             typed keys (yaml.int(200)), match steps {{where = {{...}}, nth = k, ...}} and `any`",
            C::WHO
        ))
    })
}

type Target = Result<Vec<SegBuf>, (Vec<SegBuf>, Vec<Step>)>;

fn plain_or_steps<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    who: &str,
    v: &LuaValue,
) -> mlua::Result<Target>
where
    View<C>: UserData,
{
    let steps = steps::<C>(lua, who, v)?;
    if steps.iter().all(|s| matches!(s, Step::Seg(_))) {
        let rel = steps
            .into_iter()
            .map(|s| match s {
                Step::Seg(x) => x,
                Step::Match(_) | Step::Any => unreachable!(),
            })
            .collect();
        return Ok(Ok(views::absolute::<C>(ud, who, rel)?));
    }
    let base = views::absolute::<C>(ud, who, Vec::new())?;
    Ok(Err((base, steps)))
}

fn raise<C: ViewCore>(l: Located) -> mlua::Result<Vec<SegBuf>> {
    match l {
        Located::At(p) => Ok(p),
        Located::Missing(shown) => Err(mlua::Error::runtime(format!(
            "{}: nothing at {shown}",
            C::WHO
        ))),
        Located::Ambiguous(m) | Located::Blocked(m) => Err(mlua::Error::runtime(m)),
    }
}

pub fn path<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    who: &str,
    v: &LuaValue,
) -> mlua::Result<Vec<SegBuf>>
where
    View<C>: UserData,
{
    let (base, steps) = match plain_or_steps::<C>(lua, ud, who, v)? {
        Ok(p) => return Ok(p),
        Err(t) => t,
    };
    views::read::<C, _>(ud, |c| match resolve_read(c, &base, &steps)? {
        Located::Missing(shown) => {
            if let Some((Step::Seg(last), parent)) = steps.split_last()
                && !parent.is_empty()
            {
                let mut p = raise::<C>(resolve_read(c, &base, parent)?)?;
                p.push(last.clone());
                return Ok(p);
            }
            raise::<C>(Located::Missing(shown))
        }
        other => raise::<C>(other),
    })
}

pub fn place<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    who: &str,
    v: &LuaValue,
) -> mlua::Result<Vec<SegBuf>>
where
    View<C>: UserData,
{
    raise::<C>(locate::<C>(lua, ud, who, v)?)
}

pub fn locate<C: Fields>(
    lua: &Lua,
    ud: &AnyUserData,
    who: &str,
    v: &LuaValue,
) -> mlua::Result<Located>
where
    View<C>: UserData,
{
    match plain_or_steps::<C>(lua, ud, who, v)? {
        Ok(p) => Ok(Located::At(p)),
        Err((base, steps)) => views::read::<C, _>(ud, |c| resolve_read(c, &base, &steps)),
    }
}

pub fn register<C, M>(methods: &mut Methods<'_, M>)
where
    C: Fields,
    View<C>: UserData,
    M: UserDataMethods<View<C>>,
{
    methods.add_function("select", move |lua, (ud, path): (AnyUserData, LuaValue)| {
        let steps = steps::<C>(lua, "select", &path)?;
        let base = views::absolute::<C>(&ud, "select", Vec::new())?;
        let found = views::read::<C, _>(&ud, |c| resolve_all(c, &base, &steps))?;
        views::view_list::<C>(lua, &ud, found)
    });
}

pub fn key(name: &str) -> SegBuf {
    SegBuf::Key(KeyBuf::String(name.to_string()))
}
