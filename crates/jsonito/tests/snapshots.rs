mod common;

use jsonito::debug::dump;
use jsonito::{CommentSlot, ParseOptions, Seg, edit, parse, parse_recover, parse_with};

#[test]
fn tree_scalar_and_empty() {
    insta::assert_snapshot!(dump(&parse("  null // end\n").unwrap()));
    insta::assert_snapshot!(dump(&parse("[]").unwrap()));
    insta::assert_snapshot!(dump(&parse("{}").unwrap()));
}

#[test]
fn tree_commented_object() {
    let src = "{\n  // lead\n  \"a\": 1, // trail\n  \"b\": [true, /* c */ null],\n  \"c\":\n    // key\n    \"x\"\n}\n";
    insta::assert_snapshot!(dump(&parse(src).unwrap()));
}

#[test]
fn tree_multiple_documents() {
    let opts = ParseOptions::default().with_multiple_documents(true);
    insta::assert_snapshot!(dump(
        &parse_with("1\n// two\n{\"a\":2}\n[3]", &opts).unwrap()
    ));
}

#[test]
fn tree_recovered() {
    let (tree, errors) = parse_recover("{\"a\": 1,, \"b\" 2, \"c\": [1 2}");
    insta::assert_snapshot!(format!("{}\n{errors:#?}", dump(&tree)));
}

#[test]
fn edited_documents() {
    let mut t = parse("{\n  \"a\": 1,\n  \"b\": [1, 2]\n}\n").unwrap();
    edit::insert_member(&mut t, &[], "c", "{\"x\": null}", None, &Default::default()).unwrap();
    edit::insert_element(&mut t, &[Seg::key("b")], "3", None, &Default::default()).unwrap();
    common::set_comment(&mut t, &[Seg::key("a")], CommentSlot::Leading, "first").unwrap();
    edit::rename_key(&mut t, &[Seg::key("b")], "list").unwrap();
    edit::sort_members(&mut t, &[], jsonito::edit::SortOrder::Ascending).unwrap();
    insta::assert_snapshot!(t.emit());
}
