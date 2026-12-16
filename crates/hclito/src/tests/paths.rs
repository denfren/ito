use crate::ast::{self, Node};
use crate::{Document, EditError, Seg, Seg::Index, Value, parse};
use pretty_assertions::assert_eq;

const SRC: &str = "\
name = \"web\"
ports = [80, 443]
tags = { env = \"prod\", list = [1, 2] }
svc \"api\" \"v1\" {
  port = 1
}
svc \"api\" \"v2\" {
  port = 2
}
rule {
  id = 1
}
rule {
  id = 2
}
one {
  x = 1
}
dup = 1
dup = 2
";

fn tree() -> crate::SyntaxTree {
    parse(SRC).unwrap()
}

fn text_of(path: &[Seg<'_>]) -> Option<String> {
    ast::get(&tree(), path).unwrap().map(|n| match n {
        Node::Attribute(a) => a.value().unwrap().text().to_string(),
        Node::Block(b) => b.ident(),
        Node::ObjectItem(i) => i.key_string().unwrap(),
        Node::Expr(e) => SRC[e.range()].to_string(),
        Node::Body(_) => "(body)".into(),
    })
}

#[test]
fn seg_conversions_and_display() {
    assert_eq!(Seg::from("a"), Seg::key("a"));
    assert_eq!(Seg::from(&"a".to_string()), Seg::key("a"));
    assert_eq!(Seg::from(3), Index(3));
    assert_eq!(Seg::key("a").to_string(), ".\"a\"");
    assert_eq!(
        crate::path::describe(&[Seg::key("a"), Index(3)]),
        "$.\"a\"[3]"
    );
    assert_eq!(Index(3).to_string(), "[3]");
}

#[test]
fn get_resolves_attributes_blocks_labels_and_values() {
    assert_eq!(text_of(&[]).as_deref(), Some("(body)"));
    assert_eq!(text_of(&[Seg::key("name")]).as_deref(), Some("\"web\""));
    assert_eq!(
        text_of(&[Seg::key("ports"), Index(1)]).as_deref(),
        Some("443")
    );
    assert_eq!(
        text_of(&[Seg::key("tags"), Seg::key("env")]).as_deref(),
        Some("env")
    );
    assert_eq!(
        text_of(&[Seg::key("tags"), Seg::key("list"), Index(0)]).as_deref(),
        Some("1")
    );

    assert_eq!(
        text_of(&[
            Seg::key("svc"),
            Seg::key("api"),
            Seg::key("v2"),
            Seg::key("port")
        ])
        .as_deref(),
        Some("2")
    );

    assert_eq!(
        text_of(&[Seg::key("rule"), Index(1), Seg::key("id")]).as_deref(),
        Some("2")
    );

    assert_eq!(
        text_of(&[Seg::key("one"), Seg::key("x")]).as_deref(),
        Some("1")
    );

    assert_eq!(text_of(&[Index(0)]).as_deref(), Some("\"web\""));
}

#[test]
fn get_is_none_for_missing_and_incomplete_paths_and_an_error_for_ambiguous_ones() {
    assert!(text_of(&[Seg::key("nope")]).is_none());
    assert!(text_of(&[Seg::key("ports"), Index(5)]).is_none());
    assert!(text_of(&[Seg::key("ports"), Seg::key("x")]).is_none());
    assert!(text_of(&[Seg::key("name"), Seg::key("x")]).is_none());
    assert!(text_of(&[Seg::key("svc")]).is_none(), "labels are missing");
    assert!(
        text_of(&[Seg::key("svc"), Seg::key("api")]).is_none(),
        "one label missing"
    );
    assert!(text_of(&[Seg::key("svc"), Seg::key("zzz")]).is_none());

    let ambiguous = |path: &[Seg<'_>]| {
        matches!(
            ast::get(&tree(), path),
            Err(ast::KeyError::Ambiguous { .. })
        )
    };
    assert!(ambiguous(&[Seg::key("rule")]), "two blocks: needs an Index");
    assert!(ambiguous(&[Seg::key("rule"), Seg::key("id")]));
    assert!(ambiguous(&[Seg::key("dup")]), "two attributes");
    assert_eq!(text_of(&[Seg::key("dup"), Index(1)]).as_deref(), Some("2"));
}

#[test]
fn a_path_through_a_value_that_does_not_parse_is_an_error() {
    let t =
        parse("a = [1,\nb = 2\n").unwrap_or_else(|_| crate::parse_recover("a = [1,\nb = 2\n").0);
    assert!(matches!(
        ast::get(&t, &[Seg::key("a"), Index(0)]),
        Err(ast::KeyError::UnparsableValue { .. })
    ));
}

#[test]
fn get_path_on_values_follows_the_same_shape() {
    let v = Value::parse(SRC.replace("dup = 1\ndup = 2\n", "").as_str()).unwrap();
    let at = |p: &[Seg<'_>]| v.get_path(p).unwrap().cloned();
    assert_eq!(at(&[Seg::key("ports"), Index(1)]), Some(Value::from(443)));
    assert_eq!(
        at(&[
            Seg::key("svc"),
            Seg::key("api"),
            Seg::key("v2"),
            Seg::key("port")
        ]),
        Some(Value::from(2))
    );
    assert_eq!(
        at(&[Seg::key("rule"), Index(1), Seg::key("id")]),
        Some(Value::from(2))
    );
    assert_eq!(at(&[Seg::key("nope")]), None);
    assert_eq!(at(&[]), Some(v.clone()));

    assert_eq!(at(&[Seg::key("one"), Index(0)]), Some(Value::from(1)));
}

#[test]
fn get_path_reports_an_ambiguous_key() {
    let o = crate::DecodeOptions::default().with_duplicate_keys(crate::DuplicateKeys::Keep);
    let v = Value::parse_with("a = 1\na = 2\n", &crate::ParseOptions::default(), &o).unwrap();
    let Err(crate::KeyError::Ambiguous(err)) = v.get_path(&[Seg::key("a")]) else {
        panic!()
    };
    assert_eq!(err.key, crate::KeyBuf::from("a"));
    assert_eq!((err.first.index, err.second.index), (Some(0), Some(1)));

    let nested = Value::parse_with(
        "o {\n a = 1\n a = 2\n}\n",
        &crate::ParseOptions::default(),
        &o,
    )
    .unwrap();
    let Err(crate::KeyError::Ambiguous(err)) = nested.get_path(&[Seg::key("o"), Seg::key("a")])
    else {
        panic!()
    };
    assert_eq!(err.path, vec![crate::SegBuf::from("o")]);

    let err = v.get_path(&[Seg::Key(crate::Key::Integer(1))]).unwrap_err();
    assert!(matches!(err, crate::KeyError::Unsupported(_)), "{err:?}");
    assert_eq!(v.get_path(&[Index(1)]).unwrap(), Some(&Value::from(2)));
}

#[test]
fn edit_errors_for_bad_paths() {
    let mut d = Document::parse_recover(SRC);
    assert_eq!(
        d.remove(&[Seg::key("nope")]),
        Err(EditError::NotFound(crate::NotFound::new(vec![
            crate::SegBuf::from("nope")
        ])))
    );
    let Err(EditError::AmbiguousKey(e)) = d.set(
        &[Seg::key("rule"), Seg::key("id")],
        "9",
        &crate::LayoutOptions::default(),
    ) else {
        panic!()
    };
    assert_eq!(e.key, crate::KeyBuf::from("rule"));
    assert_eq!((e.first.index, e.second.index), (Some(5), Some(6)));
    assert!(matches!(
        d.set(
            &[Seg::key("ports"), Seg::key("x")],
            "9",
            &crate::LayoutOptions::default()
        ),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        d.set(&[Seg::key("svc")], "9", &crate::LayoutOptions::default()),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        d.set(&[], "9", &crate::LayoutOptions::default()),
        Err(EditError::WrongKind(_))
    ));
    assert_eq!(d.remove(&[]), Err(EditError::RemoveRoot));
    assert_eq!(
        d.remove(&[Seg::key("ports"), Index(9)]),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![crate::SegBuf::from("ports")],
            9,
            2
        )))
    );
    assert_eq!(d.text(), SRC);
}

