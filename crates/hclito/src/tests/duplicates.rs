use crate::ast::{self, duplicates};
use crate::edit::SortOrder;
use crate::path::SegBuf;
use crate::{DecodeOptions, Document, DuplicateKeys, EditError, Seg, Value};

#[allow(non_snake_case)]
fn K(s: &str) -> crate::Seg<'_> {
    crate::Seg::key(s)
}

fn key(s: &str) -> SegBuf {
    SegBuf::Key(s.into())
}

const DUP: &str = "a = 1\nb = 0\na = 2\n";

#[test]
fn parse_is_lenient_and_round_trips() {
    let doc = Document::parse(DUP).expect("a repeated attribute is not a parse error");
    assert!(doc.diagnostics().is_empty());
    assert_eq!(doc.tree().emit(), DUP);
    assert_eq!(doc.text(), DUP);
}

#[test]
fn value_get_errors_pairs_and_nth_read_by_position() {
    let doc = Document::parse(DUP).unwrap();
    let v = doc
        .value_with(&DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Keep))
        .unwrap();
    assert!(v.get("a").is_err());
    assert!(v.get_path(&[K("a")]).is_err());
    assert_eq!(v.get("b").unwrap().unwrap(), &v.pairs()[1].1);
    assert_eq!(v.get_all("a").count(), 2);
    assert_eq!(v.pairs().len(), 3);
    let (k, x) = v.nth(2).unwrap();
    assert_eq!(k, "a");
    assert_eq!(x, &v.pairs()[2].1);
    assert_eq!(v.nth(0).unwrap().0, "a");
    assert!(v.nth(3).is_none());
    assert!(Value::Bool(true).nth(0).is_none());
    assert_eq!(v.get_index(2), Some(&v.pairs()[2].1));

    assert!(doc.value().is_err());
}

#[test]
fn ast_get_and_every_edit_refuse_a_repeated_name() {
    let doc = Document::parse(DUP).unwrap();
    assert!(matches!(
        ast::get(doc.tree(), &[K("a")]),
        Err(ast::KeyError::Ambiguous { .. })
    ));
    assert!(ast::get(doc.tree(), &[Seg::Index(2)]).unwrap().is_some());

    let amb = |r: Result<(), EditError>, what: &str| {
        assert!(
            matches!(r, Err(EditError::AmbiguousKey(_))),
            "{what}: {r:?}"
        );
    };
    let edit = |f: &dyn Fn(&mut Document) -> Result<(), EditError>, what: &str| {
        let mut d = Document::parse(DUP).unwrap();
        amb(f(&mut d), what);
        assert_eq!(d.text(), DUP, "{what} must leave the text alone");
    };
    let v = Value::Bool(true);
    edit(
        &|d| d.set(&[K("a")], "9", &crate::LayoutOptions::default()),
        "set",
    );
    edit(
        &|d| d.set(&[K("a")], &v, &crate::LayoutOptions::default()),
        "set_value",
    );
    edit(&|d| d.remove(&[K("a")]), "remove");
    edit(
        &|d| {
            d.remove_with(
                &[K("a")],
                &crate::RemoveOptions {
                    comment: false,
                    ..Default::default()
                },
            )
        },
        "remove_with_comment_false",
    );
    edit(&|d| d.rename_key(&[K("a")], "z"), "rename_key");
    edit(
        &|d| d.move_member(&[K("a")], 0, &crate::LayoutOptions::default()),
        "move_member",
    );
    edit(&|d| d.set_leading_comment(&[K("a")], "c"), "leading");
    edit(&|d| d.remove_leading_comment(&[K("a")]), "clear leading");
    edit(&|d| d.set_trailing_comment(&[K("a")], "c"), "trailing");
    edit(&|d| d.remove_trailing_comment(&[K("a")]), "clear trailing");
    edit(&|d| d.set_key_comment(&[K("a")], "c"), "key comment");
    edit(&|d| d.remove_key_comment(&[K("a")]), "clear key comment");

    let mut d = Document::parse(DUP).unwrap();
    d.sort_members(&[], SortOrder::Ascending, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 1\na = 2\nb = 0\n");

    let mut d = Document::parse(DUP).unwrap();
    d.set(&[Seg::Index(2)], "9", &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "a = 1\nb = 0\na = 9\n");
}

#[test]
fn duplicates_in_root_and_nested_blocks() {
    let src = "\
a = 1
b = 2
a = 3
resource \"t\" \"n\" {
  x = 1
  y = 1
  x = 2
  x = 3
  inner { z = 1 }
  inner {
    q = 1
    q = 2
  }
}
";
    let doc = Document::parse(src).unwrap();
    let d = duplicates(doc.tree());
    assert_eq!(d.len(), 3, "{d:#?}");

    assert_eq!(d[0].path, [key("a")]);
    assert_eq!(d[0].ranges.len(), 2);
    for r in &d[0].ranges {
        assert_eq!(&src[usize::from(r.start())..usize::from(r.end())], "a");
    }
    assert!(d[0].ranges[0].start() < d[0].ranges[1].start());

    assert_eq!(d[1].path, [key("resource"), key("t"), key("n"), key("x")]);
    assert_eq!(d[1].ranges.len(), 3);
    let lines: Vec<_> = d[1]
        .ranges
        .iter()
        .map(|r| src[..usize::from(r.start())].matches('\n').count())
        .collect();
    assert_eq!(lines, [4, 6, 7]);

    assert_eq!(
        d[2].path,
        [
            key("resource"),
            key("t"),
            key("n"),
            key("inner"),
            SegBuf::Index(1),
            key("q")
        ]
    );

    let borrowed = crate::path::segs(&d[2].path);
    assert!(matches!(
        ast::get(doc.tree(), &borrowed),
        Err(ast::KeyError::Ambiguous { .. })
    ));
    let (_, parent) = borrowed.split_last().unwrap();
    assert!(ast::get(doc.tree(), parent).unwrap().is_some());
}

