use crate::ast::*;
use crate::{Document, EditError, Seg, Seg::Index, Value};
use pretty_assertions::assert_eq;
use proptest::prelude::*;

fn doc(s: &str) -> Document {
    Document::parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"))
}

#[test]
fn set_keeps_everything_around_the_value() {
    let mut d = doc("# top\na   =   1   # trailing\n\n\nb = 2\n");
    d.set(&[Seg::key("a")], "\"x\"", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "# top\na   =   \"x\"   # trailing\n\n\nb = 2\n");
}

#[test]
fn set_multi_line_value_indents_continuation_lines() {
    let mut d = doc("r {\n  a = 1\n}\n");
    d.set(
        &[Seg::key("r"), Seg::key("a")],
        "{\n  x = 1\n}",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  a = {\n    x = 1\n  }\n}\n");
}

#[test]
fn heredoc_fragments_are_not_reindented() {
    let mut d = doc("r {\n  a = 1\n}\n");
    d.set(
        &[Seg::key("r"), Seg::key("a")],
        "<<EOT\nline\nEOT",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  a = <<EOT\nline\nEOT\n}\n");
}

#[test]
fn bad_fragments_are_refused_and_leave_the_document_alone() {
    let src = "a = 1\nb = 2\n";
    let mut d = doc(src);
    for bad in [
        "",
        "1 2",
        "}",
        "1\nb = 3",
        "(",
        "\"x",
        "1 // swallows what follows",
    ] {
        let err = d
            .set(&[Seg::key("a")], bad, &crate::LayoutOptions::default())
            .unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{bad:?}: {err}");
        assert_eq!(d.text(), src);
    }
}

