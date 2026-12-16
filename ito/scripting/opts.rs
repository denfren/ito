use std::collections::HashMap;

use mlua::Value as LuaValue;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Bool,

    Int(i64),

    Enum(&'static [&'static str]),

    EnumOrFalse(&'static [&'static str]),

    StrMap,
}

impl Kind {
    fn describe(self) -> String {
        match self {
            Kind::Bool => "boolean".into(),
            Kind::Int(min) => format!("integer >= {min}"),
            Kind::Enum(names) => names
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(" | "),
            Kind::EnumOrFalse(names) => names
                .iter()
                .map(|n| format!("\"{n}\""))
                .chain(["false".to_string()])
                .collect::<Vec<_>>()
                .join(" | "),
            Kind::StrMap => "table of strings".into(),
        }
    }
}

pub(crate) type Spec = (&'static str, Kind);

pub(crate) const PRETTY: Spec = ("pretty", Kind::Bool);
pub(crate) const INDENT: Spec = ("indent", Kind::Int(0));
pub(crate) const NEWLINE: Spec = ("newline", Kind::Enum(&["lf", "crlf"]));
pub(crate) const MAX_DEPTH: Spec = ("max_depth", Kind::Int(1));

pub(crate) fn newline(o: &Opts) -> Option<itocore::Newline> {
    match o.str("newline") {
        Some("lf") => Some(itocore::Newline::Lf),
        Some("crlf") => Some(itocore::Newline::CrLf),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum Val {
    Bool(bool),
    Int(i64),
    Str(String),
    Map(HashMap<String, String>),
}

#[derive(Debug, Default)]
pub(crate) struct Opts(Vec<(String, Val)>);

impl Opts {
    pub(crate) fn read(who: &str, opts: Option<LuaValue>, spec: &[Spec]) -> mlua::Result<Opts> {
        let expected = || {
            spec.iter()
                .map(|(n, kind)| format!("`{n}`: {}", kind.describe()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let table = match opts {
            None | Some(LuaValue::Nil) => return Ok(Opts::default()),
            Some(LuaValue::Table(t)) => t,
            Some(other) => {
                return Err(mlua::Error::runtime(format!(
                    "{who}: options must be a table, got {} (expected {})",
                    type_name(&other),
                    expected()
                )));
            }
        };
        let mut out = Vec::new();
        for pair in table.pairs::<LuaValue, LuaValue>() {
            let (k, v) = pair?;
            let LuaValue::String(k) = &k else {
                return Err(mlua::Error::runtime(format!(
                    "{who}: bad option key of type {} (option names are strings; expected {})",
                    type_name(&k),
                    expected()
                )));
            };
            let name = k.to_string_lossy();
            let bad = || {
                mlua::Error::runtime(format!(
                    "{who}: bad option `{name}` (expected {})",
                    expected()
                ))
            };
            let Some((_, kind)) = spec.iter().find(|(n, _)| *n == name) else {
                return Err(bad());
            };
            let val = match (kind, &v) {
                (Kind::Bool, LuaValue::Boolean(b)) => Val::Bool(*b),
                (Kind::Int(min), v) => match int_of(v) {
                    Some(n) if n >= *min => Val::Int(n),
                    _ => return Err(bad()),
                },
                (Kind::Enum(names), LuaValue::String(s))
                    if names.contains(&s.to_string_lossy().as_str()) =>
                {
                    Val::Str(s.to_string_lossy())
                }
                (Kind::EnumOrFalse(_), LuaValue::Boolean(false)) => Val::Bool(false),
                (Kind::EnumOrFalse(names), LuaValue::String(s))
                    if names.contains(&s.to_string_lossy().as_str()) =>
                {
                    Val::Str(s.to_string_lossy())
                }
                (Kind::StrMap, LuaValue::Table(m)) => {
                    let mut map = HashMap::new();
                    for p in m.pairs::<LuaValue, LuaValue>() {
                        match p? {
                            (LuaValue::String(k), LuaValue::String(v)) => {
                                map.insert(k.to_string_lossy(), v.to_string_lossy());
                            }
                            _ => return Err(bad()),
                        }
                    }
                    Val::Map(map)
                }
                _ => return Err(bad()),
            };
            out.push((name.to_string(), val));
        }
        Ok(Opts(out))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn find(&self, name: &str) -> Option<&Val> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    pub(crate) fn bool(&self, name: &str) -> Option<bool> {
        match self.find(name) {
            Some(Val::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn int(&self, name: &str) -> Option<usize> {
        match self.find(name) {
            Some(Val::Int(i)) => Some(*i as usize),
            _ => None,
        }
    }

    pub(crate) fn str(&self, name: &str) -> Option<&str> {
        match self.find(name) {
            Some(Val::Str(s)) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn str_map(&self, name: &str) -> Option<&HashMap<String, String>> {
        match self.find(name) {
            Some(Val::Map(m)) => Some(m),
            _ => None,
        }
    }

    pub(crate) fn pretty_indent(&self, default: usize) -> Option<usize> {
        let pretty = self.bool("pretty").unwrap_or(false) || self.int("indent").is_some();
        pretty.then(|| self.int("indent").unwrap_or(default))
    }
}

pub(crate) fn type_name(v: &LuaValue) -> &'static str {
    match v {
        LuaValue::Integer(_) | LuaValue::Number(_) => "number",
        other => other.type_name(),
    }
}

pub(crate) fn int_of(v: &LuaValue) -> Option<i64> {
    match v {
        LuaValue::Integer(i) => Some(*i),
        LuaValue::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => Some(*n as i64),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    const SPEC: &[Spec] = &[PRETTY, INDENT, ("mode", Kind::Enum(&["a", "b"]))];

    fn read(src: &str) -> Result<Opts, String> {
        let lua = Lua::new();
        let v: LuaValue = lua.load(src).eval().unwrap();
        Opts::read("f.g", Some(v), SPEC).map_err(|e| {
            e.to_string()
                .trim_start_matches("runtime error: ")
                .to_string()
        })
    }

    #[test]
    fn reads_typed_values() {
        let o = read("return {pretty = true, indent = 4.0, mode = 'b'}").unwrap();
        assert_eq!(o.bool("pretty"), Some(true));
        assert_eq!(o.int("indent"), Some(4));
        assert_eq!(o.str("mode"), Some("b"));
        assert_eq!(o.bool("nope"), None);
        assert_eq!(o.pretty_indent(2), Some(4));
        assert_eq!(
            read("return {pretty = true}").unwrap().pretty_indent(2),
            Some(2)
        );
        assert_eq!(read("return {}").unwrap().pretty_indent(2), None);
    }

    #[test]
    fn bad_keys_and_values_are_one_error() {
        let want = "`pretty`: boolean, `indent`: integer >= 0, `mode`: \"a\" | \"b\"";
        for src in [
            "return {x = 1}",
            "return {pretty = 1}",
            "return {indent = -1}",
            "return {indent = 1.5}",
            "return {mode = 'c'}",
        ] {
            let e = read(src).unwrap_err();
            assert!(e.starts_with("f.g: bad option `"), "{e}");
            assert!(e.ends_with(&format!("(expected {want})")), "{e}");
        }
        assert!(
            read("return {1}")
                .unwrap_err()
                .starts_with("f.g: bad option key of type number")
        );
        assert!(
            read("return 4")
                .unwrap_err()
                .starts_with("f.g: options must be a table, got number")
        );
    }
}
