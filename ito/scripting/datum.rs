use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

use mlua::{
    AnyUserData, Lua, LuaSerdeExt, MetaMethod, UserData, UserDataMethods, Value as LuaValue,
};
use tomlito::DatetimeKind;

use super::args::{LuaExt, Methods};
use super::codec::{self, Conv};
use super::hcl::expr::Expr;
use super::value::{EXACT_INT, Json, Layout, Style, Typed, Value, Yaml};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Fmt {
    Json,
    Yaml,
    #[default]
    Toml,
    Hcl,
}

impl Fmt {
    pub fn name(self) -> &'static str {
        match self {
            Fmt::Json => "json",
            Fmt::Yaml => "yaml",
            Fmt::Toml => "toml",
            Fmt::Hcl => "hcl",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cx {
    pub origin: Fmt,

    pub who: String,

    pub conv: Conv,
}

enum Body {
    Value(Value),

    Refused(String),
}

#[derive(Clone)]
pub struct Node {
    body: Rc<Body>,

    path: Vec<usize>,

    at: String,
    cx: Rc<Cx>,

    hint: Rc<Cell<Option<Hint>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hint {
    Yaml(Style),
    Toml(Layout),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tag {
    Null,
    Bool,
    Int,
    Float,
    Str,
    Seq,
    Map,
    Date,
    Time,
    DateTime,
    Tagged,
    Binary,
    Unsupported,

    Traversal,
    Call,
    Template,
    Conditional,
    Unop,
    Binop,
    Paren,
    Tuple,
    Object,
    For,
}

impl Tag {
    pub fn name(self) -> &'static str {
        match self {
            Tag::Null => "null",
            Tag::Bool => "bool",
            Tag::Int => "int",
            Tag::Float => "float",
            Tag::Str => "string",
            Tag::Seq => "seq",
            Tag::Map => "map",
            Tag::Date => "date",
            Tag::Time => "time",
            Tag::DateTime => "datetime",
            Tag::Tagged => "tagged",
            Tag::Binary => "binary",
            Tag::Unsupported => "unsupported",
            Tag::Traversal => "traversal",
            Tag::Call => "call",
            Tag::Template => "template",
            Tag::Conditional => "conditional",
            Tag::Unop => "unop",
            Tag::Binop => "binop",
            Tag::Paren => "paren",
            Tag::Tuple => "tuple",
            Tag::Object => "object",
            Tag::For => "for",
        }
    }
}

pub fn type_name(origin: Fmt, tag: Tag) -> String {
    match tag {
        Tag::Date | Tag::Time | Tag::DateTime => format!("toml.{}", tag.name()),
        _ => format!("{}.{}", origin.name(), tag.name()),
    }
}

fn tag_of(v: &Value) -> Tag {
    match v.unhinted() {
        Value::Null => Tag::Null,
        Value::Bool(_) => Tag::Bool,
        Value::Int(_) | Value::BigInt { .. } => Tag::Int,
        Value::Float(_) | Value::BigFloat(_) => Tag::Float,
        Value::Str(_) => Tag::Str,
        Value::Array(_) => Tag::Seq,
        Value::Object(_) => Tag::Map,
        Value::Typed(Typed::Toml(d)) => match d.kind() {
            DatetimeKind::LocalDate => Tag::Date,
            DatetimeKind::LocalTime => Tag::Time,
            _ => Tag::DateTime,
        },
        Value::Typed(Typed::Yaml(Yaml::Tagged { .. })) => Tag::Tagged,
        Value::Typed(Typed::Yaml(Yaml::Binary(_))) => Tag::Binary,
        Value::Typed(Typed::Yaml(Yaml::Map(_) | Yaml::Hinted(..))) => Tag::Map,
        Value::Typed(Typed::Hcl(h)) => h.with(|e| match e {
            Expr::Traversal { .. } => Tag::Traversal,
            Expr::Call { .. } => Tag::Call,
            Expr::Template { .. } => Tag::Template,
            Expr::Cond(..) => Tag::Conditional,
            Expr::Unary(..) => Tag::Unop,
            Expr::Binary(..) => Tag::Binop,
            Expr::Paren(_) => Tag::Paren,
            Expr::Tuple(_) => Tag::Tuple,
            Expr::Object(_) => Tag::Object,
            Expr::For(_) => Tag::For,

            Expr::Lit(_) => Tag::Unsupported,
        }),

        Value::Typed(Typed::Json(_) | Typed::TomlLayout(..)) => Tag::Unsupported,
    }
}

fn is_expr_tag(t: Tag) -> bool {
    matches!(
        t,
        Tag::Traversal
            | Tag::Call
            | Tag::Template
            | Tag::Conditional
            | Tag::Unop
            | Tag::Binop
            | Tag::Paren
            | Tag::Tuple
            | Tag::Object
            | Tag::For
    )
}

impl Node {
    pub fn type_name(&self) -> String {
        type_name(self.cx.origin, self.tag())
    }

    fn value(&self) -> Option<&Value> {
        let Body::Value(root) = &*self.body else {
            return None;
        };
        let mut v = root.unhinted();
        for &i in &self.path {
            v = nth(v, i)?.unhinted();
        }
        Some(v)
    }

    pub fn tag(&self) -> Tag {
        self.value().map_or(Tag::Unsupported, tag_of)
    }

    pub fn to_value(&self) -> Result<Value, String> {
        let v = match (&*self.body, self.raw()) {
            (_, Some(v)) => v.clone(),
            (Body::Refused(m), _) => return Err(format!("it could not be read ({m})")),
            _ => return Err("it is gone".to_string()),
        };
        Ok(match self.hint.get() {
            Some(Hint::Yaml(style)) => Value::Typed(Typed::Yaml(Yaml::Hinted(style, Box::new(v)))),
            Some(Hint::Toml(layout)) => Value::Typed(Typed::TomlLayout(layout, Box::new(v))),
            None => v,
        })
    }

    fn spelling(&self) -> Option<String> {
        match self.raw()? {
            Value::Typed(Typed::Json(Json::Spelled(text, _))) => Some(text.clone()),
            _ => None,
        }
    }

    fn raw(&self) -> Option<&Value> {
        let Body::Value(root) = &*self.body else {
            return None;
        };
        let mut v = root;
        for &i in &self.path {
            v = nth(v.unhinted(), i)?;
        }
        Some(v)
    }

    fn child(&self, idx: usize) -> Option<Node> {
        let v = self.value()?;
        let at = match v {
            Value::Array(_) => format!("{}[{}]", self.at, idx + 1),
            Value::Object(entries) => {
                let k = &entries.get(idx)?.0;
                if self.at.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{k}", self.at)
                }
            }
            Value::Typed(Typed::Yaml(Yaml::Map(pairs))) => {
                let k = &pairs.get(idx)?.0;
                let shown = match scalar_call(k) {
                    Some(call) => call,
                    None => (idx + 1).to_string(),
                };
                format!("{}[{shown}]", self.at)
            }
            Value::Typed(Typed::Yaml(Yaml::Tagged { .. })) if idx == 0 => self.at.clone(),
            _ => return None,
        };
        nth(v, idx)?;
        let mut path = self.path.clone();
        path.push(idx);
        Some(Node {
            body: self.body.clone(),
            path,
            at,
            cx: self.cx.clone(),
            hint: Rc::new(Cell::new(None)),
        })
    }

    pub fn with_expr<R>(&self, f: impl FnOnce(&Expr) -> R) -> Option<R> {
        match self.value()? {
            Value::Typed(Typed::Hcl(h)) => Some(h.with(f)),
            _ => None,
        }
    }

    pub fn expr_cell(&self) -> Option<super::hcl::HclExpr> {
        match self.raw()? {
            Value::Typed(Typed::Hcl(h)) => Some(h.clone_handle()),
            _ => None,
        }
    }

    fn len(&self) -> Option<usize> {
        count(self.value()?)
    }
}

fn nth(v: &Value, i: usize) -> Option<&Value> {
    match v {
        Value::Array(items) => items.get(i),
        Value::Object(entries) => entries.get(i).map(|e| &e.1),
        Value::Typed(Typed::Yaml(Yaml::Map(pairs))) => pairs.get(i).map(|e| &e.1),
        Value::Typed(Typed::Yaml(Yaml::Tagged { value, .. })) if i == 0 => Some(value),
        _ => None,
    }
}

fn count(v: &Value) -> Option<usize> {
    match v {
        Value::Array(a) => Some(a.len()),
        Value::Object(o) => Some(o.len()),
        Value::Typed(Typed::Yaml(Yaml::Map(p))) => Some(p.len()),
        _ => None,
    }
}

fn key_at(v: &Value, i: usize) -> Option<Value> {
    match v {
        Value::Object(o) => o.get(i).map(|e| Value::Str(e.0.clone())),
        Value::Typed(Typed::Yaml(Yaml::Map(p))) => p.get(i).map(|e| e.0.clone()),
        _ => None,
    }
}

pub fn scalar_call(k: &Value) -> Option<String> {
    Some(match k.unhinted() {
        Value::Null => "yaml.null()".to_string(),
        Value::Bool(b) => format!("yaml.bool({b})"),
        Value::Int(i) => format!("yaml.int({i})"),
        Value::BigInt { spelling, .. } => format!("yaml.int(\"{spelling}\")"),
        Value::Float(f) => format!("yaml.float({f:?})"),
        _ => return None,
    })
}

pub trait Kind: 'static {
    const TAG: Tag;
}

pub trait Origin: 'static {
    const FMT: Fmt;
}

