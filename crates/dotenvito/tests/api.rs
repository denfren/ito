use dotenvito::{Dialect, NewValue, Scope, parse, parse_recover};

#[test]
fn parses_round_trips_and_edits_end_to_end() {
    let src = "# c\nA=1\nB=\"x y\"\n";
    let doc = parse(src, &Dialect::strict()).unwrap();
    assert_eq!(doc.to_string(), src);

    let mut doc = parse("A=1\nB=2\n", &Dialect::strict()).unwrap();
    doc.set("A", NewValue::Literal("10")).unwrap();
    assert_eq!(doc.to_string(), "A=10\nB=2\n");
}

#[test]
fn resolves_variables_end_to_end() {
    let doc = parse("A=1\nB=${A}\n", &Dialect::strict()).unwrap();
    let resolved = doc
        .resolve(&dotenvito::Resolver::new(Scope::Earlier))
        .unwrap();
    assert_eq!(
        resolved.get("B"),
        Some(&dotenvito::Resolved::Set("1".into()))
    );
}

#[test]
fn parse_errors_carry_positions() {
    let src = "A=1\nBAD LINE\n";
    let err = parse(src, &Dialect::strict()).unwrap_err();
    assert_eq!(err.location.line, 2);
}

#[test]
fn parse_recover_is_lossless_and_reports_the_first_error() {
    let src = "A=1\nBAD LINE\nB=2\n";
    let d = Dialect {
        bare_keys: dotenvito::BareKeys::Allow,
        ..Dialect::strict()
    };
    let (doc, errors) = parse_recover(src, &d);
    assert_eq!(doc.to_string(), src);
    assert_eq!(errors, vec![parse(src, &d).unwrap_err()]);
    assert_eq!(doc.get("B").unwrap().unwrap().literal().unwrap(), Some("2"));
}

#[test]
fn public_dialect_document_entry_and_error_modules_end_to_end() {
    use dotenvito::{
        BareKeys, Binding, Bom, Continuation, Dialect, DollarEscape, DuplicateKey, EditError,
        EntryId, Eol, EqSpacing, Escapes, Expansion, Export, Hint, InlineComment, KeyChars,
        Location, Multiline, NewValue, ParseErrorKind, Quote, QuoteStyle, Unrepresentable,
    };
    use std::collections::HashMap;

    let presets = [
        Dialect::strict(),
        Dialect::compose(),
        Dialect::node(),
        Dialect::systemd(),
        Dialect::posix(),
    ];
    assert_eq!(presets.len(), 5);
    let custom = Dialect {
        export: Export::Reject,
        bare_keys: BareKeys::Allow,
        eq_spacing: EqSpacing::Trim,
        inline_comment: InlineComment::AfterSpace,
        quotes: dotenvito::Quotes {
            single: true,
            double: true,
            backtick: false,
        },
        escapes: Escapes::None,
        multiline: Multiline::Off,
        continuation: Continuation::Off,
        expansion: Expansion::Off,
        dollar_escape: DollarEscape {
            backslash: false,
            doubled: false,
        },
        key_chars: KeyChars::Loose,
        bom: Bom::Strip,
    };
    let doc = parse("A = 1 # c\nBARE\n", &custom).unwrap();
    assert_eq!(doc.dialect(), &custom);
    assert_eq!(doc.to_string(), "A = 1 # c\nBARE\n");
    assert!(
        matches!(parse("export A=1\n", &custom), Err(e) if e.kind == ParseErrorKind::ExportNotAllowed)
    );

    let doc = parse("# c\nexport A=1 # one\nA=2\n", &Dialect::strict()).unwrap();
    let a = doc.get_first("A").unwrap();
    assert_eq!(a.key(), "A");
    assert_eq!(a.line(), 2);
    assert_eq!(a.end_line(), 2);
    assert!(a.is_exported());
    assert!(matches!(a.binding(), Binding::Assigned(_)));
    assert_eq!(a.quote_style(), Some(QuoteStyle::Unquoted));
    assert_eq!(a.comment(), Some("one"));
    assert_eq!(a.literal().unwrap(), Some("1"));
    let id: EntryId = a.id();
    assert_eq!(doc.entry(id).unwrap().key(), "A");
    assert_eq!(doc.get_last("A").unwrap().literal().unwrap(), Some("2"));
    assert_eq!(doc.get_all("A").len(), 2);
    assert!(doc.contains("A"));
    assert_eq!(doc.entries().count(), 2);
    assert!(matches!(doc.get("A"), Err(DuplicateKey { .. })));
    assert!(parse("A=1\r\n", &Dialect::strict()).is_ok());
    let _ = Eol::Lf;
    let _ = Eol::CrLf;
    let _ = Eol::None;

    let mut doc = parse("A=1\nB=\"x\"\n", &Dialect::strict()).unwrap();
    let a = doc.get_first("A").unwrap().id();
    doc.set("A", NewValue::Literal("10")).unwrap();
    doc.set_styled("C", NewValue::Literal("y"), Quote::Double)
        .unwrap();
    doc.set_at(a, NewValue::Literal("11"), Quote::Auto).unwrap();
    let unq = doc.set("D", NewValue::Literal("plain")).unwrap();
    doc.set_styled("D", NewValue::Literal("plain"), Quote::Unquoted)
        .ok();
    doc.set("E", NewValue::Raw("x")).ok();
    doc.remove_at(unq).unwrap();
    doc.remove("E").ok();
    doc.remove("C").ok();
    doc.set("T", NewValue::Template(dotenvito::Template::literal("v")))
        .unwrap();
    assert!(doc.to_string().contains("A=11"));
    assert!(doc.get("missing").unwrap().is_none());

    let err = parse("A = 1\n", &Dialect::strict()).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::SpaceBeforeEquals);
    assert_eq!(err.location, Location { line: 1, column: 2 });
    assert_eq!(
        err.kind.hint(),
        Some(Hint::Dialect {
            field: "eq_spacing",
            setting: "Trim"
        })
    );
    assert!(err.to_string().contains("hint:"));
    assert_eq!(
        Location { line: 2, column: 3 }.to_string(),
        "line 2, column 3"
    );
    assert_eq!(
        Hint::QuoteTheValue.to_string(),
        "use single quotes, write `\\$`, or set `Dialect::expansion` to `Off`"
    );
    let err = parse("A=${B:=x}\n", &Dialect::strict()).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::AssignmentNotSupported);
    assert!(err.kind.hint().is_none());
    assert_eq!(
        parse("A=1\n", &Dialect::strict()).unwrap().to_string(),
        "A=1\n"
    );

    let dup = DuplicateKey {
        key: "A".into(),
        lines: vec![1, 2],
    };
    assert!(dup.to_string().contains("defined 2 times"));
    let u = Unrepresentable::Newline;
    assert_eq!(u.to_string(), "the dialect does not allow a newline here");
    assert_eq!(
        Unrepresentable::BareKeysNotAllowed.to_string(),
        "the dialect does not allow keys without a value"
    );
    assert_eq!(
        EditError::NotFound { key: "X".into() }.to_string(),
        "key `X` is not in the document"
    );
    assert_eq!(
        EditError::UnknownEntry.to_string(),
        "the entry is not in the document"
    );
    assert_eq!(
        EditError::InvalidKey { key: "1".into() }.to_string(),
        "\"1\" is not a valid key in this dialect"
    );
    let e = doc.set("", NewValue::Literal("x")).unwrap_err();
    assert!(matches!(e, EditError::InvalidKey { .. }));
    let e = doc.remove("nope").unwrap_err();
    assert!(matches!(e, EditError::NotFound { .. }));
    let _ = HashMap::<String, String>::new();
}

