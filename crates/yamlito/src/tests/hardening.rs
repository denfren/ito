use crate::{ParseOptions, Value, parse, parse_recover, parse_recover_with, parse_with};

struct Shape {
    name: &'static str,
    source: fn(usize) -> String,
    opener: fn(usize) -> usize,
}

const SHAPES: &[Shape] = &[
    Shape {
        name: "flow sequence",
        source: |n| format!("{}{}\n", "[".repeat(n), "]".repeat(n)),
        opener: |level| level,
    },
    Shape {
        name: "flow mapping",
        source: |n| format!("{}1{}\n", "{a: ".repeat(n), "}".repeat(n)),
        opener: |level| level * 4,
    },
    Shape {
        name: "flow sequence of single-pair mappings",

        source: |n| format!("{}1{}\n", "[a: ".repeat(n / 2), "]".repeat(n / 2)),
        opener: |level| level / 2 * 4 + level % 2,
    },
    Shape {
        name: "compact block sequence",
        source: |n| format!("{}a\n", "- ".repeat(n)),
        opener: |level| level * 2,
    },
    Shape {
        name: "block sequence, one level per line",
        source: |n| {
            let mut s = String::new();
            for level in 0..n {
                s.push_str(&" ".repeat(level));
                s.push_str("-\n");
            }
            s
        },
        opener: |level| level * (level + 5) / 2,
    },
    Shape {
        name: "block mapping",
        source: |n| {
            let mut s = String::new();
            for level in 0..n {
                s.push_str(&" ".repeat(level));
                s.push_str("k:\n");
            }
            s
        },
        opener: |level| level * (level + 7) / 2,
    },
    Shape {
        name: "mapping in a compact sequence item",

        source: |n| {
            let mut s = String::new();
            for line in 0..n / 2 {
                s.push_str(&" ".repeat(line * 2));
                s.push_str("- k:\n");
            }
            s
        },
        opener: |level| {
            let line = level / 2;
            line * (line + 6) + level % 2 * 2
        },
    },
    Shape {
        name: "explicit keys",
        source: |n| format!("{}a\n", "? ".repeat(n)),
        opener: |level| level * 2,
    },
    Shape {
        name: "compact sequences as explicit keys",

        source: |n| format!("{}a\n", "? - ".repeat(n / 2)),
        opener: |level| level * 2,
    },
    Shape {
        name: "explicit keys in compact sequence items",
        source: |n| format!("{}a\n", "- ? ".repeat(n / 2)),
        opener: |level| level * 2,
    },
    Shape {
        name: "compact sequence after an explicit ':', one pair per line",

        source: explicit_value_chain,
        opener: |level| {
            let source = explicit_value_chain(level + 4);
            let (at, _) = source
                .match_indices(['?', '-'])
                .nth(level)
                .expect("an opener per level");
            at
        },
    },
    Shape {
        name: "empty-key block mapping, one level per line",

        source: |n| {
            let mut s = String::new();
            for level in 0..n {
                s.push_str(&" ".repeat(level));
                s.push_str(":\n");
            }
            s
        },
        opener: |level| level * (level + 5) / 2,
    },
    Shape {
        name: "flow sequence of empty-key pairs",

        source: |n| format!("{}1{}\n", "[: ".repeat(n / 2), "]".repeat(n / 2)),
        opener: |level| level / 2 * 3 + level % 2,
    },
];

fn explicit_value_chain(n: usize) -> String {
    let pairs = n / 2;
    let mut s = String::from("? k\n");
    for pair in 1..pairs {
        s.push_str(&" ".repeat((pair - 1) * 4));
        s.push_str(": - ? k\n");
    }
    s.push_str(&" ".repeat((pairs - 1) * 4));
    s.push_str(": - x\n");
    s
}

const LIMIT: usize = 128;

#[test]
fn default_max_depth_is_128() {
    assert_eq!(ParseOptions::default().max_depth, LIMIT);
}

#[test]
fn nesting_at_the_limit_parses() {
    for shape in SHAPES {
        let source = (shape.source)(LIMIT);
        let tree = parse(&source)
            .unwrap_or_else(|e| panic!("{}: {LIMIT} levels must parse: {e}", shape.name));
        assert_eq!(tree.emit(), source, "{}", shape.name);

        let _ = Value::from_stream(&tree);
        let _ = crate::debug::cst_string(&tree);
        let _ = crate::debug::ast_string(&tree);
    }
}

#[test]
fn nesting_past_the_limit_is_a_positioned_error() {
    for shape in SHAPES {
        let source = (shape.source)(LIMIT + 2);
        let err = parse(&source).expect_err(shape.name);
        assert!(
            err.message.contains("128") && err.message.contains("max_depth"),
            "{}: the message must name the limit and the option: {}",
            shape.name,
            err.message
        );
        assert_eq!(
            usize::from(err.offset),
            (shape.opener)(LIMIT),
            "{}: the error must point at the collection that crosses the limit",
            shape.name
        );
    }
}

#[test]
fn recovery_from_the_limit_is_lossless() {
    for shape in SHAPES {
        let source = (shape.source)(LIMIT + 2);
        let (tree, errors) = parse_recover(&source);
        assert_eq!(errors.len(), 1, "{}", shape.name);
        assert_eq!(tree.emit(), source, "{}", shape.name);
    }
}

#[test]
fn very_deep_nesting_does_not_overflow_the_stack() {
    for shape in SHAPES {
        if shape.name.contains("per line") || shape.name.contains("mapping") {
            continue;
        }
        let source = (shape.source)(100_000);
        assert!(parse(&source).is_err(), "{}", shape.name);
    }
    for shape in SHAPES {
        let source = (shape.source)(2_000);
        assert!(parse(&source).is_err(), "{}", shape.name);
    }
}

#[test]
fn a_long_run_of_property_lines_is_not_recursion() {
    let source = format!("{}a\n", "!t\n".repeat(100_000));
    let (tree, _) = parse_recover(&source);
    assert_eq!(tree.emit(), source);
}

#[test]
fn max_depth_is_configurable() {
    let two = ParseOptions::default().with_max_depth(2);
    assert!(parse_with("a: [1, 2]\n", &two).is_ok());
    let err = parse_with("a: [[1], 2]\n", &two).expect_err("three levels");
    assert_eq!(usize::from(err.offset), 4);
    assert!(err.message.contains("2 levels"), "{}", err.message);

    let zero = ParseOptions::default().with_max_depth(0);
    assert!(parse_with("just a scalar\n", &zero).is_ok());
    assert!(parse_with("a: 1\n", &zero).is_err());
    let one = ParseOptions::default().with_max_depth(1);
    assert!(parse_with("a: 1\n---\nb: 2\n---\n- c\n", &one).is_ok());

    let (tree, errors) = parse_recover_with("[[[]]]\n", &two);
    assert_eq!(errors.len(), 1);
    assert_eq!(tree.emit(), "[[[]]]\n");
}

#[test]
fn a_raised_limit_parses_deeper_input() {
    ito_testkit::with_big_stack(|| {
        let options = ParseOptions::default().with_max_depth(5_000);
        for shape in SHAPES {
            let source = (shape.source)(1_000);
            let tree =
                parse_with(&source, &options).unwrap_or_else(|e| panic!("{}: {e}", shape.name));
            assert_eq!(tree.emit(), source, "{}", shape.name);
        }
    });
}

#[test]
fn builder_output_within_the_limit_builds() {
    let mut seq = Value::Integer(1);
    let mut map = Value::Integer(1);
    for _ in 0..LIMIT {
        seq = Value::Array(vec![seq]);
        map = Value::Object(vec![("k".into(), map)]);
    }
    for value in [seq, map] {
        let tree = value.build().unwrap();
        assert_eq!(Value::from_tree(&tree).unwrap(), value);
    }
}

#[test]
fn builder_output_past_the_limit_is_not_a_panic() {
    let mut seq = Value::Integer(1);
    for _ in 0..LIMIT + 1 {
        seq = Value::Array(vec![seq]);
    }
    let built = crate::tests::common::catch(|| seq.build());
    assert!(built.is_ok(), "build() panicked: {}", built.unwrap_err());
    let too_deep = crate::BuildError::TooDeep { max_depth: LIMIT };
    assert_eq!(built.unwrap().unwrap_err(), too_deep);
    assert_eq!(seq.to_yaml_string().unwrap_err(), too_deep);
    assert_eq!(
        too_deep.to_string(),
        "the value is nested deeper than 128 levels"
    );
}

#[test]
fn parse_recover_is_lossless_over_the_corpus() {
    let corpus = crate::tests::common::corpus();
    assert!(corpus.len() > 300, "corpus went missing");
    let mut failed = 0;
    for source in &corpus {
        let (tree, errors) = parse_recover(source);
        assert_eq!(tree.emit(), *source, "emit() != source");
        failed += usize::from(!errors.is_empty());

        for (at, _) in source.match_indices('\n') {
            let prefix = &source[..at];
            assert_eq!(
                parse_recover(prefix).0.emit(),
                prefix,
                "prefix of {source:?}"
            );
        }
    }
    assert!(failed > 0, "the corpus has no failing documents");
}

#[test]
fn every_valid_escape_parses() {
    let source = concat!(
        r#""\0 \a \b \t \	 \n \v \f \r \e \  \" \/ \\ \N \_ \L \P \x41 \u00e9 \U0001F600""#,
        "\n"
    );
    let tree = parse(source).expect("all escapes are valid");
    assert_eq!(
        Value::from_tree(&tree).unwrap(),
        Value::String(
            "\0 \u{7} \u{8} \t \t \n \u{b} \u{c} \r \u{1b}   \" / \\ \u{85} \u{a0} \u{2028} \u{2029} A é 😀"
                .to_string()
        )
    );

    let tree = parse("\"a\\\n  b\"\n").unwrap();
    assert_eq!(Value::from_tree(&tree).unwrap(), Value::String("ab".into()));
    let tree = parse("\"a\\\r\n  b\"\r\n").unwrap();
    assert_eq!(Value::from_tree(&tree).unwrap(), Value::String("ab".into()));
}

#[test]
fn an_invalid_escape_is_a_parse_error_at_the_backslash() {
    for (source, offset, needle) in [
        ("\"\\.\"\n", 1, "\\."),
        ("a: \"quoted \\' scalar\"\n", 11, "\\'"),
        ("- \"\\q\"\n", 3, "\\q"),
        ("[\"ok\", \"\\é\"]\n", 8, "\\é"),
        ("{\"\\q\": 1}\n", 2, "\\q"),
        ("\"\\q\": 1\n", 1, "\\q"),
        ("k: v\n\"\\q\": 1\n", 6, "\\q"),
        ("a: \"\\x4\"\n", 4, "\\x"),
        ("a: \"\\xZZ\"\n", 4, "\\x"),
        ("a: \"\\x+1\"\n", 4, "\\x"),
        ("a: \"\\u12\"\n", 4, "\\u"),
        ("a: \"\\U0000004\"\n", 4, "\\U"),
        ("a: \"\\U00110000\"\n", 4, "\\U"),
    ] {
        let err = parse(source).expect_err(source);
        assert_eq!(
            usize::from(err.offset),
            offset,
            "{source:?}: {}",
            err.message
        );
        assert!(
            err.message.contains(needle),
            "{source:?}: the message must quote the escape: {}",
            err.message
        );
        let (tree, errors) = parse_recover(source);
        assert_eq!(errors.len(), 1);
        assert_eq!(tree.emit(), source);
    }
}