pub struct Datum<O, K>(pub Node, PhantomData<(O, K)>);

macro_rules! kinds {
    ($($tag:ident => $ty:ident),* $(,)?) => {
        $(
            pub struct $ty;
            impl Kind for $ty { const TAG: Tag = Tag::$tag; }
        )*

        fn make_in<O: Origin>(lua: &Lua, node: Node) -> mlua::Result<AnyUserData> {
            let ud = match node.tag() {
                $(Tag::$tag => lua.create_userdata(Datum::<O, $ty>(node, PhantomData))?,)*
            };
            Ok(ud)
        }

        fn node_in<O: Origin>(ud: &AnyUserData) -> Option<Node> {
            $(if let Ok(d) = ud.borrow::<Datum<O, $ty>>() { return Some(d.0.clone()); })*
            None
        }
    };
}

macro_rules! origins {
    ($($fmt:ident => $ty:ident),* $(,)?) => {
        $(
            pub struct $ty;
            impl Origin for $ty { const FMT: Fmt = Fmt::$fmt; }
        )*

        fn make_node(lua: &Lua, node: Node) -> mlua::Result<AnyUserData> {
            let (fmt, tag) = (node.cx.origin, node.tag());
            let ud = match fmt {
                $(Fmt::$fmt => make_in::<$ty>(lua, node)?,)*
            };
            share_eq(lua, &ud, fmt, tag)?;
            Ok(ud)
        }

        pub fn node_of(ud: &AnyUserData) -> Option<Node> {
            $(if let Some(n) = node_in::<$ty>(ud) { return Some(n); })*
            None
        }
    };
}

