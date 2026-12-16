use crate::ast::{
    AstNode, BlockMappingEntry, BlockSequenceEntry, CommentErrorKind, CommentSlot, FlowMappingEntry,
};
use crate::{
    BigNumbers, DecodeOptions, DuplicateKeys, MergeKeys, ParseErrorKind, ParseOptions, SyntaxTree,
    UnknownTags, Value, ValueErrorKind, parse, parse_recover, parse_with,
};

fn options(set: impl FnOnce(&mut DecodeOptions)) -> DecodeOptions {
    let mut options = DecodeOptions::default();
    set(&mut options);
    options
}

#[test]
fn every_value_error_kind_has_its_span() {
    use ValueErrorKind as K;
    let default = DecodeOptions::default();
    let merge_on = options(|o| o.merge_keys = MergeKeys::On);
    #[rustfmt::skip]
    let cases: Vec<(&str, DecodeOptions, K, &str, &str, &str)> = vec![
        (
            "a: 1\na: 2\n", options(|o| o.duplicate_keys = DuplicateKeys::Error),
            K::DuplicateKey, "a",
            "duplicate key \"a\" (first at byte 0)", "",
        ),
        (
            "a: 1\nb: *x\n", default.clone(),
            K::UndefinedAlias, "*x",
            "alias *x has no anchor &x before it in its document", "",
        ),
        (
            "a: &a [1, *a]\n", default.clone(),
            K::RecursiveAlias, "*a",
            "alias *a refers to the node it is in (a recursive alias)", "",
        ),
        (
            "x: &x [1]\ny: &y [*x]\nz: *y\n", options(|o| o.max_alias_depth = 1),
            K::AliasDepth, "*y",
            "alias *y nests aliases 2 levels deep, past the limit of 1",
            " (DecodeOptions::max_alias_depth)",
        ),
        (
            "a: &a [1, 2]\nb: *a\n", options(|o| o.max_expanded_nodes = 1),
            K::ExpandedNodes, "*a",
            "expanding alias *a takes the document to 3 expanded values, past the limit of 1",
            " (DecodeOptions::max_expanded_nodes)",
        ),
        (
            "a: &a {x: 1}\nb:\n  <<: *a\n", default.clone(),
            K::MergeKeyRefused, "<<",
            "merge key `<<` is not applied",
            ": MergeKeys::On merges it, MergeKeys::Literal keeps `<<` as an ordinary key",
        ),
        (
            "a: &a {x: 1}\nb:\n  <<: *a\n",
            options(|o| { o.merge_keys = MergeKeys::On; o.expand_aliases = false; }),
            K::MergeKeyUnexpanded, "<<",
            "merge key `<<` cannot be merged while aliases are not expanded",
            ": set DecodeOptions::expand_aliases, or MergeKeys::Literal to keep `<<` as a key",
        ),
        (
            "a: &a 1\nb:\n  <<: *a\n", merge_on.clone(),
            K::MergeSourceNotMapping, "*a",
            "a source of merge key `<<` is not a mapping", " (MergeKeys::On)",
        ),
        (
            "a: &a {x: 1, x: 2}\nb:\n  <<: *a\n", merge_on.clone(),
            K::MergeSourceDuplicateKey, "*a",
            "a source of merge key `<<` has the key \"x\" twice", "",
        ),
        (
            "n: 99999999999999999999\n", default.clone(),
            K::NumberOutOfRange, "99999999999999999999",
            "integer 99999999999999999999 does not fit in 64 bits",
            " (BigNumbers::Str keeps it as a string)",
        ),
        (
            "f: 1e999\n", default.clone(),
            K::NumberOutOfRange, "1e999",
            "float 1e999 is too large for a 64-bit float",
            " (BigNumbers::Str keeps it as a string)",
        ),
        (
            "k: !x 1\n", options(|o| o.unknown_tags = UnknownTags::Error),
            K::UnknownTag, "!x",
            "tag !x is not a YAML 1.2 Core schema tag",
            " (UnknownTags::Keep keeps it as Value::Tagged, UnknownTags::Ignore drops it)",
        ),
        (
            "k: !!int abc\n", default.clone(),
            K::TagMismatch, "!!int",
            "tag !!int does not fit the scalar \"abc\"",
            " (TagMismatch::Keep keeps the node as written under Value::Tagged)",
        ),
        (
            "k: !e!x 1\n", default.clone(),
            K::UndefinedTagHandle, "!e!x",
            "tag !e!x cannot be resolved: tag handle !e! is not defined by a %TAG directive", "",
        ),
        (
            "k: !<> 1\n", default.clone(),
            K::InvalidTag, "!<>",
            "tag !<> cannot be resolved: the tag has no name", "",
        ),
    ];
    for (src, options, kind, spanned, problem, hint) in cases {
        let tree = parse(src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        let err = Value::from_tree_with(&tree, &options).expect_err(src);
        assert_eq!(err.kind, kind, "{src:?}: {err}");
        let span = err
            .text_range()
            .unwrap_or_else(|| panic!("{src:?}: no span"));
        assert_eq!(&src[span], spanned, "{src:?}: {err}");
        assert_eq!(err.offset, span.start(), "{src:?}");
        assert_eq!(err.problem(), problem, "{src:?}");
        assert_eq!(err.message, format!("{problem}{hint}"), "{src:?}");
        assert_eq!(
            err.to_string(),
            format!("{problem}{hint} at byte {}", u32::from(span.start())),
            "{src:?}"
        );
    }
}

#[test]
fn the_setting_a_message_names_allows_the_input() {
    let tree = parse("n: 99999999999999999999\n").unwrap();
    let options = options(|o| o.big_numbers = BigNumbers::Str);
    let value = Value::from_tree_with(&tree, &options).unwrap();
    assert_eq!(
        value,
        Value::Object(vec![(
            Value::String("n".into()),
            Value::String("99999999999999999999".into())
        )])
    );
}

#[test]
fn value_errors_without_a_node() {
    let src = "a\n---\nb\n";
    let err = Value::from_tree(&parse(src).unwrap()).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::MultipleDocuments);
    assert_eq!(err.message, "multi-document streams are not supported");
    assert!(src[err.text_range().unwrap()].starts_with("---"), "{err}");
}

