use std::cell::RefCell;
use std::collections::HashMap;

use dotenvito::{
    Binding, Document, Duplicates, EditError, Entry, EntryId, ExpandError, NewValue, ParseError,
    ParseErrorKind, Precedence, Quote, QuoteStyle, Resolved, Resolver, Scope,
};
use mlua::{
    AnyUserData, Lua, LuaSerdeExt, MetaMethod, Table, UserData, UserDataMethods, Value as LuaValue,
};

use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::fmtpath;
use crate::scripting::opts::{Kind, Opts, Spec};

const DIALECTS: &[&str] = &["strict", "compose", "node", "systemd", "posix"];

const READ_SPEC: &[Spec] = &[
    ("dialect", Kind::Enum(DIALECTS)),
    ("duplicates", Kind::Enum(&["error", "first", "last"])),
    ("expand", Kind::EnumOrFalse(&["earlier", "any"])),
    ("env", Kind::StrMap),
    ("precedence", Kind::Enum(&["file", "env"])),
];

const EDIT_SPEC: &[Spec] = &[
    ("line", Kind::Int(1)),
    (
        "quote",
        Kind::Enum(&["auto", "unquoted", "single", "double", "backtick"]),
    ),
];

fn rt(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

#[derive(Clone)]
struct ReadOpts {
    dialect: dotenvito::Dialect,
    duplicates: Duplicates,
    expand: Option<Scope>,
    env: Option<HashMap<String, String>>,
    precedence: Option<Precedence>,
}

impl ReadOpts {
    fn read(who: &str, opts: Option<LuaValue>) -> mlua::Result<ReadOpts> {
        let t = Opts::read(who, opts, READ_SPEC)?;
        let o = ReadOpts {
            dialect: match t.str("dialect") {
                None | Some("strict") => dotenvito::Dialect::strict(),
                Some("compose") => dotenvito::Dialect::compose(),
                Some("node") => dotenvito::Dialect::node(),
                Some("systemd") => dotenvito::Dialect::systemd(),
                _ => dotenvito::Dialect::posix(),
            },
            duplicates: match t.str("duplicates") {
                Some("first") => Duplicates::First,
                Some("last") => Duplicates::Last,
                _ => Duplicates::Error,
            },
            expand: match t.str("expand") {
                Some("earlier") => Some(Scope::Earlier),
                Some("any") => Some(Scope::Any),
                _ => None,
            },
            env: t.str_map("env").cloned(),
            precedence: match t.str("precedence") {
                Some("file") => Some(Precedence::File),
                Some("env") => Some(Precedence::Env),
                _ => None,
            },
        };
        if o.env.is_some() && o.precedence.is_none() {
            return Err(rt(format!(
                "{who}: `env` needs `precedence` = \"file\" (the file wins, the env fills gaps) \
                 or \"env\" (the env wins what references see); it is not guessed"
            )));
        }
        if (o.env.is_some() || o.precedence.is_some()) && o.expand.is_none() {
            return Err(rt(format!(
                "{who}: `env` and `precedence` only matter to references: set `expand` = \"earlier\" or \"any\""
            )));
        }
        Ok(o)
    }

    fn resolver(&self, scope: Scope) -> Resolver<'_> {
        let mut r = Resolver::new(scope).duplicates(self.duplicates);
        if let (Some(env), Some(p)) = (&self.env, self.precedence) {
            r = r.with_env(env, p);
        }
        r
    }

    fn resolve(&self, who: &str, doc: &Document) -> mlua::Result<dotenvito::Resolution> {
        let scope = self.expand.expect("expand is set");
        doc.resolve(&self.resolver(scope))
            .map_err(|e| rt(format!("{who}: {}", expand_error(&e))))
    }

    fn resolve_entry(
        &self,
        who: &str,
        doc: &Document,
        id: EntryId,
        scope: Scope,
    ) -> mlua::Result<Resolved> {
        doc.resolve_entry(id, &self.resolver(scope))
            .map_err(|e| rt(format!("{who}: {}", expand_error(&e))))
    }
}

fn at(l: &dotenvito::Location) -> String {
    format!("line {}, column {}", l.line, l.column)
}

fn expand_error(e: &ExpandError) -> String {
    match e {
        ExpandError::Unset { name, at: l } => format!("{}: `{name}` is not set", at(l)),
        ExpandError::Required {
            name,
            message,
            at: l,
        } => format!("{}: `{name}` is required: {message}", at(l)),
        ExpandError::Cycle { path, at: l } => {
            let hint = if path.len() == 2 {
                " (a self-reference needs `expand = \"earlier\"`)"
            } else {
                ""
            };
            format!(
                "{}: variables refer to each other: {}{hint}",
                at(l),
                path.join(" -> ")
            )
        }
        ExpandError::DuplicateKey(d) => dup_text(d),
        ExpandError::TooDeep { at: l } => format!("{}: references nest too deeply", at(l)),
    }
}

