use itocore::{
    AmbiguousKey, CommentError, CommentErrorKind, CommentSlot, IndexOutOfRange, InputKind,
    InvalidInput, KeyBuf, KeyExists, KeyTypeMismatch, NodeKind, NotFound, Occurrence, SegBuf,
    TooWide, TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey, WrongKind,
};
use mlua::{Lua, LuaSerdeExt, Table, Value as LuaValue};

use crate::scripting::datum;
use crate::scripting::opts::int_of;
use crate::scripting::value::Value;

pub(crate) fn element(
    lua: &Lua,
    v: &LuaValue,
    pos: usize,
    documents: bool,
    format: Format,
) -> Result<SegBuf, String> {
    match v {
        LuaValue::String(s) => match s.to_str() {
            Ok(s) => Ok(SegBuf::Key(KeyBuf::String(s.to_string()))),
            Err(_) => Err(format!("element {pos} is not valid UTF-8")),
        },
        LuaValue::Table(t) => table_element(lua, t, pos, documents, format),
        LuaValue::UserData(ud) => match datum::node_of(ud) {
            Some(node) => node
                .to_value()
                .map_err(|m| m.to_string())
                .and_then(|v| key_of_value(&v))
                .map(SegBuf::Key)
                .map_err(|why| format!("element {pos}: {why}")),
            None => Err(format!("element {pos} is of type userdata")),
        },
        other => match int_of(other) {
            Some(n) if n >= 1 => Ok(SegBuf::Index(n as usize - 1)),
            Some(n) => Err(format!(
                "element {pos} is {n}; a position is an integer >= 1"
            )),
            None => Err(format!(
                "element {pos} is {}",
                match other {
                    LuaValue::Number(n) => format!("the number {n}"),
                    o => format!("of type {}", o.type_name()),
                }
            )),
        },
    }
}

fn table_element(
    _lua: &Lua,
    t: &Table,
    pos: usize,
    documents: bool,
    format: Format,
) -> Result<SegBuf, String> {
    let mut fields = Vec::new();
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(|e| e.to_string())?;
        fields.push(match k {
            LuaValue::String(s) => s.to_string_lossy().to_string(),
            other => format!("[{}]", other.type_name()),
        });
    }
    let shape = if documents {
        "a path element is a string key, a position (integer >= 1), a typed scalar \
         (yaml.int(200), yaml.bool(true), ...) or, first, {document = n}"
    } else {
        "a path element is a string key, a position (integer >= 1) or a typed scalar \
         (yaml.int(200), yaml.bool(true), ...)"
    };
    match fields.as_slice() {
        [f] if f == "document" && documents => {
            if pos != 1 {
                return Err(format!(
                    "element {pos} is {{document = n}}, which is only allowed as the first element"
                ));
            }
            let v: LuaValue = t.raw_get("document").map_err(|e| e.to_string())?;
            match int_of(&v) {
                Some(n) if n >= 1 => Ok(SegBuf::Document(n as usize - 1)),
                _ => Err(format!(
                    "element 1: `document` must be an integer >= 1, got {}",
                    describe_lua(&v)
                )),
            }
        }

        [f] if f == "key" && matches!(format, Format::Yaml) => Err(format!(
            "element {pos} is {{key = v}}, which is gone: write the key as a typed value \
             (yaml.int(200), yaml.bool(true), yaml.null(), yaml.float(1.5)) or a string; {shape}"
        )),
        _ => Err(format!(
            "element {pos} is a table with the fields {{{}}}; {shape}",
            fields.join(", ")
        )),
    }
}

pub(crate) fn key_of_value(v: &Value) -> Result<KeyBuf, String> {
    match v.unhinted() {
        Value::Str(s) => Ok(KeyBuf::String(s.clone())),
        Value::Int(i) => Ok(KeyBuf::Integer(*i)),
        Value::BigInt { value: Some(i), .. } => Ok(KeyBuf::Integer(*i)),
        Value::BigInt { spelling, .. } => Err(format!(
            "the integer {spelling} is beyond 64 bits and cannot be a key in a path"
        )),
        Value::Bool(b) => Ok(KeyBuf::Bool(*b)),
        Value::Null => Ok(KeyBuf::Null),
        Value::Float(f) if f.is_nan() => Err("a NaN cannot be a key in a path".to_string()),
        Value::Float(f) => Ok(KeyBuf::Float(*f)),
        Value::Array(_) | Value::Object(_) | Value::Typed(_) | Value::BigFloat(_) => Err(
            "only a string or a typed scalar (yaml.int(200), yaml.bool(true), yaml.null(), \
             yaml.float(1.5)) can be a key; a key that is a sequence or a mapping is reached \
             by its position"
                .to_string(),
        ),
    }
}

