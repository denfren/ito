use crate::EditError;
use crate::ast::*;
use crate::{Document, Seg, Value};

const BAD: &str = "\
good = 1
broken = [1,
next = \"after the broken value\"
str = \"unclosed ${
more = { a = 1 }
bad_escape = \"\\q\"
tpl = \"${\"
last = true
";

#[test]
fn a_broken_document_still_has_its_structure() {
    let d = Document::parse_recover(BAD);
    let names: Vec<String> = d.body().attributes().map(|a| a.name()).collect();
    assert_eq!(
        names,
        [
            "good",
            "broken",
            "next",
            "str",
            "more",
            "bad_escape",
            "tpl",
            "last"
        ]
    );
    assert!(!d.diagnostics().is_empty());

    let get = |n: &str| {
        d.body()
            .attributes_named(n)
            .next()
            .unwrap()
            .value()
            .unwrap()
    };
    assert_eq!(get("good").text(), "1");
    assert_eq!(get("next").text(), "\"after the broken value\"");
    assert!(get("next").parse().errors().is_empty());
    assert!(get("last").parse().errors().is_empty());

    assert!(!get("broken").parse().errors().is_empty());
    let Some(Expr::String(s)) = get("bad_escape").parse().expr() else {
        panic!()
    };
    assert!(
        get("bad_escape").parse().errors().is_empty(),
        "layer 2 does not look inside strings"
    );
    assert!(!s.template().errors().is_empty(), "layer 3 does");
}

#[test]
fn reading_a_value_is_where_it_is_decided() {
    let d = Document::parse_recover(BAD);

    let err = d.value().unwrap_err();
    let start = BAD.find("[1,").unwrap();
    assert!(
        (start..=start + 3).contains(&usize::from(err.offset)),
        "{err}"
    );

    let one = |n: &str| {
        Value::from_raw(
            &d.body()
                .attributes_named(n)
                .next()
                .unwrap()
                .value()
                .unwrap(),
        )
    };
    assert_eq!(
        one("good").unwrap(),
        Value::Number(crate::Number::from_i64(1))
    );
    assert!(one("broken").is_err());
    assert!(one("bad_escape").is_err());
    assert!(one("last").is_ok());
}

#[test]
fn numbers_are_source_text_until_asked() {
    let d = Document::parse_recover("a = 1e3\nb = 007\nc = 0.10\nd = 12345678901234567890\n");
    let lit = |n: &str| match d
        .body()
        .attributes_named(n)
        .next()
        .unwrap()
        .value()
        .unwrap()
        .parse()
        .expr()
        .unwrap()
    {
        Expr::Literal(l) => l.text(),
        _ => panic!(),
    };
    assert_eq!(lit("a"), "1e3");
    assert_eq!(lit("b"), "007");
    assert_eq!(lit("c"), "0.10");
    let Value::Object(v) = d.value().unwrap() else {
        panic!()
    };
    let Value::Number(a) = &v[0].1 else { panic!() };
    assert_eq!(
        (a.spelling(), a.as_i64(), a.as_f64()),
        ("1e3", Some(1000), Some(1000.0))
    );
    let Value::Number(c) = &v[2].1 else { panic!() };
    assert_eq!((c.spelling(), c.as_i64()), ("0.10", None));
    let Value::Number(dd) = &v[3].1 else { panic!() };
    assert_eq!(
        (dd.as_i64(), dd.as_f64()),
        (None, Some(12345678901234567890.0))
    );
}

#[test]
fn strings_are_opaque_until_templated() {
    let d = Document::parse_recover("a = \"x ${ f(\"nested ${y}\") } %{ if z }q%{ endif } \\n\"\n");
    let et = d
        .body()
        .attributes()
        .next()
        .unwrap()
        .value()
        .unwrap()
        .parse();
    assert!(et.errors().is_empty());
    let Some(Expr::String(s)) = et.expr() else {
        panic!()
    };
    let t = s.template();
    assert!(t.errors().is_empty());
    let kinds: Vec<&str> = t
        .parts()
        .map(|p| match p {
            Part::Literal(_) => "lit",
            Part::Interpolation(_) => "interp",
            Part::Directive(_) => "dir",
        })
        .collect();
    assert_eq!(kinds, ["lit", "interp", "lit", "dir", "lit", "dir", "lit"]);
    let Part::Interpolation(i) = &t.parts().nth(1).unwrap() else {
        panic!()
    };

    let inner = i.expr().unwrap();
    assert!(matches!(inner.expr(), Some(Expr::Call(_))));
    assert_eq!(&d.text()[i.raw().unwrap().range()], " f(\"nested ${y}\") ");
    assert!(d.diagnostics().is_empty());
}

#[test]
fn a_broken_value_can_be_replaced_and_the_document_is_then_clean() {
    let mut d = Document::parse_recover(BAD);
    let before = d.diagnostics().len();
    d.set(
        &[Seg::key("broken")],
        "[1, 2]",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert!(d.diagnostics().len() < before);
    assert!(d.text().contains("broken = [1, 2]\nnext ="));
}

#[test]
fn edits_may_not_add_errors_but_may_touch_documents_that_have_some() {
    let mut d = Document::parse_recover(BAD);
    let before = d.diagnostics().len();

    d.set(
        &[Seg::key("added")],
        "\"ok\"",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.diagnostics().len(), before);

    let err = d
        .set(
            &[Seg::key("added")],
            "\"bad \\q\"",
            &crate::LayoutOptions::default(),
        )
        .unwrap_err();
    assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
}

#[test]
fn labels_must_be_plain() {
    assert!(
        !Document::parse_recover("r \"${x}\" {}\n")
            .diagnostics()
            .is_empty()
    );
    assert!(
        Document::parse_recover("r \"a\" \"b\" {}\n")
            .diagnostics()
            .is_empty()
    );
}

#[test]
fn unclosed_template_sequence_stays_in_its_string() {
    let d = Document::parse_recover("a = \"${\"\nb = <<EOT\n${\nEOT\nc = 1\n");
    let names: Vec<String> = d.body().attributes().map(|a| a.name()).collect();
    assert_eq!(names, ["a", "b", "c"]);
}

#[test]
fn string_values_are_nfc_normalized() {
    use crate::Value;

    let v = Value::parse("a = \"an\u{303}os\"\nb = \"an\\u0303os\"\nc = <<EOT\nan\u{303}os\nEOT\n")
        .unwrap();
    for k in ["a", "b"] {
        assert_eq!(v.get(k).unwrap(), Some(&Value::String("a\u{f1}os".into())));
    }
    assert_eq!(
        v.get("c").unwrap(),
        Some(&Value::String("a\u{f1}os\n".into()))
    );

    let src = "a = \"an\u{303}os\"\n";
    assert_eq!(crate::Document::parse_recover(src).tree().emit(), src);
}
