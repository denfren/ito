use crate::{LayoutOptions, Value};
use proptest::prelude::*;

const HOSTILE: &[&str] = &[
    "\n",
    "\r",
    "\t",
    ",",
    "]",
    "}",
    "[",
    "{",
    ":",
    "#",
    " ",
    "-",
    "?",
    "&",
    "*",
    "!",
    "|",
    ">",
    "'",
    "\"",
    "%",
    "@",
    "`",
    "\\",
    ": ",
    " #",
    "yes",
    "no",
    "on",
    "off",
    "true",
    "false",
    "null",
    "Yes",
    "No",
    "On",
    "Off",
    "True",
    "False",
    "Null",
    "YES",
    "NO",
    "ON",
    "OFF",
    "TRUE",
    "FALSE",
    "NULL",
    "~",
    "0",
    "010",
    "42",
    "-7",
    "1.5",
    "1:30",
    "12:34:56",
    ".inf",
    ".nan",
    "---",
    "...",
    "--- ",
    "... ",
    "\u{FEFF}",
    "-9223372036854775808",
    "9223372036854775807",
    "\u{80}",
    "\u{85}",
    "\u{9F}",
    "\u{2028}",
    "\u{2029}",
    "\u{FFFE}",
    "\u{FFFF}",
    "\u{0}",
    "\u{7F}",
    "\u{A0}",
    "é",
    "\u{1F600}",
    "y",
    "N",
    "1_000",
    "0b11",
    "0x_1",
    "2001-01-01",
    "<<",
    "=",
    "_",
    "+",
    ".",
    "e3",
    "\n\n",
    "a\n",
    "\n  ",
    "line one\nline two\n",
    "  indented\n",
    " \n",
    "\t\n",
    "# c\n",
    "- x\n",
    "k: v\n",
    "a",
    "b",
    "hello",
    "key_name",
    "it's",
    "http://x",
];

fn hostile_string() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(HOSTILE), 0..6).prop_map(|parts| parts.concat())
}

fn multi_line_string() -> impl Strategy<Value = String> {
    const LINES: &[&str] = &[
        "",
        "",
        "a",
        "two words",
        "  indented",
        " one",
        "# comment",
        "- item",
        "key: value",
        "---",
        "...",
        "a\tb",
        "'q'",
        "\"q\"",
        "|",
        ">-",
        "trailing ",
        "\tlead",
        "é",
    ];
    (
        prop::collection::vec(prop::sample::select(LINES), 1..6),
        0..4usize,
    )
        .prop_map(|(lines, trailing)| lines.join("\n") + &"\n".repeat(trailing))
}

fn string() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => hostile_string(),
        1 => multi_line_string(),
        2 => any::<String>(),
        2 => prop::collection::vec(any::<char>(), 0..8)
            .prop_map(|chars| chars.into_iter().collect::<String>()),
    ]
}

fn float() -> impl Strategy<Value = f64> {
    prop_oneof![
        (-1.0e9..1.0e9f64),
        any::<u64>()
            .prop_map(f64::from_bits)
            .prop_filter("NaN", |f| !f.is_nan()),
        Just(0.0),
        Just(-0.0),
        Just(1.5),
        Just(1e300),
        Just(5e-324),
        Just(f64::MAX),
        Just(f64::MIN_POSITIVE),
        Just(f64::INFINITY),
        Just(f64::NEG_INFINITY),
    ]
}

fn int() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => any::<i64>(),
        1 => Just(i64::MIN),
        1 => Just(i64::MAX),
        1 => Just(0),
    ]
}

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        int().prop_map(Value::Integer),
        float().prop_map(Value::Float),
        string().prop_map(Value::String),
    ]
}

fn key(inner: impl Strategy<Value = Value> + Clone) -> impl Strategy<Value = Value> {
    prop_oneof![
        4 => string().prop_map(Value::String),
        3 => leaf(),
        1 => prop::collection::vec(inner.clone(), 0..3).prop_map(Value::Array),
        1 => prop::collection::vec((leaf(), inner), 0..3).prop_map(Value::Object),
    ]
}

fn yaml_value() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(4, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(Value::Array),
            prop::collection::vec((key(inner.clone()), inner), 0..5).prop_map(Value::Object),
        ]
    })
}

const NAMES: &[&str] = &[
    "a", "b", "c", "a:", "x*y&z", "!t", "é", "it's", "#1", "-", "?",
];