pub(crate) fn key_value(lua: &Lua, key: &KeyBuf) -> mlua::Result<LuaValue> {
    let v = match key {
        KeyBuf::String(s) => return Ok(LuaValue::String(lua.create_string(s)?)),
        KeyBuf::Integer(i) => Value::Int(*i),
        KeyBuf::Float(f) => Value::Float(*f),
        KeyBuf::Bool(b) => Value::Bool(*b),
        _ => Value::Null,
    };
    Ok(LuaValue::UserData(datum::made(
        lua,
        v,
        datum::Fmt::Yaml,
        "yaml.edit",
    )?))
}

pub(crate) fn path_value(lua: &Lua, path: &[SegBuf]) -> mlua::Result<Table> {
    let out = lua.create_table_with_capacity(path.len(), 0)?;
    for (i, seg) in path.iter().enumerate() {
        let v = match seg {
            SegBuf::Key(k) => key_value(lua, k)?,
            SegBuf::Index(n) => LuaValue::Integer(*n as i64 + 1),
            SegBuf::Document(n) => {
                let t = lua.create_table()?;
                t.raw_set("document", *n as i64 + 1)?;
                LuaValue::Table(t)
            }
            #[allow(unreachable_patterns)]
            _ => LuaValue::Nil,
        };
        out.raw_set(i + 1, v)?;
    }
    out.set_metatable(Some(lua.array_metatable()))?;
    Ok(out)
}

pub(crate) fn key_arg(_lua: &Lua, v: &LuaValue) -> Option<Result<KeyBuf, String>> {
    match v {
        LuaValue::String(s) => Some(
            s.to_str()
                .map(|s| KeyBuf::String(s.to_string()))
                .map_err(|_| "the key is not valid UTF-8".to_string()),
        ),
        LuaValue::UserData(ud) => Some(match datum::node_of(ud) {
            Some(node) => node
                .to_value()
                .map_err(|m| m.to_string())
                .and_then(|v| key_of_value(&v)),
            None => Err("a key is a string or a typed scalar (yaml.int(200), ...)".to_string()),
        }),
        _ => None,
    }
}

fn describe_lua(v: &LuaValue) -> String {
    match v {
        LuaValue::Nil => "nil".to_string(),
        LuaValue::Number(n) => n.to_string(),
        LuaValue::Integer(i) => i.to_string(),
        other => other.type_name().to_string(),
    }
}

pub(crate) fn lua_key(key: &KeyBuf) -> String {
    match key {
        KeyBuf::String(s) => format!("{s:?}"),
        KeyBuf::Integer(n) => format!("yaml.int({n})"),
        KeyBuf::Float(x) => format!("yaml.float({x:?})"),
        KeyBuf::Bool(b) => format!("yaml.bool({b})"),
        _ => "yaml.null()".to_string(),
    }
}