#[test]
fn edits_through_blocks_labels_and_indexes() {
    let mut d = Document::parse_recover(SRC);
    d.set(
        &[
            Seg::key("svc"),
            Seg::key("api"),
            Seg::key("v2"),
            Seg::key("port"),
        ],
        "22",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.set(
        &[Seg::key("rule"), Index(0), Seg::key("id")],
        "10",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.set(
        &[Seg::key("one"), Seg::key("x")],
        "11",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.set(
        &[Seg::key("tags"), Seg::key("list"), Index(2)],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let v = d
        .value_with(
            &crate::DecodeOptions::default().with_duplicate_keys(crate::DuplicateKeys::Last),
        )
        .unwrap();
    assert_eq!(
        v.get_path(&[
            Seg::key("svc"),
            Seg::key("api"),
            Seg::key("v2"),
            Seg::key("port")
        ])
        .unwrap(),
        Some(&Value::from(22))
    );
    assert_eq!(
        v.get_path(&[Seg::key("rule"), Index(0), Seg::key("id")])
            .unwrap(),
        Some(&Value::from(10))
    );
    assert_eq!(
        v.get_path(&[Seg::key("one"), Seg::key("x")]).unwrap(),
        Some(&Value::from(11))
    );
    assert_eq!(
        v.get_path(&[Seg::key("tags"), Seg::key("list")]).unwrap(),
        Some(&Value::Array(vec![1.into(), 2.into(), 3.into()]))
    );
    assert_eq!(
        d.set(
            &[Seg::key("tags"), Seg::key("list"), Index(9)],
            "3",
            &crate::LayoutOptions::default()
        ),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![crate::SegBuf::from("tags"), crate::SegBuf::from("list")],
            9,
            3
        )))
    );
}
