use dotenvito::{Dialect, NewValue, Scope, parse};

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
