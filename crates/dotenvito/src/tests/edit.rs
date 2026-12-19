use crate::*;

fn doc_in(src: &str, d: &Dialect) -> Document {
    parse(src, d).unwrap()
}

#[test]
fn set_keeps_the_rest_of_the_line() {
    let mut d = doc_in(
        "# head\nexport  A = old   # why\nB=2\n",
        &Dialect {
            eq_spacing: EqSpacing::Trim,
            ..Dialect::strict()
        },
    );
    d.set("A", NewValue::Literal("new value")).unwrap();
    assert_eq!(
        d.to_string(),
        "# head\nexport  A = 'new value'   # why\nB=2\n"
    );
    d.set("B", NewValue::Literal("")).unwrap();
    assert_eq!(d.get("B").unwrap().unwrap().literal().unwrap(), Some(""));
    assert_eq!(
        d.to_string(),
        "# head\nexport  A = 'new value'   # why\nB=\n"
    );
}

#[test]
fn set_appends_with_the_files_line_ending() {
    let mut d = doc_in("A=1\r\nB=2\r\n", &Dialect::strict());
    d.set("C", NewValue::Literal("3")).unwrap();
    assert_eq!(d.to_string(), "A=1\r\nB=2\r\nC=3\r\n");
    let mut d = doc_in("A=1", &Dialect::strict());
    d.set("B", NewValue::Literal("2")).unwrap();
    assert_eq!(
        d.to_string(),
        "A=1\nB=2",
        "a file without a final newline stays without one"
    );
    let mut d = doc_in("", &Dialect::strict());
    d.set("A", NewValue::Literal("1")).unwrap();
    assert_eq!(d.to_string(), "A=1\n");
}

#[test]
fn bare_empty_and_absent_stay_distinct_through_edits() {
    let d0 = Dialect {
        bare_keys: BareKeys::Allow,
        ..Dialect::strict()
    };
    let mut d = doc_in("A=x # c\n", &d0);
    d.set("A", NewValue::Bare).unwrap();
    assert_eq!(d.to_string(), "A # c\n");
    assert_eq!(d.get("A").unwrap().unwrap().binding(), Binding::Bare);
    d.set("A", NewValue::Literal("")).unwrap();
    assert_eq!(d.to_string(), "A= # c\n");
    assert_eq!(d.get("A").unwrap().unwrap().literal().unwrap(), Some(""));
    d.remove("A").unwrap();
    assert!(d.get("A").unwrap().is_none());
    assert_eq!(
        doc_in("", &Dialect::strict())
            .set("A", NewValue::Bare)
            .unwrap_err(),
        EditError::Unrepresentable(Unrepresentable::BareKeysNotAllowed)
    );
}

#[test]
fn repeated_keys_need_a_position() {
    let mut d = doc_in("A=1\nA=2\n", &Dialect::strict());
    assert!(matches!(
        d.set("A", NewValue::Literal("x")),
        Err(EditError::DuplicateKey(_))
    ));
    assert!(matches!(d.remove("A"), Err(EditError::DuplicateKey(_))));
    let second = d.get_last("A").unwrap().id();
    d.set_at(second, NewValue::Literal("two"), Quote::Auto)
        .unwrap();
    assert_eq!(d.to_string(), "A=1\nA=two\n");
    let first = d.get_first("A").unwrap().id();
    d.remove_at(first).unwrap();
    assert_eq!(d.to_string(), "A=two\n");
    assert_eq!(d.remove_at(first), Err(EditError::UnknownEntry));
    assert_eq!(
        d.remove("NOPE"),
        Err(EditError::NotFound { key: "NOPE".into() })
    );
}

#[test]
fn ids_survive_other_edits() {
    let mut d = doc_in("A=1\nB=2\nC=3\n", &Dialect::strict());
    let c = d.get("C").unwrap().unwrap().id();
    d.remove("A").unwrap();
    d.set("D", NewValue::Literal("4")).unwrap();
    d.set_at(c, NewValue::Literal("three"), Quote::Auto)
        .unwrap();
    assert_eq!(d.to_string(), "B=2\nC=three\nD=4\n");
    assert_eq!(d.entry(c).unwrap().key(), "C");
}