kinds! {
    Null => KNull,
    Bool => KBool,
    Int => KInt,
    Float => KFloat,
    Str => KStr,
    Seq => KSeq,
    Map => KMap,
    Date => KDate,
    Time => KTime,
    DateTime => KDateTime,
    Tagged => KTagged,
    Binary => KBinary,
    Unsupported => KUnsupported,
    Traversal => KTraversal,
    Call => KCall,
    Template => KTemplate,
    Conditional => KConditional,
    Unop => KUnop,
    Binop => KBinop,
    Paren => KParen,
    Tuple => KTuple,
    Object => KObject,
    For => KFor,
}

origins! {
    Json => OJson,
    Yaml => OYaml,
    Toml => OToml,
    Hcl => OHcl,
}

struct SharedEq {
    f: mlua::Function,
    done: std::collections::HashSet<(Fmt, Tag)>,
}

fn share_eq(lua: &Lua, ud: &AnyUserData, fmt: Fmt, tag: Tag) -> mlua::Result<()> {
    if let Some(s) = lua.app_data_ref::<SharedEq>()
        && s.done.contains(&(fmt, tag))
    {
        return Ok(());
    }
    let f = match lua.app_data_ref::<SharedEq>() {
        Some(s) => s.f.clone(),
        None => lua.function("value ==", |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(match (node_of(&a), node_of(&b)) {
                (Some(a), Some(b)) => match (a.value(), b.value()) {
                    (Some(x), Some(y)) => same(x, y),
                    _ => false,
                },
                _ => false,
            })
        })?,
    };
    ud.metatable()?.set(MetaMethod::Eq.name(), f.clone())?;
    match lua.app_data_mut::<SharedEq>() {
        Some(mut s) => {
            s.done.insert((fmt, tag));
        }
        None => {
            lua.set_app_data(SharedEq {
                f,
                done: [(fmt, tag)].into(),
            });
        }
    }
    Ok(())
}

pub fn make(lua: &Lua, value: Value, cx: Rc<Cx>, at: &str) -> mlua::Result<AnyUserData> {
    make_node(
        lua,
        Node {
            body: Rc::new(Body::Value(value)),
            path: Vec::new(),
            at: at.to_string(),
            cx,
            hint: Rc::new(Cell::new(None)),
        },
    )
}

pub fn refused(lua: &Lua, message: String, cx: Rc<Cx>) -> mlua::Result<AnyUserData> {
    make_node(
        lua,
        Node {
            body: Rc::new(Body::Refused(message)),
            path: Vec::new(),
            at: String::new(),
            cx,
            hint: Rc::new(Cell::new(None)),
        },
    )
}

pub fn refused_err(lua: &Lua, e: mlua::Error, cx: Rc<Cx>) -> mlua::Result<AnyUserData> {
    let message = match e {
        mlua::Error::RuntimeError(m) => m,
        other => other.to_string(),
    };
    refused(lua, message, cx)
}

