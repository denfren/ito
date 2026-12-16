#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn fixtures() -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "json") {
                out.push(path);
            }
        }
    }
    let root = fixtures_dir();
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    let mut all: Vec<(String, Vec<u8>)> = paths
        .into_iter()
        .map(|p| {
            let id = p
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (id, fs::read(&p).unwrap())
        })
        .collect();
    all.sort();
    all
}

#[allow(unused_imports)]
pub use ito_testkit::with_big_stack;

pub fn check_expected(file: &str, header: &str, actual: BTreeSet<String>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(file);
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
