use crate::*;

fn strict(src: &str) -> Document {
    parse(src, &Dialect::strict()).unwrap_or_else(|e| panic!("{src:?}: {e}"))
}

fn lit(doc: &Document, key: &str) -> Option<String> {
    doc.get(key)
        .unwrap()
        .expect("present")
        .literal()
        .unwrap()
        .map(str::to_string)
}

fn err(src: &str, d: &Dialect) -> ParseError {
    parse(src, d).expect_err(src)
}

#[test]
fn basics() {
    let d = strict("A=1\nB = x\n".replace("B = x", "B=x").as_str());
    assert_eq!(lit(&d, "A").as_deref(), Some("1"));
    assert_eq!(lit(&d, "B").as_deref(), Some("x"));
}

#[test]
fn absent_bare_and_empty_are_three_things() {
    let d = Dialect {
        bare_keys: BareKeys::Allow,
        ..Dialect::strict()
    };
    let doc = parse("BARE\nEMPTY=\nQUOTED=\"\"\nSPACED=  # c\n", &d).unwrap();
    assert!(doc.get("ABSENT").unwrap().is_none());
    assert_eq!(doc.get("BARE").unwrap().unwrap().binding(), Binding::Bare);
    assert_eq!(doc.get("BARE").unwrap().unwrap().literal().unwrap(), None);
    for k in ["EMPTY", "QUOTED", "SPACED"] {
        let e = doc.get(k).unwrap().unwrap();
        assert_eq!(e.literal().unwrap(), Some(""), "{k}");
        assert!(matches!(e.binding(), Binding::Assigned(t) if t.as_literal() == Some("")));
    }
    assert_eq!(
        doc.get("EMPTY").unwrap().unwrap().quote_style(),
        Some(QuoteStyle::Unquoted)
    );
    assert_eq!(
        doc.get("QUOTED").unwrap().unwrap().quote_style(),
        Some(QuoteStyle::Double)
    );
    assert_eq!(doc.get("BARE").unwrap().unwrap().quote_style(), None);
}

