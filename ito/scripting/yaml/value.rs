use yamlito::{
    BigNumbers, DecodeOptions, MergeKeys, PlainDups, PlainError, PlainKeys, PlainOptions,
    PlainTags, SegBuf, TagMismatch, UnknownTags, ValueError, ValueErrorKind,
};

use crate::scripting::bignum::{self, Big};
use crate::scripting::codec;
use crate::scripting::fmtpath;
use crate::scripting::value::{BINARY_TAG, Style, Typed, Value, Yaml};

#[derive(Debug, Clone, Copy, Default)]
pub struct ParseOpts {
    pub duplicate_keys: PlainDups,
    pub big_numbers: BigNumbers,
    pub merge_keys: MergeKeys,
    pub strip_tags: bool,
}

impl ParseOpts {
    pub fn decode(&self) -> DecodeOptions {
        let mut options = DecodeOptions::default();

        options.big_numbers = BigNumbers::Marked;
        options.merge_keys = self.merge_keys;
        (options.unknown_tags, options.tag_mismatch) = if self.strip_tags {
            (UnknownTags::Keep, TagMismatch::Keep)
        } else {
            (UnknownTags::Error, TagMismatch::Error)
        };
        options
    }

    pub fn conv(&self) -> codec::Conv {
        codec::Conv {
            big: self.big(),
            tags: if self.strip_tags {
                codec::Tags::Strip
            } else {
                codec::Tags::Error
            },
            dups: match self.duplicate_keys {
                PlainDups::FirstWins => codec::Dups::First,
                PlainDups::LastWins => codec::Dups::Last,
                _ => codec::Dups::Error,
            },
        }
    }

    pub fn decode_typed(&self) -> DecodeOptions {
        let mut options = self.decode();
        options.unknown_tags = UnknownTags::Keep;
        options.tag_mismatch = TagMismatch::Keep;
        options
    }

    pub fn big(&self) -> Big {
        match self.big_numbers {
            BigNumbers::Str => Big::Str,
            _ => Big::Error,
        }
    }

    fn plain(&self) -> PlainOptions {
        let mut options = PlainOptions::default();
        options.keys = PlainKeys::StringifyScalars;
        options.duplicate_keys = self.duplicate_keys;
        options.tags = if self.strip_tags {
            PlainTags::Strip
        } else {
            PlainTags::Error
        };
        options
    }
}

#[derive(Debug)]
pub struct Refusal {
    pub problem: String,
    pub offset: Option<u32>,
    pub option: Option<&'static str>,
}

impl Refusal {
    pub fn render(&self, text: &str) -> String {
        let at = self.offset.map(|o| {
            let (line, col) = yamlito::line_col(yamlito::TextSize::from(o), text);
            format!(" at line {line}, column {}", col + 1)
        });
        self.finish(at)
    }

    pub fn render_plain(&self) -> String {
        let at = self.offset.map(|o| format!(" at byte {o}"));
        match at {
            Some(at) => format!("{}{at}", self.problem),
            None => self.problem.clone(),
        }
    }

    fn finish(&self, at: Option<String>) -> String {
        let mut out = format!("{}{}", self.problem, at.unwrap_or_default());
        if let Some(option) = self.option {
            out.push_str(&format!(" ({option})"));
        }
        out
    }
}

pub fn parse_refusal(e: &yamlito::ParseError) -> Refusal {
    let problem = match e.kind {
        yamlito::ParseErrorKind::DepthLimit { max_depth } => {
            format!("nesting deeper than {max_depth} levels (option `max_depth`)")
        }
        _ => e.message.clone(),
    };
    Refusal {
        problem,
        offset: Some(u32::from(e.offset)),
        option: None,
    }
}

