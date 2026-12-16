use crate::ast::{self, KeyError};
use crate::{
    BuildError, DecodeOptions, Document, EditError, Error, LayoutError, LayoutOptions, Newline,
    NodeKind, ParseOptions, Seg, Value, ValueErrorKind, edit, parse, parse_recover,
};
use pretty_assertions::assert_eq;

use Seg::Index as I;

#[allow(non_snake_case)]
fn K(s: &str) -> Seg<'_> {
    Seg::key(s)
}

#[test]
fn value_parse_fails_with_the_root_error() {
    let src = "a = 1\n???\n";
    let e = Value::parse(src).unwrap_err();
    let Error::Parse(p) = &e else { panic!("{e:?}") };
    assert_eq!(p, &parse(src).unwrap_err());

    let e = Value::parse("a = f(1)\n").unwrap_err();
    let Error::Value(v) = &e else { panic!("{e:?}") };
    assert_eq!(v.kind, ValueErrorKind::NeedsEvaluation);

    let from_parse: Error = parse("a =\n").unwrap_err().into();
    assert!(matches!(from_parse, Error::Parse(_)));
    assert_eq!(
        from_parse.to_string(),
        parse("a =\n").unwrap_err().to_string()
    );
    let from_value: Error = v.clone().into();
    assert_eq!(from_value.to_string(), v.to_string());
}

#[test]
fn value_parse_with_takes_parse_and_decode_options() {
    let deep = "a {\nb {\nc = 1\n}\n}\n";
    let shallow = ParseOptions::default().with_max_depth(1);
    let e = Value::parse_with(deep, &shallow, &DecodeOptions::default()).unwrap_err();
    assert!(matches!(e, Error::Parse(_)), "{e:?}");
    assert!(Value::parse_with(deep, &ParseOptions::default(), &DecodeOptions::default()).is_ok());
}

#[test]
fn parse_error_text_range_underlines_the_word_at_the_offset() {
    let src = "a = (1 + \n";
    let e = parse(src).unwrap_err();
    let r = e.text_range(src);
    assert_eq!(r.start(), e.offset);
    assert!(usize::from(r.end()) <= src.len());

    let r = e.text_range("");
    assert!(r.is_empty());
}

#[test]
fn value_error_has_offset_text_range_and_line_col() {
    let Err(Error::Value(v)) = Value::parse("a = 1\nb = x\n") else {
        panic!()
    };
    assert_eq!(usize::from(v.offset), 10);

    assert_eq!(&"a = 1\nb = x\n"[v.text_range().unwrap()], "x");
    assert_eq!(v.line_col("a = 1\nb = x\n"), (2, 4));
}

#[test]
fn newline_is_a_type_with_as_str_and_a_builder() {
    assert_eq!(Newline::Lf.as_str(), "\n");
    assert_eq!(Newline::CrLf.as_str(), "\r\n");
    let l = LayoutOptions::default().with_newline(Newline::CrLf);
    assert_eq!(l.newline, Some(Newline::CrLf));
    let v = Value::from_iter([("a", 1)]);
    assert_eq!(v.to_hcl_string_with(&l).unwrap(), "a = 1\r\n");

    let mut d = Document::parse("a = 1\n").unwrap();
    d.insert_member(&[], "b", "2", None, &l).unwrap();
    assert_eq!(d.text(), "a = 1\nb = 2\r\n");
}

#[test]
fn layout_error_has_option_and_width_everywhere() {
    let bad = LayoutOptions::default().with_indent(LayoutOptions::MAX_WIDTH + 1);
    let want = LayoutError::TooWide(
        crate::TooWide::check(
            "indent",
            LayoutOptions::MAX_WIDTH + 1,
            LayoutOptions::MAX_WIDTH,
        )
        .unwrap_err(),
    );
    assert_eq!(bad.check(), Err(want));
    assert_eq!(
        Value::from_iter([("a", 1)]).to_hcl_string_with(&bad),
        Err(BuildError::Layout(want))
    );
    let mut t = parse("a = 1\n").unwrap();
    assert_eq!(
        edit::set(&mut t, &[K("a")], "2", &bad),
        Err(EditError::Layout(want))
    );
    assert!(want.to_string().contains("too wide"));
}

#[test]
fn build_returns_a_tree_and_document_wraps_it() {
    let v = Value::parse("a = [1, 2]\nb { c = 3 }\n").unwrap();
    let tree = v.build().unwrap();
    assert_eq!(tree.emit(), v.to_hcl_string().unwrap());
    assert_eq!(Value::from_tree(&tree).unwrap(), v);
    let wide = LayoutOptions::default().with_indent(4);
    assert_eq!(
        v.build_with(&wide).unwrap().emit(),
        v.to_hcl_string_with(&wide).unwrap()
    );
    assert_eq!(Value::from(1).build().unwrap_err(), BuildError::NotAnObject);
}

