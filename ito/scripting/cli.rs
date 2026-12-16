use crate::scripting::args::{LuaExt, Methods};
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use mlua::{IntoLua, Lua, MetaMethod, UserData, UserDataMethods};

#[derive(Debug, Clone, Copy)]
pub struct CliExit {
    pub code: i32,
}

impl fmt::Display for CliExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cli.parse exited with {}", self.code)
    }
}

impl std::error::Error for CliExit {}

pub fn exit_code(e: &mlua::Error) -> Option<i32> {
    match e {
        mlua::Error::ExternalError(err) => err.downcast_ref::<CliExit>().map(|x| x.code),
        mlua::Error::CallbackError { cause, .. } => exit_code(cause),
        mlua::Error::WithContext { cause, .. } => exit_code(cause),
        _ => None,
    }
}

pub(crate) fn exit_error(code: i32) -> mlua::Error {
    mlua::Error::external(CliExit { code })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arity {
    Flag,

    Required,

    Optional,

    Many,
}

#[derive(Debug, Clone)]
struct OptSpec {
    short: Option<char>,
    long: Option<String>,
    arity: Arity,
    description: Option<String>,

    details: Option<String>,

    help: Help,

    extra: Extra,
}

#[derive(Debug, Clone, Default)]
struct Extra {
    default: Option<String>,

    required: bool,

    choices: Vec<String>,

    value_name: Option<String>,
}

impl Extra {
    fn notes(&self) -> String {
        let mut s = String::new();
        if self.required {
            s.push_str(" [required]");
        }
        if !self.choices.is_empty() {
            s.push_str(&format!(" [choices: {}]", self.choices.join(", ")));
        }
        if let Some(d) = &self.default {
            s.push_str(&format!(" [default: {d}]"));
        }
        s
    }

    fn check(&self, name: &str, value: &str) -> Result<(), String> {
        if self.choices.is_empty() || self.choices.iter().any(|c| c == value) {
            return Ok(());
        }
        Err(format!(
            "invalid value {value:?} for {name} (choices: {})",
            self.choices.join(", ")
        ))
    }
}

fn with_notes(description: Option<&str>, extra: &Extra) -> Option<String> {
    let notes = extra.notes();
    match (description, notes.is_empty()) {
        (None, true) => None,
        (Some(d), true) => Some(d.to_string()),
        (Some(d), false) => Some(format!("{d}{notes}")),
        (None, false) => Some(notes.trim_start().to_string()),
    }
}

fn read_extras(
    value: Option<mlua::Value>,
    what: &str,
    positional: bool,
) -> mlua::Result<(Option<String>, Extra)> {
    let err = |m: String| mlua::Error::runtime(format!("{what}: {m}"));
    let table = match value {
        None | Some(mlua::Value::Nil) => return Ok((None, Extra::default())),
        Some(mlua::Value::String(s)) => {
            return Ok((Some(s.to_str()?.to_string()), Extra::default()));
        }
        Some(mlua::Value::Table(t)) => t,
        Some(other) => {
            return Err(err(format!(
                "expected a details string or an options table, got {}",
                other.type_name()
            )));
        }
    };
    let mut details = None;
    let mut extra = Extra::default();
    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        let mlua::Value::String(key) = &key else {
            return Err(err("the options table takes named keys only".to_string()));
        };
        let key = key.to_str()?.to_string();
        let text = |v: &mlua::Value| -> mlua::Result<String> {
            match v {
                mlua::Value::String(s) => Ok(s.to_str()?.to_string()),
                mlua::Value::Integer(_) | mlua::Value::Number(_) => Ok(v.to_string()?),
                other => Err(err(format!(
                    "{key} expects a string, got {}",
                    other.type_name()
                ))),
            }
        };
        match (key.as_str(), &value) {
            ("details", _) => details = Some(text(&value)?),
            ("default", _) => extra.default = Some(text(&value)?),
            ("required", mlua::Value::Boolean(b)) if !positional => extra.required = *b,
            ("required", _) if !positional => {
                return Err(err("required expects a boolean".to_string()));
            }
            ("value_name", _) if !positional => extra.value_name = Some(text(&value)?),
            ("choices", mlua::Value::Table(list)) => {
                for v in list.sequence_values::<mlua::Value>() {
                    extra.choices.push(text(&v?)?);
                }
            }
            ("choices", _) => return Err(err("choices expects a list of strings".to_string())),
            (other, _) => {
                return Err(err(format!("unknown key {other:?} in the options table")));
            }
        }
    }
    Ok((details, extra))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Help {
    No,

    Lone,

    Row,
    Folded,
}

impl OptSpec {
    fn label(&self) -> String {
        let mut s = String::new();

        if self.help == Help::Row {
            return "-h, --help".to_string();
        }
        match (self.short, &self.long) {
            (Some(c), Some(l)) => {
                s.push_str(&format!("-{c}, --{l}"));
            }
            (Some(c), None) => s.push_str(&format!("-{c}")),
            (None, Some(l)) => s.push_str(&format!("    --{l}")),
            (None, None) => unreachable!("a spec with neither half is rejected at parse"),
        }
        let v = self.extra.value_name.as_deref().unwrap_or("value");
        match self.arity {
            Arity::Flag => {}
            Arity::Required => s.push_str(&format!("=<{v}>")),
            Arity::Optional => s.push_str(&format!("[=<{v}>]")),
            Arity::Many => s.push_str(&format!("=<{v}>...")),
        }
        s
    }

    fn name(&self) -> String {
        match (&self.long, self.short) {
            (Some(l), _) => format!("--{l}"),
            (None, Some(c)) => format!("-{c}"),
            (None, None) => unreachable!("a spec with neither half is rejected at parse"),
        }
    }
}

fn parse_spec(spec: &str) -> Result<(Option<char>, Option<String>, Arity), String> {
    let (names, arity) = if let Some(head) = spec.strip_suffix("=?") {
        (head, Arity::Optional)
    } else if let Some(head) = spec.strip_suffix("=+") {
        (head, Arity::Many)
    } else if let Some(head) = spec.strip_suffix('=') {
        (head, Arity::Required)
    } else {
        (spec, Arity::Flag)
    };

    if names.contains('=') {
        return Err(format!(
            "bad option spec {spec:?}: `=` may only appear at the end, as `=`, `=?` or `=+`"
        ));
    }

    let (short, long) = match names.split_once('/') {
        Some((s, l)) => {
            let short = match (s.chars().next(), s.chars().nth(1)) {
                (Some(c), None) => Some(c),
                (None, _) => None,
                _ => {
                    return Err(format!(
                        "bad option spec {spec:?}: the short name before `/` must be exactly one character"
                    ));
                }
            };
            let long = if l.is_empty() {
                None
            } else {
                Some(l.to_string())
            };
            if short.is_none() && long.is_none() {
                return Err(format!(
                    "bad option spec {spec:?}: an option needs a name on one side of the `/`"
                ));
            }
            (short, long)
        }

        None => {
            let mut chars = names.chars();
            match (chars.next(), chars.next()) {
                (None, _) => Err("bad option spec \"\": an option needs a name".to_string())?,
                (Some(c), None) => (Some(c), None),
                _ => (None, Some(names.to_string())),
            }
        }
    };

    if let Some(c) = short
        && !c.is_ascii_alphanumeric()
    {
        return Err(format!(
            "bad option spec {spec:?}: the short name must be a letter or digit"
        ));
    }
    if let Some(l) = &long
        && !l
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "bad option spec {spec:?}: a long name may only contain letters, digits, `-` and `_`"
        ));
    }

    Ok((short, long, arity))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgKind {
    Required,

    Optional,

    Rest,
}