#[test]
fn single_quoted_scalars_have_no_escapes_to_reject() {
    let tree = parse("'\\. \\q \\x'\n").unwrap();
    assert_eq!(
        Value::from_tree(&tree).unwrap(),
        Value::String("\\. \\q \\x".into())
    );
}

#[test]
fn a_surrogate_pair_escape_is_one_character() {
    for source in ["\"\\ud83d\\ude00\"\n", "\"\\uD83D\\uDE00\"\n"] {
        let tree = parse(source).expect(source);
        assert_eq!(Value::from_tree(&tree).unwrap(), Value::String("😀".into()));
    }
    let tree = parse("{\"k\": \"a\\ud83d\\ude00b \\udbff\\udfff\"}\n").unwrap();
    assert_eq!(
        Value::from_tree(&tree).unwrap(),
        Value::Object(vec![("k".into(), Value::String("a😀b \u{10FFFF}".into()))])
    );
}

#[test]
fn ascii_json_is_yaml() {
    let json = r#"{"emoji": "\ud83d\ude00", "list": ["\u00e9", "\ud834\udd1e"]}"#;
    let expected: serde_json::Value = serde_json::from_str(json).unwrap();
    let tree = parse(json).unwrap();
    let got = serde_json::to_value(Value::from_tree(&tree).unwrap()).unwrap();
    assert_eq!(got, expected);
}

#[test]
fn a_lone_surrogate_is_an_error() {
    for (source, offset) in [
        ("\"\\ud83d\"\n", 1),
        ("\"\\ud83d x\"\n", 1),
        ("\"\\ud83d\\u0041\"\n", 1),
        ("\"\\ud83d\\ud83d\"\n", 1),
        ("\"\\ude00\"\n", 1),
        ("\"a\\ude00\\ud83d\"\n", 2),
        ("\"\\ud83d\\\n\\ude00\"\n", 1),
        ("\"\\U0000D83D\"\n", 1),
    ] {
        let err = parse(source).expect_err(source);
        assert_eq!(
            usize::from(err.offset),
            offset,
            "{source:?}: {}",
            err.message
        );
        assert!(
            err.message.contains("surrogate"),
            "{source:?}: {}",
            err.message
        );
    }
}

#[test]
fn keep_chomping_counts_a_final_whitespace_only_line() {
    let decoded = |source: &str| {
        let tree = parse(source).expect(source);
        assert_eq!(tree.emit(), source);
        Value::from_tree(&tree).unwrap()
    };
    let item = |s: &str| Value::Array(vec![Value::String(s.to_string())]);

    assert_eq!(decoded("- |+\n\n"), item("\n"));
    assert_eq!(decoded("- |+\n   \n"), item("\n"));
    assert_eq!(decoded("- |+\n   "), item("\n"));
    assert_eq!(decoded("- >+\n   "), item("\n"));

    assert_eq!(decoded("- |+\n  x\n  "), item("x\n\n"));
    assert_eq!(decoded("- |+\n  x\n"), item("x\n"));
    assert_eq!(decoded("- |+\n  x"), item("x\n"));

    assert_eq!(decoded("- |+\n"), item(""));
    assert_eq!(decoded("- |+"), item(""));

    assert_eq!(decoded("- |\n   "), item(""));
    assert_eq!(decoded("- |\n  x\n  "), item("x\n"));
    assert_eq!(decoded("- |-\n  x\n  "), item("x"));
}

fn docs(source: &str) -> Vec<Value> {
    let tree = parse(source).unwrap_or_else(|e| panic!("{source:?} does not parse: {e}"));
    assert_eq!(tree.emit(), source);
    Value::from_stream(&tree).unwrap_or_else(|e| panic!("{source:?} does not decode: {e}"))
}

fn map(pairs: &[(&str, Value)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| {
                (
                    if k.is_empty() {
                        Value::Null
                    } else {
                        Value::from(*k)
                    },
                    v.clone(),
                )
            })
            .collect(),
    )
}

fn str(s: &str) -> Value {
    Value::String(s.to_string())
}

#[track_caller]
fn assert_rejected(cases: &[(&str, usize, &str)]) {
    for &(source, offset, needle) in cases {
        let err = match parse(source) {
            Err(err) => err,
            Ok(_) => panic!("{source:?} must be rejected"),
        };
        assert_eq!(
            usize::from(err.offset),
            offset,
            "{source:?}: {}",
            err.message
        );
        assert!(
            err.message.contains(needle),
            "{source:?}: the message must mention {needle:?}: {}",
            err.message
        );
        let (tree, errors) = parse_recover(source);
        assert_eq!(errors.first(), Some(&err), "{source:?}");
        assert_eq!(tree.emit(), source);
    }
}

fn root(tree: &crate::SyntaxTree) -> crate::ast::Node {
    use crate::ast::{AstNode, Stream};
    Stream::cast(tree.root().clone())
        .unwrap()
        .documents()
        .next()
        .unwrap()
        .root_node()
        .unwrap()
}

#[test]
fn an_empty_key_is_valid_in_every_position() {
    let empty = |v: Value| map(&[("", v)]);

    assert_eq!(
        docs("k: v\n: e\n!!null : t\n"),
        [map(&[("k", str("v")), ("", str("e")), ("", str("t"))])]
    );
    assert_eq!(docs(": a\n: b\n"), [map(&[("", str("a")), ("", str("b"))])]);

    assert_eq!(
        docs("a:\n  b: 1\n  : 2\n"),
        [map(&[(
            "a",
            map(&[("b", Value::Integer(1)), ("", Value::Integer(2))])
        )])]
    );
    assert_eq!(
        docs("? a\n: 1\n: 2\n"),
        [map(&[("a", Value::Integer(1)), ("", Value::Integer(2))])]
    );

    assert_eq!(docs("- :\n"), [Value::Array(vec![empty(Value::Null)])]);
    assert_eq!(
        docs("- : a\n  b: c\n- !!str : d\n"),
        [Value::Array(vec![
            map(&[("", str("a")), ("b", str("c"))]),
            Value::Object(vec![(str(""), str("d"))]),
        ])]
    );

    assert_eq!(
        docs("[ : a, :b, :, &x : c ]\n"),
        [Value::Array(vec![
            empty(str("a")),
            str(":b"),
            empty(Value::Null),
            empty(str("c")),
        ])]
    );
    assert_eq!(docs("[:]\n"), [Value::Array(vec![empty(Value::Null)])]);
    assert_eq!(docs("{:}\n"), [empty(Value::Null)]);
    assert_eq!(
        docs("{a: 1, :}\n"),
        [map(&[("a", Value::Integer(1)), ("", Value::Null)])]
    );

    assert_eq!(docs(":\n"), [empty(Value::Null)]);
    assert_eq!(docs("a:\n  :\n"), [map(&[("a", empty(Value::Null))])]);
}

#[test]
fn an_empty_key_is_a_null_scalar_with_its_properties() {
    use crate::ast::Node;
    for source in [
        "k: v\n!t : x\n",
        "- !t : x\n",
        "[!t : x]\n",
        "{!t : x}\n",
        "!t : x\n",
    ] {
        let tree = parse(source).expect(source);
        let entry = tree
            .root()
            .descendants()
            .filter(|n| {
                matches!(
                    n.kind(),
                    crate::SyntaxKind::BLOCK_MAPPING_ENTRY | crate::SyntaxKind::FLOW_MAPPING_ENTRY
                )
            })
            .last()
            .expect(source);
        let mut nodes = entry.children().filter_map(Node::cast);
        let Some(Node::Scalar(key)) = nodes.next() else {
            panic!("{source:?}: the key is a scalar node");
        };
        assert!(key.is_null(), "{source:?}");
        let tag = key.properties().and_then(|p| p.tag()).expect(source);
        assert_eq!(tag.text(), "!t", "{source:?}");
        let Some(Node::Scalar(value)) = nodes.next() else {
            panic!("{source:?}: the value is a scalar node");
        };
        assert_eq!(
            crate::quoting::decoded_text(&value).unwrap(),
            "x",
            "{source:?}"
        );
    }
}

#[test]
fn an_explicit_key_may_be_a_block_collection() {
    use crate::ast::Node;

    for (source, seq_key, value) in [
        ("? - a\n  - b\n: c\n", true, "scalar"),
        ("?\n- a\n- b\n:\n- c\n- d\n", true, "sequence"),
        ("? - a\n: - b\n  - c\n", true, "sequence"),
        ("? a: 1\n  b: 2\n: c: 3\n  d: 4\n", false, "mapping"),
        ("? : x\n", false, "none"),
        ("?\n  a: 1\n:\n  b: 2\n", false, "mapping"),
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        let node = root(&tree);
        let mapping = node.as_mapping().expect(source);
        assert_eq!(mapping.len(), 1, "{source:?}");
        let (key, val) = mapping.pairs().next().expect(source);
        let key = key.expect(source);
        assert_eq!(key.as_sequence().is_some(), seq_key, "{source:?}");
        assert_eq!(key.as_mapping().is_some(), !seq_key, "{source:?}");
        let got = match &val {
            None => "none",
            Some(Node::Scalar(_)) => "scalar",
            Some(v) if v.as_sequence().is_some() => "sequence",
            Some(v) if v.as_mapping().is_some() => "mapping",
            Some(_) => "other",
        };
        assert_eq!(got, value, "{source:?}");
    }
}

#[test]
fn an_explicit_key_may_start_a_compact_mapping() {
    assert_eq!(
        docs("- ? earth\n  : blue\n  ? moon\n  : white\n- x\n"),
        [Value::Array(vec![
            map(&[("earth", str("blue")), ("moon", str("white"))]),
            str("x"),
        ])]
    );

    assert_eq!(docs("? a\n: b\n"), [map(&[("a", str("b"))])]);
    assert_eq!(docs("? a\n  b\n: c\n  d\n"), [map(&[("a b", str("c d"))])]);
    assert_eq!(docs("? 'a'\n: \"b\"\n"), [map(&[("a", str("b"))])]);
    assert_eq!(docs("? |\n  a\n: |\n  b\n"), [map(&[("a\n", str("b\n"))])]);
}

#[test]
fn properties_on_the_first_key_of_a_compact_mapping() {
    use crate::ast::Node;
    let source = "- &a k: v\n  b: 1\n  !t c: 2\n";
    assert_eq!(
        docs(source),
        [Value::Array(vec![Value::Object(vec![
            (str("k"), str("v")),
            (str("b"), Value::Integer(1)),
            (
                Value::Tagged("!t".into(), Box::new(str("c"))),
                Value::Integer(2)
            ),
        ])])]
    );

    let tree = parse(source).unwrap();
    let seq = root(&tree);
    let item = seq.as_sequence().unwrap().iter().next().unwrap();
    assert!(item.properties().is_none());
    let (key, _) = item.as_mapping().unwrap().pairs().next().unwrap();
    let key = key.unwrap();
    assert!(matches!(key, Node::Scalar(_)));
    assert_eq!(
        key.properties().unwrap().anchor_name().as_deref(),
        Some("a")
    );

    assert_rejected(&[("- &a k: v\n     b: 1\n", 9, "indentation")]);
}