const TAGS: &[&str] = &[
    "!Ref",
    "!a.b/c-d_e",
    "tag:yaml.org,2002:binary",
    "tag:yaml.org,2002:set",
    "tag:yaml.org,2002:python/object:x.Y",
    "tag:example.com,2000:app/x",
    "urn:x",
    "!a!b",
    "!a:b",
    "tag:yaml.org,2002:",
    "urn:a b",
    "!{[,]}",
    "urn:50%>é",
    "!#x",
];

fn referenced_value() -> impl Strategy<Value = Value> {
    let name = || prop::sample::select(NAMES).prop_map(str::to_string);
    let tag = || prop::sample::select(TAGS).prop_map(str::to_string);
    let leaf = prop_oneof![3 => leaf(), 2 => name().prop_map(Value::Alias)];
    leaf.prop_recursive(4, 32, 6, move |inner| {
        let any_key = prop_oneof![3 => key(inner.clone()).boxed(), 2 => inner.clone().boxed()];
        prop_oneof![
            2 => prop::collection::vec(inner.clone(), 0..5).prop_map(Value::Array),
            2 => prop::collection::vec((any_key, inner.clone()), 0..5).prop_map(Value::Object),
            3 => (name(), inner.clone())
                .prop_map(|(name, value)| Value::Anchored(name, Box::new(value))),
            3 => (tag(), inner).prop_map(|(tag, value)| Value::Tagged(tag, Box::new(value))),
        ]
    })
    .prop_map(|mut value| {
        well_formed(&mut value, &mut Default::default());
        value
    })
}

fn well_formed(value: &mut Value, finished: &mut std::collections::HashMap<String, bool>) {
    let (mut anchor, mut tag) = (None, None);
    let mut bare = std::mem::replace(value, Value::Null);
    loop {
        bare = match bare {
            Value::Anchored(name, inner) => {
                if anchor.is_none() && tag.is_none() {
                    anchor = Some(name);
                }
                *inner
            }
            Value::Tagged(name, inner) => {
                tag.get_or_insert(name);
                *inner
            }
            other => break *value = other,
        };
    }
    match value {
        Value::Alias(name) => {
            if finished.get(name.as_str()) != Some(&true) {
                *value = Value::String(format!("no anchor {name}"));
            }

            return;
        }
        Value::Anchored(..) | Value::Tagged(..) => unreachable!("taken off above"),
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_) => {}
    }
    if let Some(name) = &anchor {
        finished.insert(name.clone(), false);
    }
    match value {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| well_formed(item, finished)),
        Value::Object(pairs) => {
            for (key, value) in pairs {
                well_formed(key, finished);
                well_formed(value, finished);
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => {}
    }
    if let Some(name) = tag {
        *value = Value::Tagged(name, Box::new(std::mem::replace(value, Value::Null)));
    }
    if let Some(name) = anchor {
        finished.insert(name.clone(), true);
        *value = Value::Anchored(name, Box::new(std::mem::replace(value, Value::Null)));
    }
}

fn expanded(value: &Value, anchors: &mut std::collections::HashMap<String, Value>) -> Value {
    match value {
        Value::Anchored(name, inner) => {
            let inner = expanded(inner, anchors);
            anchors.insert(name.clone(), inner.clone());
            inner
        }
        Value::Alias(name) => anchors[name.as_str()].clone(),

        Value::Tagged(tag, inner) => Value::Tagged(tag.clone(), Box::new(expanded(inner, anchors))),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| expanded(item, anchors)).collect())
        }
        Value::Object(pairs) => Value::Object(
            pairs
                .iter()
                .map(|(key, value)| {
                    let key = expanded(key, anchors);
                    (key, expanded(value, anchors))
                })
                .collect(),
        ),
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::Float(_) | Value::String(_) => {
            value.clone()
        }
    }
}

fn layout() -> impl Strategy<Value = LayoutOptions> {
    (
        prop::option::weighted(0.9, 1..=8usize),
        prop::option::of(0..=8usize),
    )
        .prop_map(|(indent, seq_indent)| {
            let mut options = LayoutOptions::default();
            if let Some(indent) = indent {
                options = options.with_indent(indent);
            }
            if let Some(seq_indent) = seq_indent {
                options = options.with_seq_indent(seq_indent);
            }
            options
        })
}