pub fn decode_refusal(e: &ValueError) -> Refusal {
    const STRIP_TAGS: &str = "the option `tags = \"strip\"` drops the tag";
    let problem = e.problem();
    let offset = e.text_range().map(|_| u32::from(e.offset));
    match e.kind {
        ValueErrorKind::NumberOutOfRange => Refusal {
            problem: problem.to_string(),
            offset,
            option: Some("the option `big_numbers = \"string\"` keeps it as a string"),
        },
        ValueErrorKind::MergeKeyRefused => Refusal {
            problem: problem.to_string(),
            offset,
            option: Some(
                "the option `merge_keys = \"on\"` merges it, `merge_keys = \"literal\"` \
                 keeps `<<` as an ordinary key",
            ),
        },
        ValueErrorKind::UnknownTag => {
            let tag = problem
                .strip_suffix(" is not a YAML 1.2 Core schema tag")
                .unwrap_or(problem);
            Refusal {
                problem: format!(
                    "{tag} is not a tag of the YAML 1.2 Core schema, \
                     and a Luau value cannot carry it"
                ),
                offset,
                option: Some(STRIP_TAGS),
            }
        }
        ValueErrorKind::TagMismatch => Refusal {
            problem: problem.to_string(),
            offset,
            option: Some(STRIP_TAGS),
        },
        ValueErrorKind::MultipleDocuments => Refusal {
            problem: problem.to_string(),
            offset,
            option: Some("the option `documents = true` returns an array of all documents"),
        },

        _ => Refusal {
            problem: problem.to_string(),
            offset,
            option: None,
        },
    }
}

fn at(path: &[SegBuf]) -> String {
    if path.is_empty() {
        " in the top-level mapping".to_string()
    } else {
        format!(" in `{}`", fmtpath::render(path))
    }
}

fn shown_key(key: &yamlito::Value) -> String {
    use yamlito::Value as Y;
    match key {
        Y::String(s) => format!("{s:?}"),
        Y::Null | Y::Bool(_) | Y::Integer(_) | Y::Float(_) => {
            key.canonical_scalar_text().unwrap_or_default()
        }
        Y::Array(_) | Y::Object(_) => "<a collection>".to_string(),
        Y::Anchored(..) | Y::Alias(_) => "<an anchor or alias>".to_string(),
        Y::Tagged(..) => "<a tagged value>".to_string(),
    }
}

fn occurrence(o: &yamlito::Occurrence) -> String {
    o.index
        .map_or_else(|| "?".to_string(), |i| (i + 1).to_string())
}

fn plain_refusal(e: PlainError) -> Refusal {
    use yamlito::Value as Y;
    match e {
        PlainError::CollectionKey { path, key, index } => Refusal {
            problem: format!(
                "entry {}{} has {} as its key, which a Luau table cannot hold \
                 (yaml.edit reads such a document)",
                index + 1,
                at(&path),
                match key {
                    Y::Array(_) => "a sequence",
                    Y::Object(_) => "a mapping",
                    Y::Anchored(..) | Y::Alias(_) => "an anchor or alias",
                    Y::Tagged(..) => "a tagged value",
                    _ => "a scalar",
                },
            ),
            offset: None,
            option: None,
        },
        PlainError::DuplicateKey(e) => Refusal {
            problem: format!(
                "key {} occurs twice{} (entries {} and {})",
                shown_key(&e.key),
                at(&e.path),
                occurrence(&e.first),
                occurrence(&e.second)
            ),
            offset: None,
            option: Some("the option `duplicate_keys = \"last\"` (or \"first\") keeps one of them"),
        },

        other => Refusal {
            problem: other.to_string(),
            offset: None,
            option: None,
        },
    }
}

pub fn from_yaml(v: &yamlito::Value, opts: &ParseOpts) -> Result<Value, Refusal> {
    let prefix = free_prefix(v);
    let (plain, _losses) = unmark(v, &prefix)
        .to_plain(&opts.plain())
        .map_err(plain_refusal)?;
    from_plain(&plain, &prefix, &mut String::new())
}