#[test]
fn well_formed_directives_parse() {
    for source in [
        "%YAML 1.2\n---\na\n",
        "%YAML 1.1\n---\na\n",
        "%YAML 1.3\n---\na\n",
        "%YAML  \t 1.2  # comment\n---\n",
        "# comment\n%YAML 1.2\n---\n",
        "%TAG ! tag:example.com,2000:\n%TAG !! tag:example.com,2000:\n%TAG !e! tag:e.com:\n---\n",
        "%YAML 1.2\n%TAG !e! tag:e.com:\n---\n",
        "%FOO bar baz\n---\n",
        "%YAMLL 1.2 x y\n---\n",
        "%YAML 1.2\n---\na\n...\n%YAML 1.2\n---\nb\n",
        "a\n...\n%TAG !e! tag:e.com:\n---\nb\n",
        "--- a\n...\n# comment\n\n%YAML 1.2\n---\nb\n",
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
    }
}

#[test]
fn a_malformed_directive_is_a_positioned_error() {
    assert_rejected(&[
        ("%YAML 1.2 foo\n---\n", 10, "'foo'"),
        ("%YAML 1.2 1.2\n---\n", 10, "'1.2'"),
        ("%YAML\n---\n", 5, "version"),
        ("%YAML # c\n---\n", 5, "version"),
        ("%YAML 1\n---\n", 6, "'1'"),
        ("%YAML 1.\n---\n", 6, "'1.'"),
        ("%YAML one.two\n---\n", 6, "'one.two'"),
        ("%YAML 1.1#...\n---\n", 6, "'1.1#...'"),
        ("%YAML 2.0\n---\n", 6, "2.0"),
        ("%YAML 0.9\n---\n", 6, "0.9"),
        ("%YAML 1.2\n%YAML 1.2\n---\n", 10, "second %YAML"),
        (
            "%YAML 1.2\n%TAG !e! a:\n%YAML 1.1\n---\n",
            22,
            "second %YAML",
        ),
        ("%TAG\n---\n", 4, "handle and a prefix"),
        ("%TAG !e!\n---\n", 8, "handle and a prefix"),
        ("%TAG !e! tag:a extra\n---\n", 15, "handle and a prefix"),
        ("%TAG e tag:a\n---\n", 5, "'e'"),
        ("%TAG !e tag:a\n---\n", 5, "'!e'"),
        ("%TAG !e! tag:a\n%TAG !e! tag:b\n---\n", 15, "'!e!'"),
        ("a: 1\n%YAML 1.2\n---\nb: 2\n", 5, "'...'"),
        ("---\nscalar # c\n%YAML 1.2\n---\nx\n", 15, "'...'"),
        ("!foo \"bar\"\n%TAG ! tag:e.com:\n---\nx\n", 11, "'...'"),
        ("--- a\n--- [b]\n%FOO\n--- c\n", 14, "'...'"),
    ]);

    assert_eq!(docs("--- a\n%FOO\n"), [str("a %FOO")]);
}

#[test]
fn a_block_sequence_cannot_share_its_keys_line() {
    assert_rejected(&[
        ("key: - a\n     - b\n", 5, "block sequence"),
        ("key: -\n", 5, "block sequence"),
        ("a:\n  b: - c\n", 8, "block sequence"),
        ("- k: - a\n", 5, "block sequence"),
        (": - a\n", 2, "block sequence"),
    ]);

    for source in ["key:\n- a\n", "key:\n  - a\n", "? key\n: - a\n  - b\n"] {
        parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
    }
}

#[test]
fn properties_cannot_precede_a_block_sequence_on_its_line() {
    assert_rejected(&[
        ("&anchor - sequence entry\n", 8, "block sequence"),
        ("!t - a\n", 3, "block sequence"),
        ("- &a - b\n", 5, "block sequence"),
        ("k:\n  &a - b\n", 8, "block sequence"),
        ("? &a - b\n", 5, "block sequence"),
        ("? a\n: &a - b\n", 9, "block sequence"),
    ]);
    for source in [
        "&a\n- b\n",
        "k: &a\n  - b\n",
        "k: &a\n- b\n",
        "- &a\n  - b\n",
    ] {
        parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
    }
}

#[test]
fn a_node_has_at_most_one_anchor_and_one_tag() {
    assert_rejected(&[
        ("&a &b x\n", 3, "second anchor"),
        ("!t !u x\n", 3, "second tag"),
        ("&a !t &b x\n", 6, "second anchor"),
        ("k: !t &a !u x\n", 9, "second tag"),
        ("- &a &b\n", 5, "second anchor"),
        ("[&a &b x]\n", 4, "second anchor"),
        ("{k: !t !u x}\n", 7, "second tag"),
        ("&a &b k: v\n", 3, "second anchor"),
        ("top2: &node2\n  &v2 val2\n", 15, "second anchor"),
        ("&a\n&b x\n", 3, "second anchor"),
        ("!t\n!u\nx\n", 3, "second tag"),
        ("- !t\n  !u x\n", 7, "second tag"),
        ("k: &a\n  &b [x]\n", 8, "second anchor"),
        ("k: &a\n  &b |\n  x\n", 8, "second anchor"),
        ("k: &a\n  &b\n", 8, "second anchor"),
    ]);

    for source in [
        "&a !t x\n",
        "!t &a x\n",
        "&a\n!t x\n",
        "k: !t\n  &a x\n",
        "top1: &node1\n  &k1 key1: val1\n",
        "&a\n&b k: v\n",
        "!!map\n!!str k: v\n",
        "- &a\n  &b : v\n",
    ] {
        parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
    }
}

#[test]
fn a_byte_order_mark_has_no_width() {
    let one_two = map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))]);
    for source in [
        "\u{FEFF}a: 1\nb: 2\n",
        "\u{FEFF}# c\na: 1\nb: 2\n",
        "\u{FEFF}---\na: 1\nb: 2\n",
        "# c\n\n\u{FEFF}a: 1\nb: 2\n",
    ] {
        assert_eq!(docs(source), std::slice::from_ref(&one_two), "{source:?}");
    }
    assert_eq!(
        docs("\u{FEFF}a:\n  b: 1\n"),
        [map(&[("a", map(&[("b", Value::Integer(1))]))])]
    );
    assert_eq!(
        docs("\u{FEFF}- a\n- b\n"),
        [Value::Array(vec![str("a"), str("b")])]
    );
    assert_eq!(docs("\u{FEFF}--- a\n"), [str("a")]);
    assert_eq!(docs("\u{FEFF}%YAML 1.2\n---\na\n"), [str("a")]);
    assert_eq!(docs("\u{FEFF}a\nb\n"), [str("a b")]);
    assert_eq!(docs("\u{FEFF}"), []);
    assert_eq!(docs("\u{FEFF}\n# only a comment\n"), []);
}

#[test]
fn a_byte_order_mark_may_start_a_later_document() {
    let a = map(&[("a", Value::Integer(1))]);
    let b = map(&[("b", Value::Integer(2))]);
    assert_eq!(docs("a: 1\n...\n\u{FEFF}b: 2\n"), [a.clone(), b.clone()]);
    assert_eq!(docs("a: 1\n\u{FEFF}---\nb: 2\n"), [a.clone(), b.clone()]);
    assert_eq!(
        docs("a: 1\n...\n\u{FEFF}# c\n\u{FEFF}---\nb: 2\n"),
        [a.clone(), b.clone()]
    );
    assert_eq!(docs("a: 1\n...\n\u{FEFF}%YAML 1.2\n---\nb: 2\n"), [a, b]);

    assert_eq!(docs("a\n\u{FEFF}--- b\n"), [str("a"), str("b")]);
    assert_eq!(docs("a\n\u{FEFF}# c\n--- b\n"), [str("a"), str("b")]);
    assert_eq!(docs("|\nx\n\u{FEFF}--- b\n"), [str("x\n"), str("b")]);
    assert_eq!(docs("--- a\n\u{FEFF}"), [str("a")]);

    let tree = parse("a\n...\n\u{FEFF}b\n\u{FEFF}--- c\n").unwrap();
    let kinds: Vec<_> = tree
        .root()
        .children_with_tokens()
        .map(|e| e.kind())
        .filter(|k| *k != crate::SyntaxKind::NEWLINE)
        .collect();
    use crate::SyntaxKind::{BOM, DOCUMENT};
    assert_eq!(kinds, [DOCUMENT, BOM, DOCUMENT, BOM, DOCUMENT]);
}

#[test]
fn a_byte_order_mark_elsewhere_is_an_error() {
    assert_rejected(&[
        ("a: 1\n\u{FEFF}b: 2\n", 8, "after document"),
        ("a\n\u{FEFF}b\n", 5, "after document"),
        ("\u{FEFF}\u{FEFF}a\n", 3, "BOM"),
        ("- \u{FEFF}a\n", 2, "BOM"),
        ("a:\n  \u{FEFF}b: 1\n", 3, "BOM"),
    ]);
}

#[test]
fn a_tab_cannot_indent_the_first_line_of_a_block_scalar() {
    assert_rejected(&[
        ("foo: |\n\t\nbar: 1\n", 7, "tab"),
        ("foo: >\n\t\nbar: 1\n", 7, "tab"),
        ("foo: |\n\n\ttext\n", 8, "tab"),
        ("a:\n  b: |+\n\n \t\n  c: 1\n", 13, "tab"),
        ("foo: |\n\t\n# comment\nbar: 1\n", 7, "tab"),
    ]);

    assert_eq!(
        docs("foo: |\n \t\nbar: 1\n"),
        [map(&[("foo", str("\t\n")), ("bar", Value::Integer(1))])]
    );

    assert_eq!(docs("|\n\ta\n"), [str("\ta\n")]);

    for (source, token) in [
        ("foo: |\n\t\n", "|"),
        ("foo: |\n\t\n\n# comment\n", "|"),
        ("foo: |\n\t\n...\n", "|"),
        ("foo: |\n\t\n---\nbar\n", "|"),
        ("- |+\n\n\t\n\n\n", "|+\n\n"),
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        let scalar = tree
            .root()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == crate::SyntaxKind::LITERAL_SCALAR)
            .expect(source);
        assert_eq!(scalar.text(), token, "{source:?}");
    }
    assert_eq!(docs("foo: |\n\t\n"), [map(&[("foo", str(""))])]);
    assert_eq!(docs("- |+\n\n\t\n\n\n"), [Value::Array(vec![str("\n")])]);
}

fn nth_node(
    source: &str,
    kinds: &[crate::SyntaxKind],
    nth: usize,
) -> (crate::SyntaxTree, crate::SyntaxNode) {
    let tree = parse(source).unwrap_or_else(|e| panic!("{source:?} does not parse: {e}"));
    let node = tree
        .root()
        .descendants()
        .filter(|n| kinds.contains(&n.kind()))
        .nth(nth)
        .expect("node exists");
    (tree, node)
}