#[test]
fn repeated_blocks_and_clashes_are_not_reported() {
    let src = "\
b { x = 1 }
b { x = 2 }
l \"a\" { v = 1 }
l \"a\" { v = 1 }
l \"b\" { v = 1 }
c = 1
c { }
d = { k = 1, k = 2 }
e = [ { f = 1 }, { f = 1 } ]
";
    let doc = Document::parse(src).unwrap();
    assert!(duplicates(doc.tree()).is_empty());
    assert!(duplicates(Document::parse("").unwrap().tree()).is_empty());
    assert_eq!(doc.tree().emit(), src);
}

#[test]
fn duplicates_on_a_broken_document_and_linear_input() {
    let doc = Document::parse_recover("a = 1\na = (\nb { a = 1\n");
    let _ = duplicates(doc.tree());
    let mut big = String::new();
    for _ in 0..20000 {
        big.push_str("a = 1\n");
    }
    let d = duplicates(Document::parse(&big).unwrap().tree());
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].ranges.len(), 20000);
}

#[test]
fn get_with_picks_the_first_or_last_entry_of_a_repeated_key() {
    use crate::ast::{self, Node, Pick};
    use crate::{Seg, parse_recover};

    let (tree, _) = parse_recover("a = 1\na = 2\na = 3\nb = { x = 1, x = 2 }\n");
    let text = |p: &[Seg<'_>], pick| match ast::get_with(&tree, p, pick).unwrap() {
        Some(Node::Attribute(a)) => a.value().unwrap().text().to_string(),
        Some(Node::ObjectItem(i)) => i.value().unwrap().syntax().text().to_string(),
        other => panic!("{other:?}"),
    };
    let a = [Seg::key("a")];
    assert_eq!(text(&a, Pick::First), "1");
    assert_eq!(text(&a, Pick::Last), "3");
    let bx = [Seg::key("b"), Seg::key("x")];
    assert_eq!(text(&bx, Pick::First), "1");
    assert_eq!(text(&bx, Pick::Last), "2");

    assert!(ast::get_with(&tree, &a, Pick::Error).is_err());
    assert_eq!(text(&[Seg::Index(1)], Pick::Last), "2");
    assert!(
        ast::get_with(&tree, &[Seg::key("zz")], Pick::Last)
            .unwrap()
            .is_none()
    );
}
