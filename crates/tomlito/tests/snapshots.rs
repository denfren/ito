mod common;

use tomlito::parse;

const SELECTED: &[&str] = &[
    "valid/spec-1.1.0/common-0.toml",
    "valid/table/array-implicit.toml",
    "valid/array/mixed-int-array.toml",
    "valid/inline-table/nest.toml",
    "valid/key/dotted-01.toml",
    "valid/comment/everywhere.toml",
    "valid/string/multiline.toml",
    "valid/datetime/local.toml",
    "valid/newline-crlf.toml",
];

fn snapshot_name(id: &str) -> String {
    id.trim_end_matches(".toml").replace(['/', '.'], "_")
}

#[test]
fn corpus_trees() {
    let cases = common::cases();
    let mut seen = 0;
    for id in SELECTED {
        let case = cases
            .iter()
            .find(|c| c.id == *id)
            .unwrap_or_else(|| panic!("{id} is not in the corpus"));
        let src = String::from_utf8(case.toml.clone()).unwrap();
        let tree = parse(&src).unwrap();
        assert_eq!(tree.emit(), src);
        insta::assert_snapshot!(snapshot_name(id), format!("{:#?}", tree.root()));
        seen += 1;
    }
    assert_eq!(seen, SELECTED.len());
}

#[test]
fn small_documents() {
    for (name, src) in [
        ("empty", ""),
        ("comment_only", "# hi\n"),
        ("pair", "a = 1\n"),
        ("dotted_header", "[a.\"b c\".d]\nx = [1, 2,]\n"),
        ("array_of_tables", "[[a]]\nx = 1\n[[a]]\nx = 2\n"),
        ("inline", "a = { b = 1, c.d = [true] } # t\n"),
    ] {
        let tree = parse(src).unwrap();
        insta::assert_snapshot!(format!("small_{name}"), format!("{:#?}", tree.root()));
    }
}