#[test]
fn collapsing_a_mapping_whose_only_key_is_empty() {
    use crate::SyntaxKind::BLOCK_MAPPING;
    for (source, which, expected) in [
        ("k:\n  a: v\nz: 1\n", 1, "k: {}\nz: 1\n"),
        ("k:\n  : v\nz: 1\n", 1, "k: {}\nz: 1\n"),
        ("k:\n  :\nz: 1\n", 1, "k: {}\nz: 1\n"),
        ("-\n  : v\n- z\n", 0, "- {}\n- z\n"),
        ("k:\n  # c\n  : v\nz: 1\n", 1, "k:\n  # c\n  {}\nz: 1\n"),
    ] {
        let (mut tree, map) = nth_node(source, &[BLOCK_MAPPING], which);
        crate::edit::node::remove_member(&mut tree, &map, 0)
            .unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), expected, "{source:?}");
    }
}

#[test]
fn appending_to_a_multi_line_flow_collection_that_ends_in_an_empty_value() {
    use crate::SyntaxKind::{FLOW_MAPPING, FLOW_SEQUENCE};
    for (source, expected) in [
        (
            "{\n  a: 1,\n  b: 2\n}\n",
            "{\n  a: 1,\n  b: 2,\n  new: 7\n}\n",
        ),
        ("{\n  a: 1,\n  b:\n}\n", "{\n  a: 1,\n  b:,\n  new: 7\n}\n"),
        (
            "{\n  a: 1,\n  b: \n}\n",
            "{\n  a: 1,\n  b: ,\n  new: 7\n}\n",
        ),
        ("{\n  a: 1,\n  : \n}\n", "{\n  a: 1,\n  : ,\n  new: 7\n}\n"),
        (
            "{\n  a: 1,\n  !!str\n}\n",
            "{\n  a: 1,\n  !!str,\n  new: 7\n}\n",
        ),
    ] {
        let (mut tree, map) = nth_node(source, &[FLOW_MAPPING], 0);
        crate::edit::node::push_member(
            &mut tree,
            &map,
            "new",
            &Value::Integer(7),
            &crate::LayoutOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), expected, "{source:?}");
    }
    for (source, expected) in [
        ("[\n  a,\n  b: c\n]\n", "[\n  a,\n  b: c,\n  7\n]\n"),
        ("[\n  a,\n  b:\n]\n", "[\n  a,\n  b:,\n  7\n]\n"),
        ("[\n  a,\n  [b]\n]\n", "[\n  a,\n  [b],\n  7\n]\n"),
    ] {
        let (mut tree, seq) = nth_node(source, &[FLOW_SEQUENCE], 0);
        crate::edit::node::push_element(
            &mut tree,
            &seq,
            &Value::Integer(7),
            &crate::LayoutOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), expected, "{source:?}");
    }
}

#[test]
fn an_alias_may_be_an_implicit_key() {
    assert_eq!(
        docs("&a a: &b b\n*b : *a\n"),
        [map(&[("a", str("b")), ("b", str("a"))])]
    );
    assert_eq!(
        docs("k: &k key\ntop:\n  *k : first\n  other: 2\n  *k :\n    - nested\n"),
        [map(&[
            ("k", str("key")),
            (
                "top",
                map(&[
                    ("key", str("first")),
                    ("other", Value::Integer(2)),
                    ("key", Value::Array(vec![str("nested")])),
                ])
            ),
        ])]
    );
    assert_eq!(
        docs("- &x k\n-\n  *x : 1\n- {*x : 2, ? *x : 3, *x }\n"),
        [Value::Array(vec![
            str("k"),
            map(&[("k", Value::Integer(1))]),
            map(&[
                ("k", Value::Integer(2)),
                ("k", Value::Integer(3)),
                ("k", Value::Null)
            ]),
        ])]
    );

    let tree = parse("x: &a k\n*a : v\n").unwrap();
    let alias = tree
        .root()
        .descendants()
        .find(|n| n.kind() == crate::SyntaxKind::ALIAS_NODE)
        .unwrap();
    assert_eq!(
        alias.parent().unwrap().kind(),
        crate::SyntaxKind::BLOCK_MAPPING_ENTRY
    );

    assert_eq!(
        docs("a: &a 1\nb: *a\nc:\n  *a\nd: [*a]\n? *a\n: e\n"),
        [Value::Object(vec![
            (str("a"), Value::Integer(1)),
            (str("b"), Value::Integer(1)),
            (str("c"), Value::Integer(1)),
            (str("d"), Value::Array(vec![Value::Integer(1)])),
            (Value::Integer(1), str("e")),
        ])]
    );

    assert_eq!(
        docs("- &x k\n- *x : v\n  other: 1\n- *x :\n    - nested\n-\t*x\n"),
        [Value::Array(vec![
            str("k"),
            map(&[("k", str("v")), ("other", Value::Integer(1))]),
            map(&[("k", Value::Array(vec![str("nested")]))]),
            str("k"),
        ])]
    );
    assert_eq!(
        docs("x: &x k\n? a\n: *x : v\n  b: 1\n"),
        [map(&[
            ("x", str("k")),
            ("a", map(&[("k", str("v")), ("b", Value::Integer(1))])),
        ])]
    );
    assert_eq!(
        docs("[&x k, *x : v, *x :, *x , *x]\n"),
        [Value::Array(vec![
            str("k"),
            map(&[("k", str("v"))]),
            map(&[("k", Value::Null)]),
            str("k"),
            str("k"),
        ])]
    );
    for (source, parent) in [
        ("- &a k\n- *a : v\n", crate::SyntaxKind::BLOCK_MAPPING_ENTRY),
        ("[&a k, *a : v]\n", crate::SyntaxKind::FLOW_MAPPING_ENTRY),
    ] {
        let tree = parse(source).unwrap();
        let alias = tree
            .root()
            .descendants()
            .find(|n| n.kind() == crate::SyntaxKind::ALIAS_NODE)
            .unwrap();
        assert_eq!(alias.parent().unwrap().kind(), parent, "{source:?}");
    }

    assert_eq!(
        docs("x: &a k\ny:\n  *a\t: v\n"),
        [map(&[("x", str("k")), ("y", map(&[("k", str("v"))]))])]
    );

    for source in [
        "*a: v\n",
        "*a :v\n",
        "k: *a : v\n",
        "[*a :v]\n",
        "k:\n\t*a : v\n",
        "-\t*a : v\n",
        "*a\n: v\n",
    ] {
        let (tree, errors) = parse_recover(source);
        assert!(!errors.is_empty(), "{source:?} must be rejected");
        assert_eq!(tree.emit(), source);
    }
}

fn last_entry(tree: &crate::SyntaxTree) -> (Option<crate::ast::Node>, Option<crate::ast::Node>) {
    use crate::ast::{AstNode, BlockMappingEntry, FlowMappingEntry};
    let entry = tree
        .root()
        .descendants()
        .filter(|n| {
            matches!(
                n.kind(),
                crate::SyntaxKind::BLOCK_MAPPING_ENTRY | crate::SyntaxKind::FLOW_MAPPING_ENTRY
            )
        })
        .last()
        .expect("a mapping entry");
    match BlockMappingEntry::cast(entry.clone()) {
        Some(e) => (e.key(), e.value()),
        None => {
            let e = FlowMappingEntry::cast(entry).unwrap();
            (e.key(), e.value())
        }
    }
}

#[test]
fn a_node_that_is_only_properties_is_a_null_scalar() {
    use crate::ast::{AstNode, Node};

    for (source, has_value) in [
        ("? &a\n", false),
        ("? !t\n: 1\n", true),
        ("? &a !t # c\n: 1\n", true),
        ("k: v\n? !t\n: 1\n", true),
        ("- ? !t\n  : 1\n", true),
        ("? !t\n", false),
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        let (key, value) = last_entry(&tree);
        let Some(Node::Scalar(key)) = key else {
            panic!("{source:?}: the key is a scalar node");
        };
        assert!(key.is_null(), "{source:?}");
        assert!(key.properties().is_some(), "{source:?}");
        match value {
            Some(Node::Scalar(value)) => {
                assert!(has_value, "{source:?}");
                assert_eq!(
                    crate::quoting::decoded_text(&value).unwrap(),
                    "1",
                    "{source:?}"
                );
            }
            None => assert!(!has_value, "{source:?}"),
            Some(other) => panic!("{source:?}: value {:?}", other.syntax().kind()),
        }
    }

    assert_eq!(
        docs("-\n  &a\n- b\n"),
        [Value::Array(vec![Value::Null, str("b")])]
    );
    assert_eq!(
        docs("[&a, b]\n"),
        [Value::Array(vec![Value::Null, str("b")])]
    );
    assert_eq!(docs("[&a]\n"), [Value::Array(vec![Value::Null])]);
    assert_eq!(
        docs("a:\n  &x\nb: 1\n"),
        [map(&[("a", Value::Null), ("b", Value::Integer(1))])]
    );
    for source in [
        "--- &a\n",
        "&a\n",
        "&a\n--- b\n",
        "&a\n...\n",
        "&a # c\n",
        "a:\n  &x\nb: 1\n",
        "-\n  &a\n",
        "[&a]\n",
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        let props = tree
            .root()
            .descendants()
            .find(|n| n.kind() == crate::SyntaxKind::NODE_PROPERTIES)
            .unwrap();
        let node =
            std::iter::successors(props.next_sibling(), |n| n.next_sibling()).find_map(Node::cast);
        let Some(Node::Scalar(node)) = node else {
            panic!("{source:?}: a node follows the properties");
        };
        assert!(node.is_null(), "{source:?}");

        let between = &source[usize::from(props.text_range().end())
            ..usize::from(node.syntax().text_range().start())];
        assert!(!between.contains('\n'), "{source:?}");
    }
}

#[test]
fn entry_accessors_read_against_the_colon() {
    let tree = parse("? a\n: 1\n").unwrap();
    let (key, value) = last_entry(&tree);
    assert_eq!(key.unwrap().syntax().text().to_string(), "a");
    assert_eq!(value.unwrap().syntax().text().to_string(), "1");
    let tree = parse("{a}\n").unwrap();
    let (key, value) = last_entry(&tree);
    assert_eq!(key.unwrap().syntax().text().to_string(), "a");
    assert!(value.is_none());

    let (tree, errors) = parse_recover("? [\n: 1\n");
    assert!(!errors.is_empty());
    let (key, _) = last_entry(&tree);
    assert!(key.is_none_or(|k| k.syntax().text() != "1"));
}