#[test]
fn quotes_and_escapes() {
    let doc = strict("S='a $B \\n'\nD=\"a\\tb\\n\\\"q\\\" \\$X\"\nU=plain text here\n");
    assert_eq!(lit(&doc, "S").as_deref(), Some("a $B \\n"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("a\tb\n\"q\" $X"));
    assert_eq!(lit(&doc, "U").as_deref(), Some("plain text here"));
}

#[test]
fn comments_and_export() {
    let doc =
        strict("# top\n\nexport A=1   # one\nB=a#b # two\nC=\"x\"  # three\nD=#notacomment\n");
    let a = doc.get("A").unwrap().unwrap();
    assert!(a.is_exported());
    assert_eq!(a.comment(), Some("one"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("a#b"));
    assert_eq!(doc.get("B").unwrap().unwrap().comment(), Some("two"));
    assert_eq!(doc.get("C").unwrap().unwrap().comment(), Some("three"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("#notacomment"));

    let doc = strict("export=1\n");
    assert_eq!(lit(&doc, "export").as_deref(), Some("1"));
}

#[test]
fn multiline_follows_the_dialect() {
    let src = "A=\"one\ntwo\"\nB='x\ny'\n";
    let e = err(src, &Dialect::strict());
    assert_eq!(
        (e.kind.clone(), e.location),
        (
            ParseErrorKind::MultilineNotAllowed,
            Location { line: 3, column: 3 }
        )
    );
    let doc = parse(src, &Dialect::node()).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("one\ntwo"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("x\ny"));
    assert_eq!(doc.to_string(), src);
}

#[test]
fn strict_errors_name_the_setting_that_allows_the_input() {
    let cases: &[(&str, ParseErrorKind, &str)] = &[
        ("KEY\n", ParseErrorKind::BareKeyNotAllowed, "bare_keys"),
        ("A = 1\n", ParseErrorKind::SpaceBeforeEquals, "eq_spacing"),
        ("A= 1\n", ParseErrorKind::SpaceAfterEquals, "eq_spacing"),
        (
            "A.B=1\n",
            ParseErrorKind::InvalidKeyChar { ch: '.' },
            "key_chars",
        ),
        (
            "A=`x`\n",
            ParseErrorKind::QuoteNotEnabled { quote: '`' },
            "quotes.backtick",
        ),
        (
            "A=\"x\\q\"\n",
            ParseErrorKind::UnknownEscape { ch: 'q' },
            "escapes",
        ),
        ("A=${B:=x}\n", ParseErrorKind::AssignmentNotSupported, ""),
    ];
    for (src, kind, field) in cases {
        let e = err(src, &Dialect::strict());
        assert_eq!(&e.kind, kind, "{src:?}");
        match e.kind.hint() {
            Some(Hint::Dialect { field: f, .. }) => assert_eq!(f, *field, "{src:?}"),
            None => assert_eq!(*field, "", "{src:?}"),
            other => panic!("{other:?}"),
        }
    }
    let e = err("A=cost$5\n", &Dialect::strict());
    assert_eq!(e.kind, ParseErrorKind::InvalidDollar);
    assert_eq!(e.location, Location { line: 1, column: 7 });
    assert_eq!(e.kind.hint(), Some(Hint::QuoteTheValue));

    parse(
        "KEY\n",
        &Dialect {
            bare_keys: BareKeys::Allow,
            ..Dialect::strict()
        },
    )
    .unwrap();
    parse(
        "A = 1\n",
        &Dialect {
            eq_spacing: EqSpacing::Trim,
            ..Dialect::strict()
        },
    )
    .unwrap();
    parse(
        "A.B=1\n",
        &Dialect {
            key_chars: KeyChars::Loose,
            ..Dialect::strict()
        },
    )
    .unwrap();
}

#[test]
fn error_positions() {
    let e = err("A=1\n\nB=\"never closed\n", &Dialect::strict());
    assert_eq!(e.kind, ParseErrorKind::UnterminatedQuote { quote: '"' });
    assert_eq!(e.location, Location { line: 3, column: 3 });
    let e = err(
        "A=1\nexport B=2\n",
        &Dialect {
            export: Export::Reject,
            ..Dialect::strict()
        },
    );
    assert_eq!(e.kind, ParseErrorKind::ExportNotAllowed);
    assert_eq!(e.location, Location { line: 2, column: 1 });
    let e = err("A=\"x\" y\n", &Dialect::strict());
    assert_eq!(e.kind, ParseErrorKind::TextAfterQuote);
    assert!(e.to_string().starts_with("line 1, column 7:"), "{e}");
}

#[test]
fn dollar_handling_per_dialect() {
    let doc = parse("A=pa$word\nB=\"$HOME\"\n", &Dialect::node()).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("pa$word"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("$HOME"));

    let names = Dialect {
        expansion: Expansion::Names,
        ..Dialect::strict()
    };
    parse("A=${B}\n", &names).unwrap();
    let e = err("A=${B:-x}\n", &names);
    assert_eq!(e.kind, ParseErrorKind::OperatorNotAllowed);

    let doc = strict("A=\\$X\nB=\"\\$X\"\nC='$X'\n");
    for k in ["A", "B", "C"] {
        assert_eq!(lit(&doc, k).as_deref(), Some("$X"), "{k}");
    }
    assert_eq!(
        err("A=$$\n", &Dialect::strict()).kind,
        ParseErrorKind::InvalidDollar
    );
    let doc = parse("A=a$$b\n", &Dialect::compose()).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a$b"));
}

#[test]
fn references_are_not_literals() {
    let doc = strict("A=x${B}y\nC=\"$D\"\n");
    let e = doc.get("A").unwrap().unwrap().literal().unwrap_err();
    assert_eq!((e.key.as_str(), e.line), ("A", 1));
    assert!(doc.get("C").unwrap().unwrap().literal().is_err());
    let Binding::Assigned(t) = doc.get("A").unwrap().unwrap().binding() else {
        panic!()
    };
    assert_eq!(t.parts().len(), 3);
    assert!(t.has_references());
}

#[test]
fn operators_parse_into_a_tree() {
    let doc = strict("A=${B:-x${C}y}\n");
    let Binding::Assigned(t) = doc.get("A").unwrap().unwrap().binding() else {
        panic!()
    };
    let [Part::Var(v)] = t.parts() else {
        panic!("{t:?}")
    };
    let op = v.op.as_ref().unwrap();
    assert_eq!(
        (v.name.as_str(), op.kind, op.if_empty),
        ("B", OpKind::Default, true)
    );
    assert_eq!(op.word.parts().len(), 3);
    for (src, kind, if_empty) in [
        ("A=${B-w}", OpKind::Default, false),
        ("A=${B:?w}", OpKind::Required, true),
        ("A=${B?w}", OpKind::Required, false),
        ("A=${B:+w}", OpKind::Alternate, true),
        ("A=${B+w}", OpKind::Alternate, false),
    ] {
        let doc = strict(&format!("{src}\n"));
        let Binding::Assigned(t) = doc.get("A").unwrap().unwrap().binding() else {
            panic!()
        };
        let [Part::Var(v)] = t.parts() else { panic!() };
        let op = v.op.as_ref().unwrap();
        assert_eq!((op.kind, op.if_empty), (kind, if_empty), "{src}");
    }
}

#[test]
fn duplicate_keys_are_a_read_time_choice() {
    let doc = strict("A=1\nB=x\nA=2\nA=3\n");
    let e = doc.get("A").unwrap_err();
    assert_eq!(e.lines, vec![1, 3, 4]);
    assert!(e.to_string().contains("get_first"));
    assert_eq!(doc.get_first("A").unwrap().literal().unwrap(), Some("1"));
    assert_eq!(doc.get_last("A").unwrap().literal().unwrap(), Some("3"));
    assert_eq!(doc.get_all("A").len(), 3);
    let by_position: Vec<_> = doc
        .entries()
        .map(|e| (e.key().to_string(), e.line()))
        .collect();
    assert_eq!(by_position.len(), 4);
    assert!(doc.contains("A") && !doc.contains("Z"));
}

#[test]
fn dialect_presets() {
    let sd = Dialect::systemd();
    assert_eq!(
        err("export A=1\n", &sd).kind,
        ParseErrorKind::ExportNotAllowed
    );
    let doc = parse(
        "A=a # not a comment\nB=one \\\ntwo\nC=one\\\ntwo\nD=\"one \\\ntwo\"\nE=trail\\",
        &sd,
    )
    .unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a # not a comment"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("one two"));
    assert_eq!(lit(&doc, "C").as_deref(), Some("onetwo"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("one two"));
    assert_eq!(lit(&doc, "E").as_deref(), Some("trail"));

    // systemd unescapes only shell-special characters in double quotes; other
    // backslashes are data, and newlines are literal inside both quote styles.
    let doc = parse(
        "A=\"a\\nb\"\nB=\"a\\tb\"\nC=\"a\\qb\"\nD=\"a\\\"b\"\nE='a\\nb'\n",
        &sd,
    )
    .unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a\\nb"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("a\\tb"));
    assert_eq!(lit(&doc, "C").as_deref(), Some("a\\qb"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("a\"b"));
    assert_eq!(lit(&doc, "E").as_deref(), Some("a\\nb"));
    let multi = "A=\"x\ny\"\nB='p\nq'\n";
    let doc = parse(multi, &sd).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("x\ny"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("p\nq"));
    assert_eq!(doc.to_string(), multi);

    let doc = parse("A=a\\ b\nB=\"a\\qb\"\n", &Dialect::posix()).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a b"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("a\\qb"));

    let doc = parse("a.b-c = 1\nBARE\n", &Dialect::compose()).unwrap();
    assert_eq!(lit(&doc, "a.b-c").as_deref(), Some("1"));
    assert_eq!(doc.get("BARE").unwrap().unwrap().binding(), Binding::Bare);

    let nd = Dialect::node();
    let doc = parse(
        "A=a#b\nB=a #b\nC=#c\nD=\"a#b\" # c\nE=\"a\"#c\nF=`it's \"x\"`\n",
        &nd,
    )
    .unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("a"));
    assert_eq!(lit(&doc, "C").as_deref(), Some(""));
    assert_eq!(doc.get("C").unwrap().unwrap().comment(), Some("c"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("a#b"));
    assert_eq!(doc.get("D").unwrap().unwrap().comment(), Some("c"));
    assert_eq!(lit(&doc, "E").as_deref(), Some("a"));
    assert_eq!(doc.get("E").unwrap().unwrap().comment(), Some("c"));
    assert_eq!(lit(&doc, "F").as_deref(), Some("it's \"x\""));

    let doc = parse(
        r#"A="a\nb\rc\tq\"d\\e"
B=dontexpand\nnewlines
C='a\nb'
D=`x\ny`
E="line1
line2"
"#,
        &nd,
    )
    .unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("a\nb\rc\\tq\\\"d\\\\e"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("dontexpand\\nnewlines"));
    assert_eq!(lit(&doc, "C").as_deref(), Some("a\\nb"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("x\\ny"));
    assert_eq!(lit(&doc, "E").as_deref(), Some("line1\nline2"));
}

#[test]
fn bom_and_line_endings() {
    let src = "\u{feff}A=1\r\nB=\"x\r\ny\"\r\nC=3";
    let d = Dialect {
        multiline: Multiline::DoubleQuoted,
        ..Dialect::strict()
    };
    let doc = parse(src, &d).unwrap();
    assert_eq!(lit(&doc, "B").as_deref(), Some("x\ny"));
    assert_eq!(lit(&doc, "C").as_deref(), Some("3"));
    assert_eq!(doc.to_string(), src);
    let e = err(
        src,
        &Dialect {
            bom: Bom::Reject,
            ..d
        },
    );
    assert_eq!(e.kind, ParseErrorKind::BomNotAllowed);
    assert_eq!(
        err("A=1\rB=2\n", &Dialect::strict()).kind,
        ParseErrorKind::StrayCarriageReturn
    );
}

#[test]
fn round_trips_byte_for_byte() {
    let samples = [
        "",
        "\n",
        "# only a comment",
        "A=1",
        "A=1\n",
        "  export   A  =  1  # c\r\n\r\n\t# x\r\nB='x'\r\n",
        "A=\"multi\nline\"  # c\nB=${X:-a b}\n",
        "A= \nB=  # c\nC=\"\"   \n",
    ];
    let d = Dialect {
        eq_spacing: EqSpacing::Trim,
        multiline: Multiline::DoubleQuoted,
        ..Dialect::strict()
    };
    for s in samples {
        assert_eq!(parse(s, &d).unwrap().to_string(), s, "{s:?}");
    }
}

#[test]
fn tabs_are_whitespace_for_comments_and_trailing_trims() {
    let doc = strict("A=a\t# c\nB=b\t \t\nC=\"q\"\t# c\nD=a\tb\nE=\t# empty comment\n");
    assert_eq!(lit(&doc, "A").as_deref(), Some("a"));
    assert_eq!(doc.get("A").unwrap().unwrap().comment(), Some("c"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("b"));
    assert_eq!(doc.get("B").unwrap().unwrap().comment(), None);
    assert_eq!(lit(&doc, "C").as_deref(), Some("q"));
    assert_eq!(doc.get("C").unwrap().unwrap().comment(), Some("c"));
    assert_eq!(lit(&doc, "D").as_deref(), Some("a\tb"));
    assert_eq!(lit(&doc, "E").as_deref(), Some(""));
    assert_eq!(
        doc.get("E").unwrap().unwrap().comment(),
        Some("empty comment")
    );
    assert_eq!(
        doc.to_string(),
        "A=a\t# c\nB=b\t \t\nC=\"q\"\t# c\nD=a\tb\nE=\t# empty comment\n"
    );
}

#[test]
fn escapes_none_keeps_backslashes_literal() {
    let d = Dialect {
        escapes: Escapes::None,
        ..Dialect::strict()
    };
    let src = r#"A=a\nb
B="a\nb"
C="a\\b"
D='a\nb'
E="\$X"
F=a\b
"#;
    let doc = parse(src, &d).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some(r"a\nb"));
    assert_eq!(lit(&doc, "B").as_deref(), Some(r"a\nb"));
    assert_eq!(lit(&doc, "C").as_deref(), Some(r"a\\b"));
    assert_eq!(lit(&doc, "D").as_deref(), Some(r"a\nb"));
    assert_eq!(lit(&doc, "E").as_deref(), Some("$X"));
    assert_eq!(lit(&doc, "F").as_deref(), Some(r"a\b"));
    assert_eq!(doc.to_string(), src);

    // A backslash cannot escape a double quote when escapes are None.
    let e = err("A=\"a\\\"b\"\n", &d);
    assert_eq!(e.kind, ParseErrorKind::TextAfterQuote);
}

#[test]
fn backticks_are_literal_and_may_span_lines() {
    let nd = Dialect::node();
    let src = "A=`one\ntwo`\nB=`a $X \\n`\n";
    let doc = parse(src, &nd).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("one\ntwo"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("a $X \\n"));
    assert_eq!(doc.to_string(), src);

    let any = Dialect {
        quotes: Quotes {
            backtick: true,
            ..Dialect::strict().quotes
        },
        multiline: Multiline::AnyQuoted,
        ..Dialect::strict()
    };
    let doc = parse("A=`x\ny`\n", &any).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("x\ny"));
    assert_eq!(doc.to_string(), "A=`x\ny`\n");

    let double_only = Dialect {
        quotes: Quotes {
            backtick: true,
            ..Dialect::strict().quotes
        },
        ..Dialect::strict()
    };
    let e = err("A=`x\ny`\n", &double_only);
    assert_eq!(
        (e.kind, e.location),
        (
            ParseErrorKind::MultilineNotAllowed,
            Location { line: 1, column: 3 }
        )
    );
}

#[test]
fn continuation_backslash_joins_and_drops_a_dangling_backslash() {
    let d = Dialect {
        continuation: Continuation::Backslash,
        ..Dialect::strict()
    };
    let src = "A=one \\\ntwo\nB=one\\\ntwo\nC=tail\\";
    let doc = parse(src, &d).unwrap();
    assert_eq!(lit(&doc, "A").as_deref(), Some("one two"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("onetwo"));
    assert_eq!(lit(&doc, "C").as_deref(), Some("tail"));
    assert_eq!(doc.to_string(), src);

    // A trailing backslash is dropped, matching systemd, rather than
    // reporting the otherwise unused DanglingContinuation error.
    let (doc, errors) = parse_recover("C=tail\\", &d);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(lit(&doc, "C").as_deref(), Some("tail"));
    assert_eq!(doc.to_string(), "C=tail\\");
}

#[test]
fn parse_recover_keeps_bad_lines_and_agrees_on_the_first_error() {
    let d = Dialect {
        bare_keys: BareKeys::Allow,
        ..Dialect::strict()
    };
    let src = "A=1\nBAD LINE\nB=2\n";
    let (doc, errors) = parse_recover(src, &d);
    assert_eq!(doc.to_string(), src);
    assert_eq!(errors, vec![err(src, &d)]);
    assert_eq!(lit(&doc, "A").as_deref(), Some("1"));
    assert_eq!(lit(&doc, "B").as_deref(), Some("2"));

    let bad_bom = "\u{feff}A=1\nB=\"unterminated\n".to_string();
    let reject = Dialect {
        bom: Bom::Reject,
        ..Dialect::strict()
    };
    let (doc, errors) = parse_recover(&bad_bom, &reject);
    assert_eq!(doc.to_string(), bad_bom);
    assert_eq!(errors.first(), Some(&err(&bad_bom, &reject)));
    assert!(!errors.is_empty());
    assert_eq!(lit(&doc, "A").as_deref(), Some("1"));
}
