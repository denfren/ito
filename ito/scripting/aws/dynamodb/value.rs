use crate::scripting::args::{LuaExt, Methods};
use std::collections::HashMap;

use aws_sdk_dynamodb::primitives::Blob;
use aws_sdk_dynamodb::types::AttributeValue;
use mlua::{
    AnyUserData, Lua, LuaSerdeExt, MetaMethod, Result as LuaResult, Table, UserData,
    UserDataMethods, Value,
};

use crate::scripting::aws::err_in;

const MAX_DEPTH: usize = 64;

pub(crate) struct Binary(pub Vec<u8>);

impl UserData for Binary {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.binary");
        methods.add_method("bytes", |lua, this, ()| lua.create_string(&this.0));
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("dynamodb.binary({} bytes)", this.0.len()))
        });
        methods.add_meta_method(MetaMethod::Len, |_, this, ()| Ok(this.0.len()));
        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<Binary>().is_ok_and(|o| o.0 == this.0))
        });
    }
}

pub(crate) enum SetItems {
    Str(Vec<String>),
    Num(Vec<f64>),
    Bin(Vec<Vec<u8>>),
}

pub(crate) struct Set(pub SetItems);

impl Set {
    fn kind(&self) -> &'static str {
        match self.0 {
            SetItems::Str(_) => "S",
            SetItems::Num(_) => "N",
            SetItems::Bin(_) => "B",
        }
    }

    fn len(&self) -> usize {
        match &self.0 {
            SetItems::Str(v) => v.len(),
            SetItems::Num(v) => v.len(),
            SetItems::Bin(v) => v.len(),
        }
    }
}

impl UserData for Set {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.set");
        methods.add_method("items", |lua, this, ()| {
            let t = lua.create_table()?;
            match &this.0 {
                SetItems::Str(v) => v.iter().try_for_each(|s| t.raw_push(s.as_str()))?,
                SetItems::Num(v) => v.iter().try_for_each(|n| t.raw_push(*n))?,
                SetItems::Bin(v) => {
                    for b in v {
                        t.raw_push(lua.create_userdata(Binary(b.clone()))?)?;
                    }
                }
            }
            t.set_metatable(Some(lua.array_metatable()))?;
            Ok(t)
        });

        methods.add_method("kind", |_, this, ()| Ok(this.kind()));
        methods.add_meta_method(MetaMethod::Len, |_, this, ()| Ok(this.len()));
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("dynamodb.set({} x {})", this.len(), this.kind()))
        });
    }
}

pub(crate) fn register(lua: &Lua, exports: &Table) -> LuaResult<()> {
    exports.raw_set(
        "binary",
        lua.function("dynamodb.binary", |lua, v: Value| {
            let bytes = match &v {
                Value::String(s) => s.as_bytes().to_vec(),
                other => {
                    return Err(err_in(
                        "dynamodb.binary",
                        format!("expected a string, got {}", other.type_name()),
                    ));
                }
            };
            lua.create_userdata(Binary(bytes))
        })?,
    )?;
    exports.raw_set(
        "set",
        lua.function("dynamodb.set", |lua, v: Value| make_set(lua, &v))?,
    )?;
    Ok(())
}