#[test]
fn a_tab_may_separate_but_not_indent() {
    let a = || str("a");
    let seq = |items: &[Value]| Value::Array(items.to_vec());
    for (source, expected) in [
        ("-\ta\n", seq(&[a()])),
        ("-\t\ta\n", seq(&[a()])),
        ("- \ta\n", seq(&[a()])),
        ("- -\ta\n", seq(&[seq(&[a()])])),
        ("-\t'a'\n", seq(&[a()])),
        ("-\t[a]\n", seq(&[seq(&[a()])])),
        ("-\t|\n a\n", seq(&[str("a\n")])),
        ("-\t!!str a\n", seq(&[a()])),
        ("-\t\n  a\n", seq(&[a()])),
        ("-\t# c\n  a\n", seq(&[a()])),
        ("k:\n  -\ta\n  -\tb\n", map(&[("k", seq(&[a(), str("b")]))])),
        ("a:\tb\n", map(&[("a", str("b"))])),
        ("a:\t\tb\n", map(&[("a", str("b"))])),
        ("a:\t[b]\n", map(&[("a", seq(&[str("b")]))])),
        ("a:\t|\n  b\n", map(&[("a", str("b\n"))])),
        ("a:\t# c\n  b\n", map(&[("a", str("b"))])),
        (
            "a:\t\n  b: 1\n",
            map(&[("a", map(&[("b", Value::Integer(1))]))]),
        ),
        ("- a:\tb\n", seq(&[map(&[("a", str("b"))])])),
        ("?\ta\n:\tb\n", map(&[("a", str("b"))])),
        ("? \ta\n: \tb\n", map(&[("a", str("b"))])),
        ("?\t\n  a\n:\t\n  b\n", map(&[("a", str("b"))])),
        ("?\t|\n a\n:\tb\n", map(&[("a\n", str("b"))])),
        (
            "a: 1\t# c\nb: 2\n",
            map(&[("a", Value::Integer(1)), ("b", Value::Integer(2))]),
        ),
        ("- a\t# c\n", seq(&[a()])),
        ("a\t# c\n", a()),
        ("[a,\t# c\n b]\n", seq(&[a(), str("b")])),
        ("a: |\t# c\n b\n", map(&[("a", str("b\n"))])),
    ] {
        assert_eq!(docs(source), [expected], "{source:?}");
    }
    assert_rejected(&[
        ("-\t- a\n", 1, "tabs not allowed"),
        ("-\ta: 1\n", 1, "tabs not allowed"),
        ("-\t? a\n", 1, "tabs not allowed"),
        ("?\t- a\n", 1, "tabs not allowed"),
        ("?\ta: 1\n", 1, "tabs not allowed"),
        ("? a\n:\t- b\n", 5, "tabs not allowed"),
        ("? a\n:\tb: 1\n", 5, "tabs not allowed"),
        ("a:\n\tb: 1\n", 3, "tabs not allowed"),
        ("a:\n\t- b\n", 3, "tabs not allowed"),
    ]);
}

#[test]
fn a_percent_sign_at_column_0_inside_a_node_is_content() {
    let seq = |items: &[&str]| Value::Array(items.iter().map(|s| str(s)).collect());
    for (source, expected) in [
        ("[x,\n'%y']\n", seq(&["x", "%y"])),
        ("[x,\n# c\n'%y',\n\"%z\"]\n", seq(&["x", "%y", "%z"])),
        (
            "{a: 1,\n'%y': 2}\n",
            map(&[("a", Value::Integer(1)), ("%y", Value::Integer(2))]),
        ),
        ("[a\n%b]\n", seq(&["a %b"])),
        ("---\na\n%b\n", str("a %b")),
        ("k: a\n %b\n", map(&[("k", str("a %b"))])),
        ("\"x\n%y\"\n", str("x %y")),
        ("'x\n%y'\n", str("x %y")),
        ("[\"x\n%y\"]\n", seq(&["x %y"])),
        ("--- |\n%b\n", str("%b\n")),
    ] {
        assert_eq!(docs(source), [expected], "{source:?}");
    }

    assert_eq!(
        docs("[a]\n...\n%YAML 1.2\n---\n[a\n%b]\n"),
        [seq(&["a"]), seq(&["a %b"])]
    );
    assert_rejected(&[
        ("[a]\n%YAML 1.2\n---\nb\n", 4, "directive must follow"),
        ("[[a]\n%b\n", 5, "expected ',' or ']'"),
        ("k: a\n%b\n", 5, "directive must follow"),
        ("a: |\n%b\n", 5, "directive must follow"),
        ("a: [x,\n'%y']\n", 7, "indented past column 0"),
        ("a: \"x\n%y\"\n", 6, "indented past column 0"),
    ]);
}

#[test]
fn a_plain_key_cannot_start_with_a_percent_sign() {
    const MSG: &str = "a plain mapping key cannot start with '%'; quote the key ('%a')";
    assert_rejected(&[
        (" %a: 1\n", 1, MSG),
        (" %a:\n", 1, MSG),
        (" %a : 1\n", 1, MSG),
        ("--- %a: 1\n", 4, MSG),
        (" b: 1\n %a: 2\n", 7, MSG),
        ("k:\n  %a: 1\n", 5, MSG),
        ("k:\n  b: 1\n  %a: 2\n", 12, MSG),
        ("- %a: 1\n", 2, MSG),
        ("- b: 1\n  %a: 2\n", 9, MSG),
        ("- - %a: 1\n", 4, MSG),
        (" &x %a: 1\n", 4, MSG),
        (" !t %a: 1\n", 4, MSG),
        (" b: 1\n &x %a: 2\n", 10, MSG),
        ("? %a\n", 2, MSG),
        ("? %a\n: 1\n", 2, MSG),
        ("? %a: 1\n", 2, MSG),
        ("?\n  %a\n: 1\n", 4, MSG),
        ("? &x %a\n: 1\n", 5, MSG),
        ("? &x\n  %a\n: 1\n", 7, MSG),
        ("b: 1\n? %a\n: 2\n", 7, MSG),
        ("- ? %a\n  : 1\n", 4, MSG),
        ("? b\n: ? %a\n", 8, MSG),
        ("{%a: 1}\n", 1, MSG),
        ("{%a}\n", 1, MSG),
        ("{b: 1, %a: 2}\n", 7, MSG),
        ("{\n%a: 1}\n", 2, MSG),
        ("{b: 1,\n%a: 2}\n", 7, MSG),
        ("{? %a: 1}\n", 3, MSG),
        ("{? %a}\n", 3, MSG),
        ("{&x %a: 1}\n", 4, MSG),
        ("{b: {%a: 1}}\n", 5, MSG),
        ("k: {%a: 1}\n", 4, MSG),
        ("[%a: 1]\n", 1, MSG),
        ("[b, %a: 1]\n", 4, MSG),
        ("[\n%a: 1]\n", 2, MSG),
        ("[? %a: 1]\n", 3, MSG),
        ("[? %a]\n", 3, MSG),
        ("[&x %a: 1]\n", 4, MSG),
        ("[%a:]\n", 1, MSG),
        (" %it's: 1\n", 1, "quote the key ('%it''s')"),
        (" %: 1\n", 1, "quote the key ('%')"),
        (" %a b : 1\n", 1, "quote the key ('%a b')"),
        ("? %a\n  b\n: 1\n", 2, "quote the key ('%...')"),
        ("b: 1\n%a: 2\n", 5, "directive must follow"),
    ]);

    let one = |key: &str| map(&[(key, Value::Integer(1))]);
    for (source, expected) in [
        (" '%a': 1\n", one("%a")),
        (" \"%a\": 1\n", one("%a")),
        ("? '%a'\n: 1\n", one("%a")),
        ("{'%a': 1}\n", one("%a")),
        ("{\n\"%a\": 1}\n", one("%a")),
        ("['%a': 1]\n", Value::Array(vec![one("%a")])),
        ("a%b: 1\n", one("a%b")),
        (" a%: 1\n", one("a%")),
        ("{a%b: 1}\n", one("a%b")),
        ("? a\n  %b\n: 1\n", one("a %b")),
        ("- '%a': 1\n", Value::Array(vec![one("%a")])),
    ] {
        assert_eq!(docs(source), [expected], "{source:?}");
    }
}