fn read_back(v: &Value) -> Value {
    let text = v.to_yaml_string().unwrap();
    let tree = crate::parse(&text).unwrap_or_else(|e| panic!("parse failed for {text:?}: {e:?}"));
    Value::from_tree(&tree).unwrap_or_else(|e| panic!("from_tree failed for {text:?}: {e}"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn builder_value_round_trips(v in yaml_value()) {
        prop_assert_eq!(read_back(&v), v.clone(), "round-trip mismatch via {:?}", v.to_yaml_string().unwrap());
    }

    #[test]
    fn root_string_round_trips(s in string()) {
        let v = Value::String(s);
        prop_assert_eq!(read_back(&v), v.clone(), "round-trip mismatch via {:?}", v.to_yaml_string().unwrap());
    }

    #[test]
    fn root_string_writer_output_agrees_with_saphyr(s in string()) {
        use saphyr::LoadableYamlNode;
        let text = Value::String(s.clone()).to_yaml_string().unwrap();
        let docs = saphyr::Yaml::load_from_str(&text)
            .unwrap_or_else(|e| panic!("saphyr rejected writer output {text:?}: {e}"));
        prop_assert_eq!(docs.len(), 1, "docs for {:?}", text);
        prop_assert_eq!(docs[0].as_str(), Some(s.as_str()), "via {:?}", text);
    }

    #[test]
    fn multi_document_string_writer_output_agrees_with_saphyr(
        docs in prop::collection::vec(string(), 0..4),
    ) {
        use saphyr::LoadableYamlNode;
        let values: Vec<Value> = docs.iter().cloned().map(Value::String).collect();
        let text = Value::to_multi_string(&values).unwrap();
        let parsed = saphyr::Yaml::load_from_str(&text)
            .unwrap_or_else(|e| panic!("saphyr rejected writer output {text:?}: {e}"));
        prop_assert_eq!(parsed.len(), docs.len(), "document count for {:?}", text);
        for (doc, expected) in parsed.iter().zip(&docs) {
            prop_assert_eq!(doc.as_str(), Some(expected.as_str()), "via {:?}", text);
        }
    }

    #[test]
    fn float_round_trips_bit_for_bit(f in float()) {
        let v = Value::Float(f);
        let Value::Float(back) = read_back(&v) else {
            panic!("{:?} did not read back as a float", v.to_yaml_string().unwrap());
        };
        prop_assert_eq!(back.to_bits(), f.to_bits(), "via {:?}", v.to_yaml_string().unwrap());
    }

    #[test]
    fn multi_document_round_trips(docs in prop::collection::vec(yaml_value(), 0..4)) {
        let text = Value::to_multi_string(&docs).unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?}: {e:?}"));
        let decoded = Value::from_stream(&tree)
            .unwrap_or_else(|e| panic!("from_stream failed for {text:?}: {e}"));
        prop_assert_eq!(decoded, docs, "round-trip mismatch via {:?}", text);
    }

    #[test]
    fn anchors_and_aliases_round_trip_unexpanded(v in referenced_value()) {
        let text = v.to_yaml_string().unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?}: {e:?}"));
        prop_assert_eq!(tree.emit(), text.clone(), "emit != source");
        let options = crate::DecodeOptions {
            expand_aliases: false,
            ..crate::DecodeOptions::default()
        };
        let back = Value::from_tree_with(&tree, &options)
            .unwrap_or_else(|e| panic!("decode failed for {text:?}: {e}"));
        prop_assert_eq!(back, v.clone(), "round-trip mismatch via {:?}", text);
    }

    #[test]
    fn written_aliases_expand_to_their_anchors(v in referenced_value()) {
        let text = v.to_yaml_string().unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?}: {e:?}"));
        let options = crate::DecodeOptions {
            max_alias_depth: usize::MAX,
            ..crate::DecodeOptions::default()
        };
        let back = Value::from_tree_with(&tree, &options)
            .unwrap_or_else(|e| panic!("decode failed for {text:?}: {e}"));
        let expected = expanded(&v, &mut Default::default());
        prop_assert_eq!(back, expected, "wrong expansion of {:?}", text);
    }

    #[test]
    fn builder_value_round_trips_at_every_width(v in yaml_value(), layout in layout()) {
        let text = v.to_yaml_string_with(&layout).unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?} ({layout:?}): {e:?}"));
        prop_assert_eq!(tree.emit(), text.clone(), "emit != source");
        let back = Value::from_tree(&tree)
            .unwrap_or_else(|e| panic!("from_tree failed for {text:?} ({layout:?}): {e}"));
        prop_assert_eq!(back, v.clone(), "round-trip mismatch via {:?} ({:?})", text, layout);

        prop_assert_eq!(v.build_with(&layout).unwrap().emit(), text);
    }

    #[test]
    fn a_width_changes_indentation_only(v in yaml_value(), layout in layout()) {

        fn bare(text: &str) -> String {
            text.lines()
                .map(|line| {
                    let line = line.trim_start_matches(' ');
                    let header = line.rfind('|').is_some_and(|at| {
                        let rest = &line[at + 1..];
                        !rest.is_empty()
                            && rest.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-'))
                    });
                    match header {
                        true => line.chars().filter(|c| !c.is_ascii_digit()).collect(),
                        false => line.to_string(),
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        let plain = v.to_yaml_string().unwrap();
        let wide = v.to_yaml_string_with(&layout).unwrap();

        if plain.matches('|').count() == wide.matches('|').count() {
            prop_assert_eq!(bare(&plain), bare(&wide), "{:?}", layout);
        }
    }

    #[test]
    fn multi_document_round_trips_at_every_width(
        docs in prop::collection::vec(yaml_value(), 0..4),
        layout in layout(),
    ) {
        let text = Value::to_multi_string_with(&docs, &layout).unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?} ({layout:?}): {e:?}"));
        let decoded = Value::from_stream(&tree)
            .unwrap_or_else(|e| panic!("from_stream failed for {text:?} ({layout:?}): {e}"));
        prop_assert_eq!(decoded, docs, "round-trip mismatch via {:?} ({:?})", text, layout);
    }

    #[test]
    fn anchors_and_aliases_round_trip_at_every_width(v in referenced_value(), layout in layout()) {
        let text = v.to_yaml_string_with(&layout).unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?} ({layout:?}): {e:?}"));
        prop_assert_eq!(tree.emit(), text.clone(), "emit != source");
        let options = crate::DecodeOptions {
            expand_aliases: false,
            ..crate::DecodeOptions::default()
        };
        let back = Value::from_tree_with(&tree, &options)
            .unwrap_or_else(|e| panic!("decode failed for {text:?} ({layout:?}): {e}"));
        prop_assert_eq!(back, v.clone(), "round-trip mismatch via {:?} ({:?})", text, layout);
    }

    #[test]
    fn parse_emit_is_stable(v in yaml_value()) {
        let text = v.to_yaml_string().unwrap();
        let tree = crate::parse(&text)
            .unwrap_or_else(|e| panic!("parse failed for {text:?}: {e:?}"));
        prop_assert_eq!(tree.emit(), text.clone(), "emit != source for {:?}", text);
    }
}

fn assert_invalid_tag_refused(result: Result<String, crate::BuildError>) {
    assert_eq!(
        result,
        Err(crate::BuildError::InvalidTag { tag: "x".into() })
    );
}

#[test]
fn regression_seed_cac64_tagged_null_is_refused() {
    let v = Value::Tagged("x".into(), Box::new(Value::Null));
    assert_invalid_tag_refused(v.to_yaml_string());
    assert!(matches!(
        v.build(),
        Err(crate::BuildError::InvalidTag { .. })
    ));
}

#[test]
fn regression_seed_9cdf_tagged_null_multi_document_is_refused() {
    let v = Value::Tagged("x".into(), Box::new(Value::Null));
    assert_invalid_tag_refused(Value::to_multi_string(&[v]));
}

#[test]
fn regression_seed_ebc91_tagged_null_at_default_layout_is_refused() {
    let v = Value::Tagged("x".into(), Box::new(Value::Null));
    let layout = LayoutOptions::default();
    assert_invalid_tag_refused(v.to_yaml_string_with(&layout));
    assert!(matches!(
        v.build_with(&layout),
        Err(crate::BuildError::InvalidTag { .. })
    ));
}

#[test]
fn regression_seed_131ef_array_key_round_trips_at_default_layout() {
    let v = Value::Object(vec![(
        Value::Array(vec![Value::String("-[".into())]),
        Value::Null,
    )]);
    let layout = LayoutOptions::default();
    let text = v.to_yaml_string_with(&layout).unwrap();
    let tree = crate::parse(&text)
        .unwrap_or_else(|e| panic!("parse failed for {text:?} ({layout:?}): {e:?}"));
    assert_eq!(tree.emit(), text, "emit != source");
    let back = Value::from_tree(&tree)
        .unwrap_or_else(|e| panic!("from_tree failed for {text:?} ({layout:?}): {e}"));
    assert_eq!(back, v, "round-trip mismatch via {text:?}");
    assert_eq!(v.build_with(&layout).unwrap().emit(), text);

    let options = crate::DecodeOptions {
        expand_aliases: false,
        ..crate::DecodeOptions::default()
    };
    let back = Value::from_tree_with(&tree, &options).unwrap();
    assert_eq!(back, v);
}