#[test]
fn removing_the_last_line_keeps_a_missing_final_newline() {
    let mut d = doc_in("A=1\nB=2", &Dialect::strict());
    d.remove("B").unwrap();
    assert_eq!(d.to_string(), "A=1");
}

#[test]
fn invalid_keys_are_refused() {
    let mut d = doc_in("", &Dialect::strict());
    for k in ["", "1A", "A B", "A.B", "A=", "é"] {
        assert_eq!(
            d.set(k, NewValue::Literal("x")),
            Err(EditError::InvalidKey { key: k.into() }),
            "{k:?}"
        );
    }
    let mut d = doc_in("", &Dialect::compose());
    d.set("a.b-c", NewValue::Literal("x")).unwrap();
}

#[test]
fn raw_values_must_read_back_as_one_value() {
    let mut d = doc_in("A=1 # keep\n", &Dialect::strict());
    d.set("A", NewValue::Raw("\"a\\tb\"")).unwrap();
    assert_eq!(d.to_string(), "A=\"a\\tb\" # keep\n");
    assert_eq!(
        d.get("A").unwrap().unwrap().literal().unwrap(),
        Some("a\tb")
    );
    for bad in ["\"unterminated", "x # sneaky", "\"a\" b", "x ", "cost$5"] {
        let e = d
            .set("A", NewValue::Raw(bad))
            .expect_err(&format!("{bad:?} was accepted: {d}"));
        assert!(matches!(e, EditError::InvalidRaw { .. }), "{bad:?}: {e}");
    }
    assert_eq!(
        d.to_string(),
        "A=\"a\\tb\" # keep\n",
        "refused edits change nothing"
    );
}

#[test]
fn templates_are_written_with_references_intact() {
    let t = Template::from_parts([
        Part::Lit("pg://".into()),
        Part::Var(VarRef::new("HOST")),
        Part::Lit(":".into()),
        Part::Var(VarRef::new("PORT").with_op(Operator {
            kind: OpKind::Default,
            if_empty: true,
            word: Template::from_parts([Part::Lit("5432}".into()), Part::Var(VarRef::new("X"))]),
        })),
    ]);
    let mut d = doc_in("", &Dialect::strict());
    d.set("URL", NewValue::Template(t.clone())).unwrap();
    assert_eq!(d.to_string(), "URL=pg://${HOST}:${PORT:-5432\\}${X}}\n");
    d.set_styled("URL", NewValue::Template(t.clone()), Quote::Double)
        .unwrap();
    assert_eq!(d.to_string(), "URL=\"pg://${HOST}:${PORT:-5432\\}${X}}\"\n");
    let Binding::Assigned(back) = d.get("URL").unwrap().unwrap().binding() else {
        panic!()
    };
    assert_eq!(back, &t);

    let mut d = doc_in("", &Dialect::node());
    assert_eq!(
        d.set("URL", NewValue::Template(t)),
        Err(EditError::Unrepresentable(
            Unrepresentable::ExpansionUnavailable
        ))
    );
}