#[derive(Debug, Clone)]
struct ArgSpec {
    name: String,
    kind: ArgKind,
    description: Option<String>,

    details: Option<String>,

    extra: Extra,
}

impl ArgSpec {
    fn label(&self) -> String {
        match self.kind {
            ArgKind::Required => format!("<{}>", self.name),
            ArgKind::Optional => format!("[{}]", self.name),
            ArgKind::Rest => format!("[{}...]", self.name),
        }
    }
}

fn parse_arg_name(name: &str) -> Result<(String, ArgKind), String> {
    let (bare, kind) = if let Some(head) = name.strip_suffix("...") {
        (head, ArgKind::Rest)
    } else if let Some(head) = name.strip_suffix('?') {
        (head, ArgKind::Optional)
    } else {
        (name, ArgKind::Required)
    };

    if bare.is_empty() {
        return Err(format!(
            "bad argument name {name:?}: an argument needs a name"
        ));
    }
    if !bare
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "bad argument name {name:?}: only letters, digits, `-` and `_` are allowed"
        ));
    }

    Ok((bare.to_string(), kind))
}

#[derive(Debug, Clone)]
enum Value {
    Flag(u32),

    Absent,
    Bare,
    One(String),

    Default(String),

    List(Vec<String>),
}

impl Value {
    fn count(&self) -> u32 {
        match self {
            Value::Flag(n) => *n,
            Value::Absent | Value::Default(_) => 0,
            Value::Bare | Value::One(_) => 1,
            Value::List(items) => items.len() as u32,
        }
    }
}

impl mlua::IntoLua for Value {
    fn into_lua(self, lua: &Lua) -> mlua::Result<mlua::Value> {
        match self {
            Value::Flag(n) => Ok(mlua::Value::Boolean(n > 0)),
            Value::Absent => Ok(mlua::Value::Nil),
            Value::Bare => Ok(mlua::Value::Boolean(true)),
            Value::One(s) | Value::Default(s) => lua.create_string(&s).map(mlua::Value::String),
            Value::List(items) => lua
                .create_sequence_from(items)
                .map(|t| mlua::Value::Table(crate::scripting::codec::array(lua, t))),
        }
    }
}

#[derive(Default)]
struct Registry {
    opts: Vec<OptSpec>,
    args: Vec<ArgSpec>,

    opt_values: Vec<Value>,
    arg_values: Vec<Value>,
    parsed: bool,

    exit: Option<i32>,

    summary: Option<String>,

    details: Option<String>,

    argv: Vec<String>,
}

type Shared = Rc<RefCell<Registry>>;

struct Handle {
    registry: Shared,
    index: usize,
    positional: bool,
}

impl Handle {
    fn get(&self) -> mlua::Result<Value> {
        let reg = self.registry.borrow();
        if !reg.parsed {
            let what = if self.positional {
                reg.args[self.index].name.clone()
            } else {
                reg.opts[self.index].name()
            };
            return Err(mlua::Error::runtime(format!(
                "{what} read before cli.parse() -- declare with cli.opt/cli.arg, \
                 then call cli.parse() before reading"
            )));
        }
        Ok(if self.positional {
            reg.arg_values[self.index].clone()
        } else {
            reg.opt_values[self.index].clone()
        })
    }
}

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "handle");
        methods.add_method("get", |lua, this, ()| this.get()?.into_lua(lua));

        methods.add_method("count", |_, this, ()| Ok(this.get()?.count()));

        methods.add_meta_method(MetaMethod::Call, |lua, this, ()| this.get()?.into_lua(lua));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    Summary,

    Full,
}

fn usage(reg: &Registry, detail: Detail) -> String {
    let mut out = String::new();

    if let Some(summary) = reg.summary.as_deref() {
        out.push_str(summary.trim_end());
        out.push_str("\n\n");
        if let Some(details) = reg.details.as_deref().filter(|_| detail == Detail::Full) {
            out.push_str(details.trim_end());
            out.push_str("\n\n");
        }
    }

    let shape: Vec<String> = reg.args.iter().map(ArgSpec::label).collect();
    out.push_str("Usage:");
    if !reg.opts.is_empty() {
        out.push_str(" [options]");
    }
    for s in &shape {
        out.push(' ');
        out.push_str(s);
    }
    out.push('\n');

    let shown = || reg.opts.iter().filter(|o| o.help != Help::Folded);

    if detail == Detail::Full {
        if !reg.args.is_empty() {
            out.push_str("\nPositionals:\n\n");
            for a in &reg.args {
                let name = if a.kind == ArgKind::Rest {
                    format!("{}...", a.name)
                } else {
                    a.name.clone()
                };
                out.push_str(&render_section(
                    &name,
                    with_notes(a.description.as_deref(), &a.extra).as_deref(),
                    a.details.as_deref(),
                ));
            }
        }

        if !reg.opts.is_empty() {
            out.push_str("\nOptions:\n\n");
            for o in shown() {
                out.push_str(&render_section(
                    &o.label(),
                    with_notes(o.description.as_deref(), &o.extra).as_deref(),
                    o.details.as_deref(),
                ));
            }
        }

        while out.ends_with("\n\n") {
            out.pop();
        }
        return out;
    }

    let width = reg
        .args
        .iter()
        .map(|a| a.name.len() + if a.kind == ArgKind::Rest { 3 } else { 0 })
        .chain(shown().map(|o| o.label().len()))
        .max()
        .unwrap_or(0);

    if !reg.args.is_empty() {
        out.push_str("\nPositionals:\n");
        for a in &reg.args {
            let name = if a.kind == ArgKind::Rest {
                format!("{}...", a.name)
            } else {
                a.name.clone()
            };
            out.push_str(&render_row(
                &name,
                width,
                with_notes(a.description.as_deref(), &a.extra).as_deref(),
            ));
        }
    }

    if !reg.opts.is_empty() {
        out.push_str("\nOptions:\n");
        for o in shown() {
            out.push_str(&render_row(
                &o.label(),
                width,
                with_notes(o.description.as_deref(), &o.extra).as_deref(),
            ));
        }
    }

    out
}