fn parse_kind(k: &ParseErrorKind) -> String {
    use ParseErrorKind::*;
    let c = fmtpath::describe_char;
    match k {
        BomNotAllowed => "a byte-order mark is not allowed".to_string(),
        StrayCarriageReturn => "a carriage return must be followed by a newline".to_string(),
        ExportNotAllowed => "`export` is not allowed".to_string(),
        ExpectedKey { found: Some(ch) } => format!("expected a key, found {}", c(*ch)),
        ExpectedKey { found: None } => "expected a key".to_string(),
        InvalidKeyChar { ch } => format!("{} is not allowed in a key", c(*ch)),
        BareKeyNotAllowed => "a key without `=` is not allowed".to_string(),
        SpaceBeforeEquals => "whitespace before `=` is not allowed".to_string(),
        SpaceAfterEquals => "whitespace after `=` is not allowed".to_string(),
        ExpectedEquals { found } => format!("expected `=`, found {}", c(*found)),
        QuoteNotEnabled { quote } => format!("{} quotes are not enabled", c(*quote)),
        UnterminatedQuote { quote } => format!("unterminated {} quote", c(*quote)),
        MultilineNotAllowed => "a newline is not allowed in this value".to_string(),
        TextAfterQuote => "unexpected text after the closing quote".to_string(),
        UnknownEscape { ch } => format!("unknown escape `\\{}`", ch.escape_debug()),
        InvalidDollar => "a `$` must start `$NAME` or `${NAME}`".to_string(),
        InvalidExpansion => "invalid `${...}` expansion".to_string(),
        UnterminatedExpansion => "unterminated `${...}` expansion".to_string(),
        OperatorNotAllowed => "`${NAME<operator>word}` is not allowed".to_string(),
        AssignmentNotSupported => {
            "`${NAME:=word}` assigns to the environment and is not supported".to_string()
        }
        DanglingContinuation => "a continuation backslash on the last line".to_string(),
    }
}

fn unrepresentable(u: &dotenvito::Unrepresentable) -> String {
    use dotenvito::Unrepresentable as U;
    match u {
        U::ControlCharacter(ch) => format!(
            "control character {} cannot be written",
            fmtpath::describe_char(*ch)
        ),
        U::Newline => "the dialect does not allow a newline here".to_string(),
        U::NoEscape(ch) => format!(
            "{} cannot be escaped in this dialect",
            fmtpath::describe_char(*ch)
        ),
        U::NoSuitableQuote => "no quote style can hold this value in this dialect".to_string(),
        U::ExpansionUnavailable => {
            "this dialect cannot express a variable reference here".to_string()
        }
        U::InvalidVariableName(n) => format!("{n:?} is not a valid variable name"),
        U::BareKeysNotAllowed => "the dialect does not allow keys without a value".to_string(),
    }
}

fn dup_text(d: &dotenvito::DuplicateKey) -> String {
    let lines: Vec<String> = d.lines.iter().map(|l| l.to_string()).collect();
    format!(
        "key `{}` is defined {} times (lines {}); pass `duplicates` = \"first\" or \"last\" to \
         choose, or use `c:get_all(key)` / `c:entries()`",
        d.key,
        d.lines.len(),
        lines.join(", ")
    )
}

fn parse_doc(who: &str, text: &str, opts: &ReadOpts) -> mlua::Result<Document> {
    dotenvito::parse(text, &opts.dialect).map_err(|e: ParseError| {
        let presets: [(&str, dotenvito::Dialect); 5] = [
            ("strict", dotenvito::Dialect::strict()),
            ("compose", dotenvito::Dialect::compose()),
            ("node", dotenvito::Dialect::node()),
            ("systemd", dotenvito::Dialect::systemd()),
            ("posix", dotenvito::Dialect::posix()),
        ];
        let mut whole = Vec::new();
        let mut line_only = Vec::new();
        for (n, d) in &presets {
            if *d == opts.dialect {
                continue;
            }
            match dotenvito::parse(text, d) {
                Ok(_) => whole.push(format!("\"{n}\"")),
                Err(x) if x.location.line > e.location.line => {
                    line_only.push(format!("\"{n}\" (fails later at line {})", x.location.line));
                }
                Err(_) => {}
            }
        }
        let mut hint = String::new();
        if !whole.is_empty() {
            hint = format!(" (`dialect` = {} reads it)", whole.join(" or "));
        } else if !line_only.is_empty() {
            hint = format!(
                " (`dialect` = {} gets past this line)",
                line_only.join(" or ")
            );
        }
        rt(format!(
            "{who}: {}: {}{hint}",
            at(&e.location),
            parse_kind(&e.kind)
        ))
    })
}

