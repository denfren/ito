use super::yaml_common::{cases, eval, raises};

const STREAM: &str = "a: 1\n---\nb: 2\n---\nc: 3\n";

#[test]
fn paths_stay_in_the_first_document_and_other_documents_are_views() {
    let got = eval(
        STREAM,
        r#"local c = yaml.edit(subject)
           return table.concat({
             tostring(c:parse({"a"})), tostring((pcall(c.get, c, {"b"}))),
             tostring(c:document(2):parse({"b"})), tostring(c:document(3):parse({"c"})),
             tostring(#c:documents()), tostring((pcall(c.document, c, 4))),
             tostring(c:document(3):at({"c"}):document_number()),
           }, ",")"#,
    );

    assert_eq!(got, "1,false,2,3,3,false,3");
    cases(&[
        (
            STREAM,
            r#"c:document(2):set({"b"}, 20)"#,
            "a: 1\n---\nb: 20\n---\nc: 3\n",
        ),
        (
            STREAM,
            r#"c:document(3):insert({}, "d", 4)"#,
            "a: 1\n---\nb: 2\n---\nc: 3\nd: 4\n",
        ),
        (
            STREAM,
            r#"c:document(2):remove({"b"})"#,
            "a: 1\n--- {}\n---\nc: 3\n",
        ),
    ]);
}

#[test]
fn documents_are_inserted_pushed_removed_moved_and_reordered() {
    cases(&[
        ("a: 1\n", r#"c:push_document({b = 2})"#, "a: 1\n---\nb: 2\n"),
        (
            "a: 1\n---\nc: 3\n",
            r#"c:insert_document(2, {b = 2})"#,
            "a: 1\n---\nb: 2\n---\nc: 3\n",
        ),
        (
            "a: 1\n---\nc: 3\n",
            r#"c:insert_document(1, {z = 0})"#,
            "---\nz: 0\n---\na: 1\n---\nc: 3\n",
        ),
        (STREAM, r#"c:remove_document(2)"#, "a: 1\n---\nc: 3\n"),
        (
            STREAM,
            r#"c:move_document(1, 3)"#,
            "---\nb: 2\n---\nc: 3\n---\na: 1\n",
        ),
        (
            STREAM,
            r#"c:reorder_documents({3, 1, 2})"#,
            "---\nc: 3\n---\na: 1\n---\nb: 2\n",
        ),
    ]);
    let e = raises(STREAM, r#"yaml.edit(subject):remove_document(4)"#);
    assert!(e.contains("yaml.edit:"), "{e}");
    let e = raises(STREAM, r#"yaml.edit(subject):move_document(0, 1)"#);
    assert!(e.contains("the index must be an integer >= 1"), "{e}");

    let got = eval(
        STREAM,
        r#"local c = yaml.edit(subject)
           c:push_document({d = {1, 2}})
           local docs = yaml.parse(c:to_string(), {documents = true})
           return #docs .. docs[4].d[2]"#,
    );
    assert_eq!(got, "42");
}

#[test]
fn reorder_members_by_current_position() {
    cases(&[
        (
            "a: 1\nb: 2\nc: 3\n",
            r#"c:reorder({}, {3, 1, 2})"#,
            "c: 3\na: 1\nb: 2\n",
        ),
        (
            "# about b\na: 1\nb: 2\n",
            r#"c:reorder({}, {2, 1})"#,
            "b: 2\n# about b\na: 1\n",
        ),
        (
            "- x\n- y\n- z\n",
            r#"c:reorder({}, {2, 3, 1})"#,
            "- y\n- z\n- x\n",
        ),
        (
            "k:\n  a: 1\n  b: 2\n",
            r#"c:reorder({"k"}, {2, 1})"#,
            "k:\n  b: 2\n  a: 1\n",
        ),
    ]);
    let e = raises("a: 1\nb: 2\n", r#"yaml.edit(subject):reorder({}, {1})"#);
    assert!(e.contains("yaml.edit:"), "{e}");
    let e = raises("a: 1\nb: 2\n", r#"yaml.edit(subject):reorder({}, {1, 1})"#);
    assert!(e.contains("yaml.edit:"), "{e}");
}

#[test]
fn move_to_another_collection() {
    cases(&[
        (
            "a:\n  x: 1\n  y: 2\nb:\n  z: 3\n",
            r#"c:move_to({"a", "y"}, {"b"})"#,
            "a:\n  x: 1\nb:\n  z: 3\n  y: 2\n",
        ),
        (
            "a:\n  x: 1\n  y: 2\nb:\n  z: 3\n",
            r#"c:move_to({"a", "y"}, {"b"}, 1)"#,
            "a:\n  x: 1\nb:\n  y: 2\n  z: 3\n",
        ),
        (
            "a: [1, 2]\nb: [3]\n",
            r#"c:move_to({"a", 1}, {"b"})"#,
            "a: [2]\nb: [3, 1]\n",
        ),
        (
            "a:\n  x: 1 # one\nb:\n  z: 3\n",
            r#"c:move_to({"a", "x"}, {"b"}, 1)"#,
            "a: {}\nb:\n  x: 1 # one\n  z: 3\n",
        ),
    ]);
    let e = raises(
        "a:\n  x: 1\nb: [1]\n",
        r#"yaml.edit(subject):move_to({"a", "x"}, {"b"})"#,
    );
    assert!(e.contains("yaml.edit:"), "{e}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):move_to({"a"}, {"nope"})"#);
    assert!(e.contains("nothing at"), "{e}");
}

#[test]
fn indexes_must_be_positive_integers() {
    let e = raises("a: 1\nb: 2\n", r#"yaml.edit(subject):move({"a"}, 0)"#);
    assert!(
        e.contains("the target position must be an integer >= 1"),
        "{e}"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):insert_document(0, {})"#);
    assert!(e.contains("the index must be an integer >= 1"), "{e}");
}