#[test]
fn literals_round_trip_in_every_dialect() {
    let dialects = [
        Dialect::strict(),
        Dialect::compose(),
        Dialect::node(),
        Dialect::systemd(),
        Dialect::posix(),
        Dialect {
            escapes: Escapes::None,
            ..Dialect::strict()
        },
        Dialect {
            quotes: Quotes {
                single: false,
                double: true,
                backtick: false,
            },
            ..Dialect::strict()
        },
    ];
    let mut samples: Vec<String> = [
        "",
        " ",
        "plain",
        "two words",
        " lead",
        "trail ",
        "a#b",
        "a #b",
        "#",
        "$",
        "$X",
        "${X}",
        "$$",
        "\\",
        "\\$",
        "\\\\n",
        "'",
        "\"",
        "`",
        "it's",
        "say \"hi\"",
        "a=b",
        "=",
        "x\ty",
        "line\nbreak",
        "\n",
        "cr\rx",
        "a\r\nb",
        "tab\t",
        "ünï😀",
        "'\"`",
        "\"'$\\",
        "export x",
        "a`b",
        "pa$word",
        "100%",
        "a;b",
        "${A:-b}",
        "\u{7f}",
        "nul\0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    let alphabet: Vec<char> = " #'\"`$\\{}=\n\tabZ_é".chars().collect();
    let mut x: u64 = 0x9e3779b97f4a7c15;
    for _ in 0..400 {
        let mut s = String::new();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let len = (x % 7) as usize;
        let mut y = x;
        for _ in 0..len {
            y = y
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            s.push(alphabet[(y >> 33) as usize % alphabet.len()]);
        }
        samples.push(s);
    }
    let mut written = 0;
    for (di, dialect) in dialects.iter().enumerate() {
        for s in &samples {
            let mut d = doc_in("A=old\n", dialect);
            match d.set("A", NewValue::Literal(s)) {
                Ok(_) => {
                    written += 1;
                    let text = d.to_string();
                    let back = doc_in(&text, dialect);
                    let e = back.get("A").unwrap().unwrap();
                    assert_eq!(
                        e.literal().unwrap(),
                        Some(s.as_str()),
                        "dialect #{di}: {s:?} -> {text:?}"
                    );
                }
                Err(EditError::Unrepresentable(_)) => {}
                Err(other) => panic!("dialect #{di}: {s:?}: {other}"),
            }
        }
    }
    assert!(written > 2500, "only {written} values were representable");
}

#[test]
fn quoting_choices() {
    let mut d = doc_in("", &Dialect::strict());
    for (v, want) in [
        ("plain", "plain"),
        ("", ""),
        ("a b", "'a b'"),
        ("$X", "'$X'"),
        ("it's", "\"it's\""),
        ("it's $X", "\"it's \\$X\""),
        ("a\nb", "\"a\\nb\""),
    ] {
        d.set("K", NewValue::Literal(v)).unwrap();
        assert_eq!(d.to_string(), format!("K={want}\n"), "{v:?}");
    }
    d.set_styled("K", NewValue::Literal("x"), Quote::Double)
        .unwrap();
    assert_eq!(d.to_string(), "K=\"x\"\n");
    assert_eq!(
        d.set_styled("K", NewValue::Literal("it's"), Quote::Single),
        Err(EditError::Unrepresentable(Unrepresentable::NoEscape('\'')))
    );
    assert_eq!(
        d.set("K", NewValue::Literal("nul\0")),
        Err(EditError::Unrepresentable(
            Unrepresentable::ControlCharacter('\0')
        ))
    );
    assert_eq!(d.to_string(), "K=\"x\"\n", "refused edits change nothing");
}

#[test]
fn newlines_follow_the_dialect() {
    // systemd reads newlines literally inside both quote styles; it does not
    // expand `\n` escapes in double quotes.
    let mut d = doc_in("", &Dialect::systemd());
    d.set("K", NewValue::Literal("a\nb")).unwrap();
    assert_eq!(d.to_string(), "K='a\nb'\n");
    let back = doc_in(&d.to_string(), &Dialect::systemd());
    assert_eq!(
        back.get("K").unwrap().unwrap().literal().unwrap(),
        Some("a\nb")
    );
    d.set_styled("K", NewValue::Literal("a\nb"), Quote::Double)
        .unwrap();
    assert_eq!(d.to_string(), "K=\"a\nb\"\n");
    let back = doc_in(&d.to_string(), &Dialect::systemd());
    assert_eq!(
        back.get("K").unwrap().unwrap().literal().unwrap(),
        Some("a\nb")
    );

    let mut d = doc_in(
        "",
        &Dialect {
            escapes: Escapes::Posix,
            multiline: Multiline::Off,
            ..Dialect::strict()
        },
    );
    assert_eq!(
        d.set("K", NewValue::Literal("a\nb")),
        Err(EditError::Unrepresentable(Unrepresentable::Newline))
    );
    let mut d = doc_in("", &Dialect::posix());
    d.set("K", NewValue::Literal("a\nb")).unwrap();
    assert_eq!(d.to_string(), "K='a\nb'\n");
}

#[test]
fn systemd_does_not_write_backslash_n_for_a_newline() {
    let mut d = doc_in("", &Dialect::systemd());
    d.set_styled("K", NewValue::Literal("a\nb"), Quote::Double)
        .unwrap();
    assert_eq!(d.to_string(), "K=\"a\nb\"\n");
    assert!(!d.to_string().contains("\\n"));

    // A literal backslash followed by `n` round-trips too.
    let mut d = doc_in("", &Dialect::systemd());
    d.set("K", NewValue::Literal("a\\nb")).unwrap();
    assert_eq!(d.to_string(), "K='a\\nb'\n");
    let back = doc_in(&d.to_string(), &Dialect::systemd());
    assert_eq!(
        back.get("K").unwrap().unwrap().literal().unwrap(),
        Some("a\\nb")
    );
}

#[test]
fn node_quotes_like_motdotla_dotenv() {
    let nd = Dialect::node();
    for (value, want) in [
        ("a#b", "K='a#b'\n"),
        ("a\nb", "K='a\nb'\n"),
        ("a\\nb", "K=a\\nb\n"),
        ("a\r\nb", "K=\"a\\r\\nb\"\n"),
        ("say \"hi\" it's", "K=`say \"hi\" it's`\n"),
        ("\\", "K=\\\n"),
    ] {
        let mut d = doc_in("", &nd);
        d.set("K", NewValue::Literal(value)).unwrap();
        assert_eq!(d.to_string(), want, "{value:?}");
        let back = doc_in(&d.to_string(), &nd);
        assert_eq!(
            back.get("K").unwrap().unwrap().literal().unwrap(),
            Some(value),
            "{value:?}"
        );
    }

    // Dotenv only expands \n and \r in double quotes, so a literal
    // backslash before n/r cannot be written in double quotes.
    let mut d = doc_in("", &nd);
    assert_eq!(
        d.set_styled("K", NewValue::Literal("a\\nb"), Quote::Double),
        Err(EditError::Unrepresentable(Unrepresentable::NoSuitableQuote))
    );
    // And double quotes cannot hold a literal quote because \" stays escaped.
    assert_eq!(
        d.set_styled("K", NewValue::Literal("a\"b"), Quote::Double),
        Err(EditError::Unrepresentable(Unrepresentable::NoEscape('"')))
    );
    assert_eq!(d.to_string(), "");
    d.set("K", NewValue::Literal("a\"b")).unwrap();
    assert_eq!(d.to_string(), "K='a\"b'\n");
}

#[test]
fn set_styled_explicit_unquoted_and_backtick() {
    let mut d = doc_in("", &Dialect::node());
    d.set_styled("K", NewValue::Literal("a b"), Quote::Backtick)
        .unwrap();
    assert_eq!(d.to_string(), "K=`a b`\n");
    d.set_styled("K", NewValue::Literal("a\nb"), Quote::Backtick)
        .unwrap();
    assert_eq!(d.to_string(), "K=`a\nb`\n");
    let back = doc_in(&d.to_string(), &Dialect::node());
    assert_eq!(
        back.get("K").unwrap().unwrap().literal().unwrap(),
        Some("a\nb")
    );

    let mut s = doc_in("", &Dialect::strict());
    s.set_styled("K", NewValue::Literal("plain"), Quote::Unquoted)
        .unwrap();
    assert_eq!(s.to_string(), "K=plain\n");
    assert_eq!(
        s.set_styled("K", NewValue::Literal("a b"), Quote::Unquoted),
        Err(EditError::Unrepresentable(Unrepresentable::NoSuitableQuote))
    );
    assert_eq!(s.to_string(), "K=plain\n");
    assert_eq!(
        s.set_styled("K", NewValue::Literal("x"), Quote::Backtick),
        Err(EditError::Unrepresentable(Unrepresentable::NoSuitableQuote))
    );
    assert_eq!(s.to_string(), "K=plain\n");
}