pub fn made(lua: &Lua, value: Value, origin: Fmt, who: &str) -> mlua::Result<AnyUserData> {
    make(
        lua,
        value,
        Rc::new(Cx {
            origin,
            who: who.to_string(),
            conv: Conv::default(),
        }),
        "",
    )
}

pub fn parse_node(lua: &Lua, node: &Node) -> mlua::Result<LuaValue> {
    match (&*node.body, node.value()) {
        (_, Some(v)) => codec::to_lua_conv(lua, v, &node.cx.conv, &node.at)
            .map_err(|m| mlua::Error::runtime(format!("{}: {m}", node.cx.who))),
        (Body::Refused(m), _) => Err(mlua::Error::runtime(m.clone())),
        _ => Err(mlua::Error::runtime("the value is gone")),
    }
}

fn strict(lua: &Lua, v: &Value) -> Option<LuaValue> {
    Some(match v.unhinted() {
        Value::Null => lua.null(),
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Int(i) if (*i as f64).abs() <= EXACT_INT && i.unsigned_abs() <= EXACT_INT as u64 => {
            match i32::try_from(*i) {
                Ok(i) => LuaValue::Integer(i.into()),
                Err(_) => LuaValue::Number(*i as f64),
            }
        }
        Value::Float(f) => LuaValue::Number(*f),
        Value::Str(s) => LuaValue::String(lua.create_string(s).ok()?),
        Value::Array(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0).ok()?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, strict(lua, item)?).ok()?;
            }
            t.set_metatable(Some(lua.array_metatable())).ok()?;
            LuaValue::Table(t)
        }
        Value::Object(entries) => {
            let t = lua.create_table_with_capacity(0, entries.len()).ok()?;
            for (k, item) in entries {
                if t.raw_get::<LuaValue>(k.as_str()).ok()? != LuaValue::Nil {
                    return None;
                }
                t.raw_set(k.as_str(), strict(lua, item)?).ok()?;
            }
            LuaValue::Table(t)
        }
        _ => return None,
    })
}

pub fn same(a: &Value, b: &Value) -> bool {
    match (a.unhinted(), b.unhinted()) {
        (
            Value::Typed(Typed::Yaml(Yaml::Tagged { tag: s, value: x })),
            Value::Typed(Typed::Yaml(Yaml::Tagged { tag: t, value: y })),
        ) => s == t && same(x, y),
        (Value::Typed(Typed::Yaml(Yaml::Map(x))), Value::Typed(Typed::Yaml(Yaml::Map(y)))) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.iter().any(|(k2, v2)| same(k, k2) && same(v, v2)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && same(v, v2)))
        }
        (Value::BigInt { spelling: s, .. }, Value::BigInt { spelling: t, .. }) => s == t,
        (a, b) => a == b,
    }
}

fn order(this: &Node, other: &Node) -> mlua::Result<std::cmp::Ordering> {
    let (Some(Value::Typed(Typed::Toml(a))), Some(Value::Typed(Typed::Toml(b)))) =
        (this.value(), other.value())
    else {
        return Err(mlua::Error::runtime(format!(
            "a {} cannot be ordered",
            name_of(this)
        )));
    };
    super::toml::typed::order(a, b).map_err(mlua::Error::runtime)
}

fn name_of(n: &Node) -> String {
    type_name(n.cx.origin, n.tag())
}

type Test = fn(Tag) -> bool;

const IS: &[(&str, Test)] = &[
    ("null", |t| t == Tag::Null),
    ("bool", |t| t == Tag::Bool),
    ("int", |t| t == Tag::Int),
    ("float", |t| t == Tag::Float),
    ("number", |t| matches!(t, Tag::Int | Tag::Float)),
    ("string", |t| t == Tag::Str),
    ("seq", |t| t == Tag::Seq),
    ("map", |t| t == Tag::Map),
    ("date", |t| t == Tag::Date),
    ("time", |t| t == Tag::Time),
    ("datetime", |t| t == Tag::DateTime),
    ("tagged", |t| t == Tag::Tagged),
    ("binary", |t| t == Tag::Binary),
    ("expr", is_expr_tag),
    ("traversal", |t| t == Tag::Traversal),
    ("call", |t| t == Tag::Call),
    ("template", |t| t == Tag::Template),
    ("conditional", |t| t == Tag::Conditional),
    ("unop", |t| t == Tag::Unop),
    ("binop", |t| t == Tag::Binop),
    ("paren", |t| t == Tag::Paren),
    ("tuple", |t| t == Tag::Tuple),
    ("object", |t| t == Tag::Object),
    ("for", |t| t == Tag::For),
];