#[test]
fn a_leading_percent_sign_is_always_written_quoted() {
    use crate::SyntaxKind::{BLOCK_MAPPING, FLOW_MAPPING};
    use crate::edit::node::{insert_member, push_member};
    for s in ["%", "%a", "%a b", "%YAML 1.2", "%it's"] {
        assert!(!crate::quoting::is_plain_safe(s), "{s:?}");
    }
    assert!(crate::quoting::is_plain_safe("a%b"));
    assert!(crate::quoting::is_plain_safe("100%"));

    let value = Value::Object(vec![
        (str("%a"), str("%b")),
        (
            str("a%b"),
            Value::Array(vec![str("%c"), map(&[("%d", Value::Integer(1))])]),
        ),
        (Value::Array(vec![str("%e")]), Value::Null),
    ]);
    let text = value.to_yaml_string().unwrap();
    assert_eq!(
        text,
        "'%a': '%b'\na%b:\n  - '%c'\n  - '%d': 1\n? ['%e']\n: null\n"
    );
    assert_eq!(docs(&text), [value]);

    let (mut tree, block) = nth_node("k:\n  b: 1\n", &[BLOCK_MAPPING], 1);
    let block = insert_member(
        &mut tree,
        &block,
        0,
        "%a",
        &str("%v"),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    push_member(
        &mut tree,
        &block,
        "%z",
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "k:\n  '%a': '%v'\n  b: 1\n  '%z': 2\n");

    let (mut tree, block) = nth_node("b: 1\n", &[BLOCK_MAPPING], 0);
    insert_member(
        &mut tree,
        &block,
        0,
        "%a",
        &Value::Integer(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "'%a': 0\nb: 1\n");

    let (mut tree, flow) = nth_node("k: {b: 1}\n", &[FLOW_MAPPING], 0);
    insert_member(
        &mut tree,
        &flow,
        1,
        "%a",
        &str("%v"),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "k: {b: 1, '%a': '%v'}\n");
    assert_eq!(
        docs(&tree.emit()),
        [map(&[(
            "k",
            map(&[("b", Value::Integer(1)), ("%a", str("%v"))])
        )])]
    );
}

#[test]
fn a_plain_scalar_cannot_start_with_a_percent_sign() {
    const MSG: &str = "a plain scalar cannot start with '%'; quote it ('%y')";
    assert_rejected(&[
        ("a: %y\n", 3, MSG),
        ("a:\n  %y\n", 5, MSG),
        ("a: &x %y\n", 6, MSG),
        ("a: !t %y\n", 6, MSG),
        ("a: &x\n  %y\n", 8, MSG),
        ("? a\n: %y\n", 6, MSG),
        ("b: 1\na: %y\n", 8, MSG),
        ("- %y\n", 2, MSG),
        ("-\n  %y\n", 4, MSG),
        ("- - %y\n", 4, MSG),
        ("- &x %y\n", 5, MSG),
        ("k:\n  - %y\n", 7, MSG),
        ("? - %y\n: 1\n", 4, MSG),
        ("? [%y]\n: 1\n", 3, MSG),
        ("[%y]\n", 1, MSG),
        ("[x, %y]\n", 4, MSG),
        ("[x,\n%y]\n", 4, MSG),
        ("a: [x,\n%y]\n", 7, MSG),
        ("[\n%y]\n", 2, MSG),
        ("[x, [\n%y]]\n", 6, MSG),
        ("[&x %y]\n", 4, MSG),
        ("[x,\n# c\n%y,\n%z]\n", 8, MSG),
        ("{a: %y}\n", 4, MSG),
        ("{a:\n%y}\n", 4, MSG),
        ("{a: &x %y}\n", 7, MSG),
        ("{\"a\":%y}\n", 5, MSG),
        ("[a: %y]\n", 4, MSG),
        (" %y\n", 1, MSG),
        ("--- %y\n", 4, MSG),
        ("--- &x %y\n", 7, MSG),
        ("---\n%y\n", 4, MSG),
        ("---\n  %y\n", 6, MSG),
        ("--- !t\n%y\n", 7, MSG),
        ("a: %it's\n", 3, "quote it ('%it''s')"),
        ("a: %\n", 3, "quote it ('%')"),
        ("- %y z # c\n", 2, "quote it ('%y z')"),
        ("a: %y\n  z\n", 3, "quote it ('%...')"),
        ("---\n%YAML 1.2\n", 4, "quote it ('%YAML 1.2')"),
    ]);
    assert_rejected(&[
        ("%y\n", 3, "expected '---' after directives"),
        ("a:\n%y\n", 3, "directive must follow"),
    ]);

    let a = |v: &str| map(&[("a", str(v))]);
    let seq = |items: &[&str]| Value::Array(items.iter().map(|s| str(s)).collect());
    for (source, expected) in [
        ("a: '%y'\n", a("%y")),
        ("a: \"%y\"\n", a("%y")),
        ("- '%y'\n", seq(&["%y"])),
        ("['%y', \"%z\"]\n", seq(&["%y", "%z"])),
        ("{a: '%y'}\n", a("%y")),
        ("--- '%y'\n", str("%y")),
        ("a: y%\n", a("y%")),
        ("a: 100%\n", a("100%")),
        ("[a%b, 50% off]\n", seq(&["a%b", "50% off"])),
        ("a: |\n  %y\n", a("%y\n")),
        ("- >-\n  %y\n", seq(&["%y"])),
        ("a: x\n  %y\n", a("x %y")),
        ("a:\n  x\n  %y\n", a("x %y")),
        ("- x\n  %y\n  %z\n", seq(&["x %y %z"])),
        ("[x\n%y]\n", seq(&["x %y"])),
        ("[x\n  %y, z]\n", seq(&["x %y", "z"])),
        ("{a: x\n %y}\n", a("x %y")),
        ("---\nx\n%y\n", str("x %y")),
        (" x\n %y\n", str("x %y")),
    ] {
        assert_eq!(docs(source), [expected], "{source:?}");
    }
}

#[test]
fn a_leading_percent_sign_is_quoted_by_replace_value() {
    use crate::ast::{AstNode, BlockMappingEntry};
    use crate::edit::node::replace_value;
    for (source, expected) in [
        ("k: v\n", "k: '%y'\n"),
        ("k: 'v'\n", "k: '%y'\n"),
        ("k: \"v\"\n", "k: \"%y\"\n"),
        ("k: [a]\n", "k: '%y'\n"),
        ("k:\n  v\n", "k:\n  '%y'\n"),
    ] {
        let mut tree = parse(source).unwrap();
        let value = tree
            .root()
            .descendants()
            .find_map(BlockMappingEntry::cast)
            .unwrap()
            .value()
            .unwrap();
        replace_value(
            &mut tree,
            value.syntax(),
            &str("%y"),
            &crate::LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), expected, "{source:?}");
        assert_eq!(docs(&tree.emit()), [map(&[("k", str("%y"))])]);
    }
}

#[test]
fn properties_before_a_flow_pair_belong_to_its_key() {
    use crate::ast::{AstNode, Node, Stream};
    for (source, key_text) in [
        ("[&a k: v]\n", "k"),
        ("[x, &a k: v]\n", "k"),
        ("[&a \"k\": v]\n", "\"k\""),
        ("[&a 'k':v]\n", "'k'"),
        ("[&a :k: v]\n", ":k"),
        ("[&a\n  k: v]\n", "k"),
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        let (key, value) = last_entry(&tree);
        let key = key.unwrap();
        assert_eq!(key.syntax().text().to_string(), key_text, "{source:?}");
        let props = key
            .properties()
            .unwrap_or_else(|| panic!("{source:?}: on the key"));
        assert_eq!(props.anchor_name().as_deref(), Some("a"), "{source:?}");
        assert_eq!(value.unwrap().syntax().text().to_string(), "v");

        let pair = key
            .syntax()
            .ancestors()
            .skip(1)
            .find_map(Node::cast)
            .unwrap();
        assert!(matches!(pair, Node::FlowMapping(_)), "{source:?}");
        assert!(pair.properties().is_none(), "{source:?}");
        let doc = Stream::cast(tree.root().clone())
            .unwrap()
            .documents()
            .next()
            .unwrap();
        let anchors = doc.anchors();
        assert_eq!(anchors.len(), 1, "{source:?}");
        assert_eq!(
            anchors[0].node().unwrap().syntax().text_range(),
            key.syntax().text_range(),
            "{source:?}"
        );
    }

    assert_eq!(
        docs("[&a k: v, *a]\n"),
        [Value::Array(vec![map(&[("k", str("v"))]), str("k")])]
    );
    assert_eq!(
        docs("[!!str 1: v]\n"),
        [Value::Array(vec![map(&[("1", str("v"))])])]
    );

    for source in ["[&a k]\n", "[&a [k]]\n", "[&a {k: v}]\n"] {
        let tree = parse(source).unwrap();
        let node = root(&tree).as_sequence().unwrap().iter().next().unwrap();
        assert_eq!(
            node.properties().unwrap().anchor_name().as_deref(),
            Some("a"),
            "{source:?}"
        );
    }
}

#[test]
fn a_flow_collection_may_be_an_implicit_key() {
    let seq = |items: &[&str]| Value::Array(items.iter().map(|s| str(s)).collect());
    let pair = |k: Value, v: Value| Value::Object(vec![(k, v)]);
    let first = || map(&[("first", str("Sammy"))]);
    for (source, expected) in [
        ("[flow]: block\n", pair(seq(&["flow"]), str("block"))),
        (
            "{a: 1}: v\n",
            pair(map(&[("a", Value::Integer(1))]), str("v")),
        ),
        ("[]: x\n", pair(seq(&[]), str("x"))),
        ("{}:\n", pair(Value::Object(vec![]), Value::Null)),
        (
            "{ first: Sammy }:\n# Statistics:\n  hr:  # Home runs\n     65\n",
            pair(first(), map(&[("hr", Value::Integer(65))])),
        ),
        (
            "a: 1\n[b]: 2\n{c: d}: 3\ne:\n  [f] : 4\n  g: 5\n",
            Value::Object(vec![
                (str("a"), Value::Integer(1)),
                (seq(&["b"]), Value::Integer(2)),
                (map(&[("c", str("d"))]), Value::Integer(3)),
                (
                    str("e"),
                    Value::Object(vec![
                        (seq(&["f"]), Value::Integer(4)),
                        (str("g"), Value::Integer(5)),
                    ]),
                ),
            ]),
        ),
        (
            "- [a]: 1\n  b: 2\n- {c: d}:\n    - e\n",
            Value::Array(vec![
                Value::Object(vec![
                    (seq(&["a"]), Value::Integer(1)),
                    (str("b"), Value::Integer(2)),
                ]),
                pair(map(&[("c", str("d"))]), seq(&["e"])),
            ]),
        ),
        ("? []: x\n", pair(pair(seq(&[]), str("x")), Value::Null)),
        (
            "? k\n: [a]: 1\n  b: 2\n",
            pair(
                str("k"),
                Value::Object(vec![
                    (seq(&["a"]), Value::Integer(1)),
                    (str("b"), Value::Integer(2)),
                ]),
            ),
        ),
        (
            "[[a]: 1, {b: c}:d, [e] , [f]:]\n",
            Value::Array(vec![
                pair(seq(&["a"]), Value::Integer(1)),
                pair(map(&[("b", str("c"))]), str("d")),
                seq(&["e"]),
                pair(seq(&["f"]), Value::Null),
            ]),
        ),
        (
            "[\n  [ a, [ [[b,c]]: d, e]]: 23\n]\n",
            Value::Array(vec![pair(
                Value::Array(vec![
                    str("a"),
                    Value::Array(vec![
                        pair(Value::Array(vec![seq(&["b", "c"])]), str("d")),
                        str("e"),
                    ]),
                ]),
                Value::Integer(23),
            )]),
        ),
        (
            "{[a]:b, {c: d}:e}\n",
            Value::Object(vec![
                (seq(&["a"]), str("b")),
                (map(&[("c", str("d"))]), str("e")),
            ]),
        ),
        (
            "---\n&mapping\n&key [ &item a, b, c ]: value\n",
            pair(seq(&["a", "b", "c"]), str("value")),
        ),
        (
            "a: 1\n!!seq [b]: 2\n",
            Value::Object(vec![
                (str("a"), Value::Integer(1)),
                (seq(&["b"]), Value::Integer(2)),
            ]),
        ),
        ("[flow]\n", seq(&["flow"])),
        (
            "- [a]\n- {b: c}\n",
            Value::Array(vec![seq(&["a"]), map(&[("b", str("c"))])]),
        ),
        ("k:\n\t[a]\n", map(&[("k", seq(&["a"]))])),
    ] {
        assert_eq!(docs(source), [expected], "{source:?}");
    }

    let tree = parse("&k [a]: v\n").unwrap();
    let (key, value) = last_entry(&tree);
    let key = key.unwrap();
    assert!(matches!(key, crate::ast::Node::FlowSequence(_)));
    assert_eq!(
        key.properties().unwrap().anchor_name().as_deref(),
        Some("k")
    );
    assert_eq!(value.unwrap().syntax().text().to_string(), "v");
    assert!(root(&tree).properties().is_none());
    assert_eq!(
        root(&tree).syntax().kind(),
        crate::SyntaxKind::BLOCK_MAPPING
    );

    let tree = parse("[&k [a]: v]\n").unwrap();
    let (key, _) = last_entry(&tree);
    assert_eq!(
        key.unwrap().properties().unwrap().anchor_name().as_deref(),
        Some("k")
    );

    assert_rejected(&[
        ("[a,\n b]: v\n", 0, "one line"),
        ("k: 1\n{a: 1,\n b: 2}: v\n", 5, "one line"),
        ("[[a,\n b]: v]\n", 1, "one line"),
        ("a: 1\n[b]\n", 8, "expected ':'"),
        ("k: [a]: v\n", 6, ""),
        ("k:\n\t[a]: v\n", 3, "tabs not allowed"),
        ("&a &b [x]: v\n", 3, "second anchor"),
        ("k: &a\n  &b [x]\n", 8, "second anchor"),
    ]);

    let n = 100_000;
    let deep = format!("{}x{}\n", "[".repeat(n), "]: 1".repeat(n));
    let err = parse(&deep).unwrap_err();
    assert!(err.message.contains("nesting deeper"), "{}", err.message);
    let (tree, _) = parse_recover(&deep);
    assert_eq!(tree.emit(), deep);
    let at_limit = format!("{}x{}\n", "[".repeat(64), "]: 1".repeat(64));
    assert!(parse(&at_limit).is_ok());
}

fn scalar_tokens(tree: &crate::SyntaxTree) -> Vec<(crate::SyntaxKind, String)> {
    tree.root()
        .descendants()
        .find(|n| {
            n.kind() == crate::SyntaxKind::SCALAR && n.text().to_string().starts_with(['|', '>'])
        })
        .expect("a block scalar")
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

#[test]
fn a_block_scalar_header_comment_is_its_own_token() {
    use crate::SyntaxKind::{COMMENT, FOLDED_SCALAR, LITERAL_SCALAR, WHITESPACE};
    let t = |kind, text: &str| (kind, text.to_string());
    for (source, tokens, value) in [
        (
            "k: | # c\n  text\n",
            vec![
                t(LITERAL_SCALAR, "|"),
                t(WHITESPACE, " "),
                t(COMMENT, "# c"),
                t(LITERAL_SCALAR, "\n  text\n"),
            ],
            "text\n",
        ),
        (
            "- >-2\t  # c # d\r\n   a\r\n   b\r\n\r\n",
            vec![
                t(FOLDED_SCALAR, ">-2"),
                t(WHITESPACE, "\t  "),
                t(COMMENT, "# c # d"),
                t(FOLDED_SCALAR, "\r\n   a\r\n   b\r\n\r\n"),
            ],
            " a\n b",
        ),
        (
            "k: |+ # c\nnext: 1\n",
            vec![
                t(LITERAL_SCALAR, "|+"),
                t(WHITESPACE, " "),
                t(COMMENT, "# c"),
            ],
            "",
        ),
        (
            "k: > # c",
            vec![t(FOLDED_SCALAR, ">"), t(WHITESPACE, " "), t(COMMENT, "# c")],
            "",
        ),
        (
            "k: |\n  text\n",
            vec![t(LITERAL_SCALAR, "|\n  text\n")],
            "text\n",
        ),
        (
            "k: |2-  \n   text\n",
            vec![t(LITERAL_SCALAR, "|2-  \n   text\n")],
            " text",
        ),
        ("k: >\nnext: 1\n", vec![t(FOLDED_SCALAR, ">")], ""),
    ] {
        let tree = parse(source).unwrap_or_else(|e| panic!("{source:?}: {e}"));
        assert_eq!(tree.emit(), source);
        assert_eq!(scalar_tokens(&tree), tokens, "{source:?}");
        let scalar = tree
            .root()
            .descendants()
            .filter_map(|n| match crate::ast::Node::cast(n) {
                Some(crate::ast::Node::Scalar(s)) => Some(s),
                _ => None,
            })
            .find(|s| {
                matches!(
                    s.style(),
                    Some(crate::ast::ScalarStyle::Literal | crate::ast::ScalarStyle::Folded)
                )
            })
            .expect(source);
        assert_eq!(
            crate::quoting::decoded_text(&scalar).unwrap(),
            value,
            "{source:?}"
        );
    }

    for (with, without) in [
        ("- | # c\n a\n\n", "- |\n a\n\n"),
        ("- |+ # c\n a\n\n", "- |+\n a\n\n"),
        (
            "a:\n  b: >1- # c\n    x\n\n    y\n  c: 1\n",
            "a:\n  b: >1-\n    x\n\n    y\n  c: 1\n",
        ),
        ("--- |2 # c\n   x\n", "--- |2\n   x\n"),
        ("? | # c\n  key\n: v\n", "? |\n  key\n: v\n"),
    ] {
        assert_eq!(docs(with), docs(without), "{with:?}");
    }
}

fn seq(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

#[test]
fn a_node_on_the_line_after_its_indicator_is_indented_past_the_indicator() {
    for (source, value) in [
        ("-\n  >-\n  text\n", seq(&[str("text")])),
        ("-\n  |\n  text\n", seq(&[str("text\n")])),
        ("-\n  |\n text\n", seq(&[str("text\n")])),
        ("-\n  |\n   text\n", seq(&[str("text\n")])),
        (
            "- a\n-\n  |\n  x\n- b\n",
            seq(&[str("a"), str("x\n"), str("b")]),
        ),
        ("-\n  |2\n  x\n", seq(&[str("x\n")])),
        ("-\n  |1\n  x\n", seq(&[str(" x\n")])),
        ("-\n    |1\n  x\n", seq(&[str(" x\n")])),
        ("-\n  -\n    |\n   x\n", seq(&[seq(&[str("x\n")])])),
        ("- -\n    |\n   x\n", seq(&[seq(&[str("x\n")])])),
        ("k:\n  -\n    |\n   x\n", map(&[("k", seq(&[str("x\n")]))])),
        ("k:\n-\n  |\n x\n", map(&[("k", seq(&[str("x\n")]))])),
        ("-\n  !!str |\n  x\n", seq(&[str("x\n")])),
        ("-\n  !!str\n  |\n  x\n", seq(&[str("x\n")])),
        ("-\n   !!str\n |\n  x\n", seq(&[str("x\n")])),
        ("?\n  |\n  k\n: v\n", map(&[("k\n", str("v"))])),
        ("?\n  |\n k\n: v\n", map(&[("k\n", str("v"))])),
        ("? !!str |\n k\n: v\n", map(&[("k\n", str("v"))])),
        (
            "- ?\n    |\n   k\n  : v\n",
            seq(&[map(&[("k\n", str("v"))])]),
        ),
        ("-\n  a\n  b\n", seq(&[str("a b")])),
        ("-\n  a\n b\n- c\n", seq(&[str("a b"), str("c")])),
        ("?\n  a\n  b\n: v\n", map(&[("a b", str("v"))])),
        ("? &x a\n b\n: v\n", map(&[("a b", str("v"))])),
        (
            "-\n   &a\n  - x\n  - y\n",
            seq(&[seq(&[str("x"), str("y")])]),
        ),
        (
            "k:\n    &a\n  - x\n  - y\n",
            map(&[("k", seq(&[str("x"), str("y")]))]),
        ),
        (
            "k:\n  &a\n- x\n- y\n",
            map(&[("k", seq(&[str("x"), str("y")]))]),
        ),
        ("-\n  &a\n- x\n", seq(&[Value::Null, str("x")])),
    ] {
        assert_eq!(docs(source), vec![value], "{source:?}");
    }
}

#[test]
fn a_node_at_its_parents_column_is_not_its_child() {
    for source in [
        "- - |\n  x\n",
        "-\n  -\n    |\n  x\n",
        "-\n  -\n  |\n  x\n",
        "k:\n  !t\n|\n x\n",
        "-\n  a\n  b: 1\n",
    ] {
        assert!(parse(source).is_err(), "{source:?} must be rejected");
        assert_eq!(parse_recover(source).0.emit(), source);
    }
}

#[test]
fn a_root_collection_below_a_document_marker_may_be_indented() {
    let ab = || map(&[("b", Value::Integer(1)), ("c", Value::Integer(2))]);
    for (source, value) in [
        ("---\n  b: 1\n  c: 2\n", ab()),
        ("--- # c\n\n  b: 1\n  c: 2\n", ab()),
        ("%YAML 1.2\n---\n b: 1\n c: 2\n", ab()),
        ("---\n  - a\n  - b\n", seq(&[str("a"), str("b")])),
        (
            "---\n  - a\n  -\n   - b\n",
            seq(&[str("a"), seq(&[str("b")])]),
        ),
        ("---\n  ? b\n  : 1\n  ? c\n  : 2\n", ab()),
        ("--- !!map\n  b: 1\n  c: 2\n", ab()),
        (
            "---\n  [b]: 1\n  c: 2\n",
            Value::Object(vec![
                (seq(&[str("b")]), Value::Integer(1)),
                (str("c"), Value::Integer(2)),
            ]),
        ),
        ("a: 1\n---\n  b: 1\n  c: 2\n...\n", ab()),
        ("--- |\n x\n", str("x\n")),
        ("--- a\n b\n", str("a b")),
    ] {
        assert_eq!(docs(source).last(), Some(&value), "{source:?}");
    }

    for source in ["---\n  b: 1\n c: 2\n", "---\n  - a\n - b\n"] {
        assert!(parse(source).is_err(), "{source:?}");
    }
}

#[track_caller]
fn recovered(source: &str) -> (crate::SyntaxTree, Vec<usize>, Vec<String>) {
    let (tree, errors) = parse_recover(source);
    assert_eq!(tree.emit(), source, "lossless");
    assert_eq!(
        parse(source).err().as_ref(),
        errors.first(),
        "{source:?}: the first error"
    );
    assert!(
        errors.is_sorted_by_key(|e| e.offset),
        "{source:?}: {errors:?}"
    );
    assert!(errors.iter().all(|e| usize::from(e.offset) <= source.len()));
    let skipped = tree
        .root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| t.kind() == crate::SyntaxKind::ERROR)
        .map(|t| t.text().to_string())
        .collect();
    let offsets = errors.iter().map(|e| usize::from(e.offset)).collect();
    (tree, offsets, skipped)
}

fn block_keys(tree: &crate::SyntaxTree) -> Vec<String> {
    use crate::ast::{AstNode, BlockMappingEntry, Node};
    tree.root()
        .descendants()
        .filter_map(BlockMappingEntry::cast)
        .filter_map(|e| match e.key() {
            Some(Node::Scalar(s)) => crate::quoting::decoded_text(&s).ok(),
            _ => None,
        })
        .collect()
}

fn count(tree: &crate::SyntaxTree, kind: crate::SyntaxKind) -> usize {
    tree.root()
        .descendants()
        .filter(|n| n.kind() == kind)
        .count()
}

#[test]
fn recovery_reports_every_broken_entry_of_a_block_mapping() {
    let source = "a: \"\\q\"\nb: 2\nc: \"\\q\"\nd: 4\n";
    let (tree, offsets, skipped) = recovered(source);
    assert_eq!(offsets, [4, 17]);

    assert_eq!(skipped, ["\"\\q\"\n", "\"\\q\"\n"]);
    assert_eq!(block_keys(&tree), ["a", "b", "c", "d"]);
    assert_eq!(count(&tree, crate::SyntaxKind::BLOCK_MAPPING), 1);
    assert_eq!(count(&tree, crate::SyntaxKind::DOCUMENT), 1);
}

#[test]
fn recovery_resumes_in_the_innermost_block_collection() {
    use crate::SyntaxKind::*;
    let source = "k:\n  - a\n  - 'x\n    y: 1\n  - c\nz: 1\n";
    let (tree, offsets, skipped) = recovered(source);
    assert_eq!(offsets, [13]);
    assert_eq!(skipped, ["'x\n    y: 1\n"]);
    assert_eq!(count(&tree, BLOCK_SEQUENCE), 1);
    assert_eq!(count(&tree, BLOCK_SEQUENCE_ENTRY), 3);
    assert_eq!(block_keys(&tree), ["k", "z"]);

    let (tree, offsets, _) = recovered("k:\n  a: \"\\q\"\n  b: 2\n- \"\\q\"\n");
    assert_eq!(offsets.len(), 2, "{offsets:?}");
    assert_eq!(block_keys(&tree), ["k", "a", "b"]);
    let (tree, offsets, _) = recovered("- \"\\q\"\n- b\n-\tc: 1\n- d\n");
    assert_eq!(offsets, [3, 12]);
    assert_eq!(count(&tree, BLOCK_SEQUENCE_ENTRY), 4);
    for (source, entries) in [
        ("a: \"\\q\"\nb: 2\n", 2),
        ("*a : \"\\q\"\nb: 2\n", 2),
        (": \"\\q\"\nb: 2\n", 2),
        ("[a]: \"\\q\"\nb: 2\n", 2),
        ("? a\n: \"\\q\"\nb: 2\n", 2),
        ("? \"\\q\"\n: v\nb: 2\n", 3),
    ] {
        let (tree, offsets, _) = recovered(source);
        assert_eq!(offsets.len(), 1, "{source:?}");
        assert_eq!(count(&tree, BLOCK_MAPPING), 1, "{source:?}");
        assert_eq!(count(&tree, BLOCK_MAPPING_ENTRY), entries, "{source:?}");
    }
}

#[test]
fn recovery_ends_the_collections_the_next_line_is_left_of() {
    let source = "k:\n  x:\n    - \"\\q\"\n      more\nz: 1\ny: \"\\q\"\n";
    let (tree, offsets, skipped) = recovered(source);
    assert_eq!(offsets, [15, 39]);
    assert_eq!(skipped, ["\"\\q\"\n      more\n", "\"\\q\"\n"]);
    assert_eq!(block_keys(&tree), ["k", "x", "z", "y"]);
}

#[test]
fn recovery_leaves_the_comments_before_the_next_entry_alone() {
    let source = "a: \"\\q\"\n  junk\n\n  # about b\nb: 2\n";
    let (tree, offsets, skipped) = recovered(source);
    assert_eq!(offsets, [4]);
    assert_eq!(skipped, ["\"\\q\"\n  junk\n"]);
    use crate::ast::{AstNode, BlockMappingEntry};
    let b = tree
        .root()
        .descendants()
        .filter_map(BlockMappingEntry::cast)
        .nth(1)
        .unwrap();
    assert_eq!(b.leading_comment().as_deref(), Some("about b"));
}

#[test]
fn recovery_from_a_flow_collection_is_the_enclosing_block_collections() {
    let source = "a: [1, {x: }, [2\n  , \"\\q\", 3]]\nb: [}\n  ]\nc: 3\n";
    let (tree, offsets, skipped) = recovered(source);
    assert_eq!(offsets, [22, 35]);
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped[0].ends_with("\"\\q\", 3]]\n"), "{skipped:?}");
    assert!(skipped[1].ends_with("}\n  ]\n"), "{skipped:?}");
    assert_eq!(block_keys(&tree), ["a", "b", "c"]);

    let (tree, offsets, _) = recovered("[1, }\n  , 2]\nb: 2\n");
    assert_eq!(offsets, [4]);
    assert_eq!(block_keys(&tree), ["b"]);
}

#[test]
fn recovery_at_the_stream_level_starts_a_document() {
    use crate::SyntaxKind::*;

    let (tree, offsets, skipped) = recovered("a: 1\n- x\n  y\nb: 2\nc: \"\\q\"\n");
    assert_eq!(offsets, [5, 22]);
    assert_eq!(skipped, ["- x\n  y\n", "\"\\q\"\n"]);
    assert_eq!(count(&tree, DOCUMENT), 2);
    assert_eq!(block_keys(&tree), ["a", "b", "c"]);

    let (tree, offsets, _) =
        recovered("%YAML 3.0\n---\na: 1\n--- \"\\q\"\n--- 'x\n...\n---\nb: 2\n");
    assert_eq!(offsets, [6, 24, 35]);
    assert_eq!(block_keys(&tree), ["a", "b"]);
}

#[test]
fn recovery_from_the_nesting_limit_goes_on() {
    use crate::SyntaxKind::*;
    let two = ParseOptions::default().with_max_depth(2);
    let source = "- - - a\n  - [b]\n- c\n- d: [1]\n- e\n";
    let (tree, errors) = parse_recover_with(source, &two);
    assert_eq!(tree.emit(), source);
    let offsets: Vec<usize> = errors.iter().map(|e| e.offset.into()).collect();
    assert_eq!(offsets, [4, 12, 25]);
    assert!(
        errors.iter().all(|e| e.message.contains("2 levels")),
        "{errors:?}"
    );
    assert_eq!(errors.first(), parse_with(source, &two).err().as_ref());
    let outer = tree
        .root()
        .descendants()
        .find(|n| n.kind() == BLOCK_SEQUENCE)
        .unwrap();
    assert_eq!(
        outer
            .children()
            .filter(|n| n.kind() == BLOCK_SEQUENCE_ENTRY)
            .count(),
        4
    );

    for node in tree.root().descendants() {
        let depth = node
            .ancestors()
            .filter(|n| {
                matches!(
                    n.kind(),
                    BLOCK_SEQUENCE | BLOCK_MAPPING | FLOW_SEQUENCE | FLOW_MAPPING
                )
            })
            .count();
        assert!(depth <= 2, "{depth}");
    }
}

#[test]
fn recovery_stops_after_a_bounded_number_of_errors() {
    let max = ParseOptions::MAX_ERRORS;
    let line = "k: \"\\q\"\n";
    for lines in [max - 1, max, max + 1, max + 500] {
        let source = line.repeat(lines);
        let (tree, offsets, skipped) = recovered(&source);
        if lines <= max {
            assert_eq!(offsets.len(), lines);
            assert_eq!(skipped.len(), lines);
            continue;
        }
        assert_eq!(offsets.len(), max + 1);
        assert_eq!(skipped.len(), max + 1);
        assert_eq!(skipped[max].len(), source.len() - max * line.len() - 3);

        let (_, errors) = parse_recover(&source);
        let last = errors.last().unwrap();
        assert_eq!(usize::from(last.offset), max * line.len() + 4);
        assert!(last.message.contains("too many errors"), "{}", last.message);
        assert_eq!(block_keys(&tree).len(), max + 1);
    }

    let binary: String = (0..200_000u32)
        .map(|i| char::from_u32(i.wrapping_mul(2_654_435_761) % 0x250 + 1).unwrap_or('\n'))
        .collect();
    let (_, offsets, _) = recovered(&binary);
    assert!(offsets.len() <= max + 1);
}

#[test]
fn recovery_at_the_end_of_input_adds_nothing() {
    for source in [
        "a: [1,",
        "a: [1,\n",
        "a:\n  - [",
        "a: 1\nb: {x",
        "- \"\\q\"",
        "'",
        "? [\n: 1\n",
    ] {
        let (_, offsets, _) = recovered(source);
        assert_eq!(offsets.len(), 1, "{source:?}");
    }
}

#[test]
fn recovery_agrees_with_the_strict_parse_over_the_corpus() {
    let mut several = 0;
    for source in &crate::tests::common::corpus() {
        for (end, _) in source.char_indices().chain([(source.len(), ' ')]) {
            let (_, offsets, _) = recovered(&source[..end]);
            several += usize::from(offsets.len() > 1);
        }
    }
    assert!(
        several > 20,
        "only {several} inputs with more than one error"
    );
}

#[test]
fn a_recovered_tree_is_edited_around_its_errors() {
    use crate::ast::{AstNode, BlockMappingEntry};
    use crate::edit::{self, EditError};
    use crate::fixers::{self, SkipReason};

    let source = "a: 1 # c\nb: \"\\q\"\nc: 0755\nd: [ }\ne:\n  - yes\n";
    let fresh = || {
        let (tree, errors) = parse_recover(source);
        assert_eq!(errors.len(), 2);
        tree
    };
    let errors_of = |tree: &crate::SyntaxTree| parse_recover(&tree.emit()).1.len();
    let entry = |tree: &crate::SyntaxTree, nth: usize| {
        tree.root()
            .descendants()
            .filter_map(BlockMappingEntry::cast)
            .nth(nth)
            .unwrap()
    };
    let map = |tree: &crate::SyntaxTree| {
        tree.root()
            .descendants()
            .find(|n| n.kind() == crate::SyntaxKind::BLOCK_MAPPING)
            .unwrap()
    };

    assert_eq!(block_keys(&fresh()), ["a", "b", "c", "d", "e"]);

    let mut tree = fresh();
    let m = map(&tree);
    edit::node::push_member(
        &mut tree,
        &m,
        "z",
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(errors_of(&tree), 2);
    assert!(tree.emit().ends_with("  - yes\nz: 1\n"), "{}", tree.emit());

    let mut tree = fresh();
    let m = map(&tree);
    edit::node::remove_member(&mut tree, &m, 0).unwrap();
    assert_eq!(errors_of(&tree), 2);
    assert!(tree.emit().starts_with("b: "), "{}", tree.emit());

    let mut tree = fresh();
    let m = map(&tree);
    edit::node::rename_key(&mut tree, &m, &Value::from("a"), "z").unwrap();
    assert_eq!(errors_of(&tree), 2);
    assert!(tree.emit().starts_with("z: 1 # c\n"), "{}", tree.emit());

    let mut tree = fresh();
    let value = entry(&tree, 0).value().unwrap();
    edit::node::replace_value(
        &mut tree,
        value.syntax(),
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(errors_of(&tree), 2);
    assert!(tree.emit().starts_with("a: 2 # c\n"), "{}", tree.emit());

    let mut tree = fresh();
    let seq = tree
        .root()
        .descendants()
        .find(|n| n.kind() == crate::SyntaxKind::BLOCK_SEQUENCE)
        .unwrap();
    edit::node::push_element(
        &mut tree,
        &seq,
        &Value::Integer(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(errors_of(&tree), 2);

    let mut tree = fresh();
    let broken = entry(&tree, 1).value().unwrap();
    let err = edit::node::replace_value(
        &mut tree,
        broken.syntax(),
        &Value::Integer(2),
        &crate::LayoutOptions::default(),
    );
    assert!(matches!(err, Err(EditError::Unrepresentable(_))), "{err:?}");
    assert_eq!(tree.emit(), source);

    for nth in [0, 4] {
        let mut tree = fresh();
        let e = entry(&tree, nth);
        e.set_leading_comment(&mut tree, "x").unwrap();
        assert_eq!(errors_of(&tree), 2, "{nth}");
        let e = entry(&tree, nth);
        if nth == 0 {
            e.set_trailing_comment(&mut tree, "y").unwrap();
        } else {
            e.set_key_comment(&mut tree, "y").unwrap();
        }
        assert_eq!(errors_of(&tree), 2, "{nth}");
    }

    for fixer in [
        fixers::unquote_scalars as fn(&mut crate::SyntaxTree) -> fixers::FixReport,
        fixers::reindent,
        fixers::trim_trailing_whitespace,
        fixers::prefer_single_quotes,
        fixers::yaml11_bool_to_yaml12,
        fixers::yaml11_octal_to_quoted,
        fixers::yaml11_sexagesimal_to_quoted,
        fixers::yaml11_bool_to_quoted,
        fixers::yaml11_hazards_to_quoted,
    ] {
        let mut tree = fresh();
        let report = fixer(&mut tree);
        assert_eq!(report.changed, 0);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].reason, SkipReason::Unparseable);
        assert_eq!(tree.emit(), source);
    }
}