#[test]
fn invalid_scalar_from_a_recovered_tree() {
    for src in ["k: \"a\\qb\"\n", "k: \"\\uD800\"\n"] {
        let (tree, errors) = parse_recover(src);
        assert_eq!(errors.len(), 1, "{src:?}: {errors:?}");
        assert_eq!(errors[0].kind, ParseErrorKind::InvalidEscape);
        let err = Value::from_tree(&tree).unwrap_err();
        assert_eq!(err.kind, ValueErrorKind::InvalidScalar, "{src:?}");
        assert_eq!(&src[err.text_range().unwrap()], &src[3..], "{src:?}");
        assert_eq!(err.problem(), "scalar has no value token");
    }
}

#[test]
fn parse_error_kinds() {
    let err = parse("a: [1\n").unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::Syntax);

    let options = ParseOptions::default().with_max_depth(2);
    let err = parse_with("a: [[1]]\n", &options).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::DepthLimit { max_depth: 2 });
    assert_eq!(
        err.to_string(),
        "nesting deeper than 2 levels (ParseOptions::max_depth) at byte 4"
    );

    let src = "k: \"\\q\"\n".repeat(ParseOptions::MAX_ERRORS + 2);
    let (_, errors) = parse_recover(&src);
    assert_eq!(errors.len(), ParseOptions::MAX_ERRORS + 1);
    let (last, before) = errors.split_last().unwrap();
    assert_eq!(last.kind, ParseErrorKind::TooManyErrors);
    assert!(
        before
            .iter()
            .all(|e| e.kind == ParseErrorKind::InvalidEscape)
    );

    let kind = |src: &str| parse(src).unwrap_err().kind;
    assert_eq!(kind("a:\n\tb: 1\n"), ParseErrorKind::TabIndent);
    assert_eq!(kind("k: \"\\q\"\n"), ParseErrorKind::InvalidEscape);
    assert_eq!(
        kind("%YAML 2.0\n---\na\n"),
        ParseErrorKind::UnsupportedVersion
    );
    assert_eq!(kind("k: 'open\n"), ParseErrorKind::Unterminated);
    assert_eq!(kind("k: !<tag:x\n"), ParseErrorKind::Unterminated);
}