const AS: &[(&str, Test)] = &[
    ("bool", |t| t == Tag::Bool),
    ("int", |t| t == Tag::Int),
    ("float", |t| t == Tag::Float),
    ("number", |t| matches!(t, Tag::Int | Tag::Float)),
    ("string", |t| t == Tag::Str),
    ("seq", |t| t == Tag::Seq),
    ("map", |t| t == Tag::Map),
];

impl<O: Origin, K: Kind> UserData for Datum<O, K> {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, type_name(O::FMT, K::TAG));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "v");
        methods.add_method("kind", |_, this, ()| Ok(this.0.tag().name()));

        super::hcl::typed::add_methods(methods);
        super::hcl::typed::add_accessors(methods);
        for &(name, test) in IS {
            methods.add_method(format!("is_{name}"), move |_, this, ()| {
                Ok(test(this.0.tag()))
            });
            methods.add_method(format!("parse_as_{name}"), move |lua, this, ()| {
                if test(this.0.tag()) {
                    parse_node(lua, &this.0)
                } else {
                    Ok(LuaValue::Nil)
                }
            });
        }
        methods.add_method("parse", |lua, this, ()| parse_node(lua, &this.0));
        for &(name, test) in AS {
            methods.add_method(format!("as_{name}"), move |lua, this, ()| {
                if !test(this.0.tag()) {
                    return Ok(LuaValue::Nil);
                }
                Ok(this
                    .0
                    .value()
                    .and_then(|v| strict(lua, v))
                    .unwrap_or(LuaValue::Nil))
            });
        }

        methods.add_method("len", |_, this, ()| {
            Ok(this
                .0
                .len()
                .map_or(LuaValue::Nil, |n| LuaValue::Integer(n as _)))
        });
        methods.add_method("get", |lua, this, key: LuaValue| {
            match find(&this.0, &key)? {
                Some(i) => Ok(LuaValue::UserData(make_child(lua, &this.0, i)?)),
                None => Ok(LuaValue::Nil),
            }
        });
        methods.add_method("keys", |lua, this, ()| {
            let t = lua.create_table()?;
            match this.0.value() {
                Some(v @ (Value::Object(_) | Value::Typed(Typed::Yaml(Yaml::Map(_))))) => {
                    for i in 0..count(v).unwrap_or(0) {
                        t.raw_set(i + 1, key_value(lua, &this.0, i)?)?;
                    }
                }
                Some(Value::Array(items)) => {
                    for i in 0..items.len() {
                        t.raw_set(i + 1, i as i64 + 1)?;
                    }
                }
                _ => return Ok(LuaValue::Nil),
            }
            t.set_metatable(Some(lua.array_metatable()))?;
            Ok(LuaValue::Table(t))
        });
        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| {
            if this.0.len().is_none() {
                return Err(mlua::Error::runtime(format!(
                    "cannot iterate a {}",
                    type_name(O::FMT, K::TAG)
                )));
            }
            let node = this.0.clone();
            let next = Cell::new(0usize);
            lua.function("value iterator", move |lua, _: mlua::MultiValue| {
                let i = next.get();
                let Some(child) = node.child(i) else {
                    return Ok(mlua::MultiValue::new());
                };
                next.set(i + 1);
                let key = match node.value() {
                    Some(Value::Array(_)) => LuaValue::Integer(i as i64 + 1),
                    _ => key_value(lua, &node, i)?,
                };
                Ok(mlua::MultiValue::from_iter([
                    key,
                    LuaValue::UserData(make_node(lua, child)?),
                ]))
            })
        });

        methods.add_method("tag", |_, this, ()| {
            Ok(match this.0.value() {
                Some(Value::Typed(Typed::Yaml(Yaml::Tagged { tag, .. }))) => {
                    Some(codec::show_tag(tag))
                }
                Some(Value::Typed(Typed::Yaml(Yaml::Binary(_)))) => Some("!!binary".to_string()),
                _ => None,
            })
        });
        methods.add_method("value", |lua, this, ()| match this.0.value() {
            Some(Value::Typed(Typed::Yaml(Yaml::Tagged { .. }))) => {
                Ok(LuaValue::UserData(make_child(lua, &this.0, 0)?))
            }
            _ => Ok(LuaValue::Nil),
        });
        methods.add_method("bytes", |lua, this, ()| {
            Ok(match this.0.value() {
                Some(Value::Typed(Typed::Yaml(Yaml::Binary(b)))) => {
                    LuaValue::String(lua.create_string(b)?)
                }
                _ => LuaValue::Nil,
            })
        });

        for style in [
            Style::Flow,
            Style::Block,
            Style::Plain,
            Style::Single,
            Style::Double,
            Style::Literal,
            Style::Folded,
        ] {
            methods.add_function(style.name(), move |_, ud: AnyUserData| {
                let node = node_of(&ud).ok_or_else(|| mlua::Error::runtime("not a value"))?;
                let tag = node.tag();
                if node.cx.origin == Fmt::Toml {
                    if style == Style::Literal {
                        return toml_layout(&ud, &node, Layout::Literal);
                    }
                    return Err(mlua::Error::runtime(format!(
                        "{}(): is a layout of yaml; a {} has {}",
                        style.name(),
                        name_of(&node),
                        toml_layouts(tag)
                    )));
                }
                let fits = if style.is_collection() {
                    matches!(tag, Tag::Seq | Tag::Map)
                } else {
                    tag == Tag::Str
                };
                if !fits {
                    return Err(mlua::Error::runtime(format!(
                        "{}(): applies to {}, this is a {}",
                        style.name(),
                        if style.is_collection() {
                            "a seq or a map"
                        } else {
                            "a string (yaml.string)"
                        },
                        name_of(&node)
                    )));
                }
                node.hint.set(Some(Hint::Yaml(style)));
                Ok(ud)
            });
        }
        for layout in [
            Layout::Inline,
            Layout::Header,
            Layout::Multiline,
            Layout::Basic,
            Layout::Hex,
            Layout::Octal,
            Layout::Binary,
        ] {
            methods.add_function(layout.name(), move |_, ud: AnyUserData| {
                let node = node_of(&ud).ok_or_else(|| mlua::Error::runtime("not a value"))?;
                if node.cx.origin != Fmt::Toml {
                    return Err(mlua::Error::runtime(format!(
                        "{}(): is a layout of toml (a toml.table, toml.array, toml.string or \
                         toml.int has it), this is a {}",
                        layout.name(),
                        name_of(&node)
                    )));
                }
                toml_layout(&ud, &node, layout)
            });
        }

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            if let Some(text) = this.0.spelling() {
                return Ok(text);
            }
            Ok(match this.0.value() {
                Some(Value::Null) => "null".to_string(),
                Some(Value::Bool(b)) => b.to_string(),
                Some(Value::Int(i)) => i.to_string(),
                Some(Value::Float(f)) => f.to_string(),
                Some(Value::Str(s)) => s.clone(),
                Some(Value::BigInt { spelling, .. } | Value::BigFloat(spelling)) => {
                    spelling.clone()
                }
                Some(Value::Typed(Typed::Yaml(Yaml::Tagged { tag, value }))) => {
                    let inner = match &**value {
                        Value::Str(s) => s.clone(),
                        Value::Int(i) => i.to_string(),
                        Value::Bool(b) => b.to_string(),
                        Value::Float(f) => f.to_string(),
                        Value::Null => "null".to_string(),
                        _ => "...".to_string(),
                    };
                    format!("{} {inner}", codec::show_tag(tag))
                }
                Some(Value::Typed(Typed::Yaml(Yaml::Map(o)))) => {
                    format!("<{}: {} entries>", type_name(O::FMT, K::TAG), o.len())
                }

                Some(Value::Typed(Typed::Hcl(h))) => h
                    .with(|e| e.text())
                    .unwrap_or_else(|_| format!("<{}>", type_name(O::FMT, K::TAG))),
                Some(Value::Typed(t)) => t.plain(),
                Some(Value::Array(a)) => {
                    format!("<{}: {} items>", type_name(O::FMT, K::TAG), a.len())
                }
                Some(Value::Object(o)) => {
                    format!("<{}: {} entries>", type_name(O::FMT, K::TAG), o.len())
                }
                None => format!("<{}>", type_name(O::FMT, K::TAG)),
            })
        });
        for (meta, accept) in [
            (
                MetaMethod::Lt,
                (|o| o == std::cmp::Ordering::Less) as fn(std::cmp::Ordering) -> bool,
            ),
            (MetaMethod::Le, |o| o != std::cmp::Ordering::Greater),
        ] {
            methods.add_meta_method(meta, move |_, this, other: AnyUserData| {
                let other = node_of(&other).ok_or_else(|| {
                    mlua::Error::runtime(format!(
                        "a {} cannot be compared with another type",
                        type_name(O::FMT, K::TAG)
                    ))
                })?;
                if other.tag() != this.0.tag() {
                    return Err(mlua::Error::runtime(format!(
                        "a {} cannot be compared with a {}",
                        type_name(O::FMT, K::TAG),
                        name_of(&other)
                    )));
                }
                order(&this.0, &other).map(accept)
            });
        }

        methods.add_meta_method(MetaMethod::Index, |lua, this, name: LuaValue| {
            let LuaValue::String(name) = &name else {
                return Err(mlua::Error::runtime(format!(
                    "{}: a field name must be a string, got {}",
                    type_name(O::FMT, K::TAG),
                    name.type_name()
                )));
            };
            let name = name.to_str()?.to_string();
            match this.0.value() {
                Some(Value::Typed(Typed::Toml(d))) => super::toml::typed::field(lua, d, &name),
                _ => Err(mlua::Error::runtime(format!(
                    "{} has no method or field `{name}`",
                    type_name(O::FMT, K::TAG)
                ))),
            }
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, _, (_, _): (LuaValue, LuaValue)| -> mlua::Result<()> {
                Err(mlua::Error::runtime(format!(
                    "a {} is immutable, make a new one",
                    type_name(O::FMT, K::TAG)
                )))
            },
        );
    }
}