pub(crate) fn lua_path(path: &[SegBuf]) -> String {
    let parts: Vec<String> = path
        .iter()
        .map(|seg| match seg {
            SegBuf::Key(k) => lua_key(k),
            SegBuf::Index(i) => (i + 1).to_string(),
            SegBuf::Document(n) => format!("{{document = {}}}", n + 1),
            #[allow(unreachable_patterns)]
            _ => String::new(),
        })
        .collect();
    format!("{{{}}}", parts.join(", "))
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn render(path: &[SegBuf]) -> String {
    if path.is_empty() {
        return "the root".to_string();
    }
    let mut out = String::new();
    for seg in path {
        match seg {
            SegBuf::Document(d) => out.push_str(&format!("document {}", d + 1)),
            SegBuf::Index(i) => out.push_str(&format!("[{}]", i + 1)),
            SegBuf::Key(KeyBuf::String(k)) if is_ident(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(k);
            }
            SegBuf::Key(k) => out.push_str(&format!("[{}]", lua_key(k))),
            _ => out.push_str("[?]"),
        }
    }
    out
}

pub(crate) fn located(message: &str, text: &str, offset: usize) -> String {
    let at = itocore::text_size(offset.min(text.len()));
    let (line, col) = itocore::line_col(at, text);
    format!("{message} at line {line}, column {}", col + 1)
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub text: Option<&'a str>,

    pub input: Option<&'a str>,

    pub at: Option<&'a [SegBuf]>,

    pub removing: bool,
}

impl<'a> Ctx<'a> {
    pub(crate) fn doc(text: &'a str) -> Self {
        Ctx {
            text: Some(text),
            ..Ctx::default()
        }
    }

    pub(crate) fn at(path: &'a [SegBuf]) -> Self {
        Ctx {
            at: Some(path),
            ..Ctx::default()
        }
    }

    pub(crate) fn and_doc(self, text: &'a str) -> Self {
        Ctx {
            text: Some(text),
            ..self
        }
    }

    pub(crate) fn and_input(self, text: &'a str) -> Self {
        Ctx {
            input: Some(text),
            ..self
        }
    }

    pub(crate) fn and_removing(self, removing: bool) -> Self {
        Ctx { removing, ..self }
    }
}

#[derive(Clone, Copy)]
pub enum Format {
    Json,
    Yaml,
    Toml,
    Hcl,
}

impl Format {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Format::Json => "JSON",
            Format::Yaml => "YAML",
            Format::Toml => "TOML",
            Format::Hcl => "HCL",
        }
    }

    fn comment_syntax(self) -> &'static str {
        match self {
            Format::Json => "a `//` or `/* */` comment",
            Format::Yaml | Format::Toml => "a `#` comment",
            Format::Hcl => "a `#`, `//` or `/* */` comment",
        }
    }

    fn noun(self, kind: NodeKind) -> &'static str {
        match (self, kind) {
            (Format::Json | Format::Hcl, NodeKind::Mapping) => "an object",
            (Format::Toml, NodeKind::Mapping) => "a table",
            (Format::Json | Format::Toml, NodeKind::Sequence) => "an array",
            (Format::Hcl, NodeKind::Sequence) => "a tuple",
            (_, kind) => kind.noun(),
        }
    }
}