#[test]
fn document_parse_is_strict_and_parse_recover_is_not() {
    assert!(Document::parse("a = 1\n").is_ok());

    assert!(Document::parse("a = \"\\q\"\n").is_err());
    let d = Document::parse_recover("a = \"\\q\"\n???\n");
    assert_eq!(d.text(), "a = \"\\q\"\n???\n");
    assert!(!d.diagnostics().is_empty());
    let shallow = ParseOptions::default().with_max_depth(1);
    assert!(Document::parse_with("a {\nb {\n}\n}\n", &shallow).is_err());
    let d = Document::parse_recover_with("a {\nb {\n}\n}\n", &shallow);
    assert_eq!(d.options(), &shallow);
}

#[test]
fn ambiguity_is_reported_with_positions_by_value_ast_and_edit() {
    let src = "x = 1\nk = 1\nk = 2\n";
    let keep = DecodeOptions::default().with_duplicate_keys(crate::DuplicateKeys::Keep);
    let (tree, _) = parse_recover(src);
    let v = Value::from_tree_with(&tree, &keep).unwrap();

    let a = v.get("k").unwrap_err();
    assert_eq!(
        (a.key.clone(), a.first.index, a.second.index),
        (crate::KeyBuf::from("k"), Some(1), Some(2))
    );
    assert!(a.to_string().contains("occurs more than once"), "{a}");
    assert_eq!(v.get_all("k").count(), 2);

    let Err(KeyError::Ambiguous(a)) = ast::get(&tree, &[K("k")]) else {
        panic!()
    };
    assert_eq!(a.key, crate::KeyBuf::from("k"));
    assert_eq!(a.first.offset().map(usize::from), Some(6));
    assert_eq!(a.second.offset().map(usize::from), Some(12));
    assert_eq!((a.first.index, a.second.index), (Some(1), Some(2)));

    let mut t = tree;
    assert_eq!(
        edit::set(&mut t, &[K("k")], "3", &crate::LayoutOptions::default()),
        Err(EditError::AmbiguousKey(a))
    );

    edit::set(&mut t, &[I(2)], "3", &crate::LayoutOptions::default()).unwrap();
    assert_eq!(t.emit(), "x = 1\nk = 1\nk = 3\n");
}

#[test]
fn ambiguous_object_entries_name_their_positions() {
    let (mut t, _) = parse_recover("a = { x = 1, y = 2, x = 3 }\n");
    let Err(EditError::AmbiguousKey(a)) = edit::set(
        &mut t,
        &[K("a"), K("x")],
        "9",
        &crate::LayoutOptions::default(),
    ) else {
        panic!()
    };
    assert_eq!((a.first.index, a.second.index), (Some(0), Some(2)));
    assert_eq!(a.path, vec![crate::SegBuf::from("a")]);
}

#[test]
fn wrong_kind_and_index_out_of_range_name_the_path_and_the_kind() {
    let mut t = parse("t = [1, 2]\nb {\n}\nobj = { k = 1 }\n").unwrap();
    assert_eq!(
        edit::insert_member(
            &mut t,
            &[K("t")],
            "k",
            "1",
            None,
            &crate::LayoutOptions::default()
        ),
        Err(EditError::WrongKind(crate::WrongKind::new(
            vec![crate::SegBuf::from("t")],
            &[NodeKind::Body, NodeKind::Mapping],
            NodeKind::Sequence,
        )))
    );
    assert_eq!(
        edit::set(&mut t, &[K("b")], "1", &crate::LayoutOptions::default()),
        Err(EditError::WrongKind(crate::WrongKind::new(
            vec![crate::SegBuf::from("b")],
            &[NodeKind::Entry, NodeKind::Expression],
            NodeKind::Block,
        )))
    );
    assert_eq!(
        edit::remove(&mut t, &[K("t"), I(5)]),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![crate::SegBuf::from("t")],
            5,
            2
        )))
    );
    assert_eq!(
        edit::insert_member(
            &mut t,
            &[],
            "obj",
            "1",
            None,
            &crate::LayoutOptions::default()
        ),
        Err(EditError::KeyExists(crate::KeyExists::new(vec![], "obj")))
    );
    assert_eq!(
        edit::remove(&mut t, &[K("nope")]),
        Err(EditError::NotFound(crate::NotFound::new(vec![
            crate::SegBuf::from("nope")
        ])))
    );
    assert_eq!(
        edit::insert_member(
            &mut t,
            &[],
            "two words",
            "1",
            None,
            &crate::LayoutOptions::default()
        ),
        Err(EditError::InvalidInput(crate::InvalidInput::name(
            "two words",
            "a name here must be an identifier"
        )))
    );
}