#[test]
fn paths_are_resolved_again_for_every_edit() {
    let mut d = doc("a = 1\nb = 2\n");
    d.set(&[Seg::key("a")], "10", &crate::LayoutOptions::default())
        .unwrap();
    d.set(&[Seg::key("b")], "20", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 10\nb = 20\n");
}

#[test]
fn rename_checks_identifier_and_collisions() {
    let mut d = doc("a = 1\nb = 2\n");
    assert_eq!(
        d.rename_key(&[Seg::key("a")], "not an ident"),
        Err(EditError::InvalidInput(crate::InvalidInput::name(
            "not an ident",
            "a name here must be an identifier"
        )))
    );
    assert_eq!(
        d.rename_key(&[Seg::key("a")], "b"),
        Err(EditError::KeyExists(crate::KeyExists::new(vec![], "b")))
    );
    d.rename_key(&[Seg::key("a")], "alpha").unwrap();
    assert_eq!(d.text(), "alpha = 1\nb = 2\n");
}

#[test]
fn set_replaces_or_appends() {
    let mut d = doc("a = 1\n");
    d.set(&[Seg::key("a")], "2", &crate::LayoutOptions::default())
        .unwrap();
    d.set(&[Seg::key("b")], "[1, 2]", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 2\nb = [1, 2]\n");
}

#[test]
fn append_to_file_without_trailing_newline() {
    let mut d = doc("a = 1");
    d.set(&[Seg::key("b")], "2", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 1\nb = 2");
}

#[test]
fn append_to_empty_and_comment_only_files() {
    let mut d = doc("");
    d.set(&[Seg::key("a")], "1", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 1\n");
    let mut d = doc("# header\n");
    d.set(&[Seg::key("a")], "1", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "# header\na = 1\n");
}

#[test]
fn duplicate_attribute_is_ambiguous_not_guessed() {
    let mut d = doc("a = 1\na = 2\n");
    let Err(EditError::AmbiguousKey(e)) =
        d.set(&[Seg::key("a")], "3", &crate::LayoutOptions::default())
    else {
        panic!()
    };
    assert_eq!(e.key, crate::KeyBuf::from("a"));
    assert_eq!((e.first.index, e.second.index), (Some(0), Some(1)));

    d.set(
        &[Seg::key("a"), Index(1)],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "a = 1\na = 3\n");
    d.set(&[Index(0)], "0", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 0\na = 3\n");
}

#[test]
fn insert_into_block_uses_sibling_indentation() {
    let mut d = doc("r \"x\" {\n    a = 1\n    b = 2\n}\n");
    let p = [Seg::key("r"), Seg::key("x")];
    d.insert_item(&p, "c = 3", Some(1), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "r \"x\" {\n    a = 1\n    c = 3\n    b = 2\n}\n");
    d.insert_item(&p, "d = 4", Some(3), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(
        d.text(),
        "r \"x\" {\n    a = 1\n    c = 3\n    b = 2\n    d = 4\n}\n"
    );
}

#[test]
fn insert_into_empty_blocks() {
    let mut d = doc("r {\n}\n");
    d.insert_item(
        &[Seg::key("r")],
        "a = 1",
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  a = 1\n}\n");

    let mut d = doc("outer {\n  r {}\n}\n");
    d.insert_item(
        &[Seg::key("outer"), Seg::key("r")],
        "a = 1",
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "outer {\n  r {\n    a = 1\n  }\n}\n");
}

#[test]
fn insert_into_one_line_block_expands_it() {
    let mut d = doc("r { a = 1 }\n");
    d.insert_item(
        &[Seg::key("r")],
        "b = 2",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  a = 1\n  b = 2\n}\n");
    let mut d = doc("r { a = 1 }\n");
    d.insert_item(
        &[Seg::key("r")],
        "b = 2",
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  b = 2\n  a = 1\n}\n");
}

#[test]
fn insert_multi_line_block_item() {
    let mut d = doc("a = 1\n");
    d.insert_item(
        &[],
        "r \"x\" {\n  b = 2\n}",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "a = 1\nr \"x\" {\n  b = 2\n}\n");
    let mut d = doc("o {\n  a = 1\n}\n");
    d.insert_item(
        &[Seg::key("o")],
        "r {\n  b = 2\n}",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "o {\n  a = 1\n  r {\n    b = 2\n  }\n}\n");
}

#[test]
fn insert_goes_above_attached_comments_of_the_next_item() {
    let mut d = doc("a = 1\n\n# about b\n# more\nb = 2\n");
    d.insert_item(&[], "x = 0", Some(1), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 1\n\nx = 0\n# about b\n# more\nb = 2\n");
}

#[test]
fn insert_rejects_zero_or_many_items_and_bad_index() {
    let mut d = doc("a = 1\n");
    for bad in [
        "",
        "# only a comment",
        "x = 1\ny = 2",
        "x = ",
        "}",
        "x = 1 }",
    ] {
        assert!(
            matches!(
                d.insert_item(&[], bad, Some(0), &crate::LayoutOptions::default()),
                Err(EditError::InvalidInput(_))
            ),
            "{bad:?}"
        );
    }
    assert_eq!(
        d.insert_item(&[], "b = 1", Some(5), &crate::LayoutOptions::default()),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![],
            5,
            1
        )))
    );
    assert_eq!(d.text(), "a = 1\n");
}

#[test]
fn remove_takes_attached_comments_and_trailing_comment() {
    let src = "a = 1\n\n# about b\nb = 2 # why\n\nc = 3\n";
    let mut d = doc(src);
    d.remove(&[Seg::key("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\n\nc = 3\n");

    let mut d = doc(src);
    d.remove_with(
        &[Seg::key("b")],
        &crate::RemoveOptions {
            comment: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(d.text(), "a = 1\n\n# about b\n\nc = 3\n");
}

#[test]
fn remove_block_and_last_item_without_newline() {
    let mut d = doc("a = 1\nr \"x\" {\n  b = 2\n}\nc = 3");
    d.remove(&[Seg::key("r"), Seg::key("x")]).unwrap();
    assert_eq!(d.text(), "a = 1\nc = 3");
    d.remove(&[Index(1)]).unwrap();
    assert_eq!(d.text(), "a = 1\n");
}

#[test]
fn remove_from_one_line_block() {
    let mut d = doc("r { a = 1 }\n");
    d.remove(&[Seg::key("r"), Seg::key("a")]).unwrap();
    assert_eq!(d.text(), "r { }\n");
}

#[test]
fn comment_that_is_not_attached_stays_after_blank_line() {
    let mut d = doc("# section\n\na = 1\n");
    d.remove(&[Index(0)]).unwrap();

    assert_eq!(d.text(), "# section\n");
}

#[test]
fn crlf_documents_stay_crlf() {
    let mut d = doc("a = 1\r\nr {\r\n  b = 2\r\n}\r\n");
    d.insert_item(
        &[],
        "x {\n  y = 1\n}",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.insert_item(
        &[Seg::key("r")],
        "c = 3",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "a = 1\r\nx {\r\n  y = 1\r\n}\r\nr {\r\n  b = 2\r\n  c = 3\r\n}\r\n"
    );
}

const A: [Seg<'static>; 1] = [Seg::key("a")];

#[test]
fn tuple_single_line() {
    let mut d = doc("a = [1, 2, 3]\n");
    d.insert_element(&A, "4", None, &crate::LayoutOptions::default())
        .unwrap();
    d.insert_element(&A, "0", Some(0), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = [0, 1, 2, 3, 4]\n");
    d.remove(&[Seg::key("a"), Index(0)]).unwrap();
    d.remove(&[Seg::key("a"), Index(3)]).unwrap();
    d.remove(&[Seg::key("a"), Index(1)]).unwrap();
    assert_eq!(d.text(), "a = [1, 3]\n");
}

#[test]
fn tuple_empty_and_single_element() {
    let mut d = doc("a = []\n");
    d.insert_element(&A, "1", Some(0), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = [1]\n");
    d.remove(&[Seg::key("a"), Index(0)]).unwrap();
    assert_eq!(d.text(), "a = []\n");
}

#[test]
fn tuple_multi_line_with_trailing_commas() {
    let mut d = doc("a = [\n  1,\n  2, # two\n]\n");
    d.insert_element(&A, "3", Some(2), &crate::LayoutOptions::default())
        .unwrap();
    d.insert_element(&A, "0", Some(0), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = [\n  0,\n  1,\n  2, # two\n  3,\n]\n");
    d.remove(&[Seg::key("a"), Index(2)]).unwrap();
    assert_eq!(d.text(), "a = [\n  0,\n  1,\n  3,\n]\n");
}

#[test]
fn tuple_multi_line_without_trailing_comma() {
    let mut d = doc("a = [\n  1,\n  2 # two\n]\n");
    d.insert_element(&A, "3", Some(2), &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = [\n  1,\n  2, # two\n  3\n]\n");
}

#[test]
fn tuple_multi_line_empty() {
    let mut d = doc("r {\n  a = [\n  ]\n}\n");
    d.insert_element(
        &[Seg::key("r"), Seg::key("a")],
        "1",
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "r {\n  a = [\n    1,\n  ]\n}\n");
}

#[test]
fn tuple_out_of_range() {
    let mut d = doc("a = [1]\n");
    assert_eq!(
        d.insert_element(&A, "1", Some(2), &crate::LayoutOptions::default()),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![crate::SegBuf::from("a")],
            2,
            1
        )))
    );
    assert_eq!(
        d.remove(&[Seg::key("a"), Index(1)]),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange::new(
            vec![crate::SegBuf::from("a")],
            1,
            1
        )))
    );
}

#[test]
fn object_set_insert_remove_multi_line() {
    let mut d = doc("a = {\n  x = 1\n  y = 2\n}\n");
    d.set(
        &[Seg::key("a"), Seg::key("y")],
        "20",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.set(
        &[Seg::key("a"), Seg::key("z")],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.insert_member(
        &A,
        "with space",
        "4",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "a = {\n  x = 1\n  y = 20\n  z = 3\n  \"with space\" = 4\n}\n"
    );
    d.remove(&[Seg::key("a"), Seg::key("x")]).unwrap();
    assert_eq!(
        d.text(),
        "a = {\n  y = 20\n  z = 3\n  \"with space\" = 4\n}\n"
    );
    assert_eq!(
        d.remove(&[Seg::key("a"), Seg::key("nope")]),
        Err(EditError::NotFound(crate::NotFound::new(vec![
            crate::SegBuf::from("a"),
            crate::SegBuf::from("nope")
        ])))
    );
}

#[test]
fn object_single_line() {
    let mut d = doc("a = { x = 1, y = 2 }\n");
    d.set(
        &[Seg::key("a"), Seg::key("z")],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    d.remove(&[Seg::key("a"), Seg::key("x")]).unwrap();
    assert_eq!(d.text(), "a = { y = 2, z = 3 }\n");
}

#[test]
fn object_empty() {
    let mut d = doc("a = {}\n");
    d.set(
        &[Seg::key("a"), Seg::key("x")],
        "1",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "a = {x = 1}\n");
}

#[test]
fn object_with_commas_between_lines_keeps_commas() {
    let mut d = doc("a = {\n  x = 1,\n  y = 2,\n}\n");
    d.set(
        &[Seg::key("a"), Seg::key("z")],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "a = {\n  x = 1,\n  y = 2,\n  z = 3,\n}\n");
    let mut d = doc("a = {\n  x = 1,\n  y = 2\n}\n");
    d.set(
        &[Seg::key("a"), Seg::key("z")],
        "3",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(d.text(), "a = {\n  x = 1,\n  y = 2,\n  z = 3\n}\n");
}

#[test]
fn new_object_entries_follow_the_existing_style() {
    let mut d = doc("a = {\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}\n");
    d.set(
        &[Seg::key("a"), Seg::key("c")],
        "\"x\"",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        d.text(),
        "a = {\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": \"x\"\n}\n"
    );
    d.insert_element(
        &[Seg::key("a"), Seg::key("b")],
        "3",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert!(d.text().contains("    2,\n    3\n  ],"), "{}", d.text());
}

#[test]
fn duplicate_object_keys_are_ambiguous() {
    let mut d = doc("a = { x = 1, x = 2 }\n");
    let Err(EditError::AmbiguousKey(e)) = d.set(
        &[Seg::key("a"), Seg::key("x")],
        "3",
        &crate::LayoutOptions::default(),
    ) else {
        panic!()
    };
    assert_eq!(e.key, crate::KeyBuf::from("x"));
    assert_eq!((e.first.index, e.second.index), (Some(0), Some(1)));
    d.remove(&[Seg::key("a"), Index(0)]).unwrap();
    assert_eq!(d.text(), "a = { x = 2 }\n");
}

#[derive(Debug, Clone)]
enum Op {
    Insert(usize, i64),
    Remove(usize),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            (0usize..8, any::<i32>()).prop_map(|(i, v)| Op::Insert(i, v as i64)),
            (0usize..8).prop_map(Op::Remove)
        ],
        0..12,
    )
}

fn layouts() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "compact",
        "spaced",
        "pretty",
        "pretty_nocomma",
        "commented",
    ])
}

fn render_tuple(items: &[i64], layout: &str) -> String {
    let n = |i: usize| items[i].to_string();
    let join = |sep: &str| (0..items.len()).map(n).collect::<Vec<_>>().join(sep);
    match layout {
        "compact" => format!("a = [{}]\n", join(",")),
        "spaced" => format!("a = [{}]\n", join(", ")),
        "pretty" => format!(
            "a = [\n{}]\n",
            (0..items.len())
                .map(|i| format!("  {},\n", n(i)))
                .collect::<String>()
        ),
        "pretty_nocomma" => {
            let body = (0..items.len())
                .map(n)
                .map(|s| format!("  {s}"))
                .collect::<Vec<_>>()
                .join(",\n");
            format!(
                "a = [\n{}{}]\n",
                body,
                if items.is_empty() { "" } else { "\n" }
            )
        }
        _ => format!(
            "a = [\n{}]\n",
            (0..items.len())
                .map(|i| format!("  # item {i}\n  {}, // c{i}\n", n(i)))
                .collect::<String>()
        ),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(800))]

    #[test]
    fn tuple_edits_match_a_vec_model(start in prop::collection::vec(any::<i32>(), 0..5), layout in layouts(), ops in ops()) {
        let mut model: Vec<i64> = start.iter().map(|&i| i as i64).collect();
        let mut d = doc(&render_tuple(&model, layout));
        for op in ops {
            match op {
                Op::Insert(i, v) => {
                    let r = d.insert_element(&A, &v.to_string(), Some(i), &crate::LayoutOptions::default());
                    if i <= model.len() { prop_assert!(r.is_ok(), "{:?}\n{}", r, d.text()); model.insert(i, v) } else { prop_assert!(r.is_err()) }
                }
                Op::Remove(i) => {
                    let r = d.remove(&[Seg::key("a"), Index(i)]);
                    if i < model.len() { prop_assert!(r.is_ok(), "{:?}\n{}", r, d.text()); model.remove(i); } else { prop_assert!(r.is_err()) }
                }
            }
            let got = d.value().unwrap();
            let Value::Object(e) = got else { panic!() };
            let want = Value::Array(model.iter().map(|&i| Value::Number(crate::Number::from_i64(i))).collect());
            prop_assert_eq!(&e[0].1, &want, "{}", d.text());
        }
    }

    #[test]
    fn object_edits_match_a_map_model(
        start in prop::collection::btree_map("[a-z]{1,3}", any::<i32>(), 0..4),
        style in prop::sample::select(vec![0, 1, 2, 3]),
        edits in prop::collection::vec(("[a-z]{1,3}", prop::option::of(any::<i32>())), 0..10),
    ) {
        let mut model = start.clone();
        let render = |m: &std::collections::BTreeMap<String, i32>| -> String {
            let kv: Vec<String> = m.iter().map(|(k, v)| match style { 3 => format!("\"{k}\": {v}"), _ => format!("{k} = {v}") }).collect();
            match style {
                0 => format!("a = {{{}}}\n", kv.join(", ")),
                1 => format!("a = {{\n{}}}\n", kv.iter().map(|s| format!("  {s}\n")).collect::<String>()),
                2 => format!("a = {{\n{}}}\n", kv.iter().map(|s| format!("  {s},\n")).collect::<String>()),
                _ => format!("a = {{\n{}}}\n", kv.iter().map(|s| format!("  {s},\n")).collect::<String>()),
            }
        };
        let mut d = doc(&render(&model));
        for (k, v) in edits {
            match v {
                Some(v) => { d.set(&[Seg::key("a"), Seg::key(&k)], &v.to_string(), &crate::LayoutOptions::default()).unwrap(); model.insert(k, v); }
                None => {
                    let r = d.remove(&[Seg::key("a"), Seg::key(&k)]);
                    prop_assert_eq!(r.is_ok(), model.remove(&k).is_some(), "{}", d.text());
                }
            }
            let Value::Object(e) = d.value().unwrap() else { panic!() };
            let Value::Object(got) = &e[0].1 else { panic!() };
            let mut got: Vec<(String, i64)> = got.iter().map(|(k, v)| match v { Value::Number(n) => (k.clone(), n.as_i64().unwrap()), _ => panic!() }).collect();
            got.sort();
            let want: Vec<(String, i64)> = model.iter().map(|(k, v)| (k.clone(), *v as i64)).collect();
            prop_assert_eq!(got, want, "{}", d.text());
        }
    }
}

fn all_items(d: &Document) -> Vec<(Vec<usize>, Item)> {
    fn walk(body: &Body, prefix: &[usize], out: &mut Vec<(Vec<usize>, Item)>) {
        for (i, item) in body.items().enumerate() {
            let mut p = prefix.to_vec();
            p.push(i);
            out.push((p.clone(), item.clone()));
            if let Item::Block(b) = &item
                && let Some(inner) = b.body()
            {
                walk(&inner, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&d.body(), &[], &mut out);
    out
}

fn segs(p: &[usize]) -> Vec<Seg<'static>> {
    p.iter().map(|&i| Index(i)).collect()
}

fn squash_exprs(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        J::String(s) if s.starts_with("${") => {
            J::String(s.split_whitespace().collect::<Vec<_>>().join(" "))
        }
        J::Array(a) => J::Array(a.iter().map(squash_exprs).collect()),
        J::Object(o) => J::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), squash_exprs(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[test]
fn removing_and_reinserting_every_item_stays_valid() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hcl/terraform.tf"
    ))
    .unwrap();
    let base = doc(&src);
    let count = all_items(&base).len();
    assert!(count > 25);
    for i in 0..count {
        let mut d = doc(&src);
        let items = all_items(&d);
        let (path, item) = items[i].clone();
        let item_text = item.syntax().text().to_string();
        let nested = item
            .syntax()
            .descendants()
            .skip(1)
            .filter(|n| {
                matches!(
                    n.kind(),
                    crate::SyntaxKind::ATTRIBUTE | crate::SyntaxKind::BLOCK
                )
            })
            .count();
        let (idx, parent) = path.split_last().unwrap();
        let one_line = match d.get(&segs(parent)).unwrap() {
            Some(Node::Block(b)) => b.body().unwrap().is_one_line(),
            _ => false,
        };

        d.remove(&segs(&path))
            .unwrap_or_else(|e| panic!("remove #{i}: {e}\n{item_text}"));
        assert!(
            hcl::parse(d.text()).is_ok(),
            "oracle rejects after removing #{i}:\n{}",
            d.text()
        );
        assert_eq!(all_items(&d).len(), count - 1 - nested);

        d.insert_item(
            &segs(parent),
            &item_text,
            Some(*idx),
            &crate::LayoutOptions::default(),
        )
        .unwrap_or_else(|e| panic!("reinsert #{i}: {e}\n{item_text}"));
        assert!(
            hcl::parse(d.text()).is_ok(),
            "oracle rejects after reinserting #{i}:\n{}",
            d.text()
        );
        assert_eq!(all_items(&d).len(), count);
        if !one_line {
            assert_eq!(
                hcl::from_str::<serde_json::Value>(d.text())
                    .ok()
                    .map(|v| squash_exprs(&v)),
                hcl::from_str::<serde_json::Value>(&src)
                    .ok()
                    .map(|v| squash_exprs(&v)),
                "#{i}"
            );
        }
    }
}

#[test]
fn object_remove_last_of_several_with_the_bracket_on_its_line() {
    let mut d = doc("a = {\n  x = 1 # c\n  y = 2 }\n");
    d.remove(&[Seg::key("a"), Seg::key("y")]).unwrap();
    assert_eq!(d.text(), "a = {\n  x = 1 # c\n}\n");
    let mut d = doc("a = {\n  x = 1\n  y = 2\n  z = 3 }\n");
    d.remove(&[Seg::key("a"), Seg::key("z")]).unwrap();
    assert_eq!(d.text(), "a = {\n  x = 1\n  y = 2\n}\n");
}