fn make_set(lua: &Lua, v: &Value) -> LuaResult<AnyUserData> {
    const CTX: &str = "dynamodb.set";
    let Value::Table(t) = v else {
        return Err(err_in(
            CTX,
            format!("expected an array, got {}", v.type_name()),
        ));
    };
    let members: Vec<Value> = t.sequence_values::<Value>().collect::<LuaResult<_>>()?;
    if members.is_empty() {
        return Err(err_in(CTX, "a set needs at least one member"));
    }
    let items = match &members[0] {
        Value::String(_) => {
            let mut out: Vec<String> = Vec::new();
            for (i, m) in members.iter().enumerate() {
                let Value::String(s) = m else {
                    return Err(mixed(i, "string", m));
                };
                let s = s
                    .to_str()
                    .map_err(|_| err_in(CTX, format!("member {}: not valid UTF-8", i + 1)))?
                    .to_string();
                if s.is_empty() {
                    return Err(err_in(
                        CTX,
                        format!("member {}: DynamoDB sets cannot hold empty strings", i + 1),
                    ));
                }
                if out.contains(&s) {
                    return Err(err_in(CTX, format!("duplicate member '{s}'")));
                }
                out.push(s);
            }
            SetItems::Str(out)
        }
        Value::Integer(_) | Value::Number(_) => {
            let mut out: Vec<f64> = Vec::new();
            for (i, m) in members.iter().enumerate() {
                let n = match m {
                    Value::Integer(n) => *n as f64,
                    Value::Number(n) => *n,
                    other => return Err(mixed(i, "number", other)),
                };
                format_number(n).map_err(|e| err_in(CTX, format!("member {}: {e}", i + 1)))?;
                if out.contains(&n) {
                    return Err(err_in(CTX, format!("duplicate member {n}")));
                }
                out.push(n);
            }
            SetItems::Num(out)
        }
        Value::UserData(_) => {
            let mut out: Vec<Vec<u8>> = Vec::new();
            for (i, m) in members.iter().enumerate() {
                let bytes = match m {
                    Value::UserData(ud) => match ud.borrow::<Binary>() {
                        Ok(b) => b.0.clone(),
                        Err(_) => return Err(mixed(i, "dynamodb.binary", m)),
                    },
                    other => return Err(mixed(i, "dynamodb.binary", other)),
                };
                if out.contains(&bytes) {
                    return Err(err_in(CTX, format!("member {}: duplicate value", i + 1)));
                }
                out.push(bytes);
            }
            SetItems::Bin(out)
        }
        other => {
            return Err(err_in(
                CTX,
                format!(
                    "members must be strings, numbers or dynamodb.binary values, got {}",
                    other.type_name()
                ),
            ));
        }
    };
    lua.create_userdata(Set(items))
}

fn mixed(i: usize, want: &str, got: &Value) -> mlua::Error {
    err_in(
        "dynamodb.set",
        format!(
            "member {}: a set holds one kind of member; expected {want}, got {}",
            i + 1,
            got.type_name()
        ),
    )
}

fn attr_err(path: &str, msg: impl std::fmt::Display) -> mlua::Error {
    if path.is_empty() {
        err_in("dynamodb", msg)
    } else {
        err_in("dynamodb", format!("{path}: {msg}"))
    }
}

fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn index(path: &str, i: usize) -> String {
    format!("{path}[{i}]")
}

pub(crate) fn format_number(n: f64) -> Result<String, String> {
    if !n.is_finite() {
        return Err(format!("{n} cannot be stored as a DynamoDB number"));
    }
    if n == 0.0 {
        return Ok("0".to_string());
    }
    if n.abs() >= 1e21 || n.abs() < 1e-7 {
        return Ok(format!("{n:e}"));
    }
    Ok(format!("{n}"))
}