fn toml_layouts(tag: Tag) -> &'static str {
    match tag {
        Tag::Map => "inline() and header()",
        Tag::Seq => "inline() and multiline()",
        Tag::Str => "basic(), literal() and multiline()",
        Tag::Int => "hex(), octal() and binary()",
        _ => "no layouts",
    }
}

fn toml_layout(ud: &AnyUserData, node: &Node, layout: Layout) -> mlua::Result<AnyUserData> {
    let tag = node.tag();
    let (fits, what) = match layout {
        Layout::Inline => (matches!(tag, Tag::Map | Tag::Seq), "a table or an array"),
        Layout::Header => (tag == Tag::Map, "a table"),
        Layout::Multiline | Layout::MultilineLiteral => {
            (matches!(tag, Tag::Seq | Tag::Str), "an array or a string")
        }
        Layout::Basic | Layout::Literal => (tag == Tag::Str, "a string"),
        Layout::Hex | Layout::Octal | Layout::Binary => (tag == Tag::Int, "an integer"),
    };
    if !fits {
        return Err(mlua::Error::runtime(format!(
            "{}(): applies to {what}, this is a {}",
            layout.name(),
            name_of(node)
        )));
    }
    let now = match node.hint.get() {
        Some(Hint::Toml(old)) => old.then(layout),
        _ => layout,
    };
    node.hint.set(Some(Hint::Toml(now)));
    Ok(ud.clone())
}