fn render_row(label: &str, width: usize, description: Option<&str>) -> String {
    match description {
        Some(d) => format!("  {label:<width$}  {d}\n"),
        None => format!("  {label}\n"),
    }
}

fn render_section(label: &str, description: Option<&str>, details: Option<&str>) -> String {
    let mut out = format!("{label}\n");
    if let Some(d) = description {
        out.push_str(&format!("  {d}\n"));
    }
    if let Some(d) = details {
        out.push('\n');
        for line in d.trim_end().lines() {
            if line.is_empty() {
                out.push('\n');
            } else {
                out.push_str(&format!("  {line}\n"));
            }
        }
    }
    out.push('\n');
    out
}

fn find_long<'a>(opts: &'a [OptSpec], name: &str) -> Option<(usize, &'a OptSpec)> {
    opts.iter()
        .enumerate()
        .find(|(_, o)| o.long.as_deref() == Some(name))
}

fn find_short(opts: &[OptSpec], c: char) -> Option<(usize, &OptSpec)> {
    opts.iter().enumerate().find(|(_, o)| o.short == Some(c))
}

fn record(
    values: &mut [Value],
    spec: &OptSpec,
    index: usize,
    value: Option<String>,
) -> Result<(), String> {
    match spec.arity {
        Arity::Flag => {
            if value.is_some() {
                return Err(format!("{} takes no value", spec.name()));
            }
            let Value::Flag(n) = values[index] else {
                unreachable!("a flag's slot is always a flag")
            };
            values[index] = Value::Flag(n + 1);
        }
        Arity::Required => {
            let Some(v) = value else {
                return Err(format!("{} requires a value", spec.name()));
            };
            spec.extra.check(&spec.name(), &v)?;

            if !matches!(values[index], Value::Absent) {
                return Err(format!("{} given more than once", spec.name()));
            }
            values[index] = Value::One(v);
        }
        Arity::Optional => {
            if !matches!(values[index], Value::Absent) {
                return Err(format!("{} given more than once", spec.name()));
            }
            values[index] = match value {
                Some(v) => {
                    spec.extra.check(&spec.name(), &v)?;
                    Value::One(v)
                }
                None => Value::Bare,
            };
        }
        Arity::Many => {
            let Some(v) = value else {
                return Err(format!("{} requires a value", spec.name()));
            };
            spec.extra.check(&spec.name(), &v)?;
            let Value::List(items) = &mut values[index] else {
                unreachable!("a repeatable option's slot is always a list")
            };
            items.push(v);
        }
    }
    Ok(())
}

fn scan_options(reg: &mut Registry) -> Result<Vec<String>, String> {
    let mut opt_values: Vec<Value> = reg
        .opts
        .iter()
        .map(|o| match o.arity {
            Arity::Flag => Value::Flag(0),
            Arity::Many => Value::List(Vec::new()),
            _ => Value::Absent,
        })
        .collect();

    let mut positionals: Vec<String> = Vec::new();
    let argv = reg.argv.clone();
    let mut it = argv.into_iter().peekable();

    let digit_short = reg
        .opts
        .iter()
        .any(|o| o.short.is_some_and(|c| c.is_ascii_digit()));

    let mut only_positional = false;

    while let Some(token) = it.next() {
        if only_positional {
            positionals.push(token);
            continue;
        }
        if token == "--" {
            only_positional = true;
            continue;
        }

        if let Some(body) = token.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (body, None),
            };
            let Some((index, spec)) = find_long(&reg.opts, name) else {
                return Err(match suggest(&reg.opts, name) {
                    Some(s) => format!("unknown option \"--{name}\" (did you mean \"--{s}\"?)"),
                    None => format!("unknown option \"--{name}\""),
                });
            };
            let spec = spec.clone();

            let value = match (inline, spec.arity) {
                (Some(v), _) => Some(v),
                (None, Arity::Required | Arity::Many) => next_value(&mut it, digit_short),
                (None, _) => None,
            };
            record(&mut opt_values, &spec, index, value)?;
            continue;
        }

        if token.len() > 1
            && !(is_negative_number(&token) && !digit_short)
            && let Some(body) = token.strip_prefix('-')
        {
            let mut chars = body.chars().peekable();
            while let Some(c) = chars.next() {
                let Some((index, spec)) = find_short(&reg.opts, c) else {
                    return Err(format!("unknown option \"-{c}\""));
                };
                let spec = spec.clone();
                let value = match spec.arity {
                    Arity::Required | Arity::Many => {
                        let rest: String = chars.by_ref().collect();
                        match rest.strip_prefix('=') {
                            Some(v) => Some(v.to_string()),
                            None if rest.is_empty() => next_value(&mut it, digit_short),
                            None => Some(rest),
                        }
                    }
                    Arity::Optional => {
                        let rest: String = chars.by_ref().collect();
                        match rest.strip_prefix('=') {
                            Some(v) => Some(v.to_string()),
                            None if rest.is_empty() => None,
                            None => Some(rest),
                        }
                    }
                    Arity::Flag => None,
                };
                record(&mut opt_values, &spec, index, value)?;
            }
            continue;
        }

        positionals.push(token);
    }

    for (spec, value) in reg.opts.iter().zip(opt_values.iter_mut()) {
        if matches!(value, Value::Absent) {
            if spec.extra.required {
                return Err(format!("missing required option {}", spec.name()));
            }
            if let Some(d) = &spec.extra.default {
                *value = Value::Default(d.clone());
            }
        }
    }

    reg.opt_values = opt_values;
    Ok(positionals)
}

fn is_negative_number(token: &str) -> bool {
    token
        .strip_prefix('-')
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
        && token.parse::<f64>().is_ok()
}

