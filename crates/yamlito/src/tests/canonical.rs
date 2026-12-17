use crate::canonical::{CanonicalizeOptions, CommentPolicy, canonicalize, canonicalize_with};
use crate::{Error, ParseErrorKind};

fn drop_comments(source: &str) -> String {
    canonicalize_with(
        source,
        &CanonicalizeOptions::default().with_comments(CommentPolicy::Drop),
    )
    .expect("canonicalizes")
}

fn assert_stable(source: &str) {
    let tree = crate::parse(source).expect("source parses");
    let before = crate::value::document_shapes(&tree).expect("source has a shape");
    for options in [
        CanonicalizeOptions::default(),
        CanonicalizeOptions::default().with_comments(CommentPolicy::Drop),
    ] {
        let first = canonicalize_with(source, &options).expect("canonicalizes");
        let second = canonicalize_with(&first, &options).expect("canonical output parses");
        assert_eq!(first, second, "not idempotent: {source:?}");
        let after_tree = crate::parse(&first).expect("canonical output parses");
        let after = crate::value::document_shapes(&after_tree).expect("canonical output shapes");
        assert_eq!(
            format!("{after:?}"),
            format!("{before:?}"),
            "shape changed: {source:?}"
        );
    }
}

#[test]
fn canonicalization_is_idempotent_and_preserves_shape() {
    for source in [
        "",
        "# comment only\n",
        "a: 1\n",
        "a :   1   # note\n",
        "---\n# header\na:\n    b: [1,2 ,  3]\nc: {x: 1, y:   2}\n",
        "a: |\n  line one\n  line two\n",
        "a:\n    b: |\n      x\n      y\n    c: 1\n",
        "a: &x 1\nb: *x\n",
        "a: *undefined\n",
        "a: 1\na: 2\n",
        "a: !!str 1\n",
        "a: 0x1F\n",
        "a: 99999999999999999999\n",
        "a: \"line\\nnext\"\n",
        "a: [a: 1]\n",
        "%YAML 1.2\n---\na: 1\n...\n---\nb: 2\n",
        "a: 1\r\nb: 2\r\n",
    ] {
        assert_stable(source);
    }
}

#[test]
fn canonical_output_uses_fixed_layout_and_two_space_indentation() {
    let source = "a:\n    b:   1   # note\n    # lead\n    c:\n         - x\n         - y\n";
    let expected = "a:\n  b: 1 # note\n  # lead\n  c:\n    - x\n    - 'y'\n";
    assert_eq!(canonicalize(source).unwrap(), expected);
}

#[test]
fn block_scalar_content_is_reindented_with_its_collection() {
    let source = "a:\n    b: |\n      line one\n      line two\n    c: 1\n";
    let expected = "a:\n  b: |\n    line one\n    line two\n  c: 1\n";
    assert_eq!(canonicalize(source).unwrap(), expected);
}

#[test]
fn comments_get_fixed_indentation_and_marker_spacing() {
    let source = "# top   \nouter:\n      #inner\n      key : value #trailing\n";
    let expected = "# top\nouter:\n  # inner\n  key: value # trailing\n";
    assert_eq!(canonicalize(source).unwrap(), expected);
}

#[test]
fn canonicalization_is_invariant_under_trivia_and_comment_formatting_mutations() {
    let base = "# header\na: 1 # note\nb:\n  c: [1, 2]\n";
    let expected = "# header\na: 1 # note\nb:\n  c:\n    - 1\n    - 2\n";
    let variants = [
        "  # header\na:   1   #  note  \n\n\nb:\n    c:  [ 1 ,2 ]\n",
        "# header\r\na : 1 # note\r\nb :\r\n  c: [1, 2]\r\n",
        "\n\n# header\na: 1 # note\nb:\n  c: [1,2]\n\n",
        "# header\na: 1 #\tnote\nb:\n  c:\n    - 1\n    - 2\n",
    ];
    let canonical = canonicalize(base).unwrap();
    assert_eq!(canonical, expected);
    for variant in variants {
        assert_eq!(canonicalize(variant).unwrap(), canonical, "{variant:?}");
    }
}

#[test]
fn dropping_comments_is_invariant_under_comment_and_trivia_mutations() {
    let base = "a: 1 # first\nb:\n  c: [1, 2]\n";
    let variants = [
        "a: 1\nb:\n  c: [1, 2]\n",
        "a: 1 # completely different comment\nb:\n  c: [1, 2]\n",
        "# leading\na: 1 # first\nb: # key\n  # inside\n  c: [1, 2]\n",
        "a :    1    ###x  \nb:\r\n  c: [ 1 , 2 ]\r\n",
    ];
    let expected = drop_comments(base);
    assert_eq!(expected, "a: 1\nb:\n  c:\n    - 1\n    - 2\n");
    assert!(!expected.contains('#'));
    for variant in variants {
        assert_eq!(drop_comments(variant), expected, "{variant:?}");
    }
}

#[test]
fn comment_text_is_preserved_by_default_but_dropped_on_request() {
    let source = "# header\na: 1 # trailing\n";
    assert_eq!(canonicalize(source).unwrap(), "# header\na: 1 # trailing\n");
    assert_eq!(drop_comments(source), "a: 1\n");
}

#[test]
fn parse_errors_are_returned() {
    let err = canonicalize("a: [1, 2\n").unwrap_err();
    assert!(
        matches!(&err, Error::Parse(e) if e.kind == ParseErrorKind::Syntax),
        "{err}"
    );
}

#[test]
fn shape_error_falls_back_to_tree_layout() {
    let source = "%YAML 1.2\n---\n!missing!x a\n";
    let out = canonicalize(source).unwrap();
    assert_eq!(out, source);
    assert_eq!(canonicalize(&out).unwrap(), out);
}