#[test]
fn an_invalid_fragment_has_a_reason_and_its_position_when_it_does_not_parse() {
    let mut t = parse("a = 1\n").unwrap();
    let Err(EditError::InvalidInput(e)) =
        edit::set(&mut t, &[K("a")], "(1", &crate::LayoutOptions::default())
    else {
        panic!()
    };
    assert_eq!(e.kind, crate::InputKind::Value);
    assert!(!e.reason.is_empty());
    assert!(
        e.offset.is_some(),
        "a parse error has its place in the fragment"
    );
    let Err(EditError::InvalidInput(e)) =
        edit::set(&mut t, &[K("a")], "  ", &crate::LayoutOptions::default())
    else {
        panic!()
    };
    assert!(e.offset.is_none(), "an empty fragment is not a parse error");
}

#[test]
fn ast_root_is_the_typed_entry_point() {
    let t = parse("a = 1\nb {}\n").unwrap();
    let root = ast::root(&t);
    assert_eq!(root.body().items().count(), 2);
    assert_eq!(root.range(), 0..t.emit().len());
}

#[test]
fn from_node_decodes_what_get_found_and_from_expr_with_limits_depth() {
    let t = parse("a = [1, { k = 2 }]\nb { c = 3 }\n").unwrap();
    for (path, want) in [
        (vec![K("a")], "[1, { k = 2 }]"),
        (vec![K("a"), I(1)], "{ k = 2 }"),
        (vec![K("a"), I(1), K("k")], "2"),
        (vec![K("b")], "{ c = 3 }"),
        (vec![], "{ a = [1, { k = 2 }], b = { c = 3 } }"),
    ] {
        let node = ast::get(&t, &path).unwrap().unwrap();
        let got = Value::from_node(&node).unwrap();
        let expect = Value::parse(&format!("x = {want}\n"))
            .unwrap()
            .get("x")
            .unwrap()
            .unwrap()
            .clone();
        assert_eq!(got, expect, "{path:?}");
    }

    let deep = Document::parse_recover("a = [[[[1]]]]\n");
    let a = deep.body().attributes_named("a").next().unwrap();
    assert!(Value::from_raw(&a.value().unwrap()).is_ok());
    let shallow = ParseOptions::default().with_max_depth(2);
    let deep = Document::parse_recover_with("a = [[[[1]]]]\n", &shallow);
    let a = deep.body().attributes_named("a").next().unwrap();
    let err = Value::from_raw(&a.value().unwrap()).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::DepthLimit { max_depth: 2 });
}

#[test]
fn seg_converts_and_displays() {
    let s = String::from("k");
    assert_eq!(Seg::from(&s), K("k"));
    assert_eq!(Seg::from(3), I(3));
    assert_eq!(I(3).to_string(), "[3]");
}

fn sources(dir: &str) -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut stack = vec![root.join(dir)];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            for e in std::fs::read_dir(&p).unwrap() {
                stack.push(e.unwrap().path());
            }
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push((
                p.display().to_string(),
                std::fs::read_to_string(&p).unwrap(),
            ));
        }
    }
    out
}

fn code(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_tree_does_not_call_into_the_value_layer_and_the_value_layer_does_not_edit() {
    let mut tree_side = sources("ast");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for f in [
        "syntax.rs",
        "structure.rs",
        "expr.rs",
        "template.rs",
        "scan.rs",
        "lexer.rs",
    ] {
        let p = root.join(f);
        tree_side.push((f.into(), std::fs::read_to_string(p).unwrap()));
    }
    for (name, text) in &tree_side {
        let c = code(text);
        for banned in ["crate::value", "ValueError", "ValueErrorKind", "Value::"] {
            assert!(!c.contains(banned), "{name} mentions {banned}");
        }
    }
    for (name, text) in sources("value") {
        let c = code(&text);
        for banned in [
            "crate::edit",
            "crate::Document",
            "crate::document",
            "edit::",
        ] {
            assert!(!c.contains(banned), "{name} mentions {banned}");
        }
    }
}

#[test]
fn value_error_text_range_is_the_node_at_fault() {
    let at = |src: &str| {
        let Err(Error::Value(v)) = Value::parse(src) else {
            panic!("{src}")
        };
        let r = v.text_range().expect("hclito value errors have a range");
        assert_eq!(r.start(), v.offset, "{src}");
        src[r].to_string()
    };
    assert_eq!(at("a = 1\nb = foo(1)\n"), "foo(1)");
    assert_eq!(at("a = \"x${y}\"\n"), "${y}");
    assert_eq!(at("b \"${x}\" {}\n"), "\"${x}\"");
    assert_eq!(at("a = { (k) = 1 }\n"), "(k) = 1");
    assert_eq!(at("a = 1\na = 2\n").trim_end(), "a = 2");
}