fn canonical(s: &str) -> Option<(bool, String, i64)> {
    let s = s.trim();
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (mant, exp) = match rest.find(['e', 'E']) {
        Some(i) => (&rest[..i], rest[i + 1..].parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits = format!("{int}{frac}");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut exp = exp.checked_sub(frac.len() as i64)?;
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some((false, String::new(), 0));
    }
    let stripped = trimmed.trim_end_matches('0');
    exp = exp.checked_add((trimmed.len() - stripped.len()) as i64)?;
    Some((neg, stripped.to_string(), exp))
}

fn read_number(text: &str) -> Result<f64, String> {
    let f: f64 = text
        .trim()
        .parse()
        .map_err(|_| format!("'{text}' is not a number"))?;
    let exact = f.is_finite() && canonical(text) == canonical(&format!("{f:e}"));
    if exact {
        Ok(f)
    } else {
        Err(format!(
            "number {text} does not fit a Luau number exactly (a double holds about 15–17 \
             significant digits); reading it would lose precision"
        ))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum BigNumbers {
    #[default]
    Error,

    String,

    Float,
}

impl BigNumbers {
    pub(crate) fn parse(ctx: &str, mode: &str) -> LuaResult<Self> {
        match mode {
            "error" => Ok(Self::Error),
            "string" => Ok(Self::String),
            "float" => Ok(Self::Float),
            other => Err(err_in(
                ctx,
                format!("'{other}' is not valid (one of error, string, float)"),
            )),
        }
    }
}

thread_local! {
    static BIG_NUMBERS: std::cell::Cell<BigNumbers> = const { std::cell::Cell::new(BigNumbers::Error) };
}

pub(crate) fn with_big_numbers<R>(mode: BigNumbers, f: impl FnOnce() -> R) -> R {
    struct Restore(BigNumbers);
    impl Drop for Restore {
        fn drop(&mut self) {
            BIG_NUMBERS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(BIG_NUMBERS.with(|c| c.replace(mode)));
    f()
}

fn number_value(lua: &Lua, text: &str, path: &str) -> LuaResult<Value> {
    match read_number(text) {
        Ok(f) => Ok(Value::Number(f)),
        Err(e) => match BIG_NUMBERS.with(|c| c.get()) {
            BigNumbers::Error => Err(attr_err(path, e)),
            BigNumbers::String => Ok(Value::String(lua.create_string(text.trim())?)),
            BigNumbers::Float => text
                .trim()
                .parse::<f64>()
                .map(Value::Number)
                .map_err(|_| attr_err(path, e)),
        },
    }
}

pub(crate) fn to_attr(lua: &Lua, v: &Value, path: &str) -> LuaResult<AttributeValue> {
    to_attr_at(lua, v, path, 0)
}

fn to_attr_at(lua: &Lua, v: &Value, path: &str, depth: usize) -> LuaResult<AttributeValue> {
    if depth > MAX_DEPTH {
        return Err(attr_err(
            path,
            "nested too deeply (does the table contain itself?)",
        ));
    }
    Ok(match v {
        Value::String(s) => AttributeValue::S(
            s.to_str()
                .map_err(|_| {
                    attr_err(
                        path,
                        "string is not valid UTF-8 (wrap raw bytes in dynamodb.binary)",
                    )
                })?
                .to_string(),
        ),
        Value::Integer(n) => AttributeValue::N(n.to_string()),
        Value::Number(n) => AttributeValue::N(format_number(*n).map_err(|e| attr_err(path, e))?),
        Value::Boolean(b) => AttributeValue::Bool(*b),
        Value::LightUserData(_) if *v == lua.null() => AttributeValue::Null(true),
        Value::UserData(ud) => {
            if let Ok(b) = ud.borrow::<Binary>() {
                AttributeValue::B(Blob::new(b.0.clone()))
            } else if let Ok(s) = ud.borrow::<Set>() {
                match &s.0 {
                    SetItems::Str(v) => AttributeValue::Ss(v.clone()),
                    SetItems::Num(v) => AttributeValue::Ns(
                        v.iter()
                            .map(|n| format_number(*n).map_err(|e| attr_err(path, e)))
                            .collect::<LuaResult<_>>()?,
                    ),
                    SetItems::Bin(v) => {
                        AttributeValue::Bs(v.iter().cloned().map(Blob::new).collect())
                    }
                }
            } else {
                return Err(attr_err(path, "unsupported userdata"));
            }
        }
        Value::Table(t) => match shape(lua, t, path)? {
            Shape::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(to_attr_at(lua, item, &index(path, i + 1), depth + 1)?);
                }
                AttributeValue::L(out)
            }
            Shape::Map(entries) => {
                let mut out = HashMap::with_capacity(entries.len());
                for (k, val) in entries {
                    let p = child(path, &k);
                    out.insert(k, to_attr_at(lua, &val, &p, depth + 1)?);
                }
                AttributeValue::M(out)
            }
        },
        Value::Nil => {
            return Err(attr_err(
                path,
                "nil cannot be stored (use null for an explicit NULL)",
            ));
        }
        other => {
            return Err(attr_err(
                path,
                format!("{} cannot be stored in DynamoDB", other.type_name()),
            ));
        }
    })
}

enum Shape {
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

fn shape(lua: &Lua, t: &Table, path: &str) -> LuaResult<Shape> {
    let marked = t.metatable().is_some_and(|m| m == lua.array_metatable());
    let mut pairs: Vec<(Value, Value)> = Vec::new();
    for p in t.pairs::<Value, Value>() {
        pairs.push(p?);
    }
    let n = pairs.len();
    let sequence = t.raw_len() == n;
    if marked || (n > 0 && sequence) {
        if !sequence {
            return Err(attr_err(
                path,
                "an array must be a plain sequence (keys 1..n, no gaps or extra keys)",
            ));
        }
        return Ok(Shape::List(
            t.sequence_values::<Value>().collect::<LuaResult<_>>()?,
        ));
    }
    let mut entries = Vec::with_capacity(n);
    for (k, val) in pairs {
        match k {
            Value::String(s) => {
                let key = s
                    .to_str()
                    .map_err(|_| attr_err(path, "attribute name is not valid UTF-8"))?
                    .to_string();
                if key.is_empty() {
                    return Err(attr_err(path, "attribute names must not be empty"));
                }
                entries.push((key, val));
            }
            other => {
                return Err(attr_err(
                    path,
                    format!(
                        "a map needs string keys, found a {} key (mixed or sparse arrays \
                         cannot be stored)",
                        other.type_name()
                    ),
                ));
            }
        }
    }
    Ok(Shape::Map(entries))
}

pub(crate) fn from_attr(lua: &Lua, a: &AttributeValue, path: &str) -> LuaResult<Value> {
    Ok(match a {
        AttributeValue::S(s) => Value::String(lua.create_string(s)?),
        AttributeValue::N(n) => number_value(lua, n, path)?,
        AttributeValue::B(b) => Value::UserData(lua.create_userdata(Binary(b.as_ref().to_vec()))?),
        AttributeValue::Bool(b) => Value::Boolean(*b),
        AttributeValue::Null(_) => lua.null(),
        AttributeValue::L(items) => {
            let t = lua.create_table()?;
            for (i, item) in items.iter().enumerate() {
                t.raw_push(from_attr(lua, item, &index(path, i + 1))?)?;
            }
            t.set_metatable(Some(lua.array_metatable()))?;
            Value::Table(t)
        }
        AttributeValue::M(map) => Value::Table(map_to_table(lua, map, path)?),
        AttributeValue::Ss(v) => {
            Value::UserData(lua.create_userdata(Set(SetItems::Str(v.clone())))?)
        }
        AttributeValue::Ns(v) => {
            let nums = v
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let at = index(path, i + 1);
                    if BIG_NUMBERS.with(|c| c.get()) == BigNumbers::Float
                        && let Ok(f) = n.trim().parse::<f64>()
                        && f.is_finite()
                    {
                        return Ok(f);
                    }
                    read_number(n).map_err(|e| attr_err(&at, e))
                })
                .collect::<LuaResult<Vec<_>>>()?;
            Value::UserData(lua.create_userdata(Set(SetItems::Num(nums)))?)
        }
        AttributeValue::Bs(v) => Value::UserData(lua.create_userdata(Set(SetItems::Bin(
            v.iter().map(|b| b.as_ref().to_vec()).collect(),
        )))?),
        other => {
            return Err(attr_err(
                path,
                format!("unsupported attribute type {other:?}"),
            ));
        }
    })
}

fn map_to_table(lua: &Lua, map: &HashMap<String, AttributeValue>, path: &str) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for (k, v) in map {
        t.raw_set(k.as_str(), from_attr(lua, v, &child(path, k))?)?;
    }
    Ok(t)
}

pub(crate) fn item_to_map(lua: &Lua, item: &Value) -> LuaResult<HashMap<String, AttributeValue>> {
    match to_attr(lua, item, "")? {
        AttributeValue::M(m) => Ok(m),
        _ => Err(err_in(
            "dynamodb",
            format!(
                "an item must be a table of attributes, got {}",
                item.type_name()
            ),
        )),
    }
}

pub(crate) fn item_from_map(lua: &Lua, map: &HashMap<String, AttributeValue>) -> LuaResult<Table> {
    map_to_table(lua, map, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> Lua {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        register(&lua, &t).unwrap();
        lua.globals().set("dynamodb", t).unwrap();
        lua.globals()
            .set(
                "array",
                lua.function("array", |lua, t: Option<Table>| {
                    let t = t.unwrap_or(lua.create_table()?);
                    t.set_metatable(Some(lua.array_metatable()))?;
                    Ok(t)
                })
                .unwrap(),
            )
            .unwrap();
        lua.globals().set("null", lua.null()).unwrap();
        lua
    }

    fn attr(lua: &Lua, src: &str) -> AttributeValue {
        let v: Value = lua.load(src).eval().unwrap();
        to_attr(lua, &v, "").unwrap()
    }

    fn attr_error(lua: &Lua, src: &str) -> String {
        let v: Value = lua.load(src).eval().unwrap();
        to_attr(lua, &v, "").unwrap_err().to_string()
    }

    #[test]
    fn scalars_map_to_their_types() {
        let l = lua();
        assert_eq!(attr(&l, "return 'hi'"), AttributeValue::S("hi".into()));
        assert_eq!(attr(&l, "return true"), AttributeValue::Bool(true));
        assert_eq!(attr(&l, "return null"), AttributeValue::Null(true));
        assert_eq!(attr(&l, "return ''"), AttributeValue::S(String::new()));
    }

    #[test]
    fn numbers_are_written_without_a_spurious_fraction() {
        let l = lua();
        assert_eq!(attr(&l, "return 5"), AttributeValue::N("5".into()));
        assert_eq!(attr(&l, "return 5.0"), AttributeValue::N("5".into()));
        assert_eq!(attr(&l, "return -3"), AttributeValue::N("-3".into()));
        assert_eq!(attr(&l, "return 0.5"), AttributeValue::N("0.5".into()));
        assert_eq!(attr(&l, "return 0"), AttributeValue::N("0".into()));
        assert_eq!(attr(&l, "return -0.0"), AttributeValue::N("0".into()));
        assert_eq!(attr(&l, "return 1e300"), AttributeValue::N("1e300".into()));
        assert_eq!(attr(&l, "return 1e-9"), AttributeValue::N("1e-9".into()));
    }

    #[test]
    fn non_finite_numbers_raise() {
        let l = lua();
        for src in ["return 0/0", "return math.huge", "return -math.huge"] {
            let e = attr_error(&l, src);
            assert!(
                e.contains("dynamodb:") && e.contains("cannot be stored"),
                "{e}"
            );
        }
    }

    #[test]
    fn tables_are_lists_or_maps() {
        let l = lua();
        assert_eq!(
            attr(&l, "return {1, 'a'}"),
            AttributeValue::L(vec![
                AttributeValue::N("1".into()),
                AttributeValue::S("a".into())
            ])
        );
        assert_eq!(attr(&l, "return {}"), AttributeValue::M(HashMap::new()));
        assert_eq!(attr(&l, "return array()"), AttributeValue::L(vec![]));
        assert_eq!(attr(&l, "return array{}"), AttributeValue::L(vec![]));
        match attr(&l, "return {a = 1, b = {c = true}}") {
            AttributeValue::M(m) => {
                assert_eq!(m["a"], AttributeValue::N("1".into()));
                assert!(matches!(m["b"], AttributeValue::M(_)));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn mixed_and_sparse_tables_raise_with_the_path() {
        let l = lua();
        let e = attr_error(&l, "return {a = {1, 2, x = 3}}");
        assert!(e.contains("dynamodb: a:"), "{e}");
        let e = attr_error(&l, "return {a = {[1] = 'x', [3] = 'y'}}");
        assert!(e.contains("dynamodb: a:"), "{e}");
        let e = attr_error(&l, "return array{1, 2, x = 3}");
        assert!(e.contains("plain sequence"), "{e}");
    }

    #[test]
    fn unsupported_values_raise_with_the_path() {
        let l = lua();
        let e = attr_error(&l, "return {a = {b = {function() end}}}");
        assert!(e.contains("a.b[1]"), "{e}");
        assert!(e.contains("function"), "{e}");
        let e = attr_error(&l, "return {a = {1, print}}");
        assert!(e.contains("a[2]"), "{e}");
    }

    #[test]
    fn invalid_utf8_strings_and_empty_names_raise() {
        let l = lua();
        let e = attr_error(&l, r"return {k = '\255'}");
        assert!(e.contains("k:") && e.contains("dynamodb.binary"), "{e}");
        let e = attr_error(&l, "return {[''] = 1}");
        assert!(e.contains("must not be empty"), "{e}");
    }

    #[test]
    fn a_self_referencing_table_raises_instead_of_looping() {
        let l = lua();
        let e = attr_error(&l, "local t = {} t.self = t return t");
        assert!(e.contains("nested too deeply"), "{e}");
    }

    #[test]
    fn item_must_be_a_table() {
        let l = lua();
        let v: Value = l.load("return array{1}").eval().unwrap();
        assert!(
            item_to_map(&l, &v)
                .unwrap_err()
                .to_string()
                .contains("item")
        );
        let v: Value = l.load("return 'x'").eval().unwrap();
        assert!(item_to_map(&l, &v).is_err());
    }

    #[test]
    fn sets_and_binary_write_their_native_types() {
        let l = lua();
        assert_eq!(
            attr(&l, "return dynamodb.set{'a', 'b'}"),
            AttributeValue::Ss(vec!["a".into(), "b".into()])
        );
        assert_eq!(
            attr(&l, "return dynamodb.set{1, 2.5}"),
            AttributeValue::Ns(vec!["1".into(), "2.5".into()])
        );
        assert_eq!(
            attr(&l, "return dynamodb.set{dynamodb.binary('x')}"),
            AttributeValue::Bs(vec![Blob::new(b"x".to_vec())])
        );
        assert_eq!(
            attr(&l, r"return dynamodb.binary('\0\255')"),
            AttributeValue::B(Blob::new(vec![0u8, 255]))
        );
    }

    #[test]
    fn bad_sets_raise() {
        let l = lua();
        for (src, want) in [
            ("dynamodb.set{}", "at least one"),
            ("dynamodb.set{'a', 1}", "one kind"),
            ("dynamodb.set{1, 'a'}", "one kind"),
            ("dynamodb.set{'a', 'a'}", "duplicate"),
            ("dynamodb.set{1, 1}", "duplicate"),
            ("dynamodb.set{''}", "empty strings"),
            ("dynamodb.set{true}", "members must be"),
            ("dynamodb.set('a')", "expected an array"),
            ("dynamodb.binary(1)", "expected a string"),
        ] {
            let e = l.load(src).exec().unwrap_err().to_string();
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn reads_scalars_and_containers() {
        let l = lua();
        let item = HashMap::from([
            ("s".to_string(), AttributeValue::S("x".into())),
            ("n".to_string(), AttributeValue::N("42".into())),
            ("f".to_string(), AttributeValue::N("1.5".into())),
            ("b".to_string(), AttributeValue::Bool(false)),
            ("z".to_string(), AttributeValue::Null(true)),
            ("m".to_string(), AttributeValue::M(HashMap::new())),
            ("l".to_string(), AttributeValue::L(vec![])),
            (
                "bin".to_string(),
                AttributeValue::B(Blob::new(b"raw".to_vec())),
            ),
        ]);
        let t = item_from_map(&l, &item).unwrap();
        l.globals().set("item", t).unwrap();
        l.load(
            r#"
            assert(item.s == "x")
            assert(item.n == 42 and item.f == 1.5)
            assert(item.b == false)
            assert(item.z == null)
            assert(next(item.m) == nil and getmetatable(item.m) == nil)
            assert(next(item.l) == nil and getmetatable(item.l) ~= nil)
            assert(item.bin:bytes() == "raw")
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn round_trip_preserves_the_value() {
        let l = lua();
        let src = r#"return {
            s = "x", n = 7, f = 0.25, neg = -1e-3, big = 9007199254740992,
            b = true, z = null, e = {}, el = array{},
            list = {1, "two", {three = 3}},
            ss = dynamodb.set{"a", "b"}, ns = dynamodb.set{1, 2.5},
            bs = dynamodb.set{dynamodb.binary("q")},
            bin = dynamodb.binary("\0\1"),
        }"#;
        let v: Value = l.load(src).eval().unwrap();
        let map = item_to_map(&l, &v).unwrap();
        let back = item_from_map(&l, &map).unwrap();
        let again = item_to_map(&l, &Value::Table(back.clone())).unwrap();
        assert_eq!(map.len(), again.len());
        for (k, a) in &map {
            if !matches!(
                a,
                AttributeValue::Ss(_) | AttributeValue::Ns(_) | AttributeValue::Bs(_)
            ) {
                assert_eq!(a, &again[k], "{k}");
            }
        }
        l.globals().set("back", back).unwrap();
        l.load(
            r#"
            assert(back.list[3].three == 3 and #back.list == 3)
            assert(back.ss:kind() == "S" and #back.ss == 2)
            assert(back.ns:kind() == "N" and back.ns:items()[2] == 2.5)
            assert(back.bs:kind() == "B")
            assert(back.bin == dynamodb.binary("\0\1"))
            assert(back.big == 9007199254740992)
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn numbers_that_round_trip_are_read() {
        for ok in [
            "0",
            "-0",
            "1",
            "100",
            "1E2",
            "1e2",
            "0.1",
            "-0.5",
            "0.10",
            "1.50",
            "3.14159",
            "9007199254740992",
            "1e300",
            "123456789012345",
            "+7",
        ] {
            assert!(read_number(ok).is_ok(), "{ok}");
        }
        assert_eq!(read_number("1E2").unwrap(), 100.0);
        assert_eq!(read_number("0.10").unwrap(), 0.1);
    }

    #[test]
    fn numbers_that_do_not_fit_a_double_raise() {
        for bad in [
            "9007199254740993",
            "12345678901234567890",
            "99999999999999999999999999999999999999",
            "0.1000000000000000055511151231257827",
            "1e400",
            "abc",
        ] {
            assert!(read_number(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_big_number_read_names_the_attribute_path() {
        let l = lua();
        let item = HashMap::from([(
            "a".to_string(),
            AttributeValue::M(HashMap::from([(
                "b".to_string(),
                AttributeValue::L(vec![
                    AttributeValue::N("1".into()),
                    AttributeValue::N("9007199254740993".into()),
                ]),
            )])),
        )]);
        let e = item_from_map(&l, &item).unwrap_err().to_string();
        assert!(e.contains("dynamodb: a.b[2]:"), "{e}");
        assert!(e.contains("9007199254740993"), "{e}");
        assert!(e.contains("exactly"), "{e}");

        let top = HashMap::from([(
            "n".to_string(),
            AttributeValue::N("0.1000000000000000055511151231257827".into()),
        )]);
        let e = item_from_map(&l, &top).unwrap_err().to_string();
        assert!(e.contains("dynamodb: n:"), "{e}");
    }

    #[test]
    fn a_big_number_in_a_number_set_raises_too() {
        let l = lua();
        let item = HashMap::from([(
            "s".to_string(),
            AttributeValue::Ns(vec!["1".into(), "9007199254740993".into()]),
        )]);
        let e = item_from_map(&l, &item).unwrap_err().to_string();
        assert!(e.contains("dynamodb: s[2]:"), "{e}");
    }

    #[test]
    fn format_number_text() {
        assert_eq!(format_number(5.0).unwrap(), "5");
        assert_eq!(format_number(1e21).unwrap(), "1e21");
        assert_eq!(format_number(123456.789).unwrap(), "123456.789");
        assert!(format_number(f64::NAN).is_err());
    }

    #[test]
    fn big_numbers_modes_choose_the_fallback() {
        let lua = Lua::new();
        let big = AttributeValue::N("12345678901234567890".into());
        assert!(from_attr(&lua, &big, "n").is_err());
        let v = with_big_numbers(BigNumbers::String, || from_attr(&lua, &big, "n")).unwrap();
        assert_eq!(
            v.as_string().unwrap().to_str().unwrap(),
            "12345678901234567890"
        );
        let v = with_big_numbers(BigNumbers::Float, || from_attr(&lua, &big, "n")).unwrap();
        assert!(matches!(v, Value::Number(f) if f > 1.2e19));

        let v = with_big_numbers(BigNumbers::String, || {
            from_attr(&lua, &AttributeValue::N("5".into()), "n")
        })
        .unwrap();
        assert!(matches!(v, Value::Number(f) if f == 5.0));
        assert!(from_attr(&lua, &big, "n").is_err());
        assert!(BigNumbers::parse("f", "bogus").is_err());
    }
}