fn text_arg(who: &str, s: &mlua::LuaString) -> mlua::Result<String> {
    match std::str::from_utf8(&s.as_bytes()) {
        Ok(t) => Ok(t.to_string()),
        Err(e) => {
            let bytes = s.as_bytes();
            let at = e.valid_up_to();
            let line = bytes[..at].iter().filter(|b| **b == b'\n').count() + 1;
            let col = at
                - bytes[..at]
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |i| i + 1)
                + 1;
            Err(rt(format!(
                "{who}: line {line}, column {col}: text is not valid UTF-8"
            )))
        }
    }
}

fn literal_value(lua: &Lua, who: &str, e: &Entry<'_>) -> mlua::Result<LuaValue> {
    match e.literal() {
        Ok(None) => Ok(lua.null()),
        Ok(Some(s)) => Ok(LuaValue::String(lua.create_string(s)?)),
        Err(x) => Err(rt(format!(
            "{who}: the value of `{}` (line {}) contains variable references; pass `expand` = \
             \"earlier\" or \"any\" to resolve them, use a dialect with expansion off (`node`, \
             `systemd`), or single-quote the value",
            x.key, x.line
        ))),
    }
}

fn resolved_value(lua: &Lua, r: Option<&Resolved>) -> mlua::Result<LuaValue> {
    match r {
        Some(Resolved::Set(s)) => Ok(LuaValue::String(lua.create_string(s)?)),
        _ => Ok(lua.null()),
    }
}

fn table_of(lua: &Lua, who: &str, doc: &Document, o: &ReadOpts) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    let resolved = if o.expand.is_some() {
        Some(o.resolve(who, doc)?)
    } else {
        None
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    for e in doc.entries() {
        let key = e.key();
        let n = seen.entry(key.to_string()).or_insert(0);
        *n += 1;
        if *n > 1 {
            match o.duplicates {
                Duplicates::Error => {
                    let d = doc.get(key).expect_err("a repeated key");
                    return Err(rt(format!("{who}: {}", dup_text(&d))));
                }
                Duplicates::First => continue,
                Duplicates::Last => {}
            }
        }
        let v = match &resolved {
            Some(r) => resolved_value(lua, r.get(key))?,
            None => literal_value(lua, who, &e)?,
        };
        out.set(key, v)?;
    }
    Ok(out)
}

fn new_value<'a>(who: &str, v: &'a LuaValue, buf: &'a mut String) -> mlua::Result<NewValue<'a>> {
    match v {
        LuaValue::String(s) => {
            *buf = s
                .to_str()
                .map_err(|_| rt(format!("{who}: the value is not valid UTF-8")))?
                .to_string();
        }
        LuaValue::Integer(i) => *buf = i.to_string(),
        LuaValue::Number(n) => {
            *buf = if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        LuaValue::Boolean(b) => *buf = b.to_string(),
        LuaValue::LightUserData(_) => return Ok(NewValue::Bare),
        other => {
            return Err(rt(format!(
                "{who}: a dotenv value is a string, number, boolean or `null` (a bare key), got {}",
                other.type_name()
            )));
        }
    }
    Ok(NewValue::Literal(buf))
}

fn quote_style(q: QuoteStyle) -> &'static str {
    match q {
        QuoteStyle::Unquoted => "unquoted",
        QuoteStyle::Single => "single",
        QuoteStyle::Double => "double",
        QuoteStyle::Backtick => "backtick",
    }
}

