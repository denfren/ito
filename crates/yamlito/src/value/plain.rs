use std::collections::HashMap;
use std::fmt;

use crate::path::{KeyBuf, SegBuf, describe_buf};
use crate::value::Value;
use crate::value::key::{AmbiguousKey, describe};
use itocore::Occurrence;

type Path = Vec<SegBuf>;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PlainOptions {
    pub tags: PlainTags,

    pub keys: PlainKeys,

    pub duplicate_keys: PlainDups,

    pub aliases: PlainAliases,

    pub anchors: PlainAnchors,
}

impl PlainOptions {
    pub fn lenient() -> Self {
        Self {
            tags: PlainTags::Strip,
            keys: PlainKeys::StringifyScalars,
            duplicate_keys: PlainDups::LastWins,
            aliases: PlainAliases::Error,
            anchors: PlainAnchors::Strip,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlainTags {
    #[default]
    Error,

    Strip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlainAliases {
    #[default]
    Error,

    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlainAnchors {
    #[default]
    Error,

    Strip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlainKeys {
    #[default]
    Error,

    StringifyScalars,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlainDups {
    #[default]
    Error,

    FirstWins,

    LastWins,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Loss {
    StringifiedKey {
        path: Path,

        key: Value,

        index: usize,
    },

    DroppedDuplicate {
        path: Path,

        key: String,

        kept: usize,

        dropped: usize,
    },

    NulledAlias {
        path: Path,

        name: String,
    },

    StrippedAnchor {
        path: Path,

        name: String,
    },

    StrippedTag {
        path: Path,

        tag: String,
    },
}

impl fmt::Display for Loss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Loss::StringifiedKey { path, key, index } => {
                write!(f, "key {} became a string", describe(key))?;
                write_at(f, path)?;
                write!(f, ", entry {index}")
            }
            Loss::DroppedDuplicate {
                path,
                key,
                kept,
                dropped,
            } => {
                write!(f, "key {key:?} occurs twice")?;
                write_at(f, path)?;
                write!(f, ": entry {dropped} was dropped, entry {kept} kept")
            }
            Loss::NulledAlias { path, name } => {
                write!(f, "alias *{name} became null")?;
                write_at(f, path)
            }
            Loss::StrippedAnchor { path, name } => {
                write!(f, "anchor &{name} was dropped")?;
                write_at(f, path)
            }
            Loss::StrippedTag { path, tag } => {
                write!(f, "tag {tag} was dropped")?;
                write_at(f, path)
            }
        }
    }
}

fn write_at(f: &mut fmt::Formatter<'_>, path: &Path) -> fmt::Result {
    if path.is_empty() {
        Ok(())
    } else {
        write!(f, " at {}", describe_buf(path))
    }
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PlainError {
    NonStringKey {
        path: Path,

        key: Value,

        index: usize,
    },

    CollectionKey {
        path: Path,

        key: Value,

        index: usize,
    },

    DuplicateKey(Box<AmbiguousKey>),

    Alias {
        path: Path,

        name: String,
    },

    Anchor {
        path: Path,

        name: String,
    },

    Tag {
        path: Path,

        tag: String,
    },
}

impl fmt::Display for PlainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlainError::NonStringKey { path, key, index } => {
                write!(f, "key {} is not a string", describe(key))?;
                write_at(f, path)?;
                write!(
                    f,
                    ", entry {index} (PlainKeys::StringifyScalars converts it)"
                )
            }
            PlainError::CollectionKey { path, key, index } => {
                write!(f, "key {} is a collection", describe(key))?;
                write_at(f, path)?;
                write!(f, ", entry {index}")
            }
            PlainError::DuplicateKey(e) => {
                write!(f, "{e} (PlainDups::FirstWins or LastWins picks one)")
            }
            PlainError::Alias { path, name } => {
                write!(f, "alias *{name} was not expanded")?;
                write_at(f, path)?;
                write!(
                    f,
                    " (decode with expand_aliases for its value; PlainAliases::Null replaces it)"
                )
            }
            PlainError::Anchor { path, name } => {
                write!(f, "anchor &{name} has no plain form")?;
                write_at(f, path)?;
                write!(f, " (PlainAnchors::Strip drops it)")
            }
            PlainError::Tag { path, tag } => {
                write!(f, "tag {tag} has no plain form")?;
                write_at(f, path)?;
                write!(f, " (PlainTags::Strip drops it)")
            }
        }
    }
}

impl std::error::Error for PlainError {}

impl Value {
    pub fn to_plain(&self, options: &PlainOptions) -> Result<(Value, Vec<Loss>), PlainError> {
        let mut losses = Vec::new();
        let mut path = Path::default();
        let plain = plain(self, options, &mut path, &mut losses)?;
        Ok((plain, losses))
    }
}

fn plain(
    value: &Value,
    options: &PlainOptions,
    path: &mut Path,
    losses: &mut Vec<Loss>,
) -> Result<Value, PlainError> {
    match value {
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) | Value::String(_) => {
            Ok(value.clone())
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                path.push(SegBuf::Index(index));
                out.push(plain(item, options, path, losses)?);
                path.pop();
            }
            Ok(Value::Array(out))
        }
        Value::Object(pairs) => plain_map(pairs, options, path, losses),
        Value::Tagged(..) | Value::Anchored(..) | Value::Alias(_) => {
            let bare = without_reference(value, options, path, losses)?;
            plain(bare, options, path, losses)
        }
    }
}

fn without_reference<'a>(
    value: &'a Value,
    options: &PlainOptions,
    path: &Path,
    losses: &mut Vec<Loss>,
) -> Result<&'a Value, PlainError> {
    let mut value = value;
    loop {
        match value {
            Value::Anchored(name, inner) => {
                match options.anchors {
                    PlainAnchors::Error => {
                        return Err(PlainError::Anchor {
                            path: path.clone(),
                            name: name.clone(),
                        });
                    }
                    PlainAnchors::Strip => losses.push(Loss::StrippedAnchor {
                        path: path.clone(),
                        name: name.clone(),
                    }),
                }
                value = inner;
            }
            Value::Tagged(tag, inner) => {
                match options.tags {
                    PlainTags::Error => {
                        return Err(PlainError::Tag {
                            path: path.clone(),
                            tag: tag.clone(),
                        });
                    }
                    PlainTags::Strip => losses.push(Loss::StrippedTag {
                        path: path.clone(),
                        tag: tag.clone(),
                    }),
                }
                value = inner;
            }
            Value::Alias(name) => {
                return match options.aliases {
                    PlainAliases::Error => Err(PlainError::Alias {
                        path: path.clone(),
                        name: name.clone(),
                    }),
                    PlainAliases::Null => {
                        losses.push(Loss::NulledAlias {
                            path: path.clone(),
                            name: name.clone(),
                        });
                        Ok(&Value::Null)
                    }
                };
            }
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_) => return Ok(value),
        }
    }
}