fn find(node: &Node, key: &LuaValue) -> mlua::Result<Option<usize>> {
    let Some(v) = node.value() else {
        return Ok(None);
    };
    Ok(match (v, key) {
        (Value::Array(items), k) => match int_of(k) {
            Some(n) if n >= 1 && (n as usize) <= items.len() => Some(n as usize - 1),
            _ => None,
        },
        (Value::Object(entries), LuaValue::String(k)) => {
            let k = k.to_str()?;
            entries.iter().position(|(ek, _)| *ek == *k)
        }
        (Value::Typed(Typed::Yaml(Yaml::Map(pairs))), k) => {
            let want = match k {
                LuaValue::String(s) => Value::Str(s.to_str()?.to_string()),
                LuaValue::UserData(ud) => match node_of(ud).and_then(|n| n.to_value().ok()) {
                    Some(v) => v,
                    None => return Ok(None),
                },
                _ => return Ok(None),
            };
            pairs.iter().position(|(pk, _)| same(pk, &want))
        }
        (Value::Object(entries), LuaValue::UserData(ud)) => {
            match node_of(ud).and_then(|n| n.to_value().ok()) {
                Some(Value::Str(k)) => entries.iter().position(|(ek, _)| *ek == k),
                _ => None,
            }
        }
        _ => None,
    })
}

fn key_value(lua: &Lua, node: &Node, i: usize) -> mlua::Result<LuaValue> {
    let key = node
        .value()
        .and_then(|v| key_at(v, i))
        .ok_or_else(|| mlua::Error::runtime("the value is gone"))?;
    match key {
        Value::Str(s) => Ok(LuaValue::String(lua.create_string(s)?)),
        other => {
            let mut at = node.at.clone();
            at.push_str(&format!("[{}]", i + 1));
            Ok(LuaValue::UserData(make(lua, other, node.cx.clone(), &at)?))
        }
    }
}

fn int_of(v: &LuaValue) -> Option<i64> {
    match v {
        LuaValue::Integer(i) => Some(*i),
        LuaValue::Number(n) if n.fract() == 0.0 && n.abs() < EXACT_INT => Some(*n as i64),
        _ => None,
    }
}

