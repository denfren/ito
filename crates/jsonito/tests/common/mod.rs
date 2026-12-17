#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

pub fn fixtures_dir() -> PathBuf {
    ito_testkit::tests_dir!().join("fixtures")
}

pub const EXPECTED_FIXTURES: usize = 438;

pub fn fixtures() -> Vec<(String, Vec<u8>)> {
    let out: Vec<(String, Vec<u8>)> = ito_testkit::files(&fixtures_dir())
        .into_iter()
        .filter(|(_, path)| path.extension().is_some_and(|e| e == "json"))
        .map(|(id, path)| (id, fs::read(&path).unwrap()))
        .collect();
    assert_eq!(
        out.len(),
        EXPECTED_FIXTURES,
        "vendored fixture count changed; update EXPECTED_FIXTURES only after reviewing the new set"
    );
    for (prefix, want) in [
        ("JSONTestSuite/", 318usize),
        ("nativejson-roundtrip/", 27),
        ("JSON-Schema-Test-Suite/", 93),
    ] {
        let got = out.iter().filter(|(id, _)| id.starts_with(prefix)).count();
        assert_eq!(got, want, "fixture count changed for {prefix}");
    }
    out
}

#[allow(unused_imports)]
pub use ito_testkit::with_big_stack;

pub fn check_expected(file: &str, header: &str, actual: BTreeSet<String>) {
    let path = ito_testkit::tests_dir!().join(file);
    ito_testkit::check_list("JSONITO_BLESS", &path, header, &actual);
}

use jsonito::ast;
use jsonito::{CommentSlot, EditError, Seg, SyntaxTree, edit};

pub fn comment(tree: &SyntaxTree, path: &[Seg<'_>], slot: CommentSlot) -> Option<String> {
    comment_opt(tree, path, slot)
        .ok()
        .map(Option::unwrap_or_default)
}

pub fn comment_opt(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
) -> Result<Option<String>, jsonito::PathError> {
    match slot {
        CommentSlot::Leading => ast::leading_comment(tree, path),
        CommentSlot::Key => ast::key_comment(tree, path),
        CommentSlot::Trailing => ast::trailing_comment(tree, path),
        _ => unreachable!(),
    }
}

pub fn set_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
    text: &str,
) -> Result<(), EditError> {
    match slot {
        CommentSlot::Leading => edit::set_leading_comment(tree, path, text),
        CommentSlot::Key => edit::set_key_comment(tree, path, text),
        CommentSlot::Trailing => edit::set_trailing_comment(tree, path, text),
        _ => unreachable!(),
    }
}

pub fn remove_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
) -> Result<(), EditError> {
    match slot {
        CommentSlot::Leading => edit::remove_leading_comment(tree, path),
        CommentSlot::Key => edit::remove_key_comment(tree, path),
        CommentSlot::Trailing => edit::remove_trailing_comment(tree, path),
        _ => unreachable!(),
    }
}