#[test]
fn comment_error_kinds() {
    use CommentErrorKind as K;
    use CommentSlot as P;
    let entry = |tree: &SyntaxTree, nth: usize| {
        tree.root()
            .descendants()
            .filter_map(BlockMappingEntry::cast)
            .nth(nth)
            .unwrap()
    };

    for src in ["k:\n  a: 1\n", "k: |\n  text\n"] {
        let mut tree = parse(src).unwrap();
        let err = entry(&tree, 0)
            .set_trailing_comment(&mut tree, "c")
            .unwrap_err();
        assert_eq!(err.slot, P::Trailing, "{src:?}");
        assert_eq!(
            err.kind,
            K::NoSlot {
                instead: Some(P::Key)
            },
            "{src:?}: {err}"
        );
        assert!(err.message.starts_with("cannot set a trailing comment: "));
        assert_eq!(err.to_string(), err.message);
        assert_eq!(tree.emit(), src);
        entry(&tree, 0).set_key_comment(&mut tree, "c").unwrap();
    }

    for src in ["k: v\n", "k:\n"] {
        let mut tree = parse(src).unwrap();
        let err = entry(&tree, 0).set_key_comment(&mut tree, "c").unwrap_err();
        assert_eq!(err.slot, P::Key, "{src:?}");
        assert_eq!(
            err.kind,
            K::NoSlot {
                instead: Some(P::Trailing)
            },
            "{src:?}: {err}"
        );
        assert_eq!(tree.emit(), src);
        entry(&tree, 0)
            .set_trailing_comment(&mut tree, "c")
            .unwrap();
    }

    let mut tree = parse("- a: 1\n  b: 2\n").unwrap();
    let err = entry(&tree, 0)
        .set_leading_comment(&mut tree, "c")
        .unwrap_err();
    assert_eq!(
        (err.slot, err.kind),
        (P::Leading, K::NoSlot { instead: None })
    );
    let item = tree
        .root()
        .descendants()
        .find_map(BlockSequenceEntry::cast)
        .unwrap();
    item.set_leading_comment(&mut tree, "c").unwrap();
    assert_eq!(tree.emit(), "# c\n- a: 1\n  b: 2\n");

    let mut tree = parse("{a: 1, b: 2}\n").unwrap();
    let flow = tree
        .root()
        .descendants()
        .find_map(FlowMappingEntry::cast)
        .unwrap();
    let err = flow.set_trailing_comment(&mut tree, "c").unwrap_err();
    assert_eq!(err.kind, K::NoSlot { instead: None });

    let mut tree = parse("k: v\n").unwrap();
    let err = entry(&tree, 0)
        .set_trailing_comment(&mut tree, "a\nb")
        .unwrap_err();
    assert_eq!((err.slot, err.kind), (P::Trailing, K::LineBreak));
    assert_eq!(
        err.message,
        "cannot set a trailing comment: the text contains a line break"
    );
    let err = entry(&tree, 0)
        .set_leading_comment(&mut tree, "a\rb")
        .unwrap_err();
    assert_eq!((err.slot, err.kind), (P::Leading, K::LineBreak));

    let mut tree = parse("k: v\nl: w\n").unwrap();
    let stale = entry(&tree, 1);
    entry(&tree, 0)
        .set_trailing_comment(&mut tree, "c")
        .unwrap();
    for err in [
        stale.set_trailing_comment(&mut tree, "d").unwrap_err(),
        stale.remove_trailing_comment(&mut tree).unwrap_err(),
        stale.set_leading_comment(&mut tree, "d").unwrap_err(),
    ] {
        assert_eq!(err.kind, K::StaleHandle, "{err}");
    }
    assert_eq!(tree.emit(), "k: v # c\nl: w\n");
    entry(&tree, 1)
        .set_trailing_comment(&mut tree, "d")
        .unwrap();

    let mut tree = parse("k: v\n").unwrap();
    let stream = crate::ast::Stream::cast(tree.root().clone()).unwrap();
    let err = stream.set_leading_comment(&mut tree, "c").unwrap_err();
    assert_eq!(
        (err.slot, err.kind),
        (P::Leading, K::NoSlot { instead: None })
    );
}

#[test]
fn error_types_implement_the_error_traits() {
    fn is_error<T: std::error::Error + Clone + PartialEq + Send + Sync + 'static>() {}
    is_error::<crate::ParseError>();
    is_error::<crate::ValueError>();
    is_error::<crate::BuildError>();
    is_error::<crate::PlainError>();
    is_error::<crate::AmbiguousKey>();
    is_error::<crate::edit::EditError>();
    is_error::<crate::ast::CommentError>();
    is_error::<crate::ast::PathError>();
    is_error::<crate::quoting::DecodeError>();
}