pub(crate) enum Piece<'a> {
    NotFound(&'a NotFound),
    IndexOutOfRange(&'a IndexOutOfRange),
    WrongKind(&'a WrongKind),
    KeyTypeMismatch(&'a KeyTypeMismatch),
    KeyExists(&'a KeyExists),

    Ambiguous {
        path: &'a [SegBuf],
        key: String,
        first: Occurrence,
        second: Occurrence,
    },
    InvalidInput(&'a InvalidInput),
    UnsupportedKey(&'a UnsupportedKey),
    Unrepresentable(&'a Unrepresentable),
    Comment(&'a CommentError),
    Trivia(&'a TriviaError),
    TooWide(&'a TooWide),

    Internal,
}

pub(crate) trait AsPiece {
    fn piece(&self) -> Option<Piece<'_>>;
}

pub(crate) fn message(format: Format, piece: Piece<'_>, cx: Ctx<'_>) -> String {
    let text = cx.text;
    let editing = |msg: String| match cx.at {
        Some(at) => format!("{msg} (editing {})", render(at)),
        None => msg,
    };
    match piece {
        Piece::NotFound(e) => format!("nothing at {}", render(&e.path)),
        Piece::IndexOutOfRange(e) => format!(
            "index {} is out of range for the {} items at {}",
            e.index + 1,
            e.len,
            render(&e.path)
        ),
        Piece::WrongKind(e) => {
            let expected: Vec<&str> = e.expected.iter().map(|k| format.noun(*k)).collect();
            format!(
                "{}: expected {}, found {}",
                render(&e.path),
                expected.join(" or "),
                format.noun(e.found)
            )
        }
        Piece::KeyTypeMismatch(e) => key_type_mismatch(e),
        Piece::KeyExists(e) => format!(
            "key {} already exists at {}",
            lua_key(&e.key),
            render(&e.path)
        ),
        Piece::Ambiguous {
            path,
            key,
            first,
            second,
        } => {
            let positions = match (first.index, second.index) {
                (Some(a), Some(b)) => format!(" ({} or {} in its place in the path)", a + 1, b + 1),
                _ => String::new(),
            };
            format!(
                "key {key} occurs more than once at {} ({} and {}); address one by its position{positions}",
                render(path),
                occurrence(&first, text),
                occurrence(&second, text)
            )
        }
        Piece::InvalidInput(e) => editing(invalid_input(e, cx.input)),
        Piece::UnsupportedKey(e) => format!(
            "{} keys are strings, so the {} key {} names nothing; use the string key {:?}",
            e.format,
            e.key.kind(),
            lua_key(&e.key),
            e.key.as_key().canonical_text()
        ),
        Piece::Unrepresentable(e) => editing(format!("not possible here: {}", e.reason)),
        Piece::Comment(e) => editing(comment_error(format, e, cx.removing)),
        Piece::Trivia(e) => editing(trivia_error(format, e)),
        Piece::TooWide(e) => format!(
            "{} {} is too wide: the limit is {}",
            e.option, e.width, e.max
        ),
        Piece::Internal => editing(
            "internal error: the edit failed its own check and was not made (please report it \
             with the document and the call)"
                .to_string(),
        ),
    }
}

fn invalid_input(e: &InvalidInput, input: Option<&str>) -> String {
    let kind = match e.kind {
        InputKind::Name => "name",
        InputKind::Value => "value",
        InputKind::Comment => "comment",
        InputKind::Path => "path",
        InputKind::Options => "option",
        _ => "input",
    };
    let mut out = format!("invalid {kind}");

    if let (Some(t), false) = (&e.text, e.kind == InputKind::Path) {
        out.push_str(&format!(" {t:?}"));
    }
    out.push_str(": ");
    out.push_str(&e.reason);
    if let (Some(o), Some(input)) = (e.offset, input) {
        let (line, col) = itocore::line_col(o.min(itocore::text_size(input.len())), input);
        out.push_str(&format!(
            " (at line {line}, column {} of the text)",
            col + 1
        ));
    }
    out
}

fn comment_method(slot: CommentSlot, removing: bool) -> &'static str {
    let (_, set, remove) = match slot {
        CommentSlot::Leading => crate::scripting::trivia::CommentSlot::Leading,
        CommentSlot::Key => crate::scripting::trivia::CommentSlot::Key,
        _ => crate::scripting::trivia::CommentSlot::Trailing,
    }
    .methods();
    if removing { remove } else { set }
}

fn comment_error(format: Format, e: &CommentError, removing: bool) -> String {
    let slot = e.slot.name();
    let verb = if removing { "remove" } else { "set" };
    let head = format!("cannot {verb} a {slot} comment");
    match &e.kind {
        CommentErrorKind::NoSlot { instead } => {
            let hint = match instead {
                Some(i) => format!(
                    "; the {} comment is the one this place has (c:{})",
                    i.name(),
                    comment_method(*i, removing)
                ),
                None => String::new(),
            };
            format!("{head}: {}{hint}", e.reason)
        }
        CommentErrorKind::LineBreak if e.slot.is_single_line() => {
            format!("{head}: a {slot} comment is one line, the text has a line break")
        }
        CommentErrorKind::LineBreak => format!(
            "{head}: the text has a carriage return that is not part of a \\r\\n line break"
        ),
        CommentErrorKind::InvalidChar { ch } => format!(
            "{head}: {} cannot be part of a {} comment",
            describe_char(*ch),
            format.name()
        ),
        CommentErrorKind::BlockClose => format!(
            "{head}: the text contains `*/`, which would end the `/* */` comment it is written into"
        ),
        _ => "internal error: the comment was refused by the crate's own check and was not \
              changed (please report it with the document and the call)"
            .to_string(),
    }
}

pub(crate) fn describe_char(c: char) -> String {
    if c.is_control() || c.is_whitespace() && c != ' ' {
        format!("U+{:04X}", c as u32)
    } else {
        format!("'{c}'")
    }
}

fn trivia_error(format: Format, e: &TriviaError) -> String {
    match &e.kind {
        TriviaErrorKind::NoGap => format!("cannot set trivia: {}", e.reason),
        TriviaErrorKind::NotTrivia { line, col, found } => format!(
            "cannot set trivia: line {line}, column {col}: `{found}` is neither white space nor {}",
            format.comment_syntax()
        ),
        TriviaErrorKind::SwallowsFollowing { line, col, .. } => format!(
            "cannot set trivia: line {line}, column {col}: a line comment on the last line would swallow the comma that follows"
        ),
        TriviaErrorKind::CommentsDisabled { line, col, .. } => format!(
            "cannot set trivia: line {line}, column {col}: comments are not allowed here (this document is read without comments)"
        ),
        TriviaErrorKind::ChangesValue { detail } => {
            format!("cannot set trivia: the lines would change the document's content: {detail}")
        }
        TriviaErrorKind::LineBreak => format!("cannot set trivia: {}", e.reason),
        _ => "internal error: the trivia was refused by the crate's own check and was not \
              changed (please report it with the document and the call)"
            .to_string(),
    }
}

pub(crate) fn ambiguous_piece(x: &AmbiguousKey) -> Piece<'_> {
    ambiguous_with_key(x, lua_key(&x.key))
}

pub(crate) fn ambiguous_with_key<K>(x: &AmbiguousKey<K>, key: String) -> Piece<'_> {
    Piece::Ambiguous {
        path: &x.path,
        key,
        first: x.first,
        second: x.second,
    }
}

pub(crate) fn render_error(format: Format, e: &impl AsPiece, cx: Ctx<'_>) -> String {
    match e.piece() {
        Some(p) => message(format, p, cx),
        None => UNHANDLED.to_string(),
    }
}

pub(crate) const UNHANDLED: &str = "the edit was refused";

pub(crate) const INTERNAL: &str =
    "internal error: the value could not be written (please report it with the call)";

pub(crate) fn too_wide(x: &TooWide) -> String {
    message(Format::Json, Piece::TooWide(x), Ctx::default())
}

pub(crate) fn at(msg: &str, path: &[SegBuf]) -> String {
    format!("{msg} (editing {})", render(path))
}

fn key_type_mismatch(e: &KeyTypeMismatch) -> String {
    let entry = match e.index {
        Some(i) => format!("entry {}", i + 1),
        None => "an entry".to_string(),
    };
    let by_position = match e.index {
        Some(i) => format!(" (or by its position, {})", i + 1),
        None => " (or by its position)".to_string(),
    };
    format!(
        "no {} key {} at {}, but {entry} has the {} key {}; address it with {} in the path{by_position}",
        e.wanted.kind(),
        lua_key(&e.wanted),
        render(&e.path),
        e.found.kind(),
        lua_key(&e.found),
        lua_key(&e.found),
    )
}

fn occurrence(o: &Occurrence, text: Option<&str>) -> String {
    let line = match (o.range, text) {
        (Some(r), Some(t)) => {
            let at = usize::from(r.start()).min(t.len());
            Some(t.as_bytes()[..at].iter().filter(|&&b| b == b'\n').count() + 1)
        }
        _ => None,
    };
    match (o.index, line) {
        (Some(i), Some(l)) => format!("entry {} on line {l}", i + 1),
        (Some(i), None) => format!("entry {}", i + 1),
        (None, Some(l)) => format!("line {l}"),
        (None, None) => match o.range {
            Some(r) => format!("byte {}", u32::from(r.start())),
            None => "another entry".to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_in_luau_terms() {
        let p = vec![
            SegBuf::Document(1),
            SegBuf::from("servers"),
            SegBuf::Index(0),
            SegBuf::from("a b"),
            SegBuf::Key(KeyBuf::Integer(200)),
            SegBuf::Key(KeyBuf::Null),
        ];
        assert_eq!(
            render(&p),
            "document 2.servers[1][\"a b\"][yaml.int(200)][yaml.null()]"
        );
        assert_eq!(render(&[]), "the root");
    }

    #[test]
    fn key_type_mismatch_names_the_typed_form() {
        let e = KeyTypeMismatch::new(vec![SegBuf::from("ports")], "200", KeyBuf::Integer(200))
            .at_index(0);
        assert_eq!(
            message(Format::Yaml, Piece::KeyTypeMismatch(&e), Ctx::default()),
            "no string key \"200\" at ports, but entry 1 has the integer key yaml.int(200); \
             address it with yaml.int(200) in the path (or by its position, 1)"
        );
    }
}