#[test]
fn public_resolve_template_and_write_modules_end_to_end() {
    use dotenvito::{
        Binding, Duplicates, Env, FnEnv, NewValue, Offset, OpKind, Operator, Part, Precedence,
        Quote, Resolution, Resolved, Resolver, Scope, Template, VarRef,
    };

    struct Fixed;
    impl Env for Fixed {
        fn get(&self, name: &str) -> Option<std::borrow::Cow<'_, str>> {
            (name == "HOST").then_some(std::borrow::Cow::Borrowed("example.test"))
        }
    }

    let mut t = Template::new();
    assert_eq!(t.as_literal(), Some(""));
    t = Template::literal("hello");
    assert_eq!(t.parts().len(), 1);
    assert_eq!(t.as_literal(), Some("hello"));
    assert!(!t.has_references());
    let op = Operator {
        kind: OpKind::Default,
        if_empty: true,
        word: Template::literal("fallback"),
    };
    let var = VarRef::new("HOST").with_op(op);
    assert_eq!(var.at, Offset::default());
    let built = Template::from_parts([
        Part::Lit("https://".into()),
        Part::Var(var),
        Part::Lit("/".into()),
    ]);
    assert!(built.has_references());
    let _ = OpKind::Required;
    let _ = OpKind::Alternate;

    let mut doc = parse(
        "HOST=example.test\nURL=https://${HOST}\n",
        &Dialect::strict(),
    )
    .unwrap();
    doc.set_styled("TPL", NewValue::Template(built.clone()), Quote::Double)
        .unwrap();
    let Binding::Assigned(back) = doc.get("TPL").unwrap().unwrap().binding() else {
        panic!()
    };
    assert_eq!(back, &built);

    let env = Fixed;
    let fe = FnEnv(|name: &str| (name == "EXTRA").then_some("x".to_string()));
    assert_eq!(fe.get("EXTRA").as_deref(), Some("x"));
    let resolver = Resolver::new(Scope::Any)
        .duplicates(Duplicates::First)
        .with_env(&env, Precedence::File);
    let resolution: Resolution = doc.resolve(&resolver).unwrap();
    assert_eq!(
        resolution.get("HOST"),
        Some(&Resolved::Set("example.test".into()))
    );
    assert_eq!(
        resolved_as_str(resolution.get("URL")),
        Some("https://example.test")
    );
    assert!(resolution.iter().count() >= 2);
    assert_eq!(resolution.len(), resolution.iter().count());
    assert!(!resolution.is_empty());
    let map = resolution.clone().into_map();
    assert_eq!(map.get("HOST").map(String::as_str), Some("example.test"));
    let entry = doc.get("URL").unwrap().unwrap();
    assert_eq!(
        entry.expand(&env).unwrap().as_str(),
        Some("https://example.test")
    );
    assert_eq!(Resolved::Set("x".into()).as_str(), Some("x"));
    assert!(Resolved::Unset.is_unset());
    assert_eq!(Resolved::Unset.as_str(), None);
    let res = doc
        .resolve_entry(doc.get("HOST").unwrap().unwrap().id(), &resolver)
        .unwrap();
    assert_eq!(res.as_str(), Some("example.test"));
    let _ = Resolver::new(Scope::Earlier);
    let _ = Duplicates::Error;
    let _ = Precedence::Env;
    let _ = NewValue::Bare;
}

fn resolved_as_str(r: Option<&dotenvito::Resolved>) -> Option<&str> {
    r.and_then(dotenvito::Resolved::as_str)
}