fn edit_error(who: &str, e: &EditError) -> mlua::Error {
    let msg = match e {
        EditError::DuplicateKey(d) => format!(
            "key `{}` is defined {} times (lines {}); pass `{{line = n}}` to pick one",
            d.key,
            d.lines.len(),
            d.lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        EditError::InvalidKey { key } => format!("{key:?} is not a valid key in this dialect"),
        EditError::NotFound { key } => format!("key `{key}` is not in the document"),
        EditError::UnknownEntry => "the entry is not in the document".to_string(),
        EditError::Unrepresentable(u) => unrepresentable(u),
        EditError::InvalidRaw { reason, cause } => match cause {
            Some(k) => format!("invalid raw value: {}", parse_kind(k)),
            None => format!("invalid raw value: {reason}"),
        },
        EditError::Internal { .. } => "internal error: the edit failed its own check and was \
             not made (please report it with the file and the call)"
            .to_string(),
    };
    rt(format!("{who}: {msg}"))
}

struct Cursor {
    doc: RefCell<Document>,
    opts: ReadOpts,
}

impl Cursor {
    fn pick(&self, who: &str, key: &str, line: Option<usize>) -> mlua::Result<Option<EntryId>> {
        let doc = self.doc.borrow();
        if let Some(n) = line {
            return match doc.entries().find(|e| e.line() == n && e.key() == key) {
                Some(e) => Ok(Some(e.id())),
                None => Err(rt(format!("{who}: `{key}` is not defined on line {n}"))),
            };
        }
        match doc.get(key) {
            Ok(e) => Ok(e.map(|e| e.id())),
            Err(d) => Err(rt(format!(
                "{who}: key `{}` is defined {} times (lines {}); pass `{{line = n}}` to pick one",
                d.key,
                d.lines.len(),
                d.lines
                    .iter()
                    .map(|l| l.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

fn edit_opts(who: &str, t: Option<LuaValue>) -> mlua::Result<(Option<usize>, Quote)> {
    let o = Opts::read(who, t, EDIT_SPEC)?;
    let quote = match o.str("quote") {
        Some("unquoted") => Quote::Unquoted,
        Some("single") => Quote::Single,
        Some("double") => Quote::Double,
        Some("backtick") => Quote::Backtick,
        _ => Quote::Auto,
    };
    Ok((o.int("line"), quote))
}

impl UserData for Cursor {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "c");

        methods.add_method("get", |lua, this, key: String| {
            let who = "dotenv.edit: get";
            let doc = this.doc.borrow();
            let entry = match this.opts.duplicates {
                Duplicates::Error => doc
                    .get(&key)
                    .map_err(|d| rt(format!("{who}: {}", dup_text(&d))))?,
                Duplicates::First => doc.get_first(&key),
                Duplicates::Last => doc.get_last(&key),
            };
            let Some(e) = entry else {
                return Ok(LuaValue::Nil);
            };
            if let Some(scope) = this.opts.expand {
                let v = this.opts.resolve_entry(who, &doc, e.id(), scope)?;
                resolved_value(lua, Some(&v))
            } else {
                literal_value(lua, who, &e)
            }
        });

        methods.add_method("get_all", |lua, this, key: String| {
            let who = "dotenv.edit: get_all";
            let doc = this.doc.borrow();
            let out = lua.create_table()?;
            for (i, e) in doc.get_all(&key).iter().enumerate() {
                let v = if this.opts.expand.is_some() {
                    let r = this.opts.resolve_entry(who, &doc, e.id(), Scope::Any)?;
                    resolved_value(lua, Some(&r))?
                } else {
                    literal_value(lua, who, e)?
                };
                out.set(i + 1, v)?;
            }
            Ok(super::codec::array(lua, out))
        });
        methods.add_method("has", |_, this, key: String| {
            Ok(this.doc.borrow().contains(&key))
        });

        methods.add_method("keys", |lua, this, ()| {
            let doc = this.doc.borrow();
            let keys: Vec<String> = doc.entries().map(|e| e.key().to_string()).collect();
            Ok(super::codec::array(lua, lua.create_sequence_from(keys)?))
        });

        methods.add_method("entries", |lua, this, ()| {
            let doc = this.doc.borrow();
            let out = lua.create_table()?;
            for (i, e) in doc.entries().enumerate() {
                let t = lua.create_table()?;
                t.set("key", e.key())?;
                t.set("line", e.line())?;
                t.set("exported", e.is_exported())?;
                match e.binding() {
                    Binding::Bare => t.set("bare", true)?,
                    Binding::Assigned(_) => {
                        t.set("bare", false)?;
                        match e.literal() {
                            Ok(Some(s)) => t.set("value", s)?,
                            Ok(None) => {}
                            Err(_) => t.set("has_expansion", true)?,
                        }
                    }
                }

                t.set("multiline", e.end_line() > e.line())?;
                if let Some(q) = e.quote_style() {
                    t.set("quote", quote_style(q))?;
                }
                if let Some(c) = e.comment() {
                    t.set("comment", c)?;
                }
                out.set(i + 1, t)?;
            }
            Ok(super::codec::array(lua, out))
        });

        methods.add_method("parse", |lua, this, ()| {
            table_of(lua, "dotenv.edit: parse", &this.doc.borrow(), &this.opts)
        });

        methods.add_function(
            "set",
            |_, (ud, key, value, opts): (AnyUserData, String, LuaValue, Option<LuaValue>)| {
                let who = "dotenv.edit: set";
                let (line, quote) = edit_opts(who, opts)?;
                {
                    let this = ud.borrow::<Cursor>()?;
                    let mut buf = String::new();
                    let v = new_value(who, &value, &mut buf)?;
                    let id = this.pick(who, &key, line)?;
                    let mut doc = this.doc.borrow_mut();
                    match id {
                        Some(id) => doc.set_at(id, v, quote),
                        None => doc.set_styled(&key, v, quote),
                    }
                    .map_err(|e| edit_error(who, &e))?;
                }
                Ok(ud)
            },
        );

        methods.add_function(
            "set_raw",
            |_, (ud, key, text, opts): (AnyUserData, String, String, Option<LuaValue>)| {
                let who = "dotenv.edit: set_raw";
                let (line, _) = edit_opts(who, opts)?;
                {
                    let this = ud.borrow::<Cursor>()?;
                    let id = this.pick(who, &key, line)?;
                    let mut doc = this.doc.borrow_mut();
                    match id {
                        Some(id) => doc.set_at(id, NewValue::Raw(&text), Quote::Auto),
                        None => doc.set_styled(&key, NewValue::Raw(&text), Quote::Auto),
                    }
                    .map_err(|e| edit_error(who, &e))?;
                }
                Ok(ud)
            },
        );

        methods.add_function(
            "remove",
            |_, (ud, key, opts): (AnyUserData, String, Option<LuaValue>)| {
                let who = "dotenv.edit: remove";
                let (line, _) = edit_opts(who, opts)?;
                {
                    let this = ud.borrow::<Cursor>()?;
                    let Some(id) = this.pick(who, &key, line)? else {
                        return Err(rt(format!("{who}: key `{key}` is not in the document")));
                    };
                    this.doc
                        .borrow_mut()
                        .remove_at(id)
                        .map_err(|e| edit_error(who, &e))?;
                }
                Ok(ud)
            },
        );
        methods.add_method("to_string", |_, this, ()| Ok(this.doc.borrow().to_string()));
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(this.doc.borrow().to_string())
        });
    }
}

pub fn register(lua: &Lua) -> mlua::Result<()> {
    let module = lua.create_table()?;

    module.set(
        "parse",
        lua.function(
            "dotenv.parse",
            |lua, (text, opts): (mlua::LuaString, Option<LuaValue>)| {
                let text = text_arg("dotenv.parse", &text)?;
                let opts = ReadOpts::read("dotenv.parse", opts)?;
                let doc = parse_doc("dotenv.parse", &text, &opts)?;
                table_of(lua, "dotenv.parse", &doc, &opts)
            },
        )?,
    )?;

    module.set(
        "edit",
        lua.function(
            "dotenv.edit",
            |lua, (text, opts): (mlua::LuaString, Option<LuaValue>)| {
                let text = text_arg("dotenv.edit", &text)?;
                let opts = ReadOpts::read("dotenv.edit", opts)?;
                let doc = parse_doc("dotenv.edit", &text, &opts)?;
                lua.create_userdata(Cursor {
                    doc: RefCell::new(doc),
                    opts,
                })
            },
        )?,
    )?;

    module.set(
        "to_string",
        lua.function(
            "dotenv.to_string",
            |_, (data, opts): (Table, Option<LuaValue>)| {
                let who = "dotenv.to_string";
                let opts = ReadOpts::read(who, opts)?;
                if opts.expand.is_some() || opts.env.is_some() {
                    return Err(rt(format!(
                        "{who}: `expand`, `env` and `precedence` are for reading"
                    )));
                }
                let mut pairs: Vec<(String, LuaValue)> = Vec::new();
                for p in data.pairs::<LuaValue, LuaValue>() {
                    match p? {
                        (LuaValue::String(k), v) => pairs.push((k.to_str()?.to_string(), v)),
                        (k, _) => {
                            return Err(rt(format!(
                                "{who}: keys are strings, got {}",
                                k.type_name()
                            )));
                        }
                    }
                }
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                let mut doc = parse_doc(who, "", &opts)?;
                for (k, v) in &pairs {
                    let mut buf = String::new();
                    let nv = new_value(who, v, &mut buf)?;
                    doc.set(k, nv)
                        .map_err(|e| edit_error(&format!("{who}: `{k}`"), &e))?;
                }
                Ok(doc.to_string())
            },
        )?,
    )?;

    lua.globals().set("dotenv", module)?;
    Ok(())
}