fn make_child(lua: &Lua, node: &Node, idx: usize) -> mlua::Result<AnyUserData> {
    let child = node
        .child(idx)
        .ok_or_else(|| mlua::Error::runtime("the value is gone"))?;
    make_node(lua, child)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> Lua {
        let lua = Lua::new();
        crate::scripting::null::register(&lua).unwrap();
        codec::register_array(&lua).unwrap();
        lua
    }

    fn cx() -> Rc<Cx> {
        Rc::new(Cx {
            origin: Fmt::Toml,
            who: "t".into(),
            conv: Conv::default(),
        })
    }

    fn obj(entries: Vec<(&str, Value)>) -> Value {
        Value::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    #[test]
    fn every_value_has_its_kind() {
        let big = Value::BigInt {
            spelling: "9007199254740993".into(),
            value: Some(9007199254740993),
        };
        for (v, tag) in [
            (Value::Null, Tag::Null),
            (Value::Bool(true), Tag::Bool),
            (Value::Int(1), Tag::Int),
            (big, Tag::Int),
            (Value::Float(1.0), Tag::Float),
            (Value::BigFloat("1e999".into()), Tag::Float),
            (Value::Str("s".into()), Tag::Str),
            (Value::Array(vec![]), Tag::Seq),
            (obj(vec![]), Tag::Map),
        ] {
            let lua = lua();
            let ud = make(&lua, v, cx(), "").unwrap();
            assert_eq!(node_of(&ud).unwrap().tag(), tag);
        }
    }

    #[test]
    fn children_are_lazy_views_of_one_snapshot() {
        let lua = lua();
        let v = obj(vec![(
            "a",
            Value::Array(vec![Value::Int(1), obj(vec![("k", Value::Null)])]),
        )]);
        let root = node_of(&make(&lua, v, cx(), "x").unwrap()).unwrap();
        let a = root.child(0).unwrap();
        assert_eq!(a.at, "x.a");
        let k = a.child(1).unwrap().child(0).unwrap();
        assert_eq!(k.at, "x.a[2].k");
        assert_eq!(k.tag(), Tag::Null);
        assert!(Rc::ptr_eq(&root.body, &k.body));
        assert_eq!(a.len(), Some(2));
        assert_eq!(k.len(), None);
    }

    #[test]
    fn strict_is_exact_or_nothing() {
        let lua = lua();
        assert!(strict(&lua, &Value::Int(7)).is_some());
        assert!(strict(&lua, &Value::Int(1 << 54)).is_none());
        assert!(strict(&lua, &Value::BigFloat("1e999".into())).is_none());
        assert!(
            strict(&lua, &Value::Array(vec![Value::Int(1), Value::Null])).is_some(),
            "null is exact inside a container"
        );
        let date = Value::Typed(Typed::Toml("2024-01-02".parse().unwrap()));
        assert!(strict(&lua, &Value::Array(vec![Value::Int(1), date])).is_none());
        let dup = Value::Object(vec![
            ("a".into(), Value::Int(1)),
            ("a".into(), Value::Int(2)),
        ]);
        assert!(strict(&lua, &dup).is_none(), "a table would drop one entry");
    }

    #[test]
    fn same_is_by_kind_and_ignores_map_order() {
        assert!(!same(&Value::Int(1), &Value::Float(1.0)));
        assert!(same(
            &obj(vec![("a", Value::Int(1)), ("b", Value::Null)]),
            &obj(vec![("b", Value::Null), ("a", Value::Int(1))])
        ));
        assert!(!same(
            &Value::Array(vec![Value::Int(1)]),
            &Value::Array(vec![])
        ));
    }

    #[test]
    fn a_refused_read_raises_its_message_on_parse() {
        let lua = lua();
        let ud = refused(&lua, "t: no".into(), cx()).unwrap();
        let node = node_of(&ud).unwrap();
        assert_eq!(node.tag(), Tag::Unsupported);
        let e = parse_node(&lua, &node).unwrap_err().to_string();
        assert!(e.contains("t: no"), "{e}");
        assert!(node.to_value().is_err());
    }

    #[test]
    fn parse_uses_the_options_and_the_place_of_the_value() {
        let lua = lua();
        let big = Value::BigInt {
            spelling: "0x10000000000000000".into(),
            value: None,
        };
        let v = obj(vec![("n", Value::Array(vec![big]))]);
        let cx_err = Rc::new(Cx {
            origin: Fmt::Toml,
            who: "toml.edit".into(),
            conv: Conv::default(),
        });
        let root = node_of(&make(&lua, v.clone(), cx_err, "t").unwrap()).unwrap();
        let e = parse_node(&lua, &root.child(0).unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("toml.edit: integer 0x10000000000000000 at `t.n[1]`"),
            "{e}"
        );
        let cx_str = Rc::new(Cx {
            origin: Fmt::Toml,
            who: "x".into(),
            conv: Conv {
                big: crate::scripting::bignum::Big::Str,
                ..Default::default()
            },
        });
        let root = node_of(&make(&lua, v, cx_str, "").unwrap()).unwrap();
        let t = parse_node(&lua, &root).unwrap();
        let LuaValue::Table(t) = t else { panic!() };
        let n: mlua::Table = t.get("n").unwrap();
        assert_eq!(n.get::<String>(1).unwrap(), "0x10000000000000000");
    }
}