fn next_value(
    it: &mut std::iter::Peekable<std::vec::IntoIter<String>>,
    digit_short: bool,
) -> Option<String> {
    let t = it.peek()?;
    let flag_like = t.starts_with('-') && t.len() > 1 && !(is_negative_number(t) && !digit_short);
    if flag_like { None } else { it.next() }
}

fn suggest(opts: &[OptSpec], name: &str) -> Option<String> {
    let distance = |a: &str, b: &str| {
        let b: Vec<char> = b.chars().collect();
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.chars().enumerate() {
            let mut cur = vec![i + 1];
            for (j, cb) in b.iter().enumerate() {
                let sub = prev[j] + usize::from(ca != *cb);
                cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
            }
            prev = cur;
        }
        prev[b.len()]
    };
    opts.iter()
        .filter_map(|o| o.long.as_deref())
        .map(|l| (distance(name, l), l))
        .filter(|(d, l)| *d <= 2 && *d < l.len().max(2))
        .min_by_key(|(d, _)| *d)
        .map(|(_, l)| l.to_string())
}

fn match_positionals(reg: &mut Registry, positionals: Vec<String>) -> Result<(), String> {
    let mut arg_values: Vec<Value> = Vec::with_capacity(reg.args.len());
    let mut rest = positionals.into_iter();
    for spec in &reg.args {
        let label = format!("<{}>", spec.name);
        match spec.kind {
            ArgKind::Required => match rest.next() {
                Some(v) => {
                    spec.extra.check(&label, &v)?;
                    arg_values.push(Value::One(v));
                }
                None => return Err(format!("missing required argument <{}>", spec.name)),
            },
            ArgKind::Optional => arg_values.push(match rest.next() {
                Some(v) => {
                    spec.extra.check(&label, &v)?;
                    Value::One(v)
                }
                None => match &spec.extra.default {
                    Some(d) => Value::Default(d.clone()),
                    None => Value::Absent,
                },
            }),
            ArgKind::Rest => {
                let items: Vec<String> = rest.by_ref().collect();
                for v in &items {
                    spec.extra.check(&label, v)?;
                }
                arg_values.push(Value::List(items));
            }
        }
    }

    let leftover: Vec<String> = rest.collect();
    if !leftover.is_empty() {
        return Err(format!(
            "unexpected argument{} {}",
            if leftover.len() == 1 { "" } else { "s" },
            leftover
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    reg.arg_values = arg_values;
    reg.parsed = true;
    Ok(())
}

fn reject(r: &mut Registry, message: String) -> mlua::Error {
    let text = usage(r, Detail::Summary);

    let hint = r
        .opts
        .iter()
        .find(|o| matches!(o.help, Help::Row | Help::Lone) && o.long.is_some())
        .map(|_| "--help")
        .or_else(|| {
            r.opts
                .iter()
                .any(|o| matches!(o.help, Help::Lone | Help::Folded) && o.short == Some('h'))
                .then_some("-h")
        })
        .map(|h| format!("\nFor more information, try '{h}'.\n"))
        .unwrap_or_default();
    let _ = super::print::write(
        super::print::Out::Stderr,
        format!("error: {message}\n\n{text}{hint}").as_bytes(),
    );
    r.exit = Some(2);
    exit_error(2)
}

pub fn register(lua: &Lua, argv: &[String]) -> mlua::Result<()> {
    let registry: Shared = Rc::new(RefCell::new(Registry {
        argv: argv.to_vec(),
        ..Registry::default()
    }));
    let module = lua.create_table()?;

    let reg = registry.clone();
    module.set(
        "about",
        lua.function(
            "cli.about",
            move |_, (summary, details): (String, Option<String>)| {
                let mut r = reg.borrow_mut();
                if r.parsed {
                    return Err(mlua::Error::runtime(
                        "cli.about called after cli.parse() -- the usage block is already rendered",
                    ));
                }

                r.summary = Some(summary);
                r.details = details;
                Ok(())
            },
        )?,
    )?;

    let reg = registry.clone();
    module.set(
        "opt",
        lua.function(
            "cli.opt",
            move |_, (spec, description, third): (String, Option<String>, Option<mlua::Value>)| {
                let (short, long, arity) = parse_spec(&spec).map_err(mlua::Error::runtime)?;
                let (details, extra) = read_extras(third, "cli.opt", false)?;
                let bad = |m: &str| mlua::Error::runtime(format!("cli.opt {spec:?}: {m}"));
                if arity == Arity::Flag
                    && (extra.required || extra.default.is_some() || !extra.choices.is_empty())
                {
                    return Err(bad("a flag takes no default, required or choices"));
                }
                if arity == Arity::Many && extra.default.is_some() {
                    return Err(bad("a repeatable option takes no default"));
                }
                if extra.required && extra.default.is_some() {
                    return Err(bad("required and default contradict each other"));
                }
                if let Some(d) = &extra.default
                    && !extra.choices.is_empty()
                    && !extra.choices.contains(d)
                {
                    return Err(bad("the default is not one of the choices"));
                }
                let mut r = reg.borrow_mut();
                if r.parsed {
                    return Err(mlua::Error::runtime(
                        "cli.opt called after cli.parse() -- declare every option first",
                    ));
                }

                if let Some(c) = short
                    && find_short(&r.opts, c).is_some()
                {
                    return Err(mlua::Error::runtime(format!(
                        "option -{c} is already declared"
                    )));
                }
                if let Some(l) = &long
                    && find_long(&r.opts, l).is_some()
                {
                    return Err(mlua::Error::runtime(format!(
                        "option --{l} is already declared"
                    )));
                }
                r.opts.push(OptSpec {
                    short,
                    long,
                    arity,
                    description,
                    details,
                    help: Help::No,
                    extra,
                });
                let index = r.opts.len() - 1;
                drop(r);
                Ok(Handle {
                    registry: reg.clone(),
                    index,
                    positional: false,
                })
            },
        )?,
    )?;

    let reg = registry.clone();
    module.set(
        "arg",
        lua.function(
            "cli.arg",
            move |_, (name, description, third): (String, Option<String>, Option<mlua::Value>)| {
                let (bare, kind) = parse_arg_name(&name).map_err(mlua::Error::runtime)?;
                let (details, extra) = read_extras(third, "cli.arg", true)?;
                if extra.default.is_some() && kind != ArgKind::Optional {
                    return Err(mlua::Error::runtime(format!(
                        "cli.arg {name:?}: only an optional argument (`{bare}?`) takes a default"
                    )));
                }
                if let Some(d) = &extra.default
                    && !extra.choices.is_empty()
                    && !extra.choices.contains(d)
                {
                    return Err(mlua::Error::runtime(format!(
                        "cli.arg {name:?}: the default is not one of the choices"
                    )));
                }
                let mut r = reg.borrow_mut();
                if r.parsed {
                    return Err(mlua::Error::runtime(
                        "cli.arg called after cli.parse() -- declare every argument first",
                    ));
                }
                if r.args.iter().any(|a| a.name == bare) {
                    return Err(mlua::Error::runtime(format!(
                        "argument <{bare}> is already declared"
                    )));
                }

                if let Some(last) = r.args.last() {
                    if last.kind == ArgKind::Rest {
                        return Err(mlua::Error::runtime(format!(
                            "argument <{bare}> follows <{}...>, which already takes every \
                         remaining argument",
                            last.name
                        )));
                    }
                    if kind == ArgKind::Required && last.kind == ArgKind::Optional {
                        return Err(mlua::Error::runtime(format!(
                            "required argument <{bare}> follows optional [{}] -- optional \
                         arguments must come last",
                            last.name
                        )));
                    }
                }
                r.args.push(ArgSpec {
                    name: bare,
                    kind,
                    description,
                    details,
                    extra,
                });
                let index = r.args.len() - 1;
                drop(r);
                Ok(Handle {
                    registry: reg.clone(),
                    index,
                    positional: true,
                })
            },
        )?,
    )?;

    let reg = registry.clone();
    module.set(
        "parse",
        lua.function("cli.parse", move |_, tokens: Option<Vec<String>>| {
            let mut r = reg.borrow_mut();

            if let Some(code) = r.exit {
                return Err(exit_error(code));
            }
            if r.parsed {
                return Err(mlua::Error::runtime("cli.parse() called twice"));
            }
            if let Some(tokens) = tokens {
                r.argv = tokens;
            }

            let want_short = find_short(&r.opts, 'h').is_none();
            let want_long = find_long(&r.opts, "help").is_none();
            let both = want_short && want_long;

            let has_details = r.details.is_some();

            let short_detail = if both { Detail::Summary } else { Detail::Full };

            let split = both && has_details;
            let short_index = want_short.then(|| {
                r.opts.push(OptSpec {
                    short: Some('h'),
                    long: None,
                    arity: Arity::Flag,
                    description: Some(
                        if split {
                            "show a summary (--help for more)"
                        } else {
                            "show this help"
                        }
                        .to_string(),
                    ),
                    details: None,

                    help: if both { Help::Folded } else { Help::Lone },
                    extra: Extra::default(),
                });
                r.opts.len() - 1
            });
            let long_index = want_long.then(|| {
                r.opts.push(OptSpec {
                    short: None,
                    long: Some("help".to_string()),
                    arity: Arity::Flag,
                    description: Some(
                        if split {
                            "show help (-h for a summary)"
                        } else {
                            "show this help"
                        }
                        .to_string(),
                    ),
                    details: None,

                    help: if both { Help::Row } else { Help::Lone },
                    extra: Extra::default(),
                });
                r.opts.len() - 1
            });

            let help_asked = |r: &Registry| {
                let tokens = r.argv.iter().take_while(|t| t.as_str() != "--");
                let mut found = None;
                for t in tokens {
                    if t == "--help" && long_index.is_some() {
                        return Some(Detail::Full);
                    }
                    if t == "-h" && short_index.is_some() {
                        found = Some(short_detail);
                    }
                }
                found
            };
            let show_help = |r: &mut Registry, detail: Detail| {
                let text = usage(r, detail);
                let _ = super::print::write(super::print::Out::Stdout, text.as_bytes());
                r.exit = Some(0);
                exit_error(0)
            };

            let positionals = match scan_options(&mut r) {
                Ok(rest) => rest,
                Err(message) => {
                    if let Some(detail) = help_asked(&r) {
                        return Err(show_help(&mut r, detail));
                    }
                    return Err(reject(&mut r, message));
                }
            };

            let asked = |i: Option<usize>| i.is_some_and(|i| r.opt_values[i].count() > 0);
            let detail = if asked(long_index) {
                Some(Detail::Full)
            } else if asked(short_index) {
                Some(short_detail)
            } else {
                None
            };
            if let Some(detail) = detail {
                return Err(show_help(&mut r, detail));
            }

            match match_positionals(&mut r, positionals) {
                Ok(()) => Ok(()),
                Err(message) => Err(reject(&mut r, message)),
            }
        })?,
    )?;

    let reg = registry.clone();
    module.set(
        "assert",
        lua.function(
            "cli.assert",
            move |_, (ok, message): (mlua::Value, Option<String>)| {
                match ok {
                    mlua::Value::Boolean(true) => return Ok(()),
                    mlua::Value::Boolean(false) | mlua::Value::Nil => {}
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "cli.assert expects a boolean condition, got {}",
                            other.type_name()
                        )));
                    }
                }
                let mut r = reg.borrow_mut();
                let message = message.unwrap_or_else(|| "assertion failed".to_string());
                Err(reject(&mut r, message))
            },
        )?,
    )?;

    lua.globals().set("cli", module)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua(argv: &[&str]) -> Lua {
        let lua = Lua::new();
        let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        register(&lua, &argv).expect("register");
        lua
    }

    fn eval(argv: &[&str], src: &str) -> Result<String, mlua::Error> {
        let (result, _out) =
            crate::scripting::print::capture(|| lua(argv).load(src).eval::<String>());
        result
    }

    #[test]
    fn spec_forms_parse() {
        assert_eq!(
            parse_spec("v/verbose").unwrap(),
            (Some('v'), Some("verbose".into()), Arity::Flag)
        );
        assert_eq!(
            parse_spec("e/env=").unwrap(),
            (Some('e'), Some("env".into()), Arity::Required)
        );
        assert_eq!(
            parse_spec("f/file=?").unwrap(),
            (Some('f'), Some("file".into()), Arity::Optional)
        );
        assert_eq!(
            parse_spec("I/include=+").unwrap(),
            (Some('I'), Some("include".into()), Arity::Many)
        );
        assert_eq!(
            parse_spec("long-only").unwrap(),
            (None, Some("long-only".into()), Arity::Flag)
        );
        assert_eq!(parse_spec("x/").unwrap(), (Some('x'), None, Arity::Flag));
    }

    #[test]
    fn a_bare_name_is_short_or_long_by_length() {
        assert_eq!(parse_spec("f").unwrap(), (Some('f'), None, Arity::Flag));
        assert_eq!(
            parse_spec("f=").unwrap(),
            (Some('f'), None, Arity::Required)
        );

        assert_eq!(
            parse_spec("go").unwrap(),
            (None, Some("go".into()), Arity::Flag)
        );
    }

    #[test]
    fn malformed_specs_are_rejected() {
        for spec in ["", "ab/cd=x", "e=e/env", "bad name", "/"] {
            assert!(parse_spec(spec).is_err(), "{spec:?} should be rejected");
        }
    }

    #[test]
    fn a_slash_names_the_halves_explicitly() {
        assert_eq!(
            parse_spec("/f").unwrap(),
            (None, Some("f".into()), Arity::Flag)
        );
        assert_eq!(
            parse_spec("/force").unwrap(),
            (None, Some("force".into()), Arity::Flag)
        );
        assert_eq!(parse_spec("f/").unwrap(), (Some('f'), None, Arity::Flag));
        assert_eq!(
            parse_spec("/f=").unwrap(),
            (None, Some("f".into()), Arity::Required)
        );
    }

    #[test]
    fn reads_a_required_value_either_spelling() {
        for argv in [
            vec!["--env", "prod"],
            vec!["--env=prod"],
            vec!["-e", "prod"],
            vec!["-eprod"],
        ] {
            let got = eval(
                &argv,
                r#"local e = cli.opt("e/env=") cli.parse() return e:get()"#,
            )
            .unwrap_or_else(|e| panic!("{argv:?}: {e}"));
            assert_eq!(got, "prod", "{argv:?}");
        }
    }

    #[test]
    fn calling_a_handle_reads_it() {
        let got = eval(
            &["--env", "prod"],
            r#"local e = cli.opt("e/env=") cli.parse() return e() .. "/" .. e:get()"#,
        )
        .unwrap();
        assert_eq!(got, "prod/prod");
    }

    #[test]
    fn calling_before_parse_raises() {
        let err = eval(&[], r#"local e = cli.opt("e/env=") return e()"#).unwrap_err();
        assert!(
            err.to_string().contains("before cli.parse()"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn flags_read_as_a_boolean_and_count_separately() {
        let got = eval(
            &["-vvv"],
            r#"local v = cli.opt("v/verbose") cli.parse()
               return tostring(v:get()) .. " " .. v:count()"#,
        )
        .unwrap();
        assert_eq!(got, "true 3");
    }

    #[test]
    fn count_is_uniform_across_handle_kinds() {
        let got = eval(
            &["-I", "a", "--include", "b", "x", "y", "z"],
            r#"
            local i = cli.opt("I/include=+")
            local e = cli.opt("e/env=")
            local host = cli.arg("host")
            local rest = cli.arg("rest...")
            cli.parse()
            return string.format("%d %d %d %d", i:count(), e:count(), host:count(), rest:count())
            "#,
        )
        .unwrap();
        assert_eq!(got, "2 0 1 2");
    }

    #[test]
    fn absent_values_have_stable_shapes() {
        let got = eval(
            &[],
            r#"
            local f = cli.opt("v/verbose")
            local e = cli.opt("e/env=")
            local i = cli.opt("I/include=+")
            cli.parse()
            return string.format("%s %s %s", tostring(f:get()), tostring(e:get()), #i:get())
            "#,
        )
        .unwrap();
        assert_eq!(got, "false nil 0");
    }

    #[test]
    fn repeatable_options_accumulate() {
        let got = eval(
            &["-I", "a", "--include", "b", "--include=c"],
            r#"local i = cli.opt("I/include=+") cli.parse() return table.concat(i:get(), ",")"#,
        )
        .unwrap();
        assert_eq!(got, "a,b,c");
    }

    #[test]
    fn optional_value_is_true_when_bare() {
        let got = eval(
            &["--file"],
            r#"local f = cli.opt("f/file=?") cli.parse() return tostring(f:get())"#,
        )
        .unwrap();
        assert_eq!(got, "true");
    }

    #[test]
    fn positionals_fill_in_order() {
        let got = eval(
            &["h1", "a.txt", "b.txt"],
            r#"
            local host = cli.arg("host")
            local files = cli.arg("files...")
            cli.parse()
            return host:get() .. ":" .. table.concat(files:get(), ",")
            "#,
        )
        .unwrap();
        assert_eq!(got, "h1:a.txt,b.txt");
    }

    #[test]
    fn double_dash_ends_options() {
        let got = eval(
            &["--", "--env"],
            r#"
            local e = cli.opt("e/env=")
            local a = cli.arg("what")
            cli.parse()
            return tostring(e:get()) .. " " .. a:get()
            "#,
        )
        .unwrap();
        assert_eq!(got, "nil --env");
    }

    #[test]
    fn reading_before_parse_raises() {
        let err = eval(&[], r#"local e = cli.opt("e/env=") return e:get()"#).unwrap_err();
        assert!(
            err.to_string().contains("before cli.parse()"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn duplicate_declarations_raise() {
        let err = eval(&[], r#"cli.opt("e/env=") cli.opt("e/other=") return ''"#).unwrap_err();
        assert!(
            err.to_string().contains("already declared"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn required_after_optional_is_a_spec_error() {
        let err = eval(&[], r#"cli.arg("a?") cli.arg("b") return ''"#).unwrap_err();
        assert!(
            err.to_string().contains("must come last"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn nothing_may_follow_a_rest_argument() {
        let err = eval(&[], r#"cli.arg("files...") cli.arg("b") return ''"#).unwrap_err();
        assert!(
            err.to_string().contains("already takes every"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn unknown_option_exits_two() {
        let err = eval(&["--nope"], r#"cli.parse() return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    #[test]
    fn missing_required_argument_exits_two() {
        let err = eval(&[], r#"cli.arg("host") cli.parse() return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    #[test]
    fn leftover_arguments_exit_two() {
        let err = eval(&["a", "b"], r#"cli.arg("only") cli.parse() return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    #[test]
    fn help_exits_zero() {
        let err = eval(&["--help"], r#"cli.opt("e/env=") cli.parse() return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(0));
    }

    #[test]
    fn help_beats_a_missing_required_argument() {
        let err = eval(&["--help"], r#"cli.arg("host") cli.parse() return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(0));
    }

    #[test]
    fn claiming_one_help_spelling_leaves_the_other_automatic() {
        let err = eval(
            &["-h"],
            r#"local m = cli.opt("/help") cli.parse() return ''"#,
        )
        .unwrap_err();
        assert_eq!(exit_code(&err), Some(0));

        let got = eval(
            &["--help"],
            r#"local m = cli.opt("/help") cli.parse() return tostring(m())"#,
        )
        .unwrap();
        assert_eq!(got, "true");
    }

    #[test]
    fn claiming_long_help_makes_short_help_the_whole_page() {
        let lua = lua(&["-h"]);
        let err = lua
            .load(r#"cli.about("s", "d") cli.opt("/help") cli.parse()"#)
            .exec()
            .unwrap_err();
        assert_eq!(exit_code(&err), Some(0));

        let reg = Registry {
            summary: Some("s".into()),
            details: Some("d".into()),
            ..Registry::default()
        };
        assert_eq!(usage(&reg, Detail::Full), "s\n\nd\n\nUsage:\n");
    }

    #[test]
    fn a_partially_claimed_help_row_does_not_name_the_other_half() {
        let lone = OptSpec {
            short: None,
            long: Some("help".into()),
            arity: Arity::Flag,
            description: Some("show this help".into()),
            details: None,
            help: Help::Lone,
            extra: Extra::default(),
        };
        assert_eq!(lone.label(), "    --help");
    }

    #[test]
    fn a_script_may_claim_help_itself() {
        let got = eval(
            &["-h"],
            r#"local h = cli.opt("h/help") cli.parse() return tostring(h:get())"#,
        )
        .unwrap();
        assert_eq!(got, "true");
    }

    #[test]
    fn sentinel_survives_the_lua_boundary() {
        let err = eval(
            &["--nope"],
            r#"local function go() cli.parse() end go() return ''"#,
        )
        .unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    fn about_of(lua: &Lua, src: &str) -> (Option<String>, Option<String>) {
        lua.load(src).exec().expect("declare");
        let handle: mlua::AnyUserData = lua
            .load(r#"return cli.arg("probe")"#)
            .eval()
            .expect("probe arg");
        let handle = handle.borrow::<Handle>().expect("handle");
        let reg = handle.registry.borrow();
        (reg.summary.clone(), reg.details.clone())
    }

    fn described() -> Registry {
        Registry {
            summary: Some("Copy files to a deployment target.".into()),
            details: Some("Reads a manifest and uploads what changed.".into()),
            ..Registry::default()
        }
    }

    #[test]
    fn about_heads_the_usage_block() {
        let mut reg = Registry {
            summary: Some("Copy files to a deployment target.".into()),
            ..Registry::default()
        };
        reg.args.push(ArgSpec {
            name: "host".into(),
            kind: ArgKind::Required,
            description: None,
            details: None,
            extra: Extra::default(),
        });
        let text = usage(&reg, Detail::Summary);
        assert_eq!(
            text,
            "Copy files to a deployment target.\n\nUsage: <host>\n\nPositionals:\n  host\n"
        );
        let text = usage(&reg, Detail::Full);
        assert_eq!(
            text,
            "Copy files to a deployment target.\n\nUsage: <host>\n\nPositionals:\n\nhost\n"
        );
    }

    #[test]
    fn details_follow_the_summary_and_never_replace_it() {
        assert_eq!(
            usage(&described(), Detail::Full),
            "Copy files to a deployment target.\n\n\
             Reads a manifest and uploads what changed.\n\n\
             Usage:\n"
        );
    }

    #[test]
    fn short_help_keeps_the_summary_and_drops_the_details() {
        assert_eq!(
            usage(&described(), Detail::Summary),
            "Copy files to a deployment target.\n\nUsage:\n"
        );
    }

    #[test]
    fn details_without_a_summary_are_impossible() {
        let reg = Registry {
            summary: None,
            details: Some("orphaned".into()),
            ..Registry::default()
        };
        assert_eq!(usage(&reg, Detail::Full), "Usage:\n");
    }

    #[test]
    fn about_takes_both_halves() {
        let lua = lua(&[]);
        let got = about_of(&lua, r#"cli.about("summary", "details")"#);
        assert_eq!(got, (Some("summary".into()), Some("details".into())));
    }

    #[test]
    fn a_one_argument_about_clears_earlier_details() {
        let lua = lua(&[]);
        let got = about_of(&lua, r#"cli.about("first", "details") cli.about("second")"#);
        assert_eq!(got, (Some("second".into()), None));
    }

    #[test]
    fn usage_without_about_is_unchanged() {
        let reg = Registry::default();
        assert_eq!(usage(&reg, Detail::Full), "Usage:\n");
    }

    #[test]
    fn the_help_pair_renders_as_one_row() {
        let mut reg = Registry::default();
        reg.opts.push(OptSpec {
            short: Some('h'),
            long: None,
            arity: Arity::Flag,
            description: Some("show a summary (--help for more)".into()),
            details: None,
            help: Help::Folded,
            extra: Extra::default(),
        });
        reg.opts.push(OptSpec {
            short: None,
            long: Some("help".into()),
            arity: Arity::Flag,
            description: Some("show help (-h for a summary)".into()),
            details: None,
            help: Help::Row,
            extra: Extra::default(),
        });
        assert_eq!(
            usage(&reg, Detail::Summary),
            "Usage: [options]\n\nOptions:\n  -h, --help  show help (-h for a summary)\n"
        );
        assert_eq!(
            usage(&reg, Detail::Full),
            "Usage: [options]\n\nOptions:\n\n-h, --help\n  show help (-h for a summary)\n"
        );
    }

    #[test]
    fn about_after_parse_raises() {
        let err = eval(&[], r#"cli.parse() cli.about("x") return ''"#).unwrap_err();
        assert!(
            err.to_string().contains("already rendered"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn assert_true_is_a_no_op() {
        let got = eval(&[], r#"cli.parse() cli.assert(true, "unused") return "ok""#).unwrap();
        assert_eq!(got, "ok");
    }

    #[test]
    fn assert_false_exits_two_with_the_message() {
        let err = eval(
            &[],
            r#"cli.parse() cli.assert(false, "bad value") return ''"#,
        )
        .unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    #[test]
    fn assert_without_a_message_has_a_default() {
        let err = eval(&[], r#"cli.parse() cli.assert(false) return ''"#).unwrap_err();
        assert_eq!(exit_code(&err), Some(2));
    }

    #[test]
    fn usage_lists_both_sections() {
        let lua = lua(&["--help"]);
        let err = lua
            .load(
                r#"
                cli.opt("e/env=", "deployment target")
                cli.arg("host", "target machine")
                cli.parse()
                "#,
            )
            .exec()
            .unwrap_err();
        assert_eq!(exit_code(&err), Some(0));
    }

    fn code(argv: &[&str], src: &str) -> Option<i32> {
        eval(argv, src).err().and_then(|e| exit_code(&e))
    }

    #[test]
    fn a_value_option_does_not_swallow_a_flag() {
        let src = r#"local e = cli.opt("e/env=") local f = cli.opt("f/flag") cli.parse() return tostring(e())"#;
        assert_eq!(code(&["--env", "--flag"], src), Some(2));
        assert_eq!(code(&["-e", "--help"], src), Some(0), "help still answers");
        assert_eq!(eval(&["--env=--flag"], src).unwrap(), "--flag");
        assert_eq!(eval(&["-e=--flag"], src).unwrap(), "--flag");
    }

    #[test]
    fn negative_numbers_are_values() {
        let src = r#"local n = cli.arg("n") local e = cli.opt("e/env=") cli.parse() return n() .. "," .. tostring(e())"#;
        assert_eq!(eval(&["-5"], src).unwrap(), "-5,nil");
        assert_eq!(eval(&["-e", "-1.5", "-2"], src).unwrap(), "-2,-1.5");

        let digit = r#"local one = cli.opt("1") cli.parse() return tostring(one())"#;
        assert_eq!(eval(&["-1"], digit).unwrap(), "true");
    }

    #[test]
    fn short_and_long_equals_agree_on_an_empty_value() {
        let src = r#"local f = cli.opt("f/file=?") cli.parse() return "[" .. tostring(f()) .. "]""#;
        assert_eq!(eval(&["-f="], src).unwrap(), "[]");
        assert_eq!(eval(&["--file="], src).unwrap(), "[]");
        assert_eq!(eval(&["-f"], src).unwrap(), "[true]");
    }

    #[test]
    fn a_repeated_single_value_option_is_a_usage_error() {
        let src = r#"local e = cli.opt("e/env=") cli.parse() return e()"#;
        assert_eq!(code(&["-e", "a", "-e", "b"], src), Some(2));
        let many = r#"local e = cli.opt("e/env=+") cli.parse() return #e()"#;
        assert_eq!(eval(&["-e", "a", "-e", "b"], many).unwrap(), "2");
    }

    #[test]
    fn a_pcall_cannot_turn_an_exit_into_a_second_parse() {
        let src = r#"
            local e = cli.opt("e/env=")
            local ok1 = pcall(cli.parse)
            local ok2, err = pcall(cli.parse)
            return tostring(ok1) .. tostring(ok2)"#;
        assert_eq!(eval(&["--nope"], src).unwrap(), "falsefalse");
    }

    #[test]
    fn parse_takes_an_explicit_list() {
        let src = r#"local w = cli.arg("word") cli.parse({"hi"}) return w()"#;
        assert_eq!(eval(&["ignored", "args"], src).unwrap(), "hi");
        assert!(eval(&[], r#"cli.parse({1})"#).is_err());
    }

    #[test]
    fn help_beats_an_unknown_option() {
        let src = r#"cli.opt("e/env=") cli.parse() return ''"#;
        assert_eq!(code(&["--nope", "--help"], src), Some(0));
        assert_eq!(code(&["--nope"], src), Some(2));
    }

    #[test]
    fn a_near_miss_suggests_the_declared_option() {
        let mut reg = Registry {
            argv: vec!["--evn".into()],
            ..Default::default()
        };
        reg.opts.push(OptSpec {
            short: None,
            long: Some("env".into()),
            arity: Arity::Required,
            description: None,
            details: None,
            help: Help::No,
            extra: Extra::default(),
        });
        let err = scan_options(&mut reg).unwrap_err();
        assert!(err.contains("did you mean \"--env\""), "{err}");
        reg.argv = vec!["--zzzzzz".into()];
        assert!(!scan_options(&mut reg).unwrap_err().contains("did you mean"));
    }

    #[test]
    fn the_options_table_adds_default_required_and_choices() {
        let src = r#"
            local env = cli.opt("e/env=", "target", {default = "dev", choices = {"dev", "prod"}})
            local tag = cli.opt("t/tag=", "tag", {required = true, value_name = "tag"})
            local pos = cli.arg("mode?", "mode", {default = "fast", choices = {"fast", "slow"}})
            cli.parse()
            return env() .. "," .. tag() .. "," .. pos() .. "," .. env:count()"#;
        assert_eq!(eval(&["-t", "x"], src).unwrap(), "dev,x,fast,0");
        assert_eq!(
            eval(&["-t", "x", "-e", "prod", "slow"], src).unwrap(),
            "prod,x,slow,1"
        );
        assert_eq!(code(&[], src), Some(2), "a required option is missing");
        assert_eq!(code(&["-t", "x", "-e", "qa"], src), Some(2), "not a choice");
        assert_eq!(
            code(&["-t", "x", "medium"], src),
            Some(2),
            "positional not a choice"
        );
    }

    #[test]
    fn the_options_table_is_validated_at_the_declaration() {
        for bad in [
            r#"cli.opt("v/verbose", "", {default = "x"})"#,
            r#"cli.opt("e/env=", "", {required = true, default = "x"})"#,
            r#"cli.opt("e/env=", "", {default = "x", choices = {"a"}})"#,
            r#"cli.opt("e/env=", "", {bogus = 1})"#,
            r#"cli.arg("a", "", {default = "x"})"#,
        ] {
            assert!(eval(&[], &format!("{bad} return ''")).is_err(), "{bad}");
        }
    }

    #[test]
    fn help_shows_value_names_and_notes() {
        let mut reg = Registry::default();
        reg.opts.push(OptSpec {
            short: Some('e'),
            long: Some("env".into()),
            arity: Arity::Required,
            description: Some("target".into()),
            details: None,
            help: Help::No,
            extra: Extra {
                default: Some("dev".into()),
                choices: vec!["dev".into(), "prod".into()],
                value_name: Some("target".into()),
                ..Extra::default()
            },
        });
        let text = usage(&reg, Detail::Summary);
        assert!(
            text.contains("-e, --env=<target>  target [choices: dev, prod] [default: dev]"),
            "{text}"
        );
    }

    #[test]
    fn assert_requires_a_boolean() {
        assert_eq!(
            code(&[], r#"cli.parse() cli.assert(false) return ''"#),
            Some(2)
        );
        assert_eq!(
            code(&[], r#"cli.parse() cli.assert(nil) return ''"#),
            Some(2)
        );
        let err = eval(&[], r#"cli.parse() cli.assert("yes") return ''"#).unwrap_err();
        assert!(err.to_string().contains("expects a boolean"), "{err}");
        assert!(eval(&[], r#"cli.parse() cli.assert(1) return ''"#).is_err());
    }
}