fn plain_map(
    pairs: &[(Value, Value)],
    options: &PlainOptions,
    path: &mut Path,
    losses: &mut Vec<Loss>,
) -> Result<Value, PlainError> {
    let mut seen: HashMap<String, (usize, usize)> = HashMap::with_capacity(pairs.len());
    let mut out: Vec<Option<(Value, Value)>> = Vec::with_capacity(pairs.len());
    for (index, (key, value)) in pairs.iter().enumerate() {
        let key = without_reference(key, options, path, losses)?;
        let text = match key {
            Value::Tagged(..) | Value::Anchored(..) | Value::Alias(_) => {
                unreachable!("without_reference returns none of them")
            }
            Value::String(s) => s.clone(),
            Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
                match options.keys {
                    PlainKeys::Error => {
                        return Err(PlainError::NonStringKey {
                            path: path.clone(),
                            key: key.clone(),
                            index,
                        });
                    }
                    PlainKeys::StringifyScalars => {
                        losses.push(Loss::StringifiedKey {
                            path: path.clone(),
                            key: key.clone(),
                            index,
                        });
                        key.canonical_scalar_text().expect("a non-string scalar")
                    }
                }
            }
            Value::Array(_) | Value::Object(_) => {
                return Err(PlainError::CollectionKey {
                    path: path.clone(),
                    key: key.clone(),
                    index,
                });
            }
        };
        if let Some(&(first, slot)) = seen.get(&text) {
            match options.duplicate_keys {
                PlainDups::Error => {
                    return Err(PlainError::DuplicateKey(Box::new(AmbiguousKey::with_key(
                        path.clone(),
                        Value::String(text),
                        Occurrence::index(first),
                        Occurrence::index(index),
                    ))));
                }
                PlainDups::FirstWins => {
                    losses.push(Loss::DroppedDuplicate {
                        path: path.clone(),
                        key: text,
                        kept: first,
                        dropped: index,
                    });
                    continue;
                }
                PlainDups::LastWins => {
                    losses.push(Loss::DroppedDuplicate {
                        path: path.clone(),
                        key: text.clone(),
                        kept: index,
                        dropped: first,
                    });
                    out[slot] = None;
                }
            }
        }
        path.push(SegBuf::Key(KeyBuf::String(text.clone())));
        let value = plain(value, options, path, losses)?;
        path.pop();
        seen.insert(text.clone(), (index, out.len()));
        out.push(Some((Value::String(text), value)));
    }
    Ok(Value::Object(out.into_iter().flatten().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(src: &str) -> Value {
        Value::from_tree(&crate::parse(src).expect("parse")).expect("decode")
    }

    fn options(keys: PlainKeys, duplicate_keys: PlainDups) -> PlainOptions {
        PlainOptions {
            keys,
            duplicate_keys,
            ..PlainOptions::default()
        }
    }

    fn at(steps: &[&str]) -> Path {
        steps.iter().map(|s| SegBuf::from(*s)).collect()
    }

    #[test]
    fn default_options_are_the_strict_check() {
        let v = value("a: 1\nb: [x, {c: ~}]\n");
        assert_eq!(
            v.to_plain(&PlainOptions::default()),
            Ok((v.clone(), vec![]))
        );
        for scalar in ["1\n", "x\n", "~\n", "[1, 2]\n"] {
            let v = value(scalar);
            assert_eq!(
                v.to_plain(&PlainOptions::default()),
                Ok((v.clone(), vec![]))
            );
        }
    }

    #[test]
    fn a_non_string_key_is_an_error_by_default() {
        let err = value("services:\n  web:\n    a: 1\n    2: b\n")
            .to_plain(&PlainOptions::default())
            .unwrap_err();
        assert_eq!(
            err,
            PlainError::NonStringKey {
                path: at(&["services", "web"]),
                key: Value::Integer(2),
                index: 1,
            }
        );
        assert_eq!(
            err.to_string(),
            "key 2 is not a string at $.\"services\".\"web\", entry 1 \
             (PlainKeys::StringifyScalars converts it)"
        );
    }

    #[test]
    fn stringified_keys_use_canonical_text() {
        let (plain, losses) = value(
            "~: a\ntrue: b\nFALSE: c\n0x1F: d\n-7: e\n1.0: f\n1e3: g\n.inf: h\n.NaN: i\ns: j\n",
        )
        .to_plain(&options(PlainKeys::StringifyScalars, PlainDups::Error))
        .unwrap();
        let keys: Vec<&str> = plain
            .pairs()
            .iter()
            .map(|(k, _)| match k {
                Value::String(s) => s.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            keys,
            [
                "null", "true", "false", "31", "-7", "1.0", "1000.0", ".inf", ".nan", "s"
            ]
        );
        assert_eq!(losses.len(), 9);
        assert_eq!(
            losses[3],
            Loss::StringifiedKey {
                path: Path::default(),
                key: Value::Integer(31),
                index: 3,
            }
        );
        assert_eq!(losses[3].to_string(), "key 31 became a string, entry 3");
    }

    #[test]
    fn a_collection_key_has_no_plain_form() {
        for opts in [PlainOptions::default(), PlainOptions::lenient()] {
            let err = value("k:\n  -\n    ? [a, b]\n    : v\n")
                .to_plain(&opts)
                .unwrap_err();
            assert_eq!(
                err,
                PlainError::CollectionKey {
                    path: vec![SegBuf::from("k"), SegBuf::Index(0)],
                    key: Value::Array(vec!["a".into(), "b".into()]),
                    index: 0,
                }
            );
            assert_eq!(
                err.to_string(),
                "key [a, b] is a collection at $.\"k\"[0], entry 0"
            );
        }
    }

    #[test]
    fn a_duplicate_key_is_an_error_by_default() {
        let err = value("services:\n  web:\n    a: 1\n    b: 2\n    c: 3\n    a: 4\n")
            .to_plain(&PlainOptions::default())
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "key a occurs more than once at $.\"services\".\"web\" (entry 0 and entry 3); \
             address one by position (PlainDups::FirstWins or LastWins picks one)"
        );
    }

    #[test]
    fn keys_that_collide_after_stringifying_are_duplicates() {
        let v = value("1: a\n'1': b\n");
        let err = v
            .to_plain(&options(PlainKeys::StringifyScalars, PlainDups::Error))
            .unwrap_err();
        assert!(
            matches!(err, PlainError::DuplicateKey(ref e) if (e.first.index, e.second.index) == (Some(0), Some(1)))
        );

        let (plain, losses) = value("1: a\n0x1: b\n")
            .to_plain(&PlainOptions::lenient())
            .unwrap();
        assert_eq!(plain, Value::Object(vec![("1".into(), "b".into())]));
        assert_eq!(losses.len(), 3);
        let (plain, _) = value("1: a\n1.0: b\n")
            .to_plain(&options(PlainKeys::StringifyScalars, PlainDups::Error))
            .unwrap();
        assert_eq!(
            plain,
            Value::Object(vec![("1".into(), "a".into()), ("1.0".into(), "b".into())])
        );
    }

    #[test]
    fn first_wins_and_last_wins() {
        let v = value("a: 1\nb: 2\na: 3\nc: 4\na: 5\n");
        let (first, losses) = v
            .to_plain(&options(PlainKeys::Error, PlainDups::FirstWins))
            .unwrap();
        assert_eq!(first, value("a: 1\nb: 2\nc: 4\n"));
        assert_eq!(
            losses,
            vec![
                Loss::DroppedDuplicate {
                    path: Path::default(),
                    key: "a".into(),
                    kept: 0,
                    dropped: 2,
                },
                Loss::DroppedDuplicate {
                    path: Path::default(),
                    key: "a".into(),
                    kept: 0,
                    dropped: 4,
                },
            ]
        );
        let (last, losses) = v
            .to_plain(&options(PlainKeys::Error, PlainDups::LastWins))
            .unwrap();
        assert_eq!(last, value("b: 2\nc: 4\na: 5\n"));
        assert_eq!(
            losses,
            vec![
                Loss::DroppedDuplicate {
                    path: Path::default(),
                    key: "a".into(),
                    kept: 2,
                    dropped: 0,
                },
                Loss::DroppedDuplicate {
                    path: Path::default(),
                    key: "a".into(),
                    kept: 4,
                    dropped: 2,
                },
            ]
        );
        assert_eq!(
            losses[0].to_string(),
            "key \"a\" occurs twice: entry 0 was dropped, entry 2 kept"
        );
    }

    #[test]
    fn lenient_is_stringify_and_last_wins_with_paths() {
        let (plain, losses) = value("top:\n  - 1: a\n    x: b\n    1: c\n")
            .to_plain(&PlainOptions::lenient())
            .unwrap();
        assert_eq!(plain, value("top:\n  - x: b\n    '1': c\n"));
        let path = vec![SegBuf::from("top"), SegBuf::Index(0)];
        assert_eq!(
            losses,
            vec![
                Loss::StringifiedKey {
                    path: path.clone(),
                    key: Value::Integer(1),
                    index: 0,
                },
                Loss::StringifiedKey {
                    path: path.clone(),
                    key: Value::Integer(1),
                    index: 2,
                },
                Loss::DroppedDuplicate {
                    path,
                    key: "1".into(),
                    kept: 2,
                    dropped: 0,
                },
            ]
        );
    }

    fn unexpanded(src: &str) -> Value {
        let options = crate::DecodeOptions {
            expand_aliases: false,
            ..crate::DecodeOptions::default()
        };
        Value::from_tree_with(&crate::parse(src).expect("parse"), &options).expect("decode")
    }

    #[test]
    fn anchors_and_aliases_are_errors_by_default() {
        let v = unexpanded("top:\n  - a: &x 1\n    b: *x\n");
        let path = vec![SegBuf::from("top"), SegBuf::Index(0), SegBuf::from("a")];
        let err = v.to_plain(&PlainOptions::default()).unwrap_err();
        assert_eq!(
            err,
            PlainError::Anchor {
                path: path.clone(),
                name: "x".into()
            }
        );
        assert_eq!(
            err.to_string(),
            "anchor &x has no plain form at $.\"top\"[0].\"a\" (PlainAnchors::Strip drops it)"
        );

        let err = v.to_plain(&PlainOptions::lenient()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "alias *x was not expanded at $.\"top\"[0].\"b\" (decode with expand_aliases for its value; \
             PlainAliases::Null replaces it)"
        );

        let expanded = value("top:\n  - a: &x 1\n    b: *x\n");
        assert_eq!(
            expanded.to_plain(&PlainOptions::default()),
            Ok((expanded.clone(), vec![]))
        );
    }

    #[test]
    fn anchors_are_stripped_and_aliases_nulled_with_a_loss_each() {
        let v = unexpanded("a: &x [1, &y 2]\nb: *x\nc: [*y]\n");
        let opts = PlainOptions {
            aliases: PlainAliases::Null,
            anchors: PlainAnchors::Strip,
            ..PlainOptions::default()
        };
        let (plain, losses) = v.to_plain(&opts).unwrap();
        assert_eq!(plain, value("a: [1, 2]\nb: ~\nc: [~]\n"));
        let step = |s: &str| SegBuf::from(s);
        assert_eq!(
            losses,
            vec![
                Loss::StrippedAnchor {
                    path: vec![step("a")],
                    name: "x".into(),
                },
                Loss::StrippedAnchor {
                    path: vec![step("a"), SegBuf::Index(1)],
                    name: "y".into(),
                },
                Loss::NulledAlias {
                    path: vec![step("b")],
                    name: "x".into(),
                },
                Loss::NulledAlias {
                    path: vec![step("c"), SegBuf::Index(0)],
                    name: "y".into(),
                },
            ]
        );
        assert_eq!(losses[0].to_string(), "anchor &x was dropped at $.\"a\"");
        assert_eq!(losses[3].to_string(), "alias *y became null at $.\"c\"[0]");
        serde_json::to_string(&plain).unwrap();

        let (plain, losses) = unexpanded("&r [1]\n").to_plain(&opts).unwrap();
        assert_eq!(plain, value("[1]\n"));
        assert_eq!(losses[0].to_string(), "anchor &r was dropped");
    }

    #[test]
    fn anchored_and_alias_keys_follow_the_key_options() {
        let v = unexpanded("m:\n  &k name: 1\n  &n 2: two\n  ? *k\n  : 3\n");
        let m = vec![SegBuf::from("m")];

        let strip = PlainOptions {
            anchors: PlainAnchors::Strip,
            ..PlainOptions::default()
        };
        assert_eq!(
            v.to_plain(&strip).unwrap_err(),
            PlainError::NonStringKey {
                path: m.clone(),
                key: Value::Integer(2),
                index: 1,
            }
        );

        let opts = PlainOptions {
            aliases: PlainAliases::Null,
            ..PlainOptions::lenient()
        };
        let (plain, losses) = v.to_plain(&opts).unwrap();
        assert_eq!(plain, value("m:\n  name: 1\n  '2': two\n  'null': 3\n"));
        assert_eq!(
            losses,
            vec![
                Loss::StrippedAnchor {
                    path: m.clone(),
                    name: "k".into(),
                },
                Loss::StrippedAnchor {
                    path: m.clone(),
                    name: "n".into(),
                },
                Loss::StringifiedKey {
                    path: m.clone(),
                    key: Value::Integer(2),
                    index: 1,
                },
                Loss::NulledAlias {
                    path: m.clone(),
                    name: "k".into(),
                },
                Loss::StringifiedKey {
                    path: m.clone(),
                    key: Value::Null,
                    index: 2,
                },
            ]
        );

        let err = unexpanded("? &s [a]\n: v\n").to_plain(&opts).unwrap_err();
        assert!(
            matches!(err, PlainError::CollectionKey { index: 0, .. }),
            "{err}"
        );
    }

    #[test]
    fn the_result_always_serializes() {
        let v = value("1: a\n1: b\n~: {true: [x, {2.5: y}]}\n");
        assert!(serde_json::to_string(&v).is_err());
        let (plain, _) = v.to_plain(&PlainOptions::lenient()).unwrap();
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"1":"b","null":{"true":["x",{"2.5":"y"}]}}"#
        );
    }

    fn strip_tags() -> PlainOptions {
        PlainOptions {
            tags: PlainTags::Strip,
            ..PlainOptions::default()
        }
    }

    #[test]
    fn a_tag_is_an_error_by_default() {
        let step = |s: &str| SegBuf::from(s);
        let err = value("a:\n  - !Ref x\n")
            .to_plain(&PlainOptions::default())
            .unwrap_err();
        assert_eq!(
            err,
            PlainError::Tag {
                path: vec![step("a"), SegBuf::Index(0)],
                tag: "!Ref".into(),
            }
        );
        assert_eq!(
            err.to_string(),
            "tag !Ref has no plain form at $.\"a\"[0] (PlainTags::Strip drops it)"
        );

        let err = value("a:\n  !t k: 1\n")
            .to_plain(&PlainOptions::default())
            .unwrap_err();
        assert_eq!(
            err,
            PlainError::Tag {
                path: vec![step("a")],
                tag: "!t".into(),
            }
        );
        let err = value("!!binary aGk=\n")
            .to_plain(&PlainOptions::default())
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "tag tag:yaml.org,2002:binary has no plain form (PlainTags::Strip drops it)"
        );

        assert!(
            value("a: !!str 1\nb: !!map {}\n")
                .to_plain(&PlainOptions::default())
                .is_ok()
        );
    }

    #[test]
    fn tags_are_stripped_with_a_loss_each() {
        let v = value("a: !Ref x\nb: !t [!u 1, {!k c: 2}]\n");
        let (plain, losses) = v.to_plain(&strip_tags()).unwrap();
        assert_eq!(plain, value("a: x\nb: [1, {c: 2}]\n"));
        let step = |s: &str| SegBuf::from(s);
        assert_eq!(
            losses,
            vec![
                Loss::StrippedTag {
                    path: vec![step("a")],
                    tag: "!Ref".into(),
                },
                Loss::StrippedTag {
                    path: vec![step("b")],
                    tag: "!t".into(),
                },
                Loss::StrippedTag {
                    path: vec![step("b"), SegBuf::Index(0)],
                    tag: "!u".into(),
                },
                Loss::StrippedTag {
                    path: vec![step("b"), SegBuf::Index(1)],
                    tag: "!k".into(),
                },
            ]
        );
        assert_eq!(losses[2].to_string(), "tag !u was dropped at $.\"b\"[0]");
        serde_json::to_string(&plain).unwrap();
        let (plain, losses) = value("!t [1]\n").to_plain(&strip_tags()).unwrap();
        assert_eq!(plain, value("[1]\n"));
        assert_eq!(losses[0].to_string(), "tag !t was dropped");

        let mismatch = Value::Tagged("tag:yaml.org,2002:int".into(), Box::new("abc".into()));
        assert!(mismatch.to_plain(&PlainOptions::default()).is_err());
        assert_eq!(
            mismatch.to_plain(&strip_tags()).unwrap().0,
            Value::from("abc")
        );
    }

    #[test]
    fn a_stripped_key_follows_the_key_options() {
        let v = value("!a k: 1\n!b k: 2\n");
        let PlainError::DuplicateKey(e) = v.to_plain(&strip_tags()).unwrap_err() else {
            panic!("a duplicate key")
        };
        assert_eq!((e.first.index, e.second.index), (Some(0), Some(1)));
        let (plain, losses) = v.to_plain(&PlainOptions::lenient()).unwrap();
        assert_eq!(plain, value("k: 2\n"));
        assert_eq!(losses.len(), 3);
        assert!(matches!(
            losses[2],
            Loss::DroppedDuplicate {
                kept: 1,
                dropped: 0,
                ..
            }
        ));

        assert!(matches!(
            value("!t 1: x\n").to_plain(&strip_tags()).unwrap_err(),
            PlainError::NonStringKey { index: 0, .. }
        ));
        assert_eq!(
            value("!t 1: x\n")
                .to_plain(&PlainOptions::lenient())
                .unwrap()
                .0,
            value("'1': x\n")
        );
        assert!(matches!(
            value("? !t [a]\n: x\n")
                .to_plain(&PlainOptions::lenient())
                .unwrap_err(),
            PlainError::CollectionKey { index: 0, .. }
        ));
    }

    #[test]
    fn lenient_strips_an_anchor_and_a_tag_on_one_node() {
        let v = unexpanded("a: &x !t [1]\nb: *x\n");
        let opts = PlainOptions {
            aliases: PlainAliases::Null,
            ..PlainOptions::lenient()
        };
        let (plain, losses) = v.to_plain(&opts).unwrap();
        assert_eq!(plain, value("a: [1]\nb: ~\n"));
        let texts: Vec<String> = losses.iter().map(Loss::to_string).collect();
        assert_eq!(
            texts,
            [
                "anchor &x was dropped at $.\"a\"",
                "tag !t was dropped at $.\"a\"",
                "alias *x became null at $.\"b\""
            ]
        );
    }
}