fn free_prefix(v: &yamlito::Value) -> String {
    fn uses(v: &yamlito::Value, prefix: &str) -> bool {
        use yamlito::Value as Y;
        match v {
            Y::String(s) => s.starts_with(prefix),
            Y::Array(a) => a.iter().any(|x| uses(x, prefix)),
            Y::Object(o) => o.iter().any(|(k, x)| uses(k, prefix) || uses(x, prefix)),
            Y::Tagged(_, x) | Y::Anchored(_, x) => uses(x, prefix),
            _ => false,
        }
    }
    (0u32..)
        .map(|n| format!("\u{E000}big{n}:"))
        .find(|p| !uses(v, p))
        .expect("a free prefix")
}

fn unmark(v: &yamlito::Value, prefix: &str) -> yamlito::Value {
    use yamlito::Value as Y;
    match v {
        Y::Tagged(tag, inner)
            if tag == yamlito::BIG_INTEGER_TAG || tag == yamlito::BIG_FLOAT_TAG =>
        {
            let kind = if tag == yamlito::BIG_INTEGER_TAG {
                'i'
            } else {
                'f'
            };
            match &**inner {
                Y::String(t) => Y::String(format!("{prefix}{kind}{t}")),
                other => other.clone(),
            }
        }
        Y::Tagged(t, x) => Y::Tagged(t.clone(), Box::new(unmark(x, prefix))),
        Y::Anchored(n, x) => Y::Anchored(n.clone(), Box::new(unmark(x, prefix))),
        Y::Array(a) => Y::Array(a.iter().map(|x| unmark(x, prefix)).collect()),
        Y::Object(o) => Y::Object(
            o.iter()
                .map(|(k, x)| (unmark(k, prefix), unmark(x, prefix)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn marked_number(s: &str, prefix: &str) -> Option<Value> {
    let rest = s.strip_prefix(prefix)?;
    let (kind, text) = (rest.chars().next()?, &rest[1..]);
    Some(match kind {
        'i' => match text.parse::<i64>() {
            Ok(i) => bignum::integer(i, text),
            Err(_) => bignum::big_integer(text),
        },
        _ => Value::BigFloat(text.to_string()),
    })
}

fn refusal(problem: String) -> Refusal {
    Refusal {
        problem,
        offset: None,
        option: None,
    }
}

fn push_key(path: &mut String, k: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(k);
}

fn from_plain(y: &yamlito::Value, prefix: &str, path: &mut String) -> Result<Value, Refusal> {
    use yamlito::Value as Y;
    Ok(match y {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(*b),
        Y::Integer(i) => bignum::integer(*i, &i.to_string()),
        Y::Float(f) => Value::Float(*f),
        Y::String(s) => marked_number(s, prefix).unwrap_or_else(|| Value::Str(s.clone())),
        Y::Array(a) => {
            let base = path.len();
            let mut out = Vec::with_capacity(a.len());
            for (i, item) in a.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(from_plain(item, prefix, path)?);
                path.truncate(base);
            }
            Value::Array(out)
        }
        Y::Object(o) => {
            let base = path.len();
            let mut out = Vec::with_capacity(o.len());
            for (k, v) in o {
                let Y::String(k) = k else {
                    return Err(refusal("a mapping key is not a string".to_string()));
                };

                let k = &k
                    .strip_prefix(prefix)
                    .map_or(k.clone(), |r| r[1..].to_string());
                push_key(path, k);
                out.push((k.clone(), from_plain(v, prefix, path)?));
                path.truncate(base);
            }
            Value::Object(out)
        }

        Y::Tagged(..) | Y::Anchored(..) | Y::Alias(_) => {
            return Err(Refusal {
                problem: "a YAML tag, anchor or alias has no Luau form".to_string(),
                offset: None,
                option: None,
            });
        }
    })
}

pub fn to_yaml(v: &Value) -> Result<yamlito::Value, String> {
    let built = to_yaml_holes(v)?;
    match built.holes.first() {
        None => Ok(built.value),
        Some(h) if h.float => Err(format!(
            "yaml serialize error: the number {} is outside the range of a double (write it with set_raw)",
            h.spelling
        )),
        Some(h) => Err(format!(
            "yaml serialize error: the integer {} is beyond 64 bits, which this YAML writer cannot hold here (write it with set_raw)",
            h.spelling
        )),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    pub path: Vec<itocore::SegBuf>,
    pub spelling: String,

    pub float: bool,
}

#[derive(Debug, Clone)]
pub struct Built {
    pub value: yamlito::Value,
    pub holes: Vec<Hole>,

    pub styles: Vec<(Vec<itocore::SegBuf>, Style)>,

    pub base: Vec<itocore::SegBuf>,
}

pub fn to_yaml_holes(v: &Value) -> Result<Built, String> {
    to_yaml_holes_at(v, &[])
}

pub fn to_yaml_holes_at(v: &Value, base: &[itocore::SegBuf]) -> Result<Built, String> {
    let mut out = Built {
        value: yamlito::Value::Null,
        holes: Vec::new(),
        styles: Vec::new(),
        base: base.to_vec(),
    };
    out.value = holes_into(v, &mut Vec::new(), &mut out, false)?;
    Ok(out)
}

fn at_text(base: &[itocore::SegBuf], at: &[itocore::SegBuf]) -> String {
    let mut all = base.to_vec();
    all.extend(at.iter().cloned());
    fmtpath::render(&all)
}

fn holes_into(
    v: &Value,
    at: &mut Vec<itocore::SegBuf>,
    out: &mut Built,
    in_flow: bool,
) -> Result<yamlito::Value, String> {
    use itocore::{KeyBuf, SegBuf};
    use yamlito::Value as Y;
    Ok(match v {
        Value::Typed(Typed::Yaml(Yaml::Hinted(style, inner))) => {
            let inner_tag = inner.unhinted();
            let ok = if style.is_collection() {
                matches!(inner_tag, Value::Array(_) | Value::Object(_))
                    || matches!(inner_tag, Value::Typed(Typed::Yaml(Yaml::Map(_))))
            } else {
                matches!(inner_tag, Value::Str(_))
            };
            if !ok {
                return Err(format!(
                    "yaml serialize error at `{}`: {} cannot be asked of this value",
                    at_text(&out.base, at),
                    style.name()
                ));
            }
            if in_flow && matches!(style, Style::Block | Style::Literal | Style::Folded) {
                return Err(format!(
                    "yaml serialize error at `{}`: {} was asked inside a flow collection, \
                     where only flow style is possible",
                    at_text(&out.base, at),
                    style.name()
                ));
            }
            out.styles.push((at.clone(), *style));
            let flow = in_flow || *style == Style::Flow;
            holes_into(inner, at, out, flow)?
        }
        Value::Typed(Typed::Yaml(Yaml::Tagged { tag, value })) => {
            let inner = holes_into(value, at, out, in_flow)?;
            if matches!(inner, Y::Tagged(..)) {
                return Err(format!(
                    "yaml serialize error at `{}`: a tagged value cannot be tagged again",
                    at_text(&out.base, at)
                ));
            }
            Y::Tagged(tag.clone(), Box::new(inner))
        }
        Value::Typed(Typed::Yaml(Yaml::Binary(bytes))) => Y::Tagged(
            BINARY_TAG.to_string(),
            Box::new(Y::String(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                bytes,
            ))),
        ),
        Value::Typed(Typed::Yaml(Yaml::Map(pairs))) => {
            let mut o = Vec::with_capacity(pairs.len());
            for (i, (k, x)) in pairs.iter().enumerate() {
                at.push(SegBuf::Index(i));
                let before = out.holes.len();
                let key = holes_into(k, at, out, in_flow)?;
                if out.holes.len() != before {
                    return Err(format!(
                        "yaml serialize error at `{}`: a key beyond 64 bits cannot be written",
                        at_text(&out.base, at)
                    ));
                }
                o.push((key, holes_into(x, at, out, in_flow)?));
                at.pop();
            }
            Y::Object(o)
        }
        Value::Typed(t) => return Err(t.refuse("yaml serialize error", "", "yaml")),
        Value::Null => Y::Null,
        Value::Bool(b) => Y::Bool(*b),
        Value::Int(i) => Y::Integer(*i),
        Value::BigInt { value: Some(i), .. } => Y::Integer(*i),
        Value::BigInt { spelling, .. } | Value::BigFloat(spelling) => {
            out.holes.push(Hole {
                path: at.clone(),
                spelling: spelling.clone(),
                float: matches!(v, Value::BigFloat(_)),
            });
            Y::Null
        }
        Value::Float(f) => Y::Float(*f),
        Value::Str(s) => Y::String(s.clone()),
        Value::Array(a) => {
            let mut o = Vec::with_capacity(a.len());
            for (i, x) in a.iter().enumerate() {
                at.push(SegBuf::Index(i));
                o.push(holes_into(x, at, out, in_flow)?);
                at.pop();
            }
            Y::Array(o)
        }
        Value::Object(o) => {
            let mut res = Vec::with_capacity(o.len());
            for (k, x) in o {
                at.push(SegBuf::Key(KeyBuf::String(k.clone())));
                res.push((Y::String(k.clone()), holes_into(x, at, out, in_flow)?));
                at.pop();
            }
            Y::Object(res)
        }
    })
}

pub fn from_yaml_typed(y: &yamlito::Value, opts: &ParseOpts) -> Result<Value, Refusal> {
    typed(y, opts, &mut String::new(), false)
}

pub fn from_yaml_parsed(y: &yamlito::Value, opts: &ParseOpts) -> Result<Value, Refusal> {
    typed(y, opts, &mut String::new(), true)
}

fn typed(
    y: &yamlito::Value,
    opts: &ParseOpts,
    path: &mut String,
    plain: bool,
) -> Result<Value, Refusal> {
    use yamlito::Value as Y;
    Ok(match y {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(*b),
        Y::Integer(i) => bignum::integer(*i, &i.to_string()),
        Y::Float(f) => Value::Float(*f),
        Y::String(s) => Value::Str(s.clone()),
        Y::Anchored(_, x) => typed(x, opts, path, plain)?,
        Y::Alias(name) => {
            return Err(refusal(format!(
                "the alias *{name} was not expanded and has no value here"
            )));
        }
        Y::Tagged(tag, inner) if tag == yamlito::BIG_INTEGER_TAG => match &**inner {
            Y::String(t) => match t.parse::<i64>() {
                Ok(i) => bignum::integer(i, t),
                Err(_) => bignum::big_integer(t),
            },
            other => typed(other, opts, path, plain)?,
        },
        Y::Tagged(tag, inner) if tag == yamlito::BIG_FLOAT_TAG => match &**inner {
            Y::String(t) => Value::BigFloat(t.clone()),
            other => typed(other, opts, path, plain)?,
        },
        Y::Tagged(tag, inner) => {
            if tag == BINARY_TAG
                && (!plain || opts.strip_tags)
                && let Y::String(text) = &**inner
            {
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if let Ok(bytes) = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    compact.as_bytes(),
                ) {
                    return Ok(Value::Typed(Typed::Yaml(Yaml::Binary(bytes))));
                }
            }
            Value::Typed(Typed::Yaml(Yaml::Tagged {
                tag: tag.clone(),
                value: Box::new(typed(inner, opts, path, plain)?),
            }))
        }
        Y::Array(a) => {
            let base = path.len();
            let mut out = Vec::with_capacity(a.len());
            for (i, item) in a.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(typed(item, opts, path, plain)?);
                path.truncate(base);
            }
            Value::Array(out)
        }
        Y::Object(o) => {
            let kept = settle_duplicates(o, opts.duplicate_keys, path)?;
            let base = path.len();
            let mut out = Vec::with_capacity(kept.len());
            for (i, (k, v)) in kept.into_iter().enumerate() {
                let key = typed(k, opts, path, plain)?;
                if plain && opts.big() == Big::Error {
                    let bad = match key.unhinted() {
                        Value::BigInt { spelling, .. } => Some((spelling, false)),
                        Value::BigFloat(spelling) => Some((spelling, true)),
                        _ => None,
                    };
                    if let Some((spelling, float)) = bad {
                        let msg = bignum::plain_text(spelling, float, path, opts.big())
                            .expect_err("Big::Error refuses big numbers");
                        return Err(refusal(msg));
                    }
                }
                match &key {
                    Value::Str(s) => push_key(path, s),
                    _ => path.push_str(&format!("[{}]", i + 1)),
                }
                out.push((key, typed(v, opts, path, plain)?));
                path.truncate(base);
            }
            Value::mapping(out)
        }
    })
}

fn settle_duplicates<'a>(
    pairs: &'a [(yamlito::Value, yamlito::Value)],
    dups: PlainDups,
    path: &str,
) -> Result<Vec<(&'a yamlito::Value, &'a yamlito::Value)>, Refusal> {
    use std::collections::HashMap;
    let mut by_text: HashMap<&str, usize> = HashMap::new();
    let mut out: Vec<Option<(&yamlito::Value, &yamlito::Value, usize)>> = Vec::new();
    for (i, (k, v)) in pairs.iter().enumerate() {
        let found = match k {
            yamlito::Value::String(s) => by_text.get(s.as_str()).copied(),
            _ => out.iter().position(|e| {
                e.is_some_and(|(k2, _, _)| !matches!(k2, yamlito::Value::String(_)) && k2.key_eq(k))
            }),
        };
        match found {
            None => {
                if let yamlito::Value::String(s) = k {
                    by_text.insert(s.as_str(), out.len());
                }
                out.push(Some((k, v, i)));
            }
            Some(j) => match dups {
                PlainDups::FirstWins => {}
                PlainDups::LastWins => {
                    let first = out[j].take();
                    let _ = first;
                    if let yamlito::Value::String(s) = k {
                        by_text.insert(s.as_str(), out.len());
                    }
                    out.push(Some((k, v, i)));
                }
                _ => {
                    let first = out[j].map_or(0, |e| e.2);
                    return Err(Refusal {
                        problem: format!(
                            "key {} occurs twice{} (entries {} and {})",
                            shown_key(k),
                            if path.is_empty() {
                                " in the top-level mapping".to_string()
                            } else {
                                format!(" in `{path}`")
                            },
                            first + 1,
                            i + 1
                        ),
                        offset: None,
                        option: Some(
                            "the option `duplicate_keys = \"last\"` (or \"first\") keeps one of them",
                        ),
                    });
                }
            },
        }
    }
    Ok(out.into_iter().flatten().map(|(k, v, _)| (k, v)).collect())
}

pub fn parse_text(text: &str) -> Result<Value, String> {
    let opts = ParseOpts::default();
    let tree = yamlito::parse(text).map_err(|e| parse_refusal(&e).render_plain())?;
    let y = yamlito::Value::from_tree_with(&tree, &opts.decode())
        .map_err(|e| decode_refusal(&e).render_plain())?;
    from_yaml(&y, &opts).map_err(|r| r.render_plain())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Value, String> {
        parse_text(text)
    }

    fn obj(entries: &[(&str, Value)]) -> Value {
        Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn scalars_and_collections() {
        assert_eq!(
            parse("a: 1\nb: [x, 2.5, true, ~]\n").unwrap(),
            obj(&[
                ("a", Value::Int(1)),
                (
                    "b",
                    Value::Array(vec![
                        Value::Str("x".into()),
                        Value::Float(2.5),
                        Value::Bool(true),
                        Value::Null
                    ])
                ),
            ])
        );
        assert_eq!(parse("").unwrap(), Value::Null);
    }

    #[test]
    fn scalar_keys_become_canonical_text() {
        let v = parse("1: a\n0x1F: b\ntrue: c\n~: d\n1.0: e\n'1.50': f\n").unwrap();
        let keys: Vec<_> = v
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys, ["1", "31", "true", "null", "1.0", "1.50"]);
    }

    #[test]
    fn collection_keys_are_refused() {
        let e = parse("[1, 2]: a\n").unwrap_err();
        assert!(e.contains("has a sequence as its key"), "{e}");
    }

    #[test]
    fn duplicate_keys_follow_the_option() {
        let e = parse("a: 1\na: 2\n").unwrap_err();
        assert!(e.contains("key \"a\" occurs twice"), "{e}");
        let tree = yamlito::parse("a: 1\na: 2\n").unwrap();
        let y = yamlito::Value::from_tree(&tree).unwrap();
        for (dups, want) in [(PlainDups::FirstWins, 1), (PlainDups::LastWins, 2)] {
            let opts = ParseOpts {
                duplicate_keys: dups,
                ..Default::default()
            };
            assert_eq!(
                from_yaml(&y, &opts).unwrap(),
                obj(&[("a", Value::Int(want))])
            );
        }
    }

    #[test]
    fn tags_are_refused_or_stripped() {
        let tree = yamlito::parse("a: !Ref x\nb: !!str 1\nc: !!int abc\n").unwrap();
        let strict = ParseOpts::default();
        let e = yamlito::Value::from_tree_with(&tree, &strict.decode()).unwrap_err();
        let r = decode_refusal(&e);
        assert!(
            r.problem.contains("not a tag of the YAML 1.2 Core schema"),
            "{r:?}"
        );
        assert!(r.option.unwrap().contains("tags = \"strip\""));
        let lax = ParseOpts {
            strip_tags: true,
            ..Default::default()
        };
        let y = yamlito::Value::from_tree_with(&tree, &lax.decode()).unwrap();
        let v = from_yaml(&y, &lax).unwrap();
        assert_eq!(v.get("a"), Some(&Value::Str("x".into())));
        assert_eq!(v.get("b"), Some(&Value::Str("1".into())));
    }

    #[test]
    fn big_numbers_and_merge_keys_name_their_option() {
        let v = parse("n: 18446744073709551616\n").unwrap();
        assert_eq!(
            v.get("n"),
            Some(&bignum::big_integer("18446744073709551616"))
        );
        let tree = yamlito::parse("n: 18446744073709551616\n").unwrap();

        let e = yamlito::Value::from_tree(&tree).unwrap_err();
        assert!(decode_refusal(&e).option.unwrap().contains("big_numbers"));
        let e = parse("a: &x {k: 1}\nb: {<<: *x}\n").unwrap_err();
        assert!(
            e.contains("merge key `<<` is not applied at byte 17"),
            "{e}"
        );
        assert!(!e.contains("MergeKeys") && !e.contains("option"), "{e}");
    }

    #[test]
    fn aliases_are_the_value_of_their_anchor() {
        let v = parse("a: &x [1]\nb: *x\n").unwrap();
        assert_eq!(v.get("b"), v.get("a"));
    }

    #[test]
    fn to_yaml_round_trips_plain_data() {
        let v = obj(&[
            ("n", Value::Null),
            ("s", Value::Str("1".into())),
            ("t", Value::Str("true".into())),
            ("l", Value::Array(vec![Value::Int(1), Value::Float(2.5)])),
        ]);
        let text = to_yaml(&v).unwrap().to_yaml_string().unwrap();
        assert_eq!(parse(&text).unwrap(), v, "{text}");
    }

    #[test]
    fn nan_and_infinity_have_yaml_forms() {
        let v = Value::Array(vec![
            Value::Float(f64::NAN),
            Value::Float(f64::INFINITY),
            Value::Float(f64::NEG_INFINITY),
        ]);
        let text = to_yaml(&v).unwrap().to_yaml_string().unwrap();
        assert_eq!(text, "- .nan\n- .inf\n- -.inf\n");
        let back = parse(&text).unwrap();
        let items = back.as_array().unwrap();
        assert!(items[0].as_f64().unwrap().is_nan());
        assert_eq!(items[1].as_f64(), Some(f64::INFINITY));
        assert_eq!(items[2].as_f64(), Some(f64::NEG_INFINITY));
    }
}
