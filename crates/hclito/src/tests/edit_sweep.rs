use std::path::{Path, PathBuf};

use crate::ast::{Expr, Item};
use crate::{Document, EditError, Seg, Value};

#[allow(non_snake_case)]
fn K(s: &str) -> crate::Seg<'_> {
    crate::Seg::key(s)
}

const HEREDOC: &str = "<<EOT\nhi\nEOT";

fn edited(src: &str, f: impl FnOnce(&mut Document) -> Result<(), EditError>) -> String {
    let mut d = Document::parse_recover(src);
    assert!(d.diagnostics().is_empty(), "fixture has errors: {src:?}");
    f(&mut d).unwrap_or_else(|e| panic!("{src:?}: {e}"));
    assert!(
        d.diagnostics().is_empty(),
        "edit left errors in {:?}: {:?}",
        d.text(),
        d.diagnostics()
    );
    d.text().to_string()
}

fn refused(src: &str, f: impl FnOnce(&mut Document) -> Result<(), EditError>) -> EditError {
    let mut d = Document::parse_recover(src);
    let e = f(&mut d).expect_err("expected a refusal");
    assert!(
        !matches!(e, EditError::Internal(_)),
        "{src:?}: internal error {e}"
    );
    assert_eq!(d.text(), src, "a refused edit changes nothing");
    e
}

#[test]
fn heredoc_value_where_a_line_end_follows() {
    assert_eq!(
        edited("a = 1\nb = 2\n", |d| d.set(
            &[K("a")],
            HEREDOC,
            &crate::LayoutOptions::default()
        )),
        "a = <<EOT\nhi\nEOT\nb = 2\n"
    );
}

#[test]
fn heredoc_value_with_a_trailing_comment_is_unplaceable_not_internal() {
    let e = refused("a = 1 # c\n", |d| {
        d.set(&[K("a")], HEREDOC, &crate::LayoutOptions::default())
    });
    assert!(matches!(e, EditError::Unrepresentable(_)), "{e:?}");
}

#[test]
fn heredoc_value_in_a_one_line_block_is_unplaceable() {
    let e = refused("b { a = 1 }\n", |d| {
        d.set(&[K("b"), K("a")], HEREDOC, &crate::LayoutOptions::default())
    });
    assert!(matches!(e, EditError::Unrepresentable(_)), "{e:?}");
}

#[test]
fn heredoc_element_in_a_one_line_tuple() {
    let out = edited("a = [1, 2]\n", |d| {
        d.set(
            &[K("a"), Seg::Index(0)],
            HEREDOC,
            &crate::LayoutOptions::default(),
        )
    });
    assert_eq!(out, "a = [<<EOT\nhi\nEOT\n, 2]\n");
    let out = edited("a = [1, 2]\n", |d| {
        d.insert_element(&[K("a")], HEREDOC, None, &crate::LayoutOptions::default())
    });
    assert_eq!(out, "a = [1, 2, <<EOT\nhi\nEOT\n]\n");
    let out = edited("a = [1, 2]\n", |d| {
        d.insert_element(
            &[K("a")],
            HEREDOC,
            Some(0),
            &crate::LayoutOptions::default(),
        )
    });
    assert_eq!(out, "a = [<<EOT\nhi\nEOT\n, 1, 2]\n");
}

#[test]
fn heredoc_member_in_a_one_line_object() {
    let out = edited("a = { x = 1 }\n", |d| {
        d.insert_member(
            &[K("a")],
            "y",
            HEREDOC,
            None,
            &crate::LayoutOptions::default(),
        )
    });
    assert_eq!(out, "a = { x = 1, y = <<EOT\nhi\nEOT\n }\n");
    let out = edited("a = { x = 1 }\n", |d| {
        d.insert_member(
            &[K("a")],
            "y",
            HEREDOC,
            Some(0),
            &crate::LayoutOptions::default(),
        )
    });
    assert_eq!(out, "a = { y = <<EOT\nhi\nEOT\nx = 1 }\n");
}

#[test]
fn heredoc_entry_value_drops_the_comma_a_newline_replaces() {
    let out = edited("a = {\n  x = 1,\n  y = 2\n}\n", |d| {
        d.set(&[K("a"), K("x")], HEREDOC, &crate::LayoutOptions::default())
    });
    assert_eq!(out, "a = {\n  x = <<EOT\nhi\nEOT\n  y = 2\n}\n");
}

#[test]
fn heredoc_in_a_multi_line_tuple_keeps_its_comma_on_its_own_line() {
    let out = edited("a = [\n  1,\n  2,\n]\n", |d| {
        d.insert_element(
            &[K("a")],
            HEREDOC,
            Some(1),
            &crate::LayoutOptions::default(),
        )
    });
    assert_eq!(out, "a = [\n  1,\n  <<EOT\nhi\nEOT\n  ,\n  2,\n]\n");
}

#[test]
fn heredoc_comment_edits() {
    let e = refused("a = <<EOT\nhi\nEOT\n", |d| {
        d.set_trailing_comment(&[K("a")], "c")
    });
    assert!(
        matches!(&e, EditError::Comment(c) if matches!(c.kind, crate::CommentErrorKind::NoSlot { .. })),
        "{e:?}"
    );
}

#[test]
fn an_edit_never_leaves_a_heredoc_as_the_last_bytes() {
    assert_eq!(
        edited("a = 1", |d| d.set(
            &[K("a")],
            HEREDOC,
            &crate::LayoutOptions::default()
        )),
        "a = <<EOT\nhi\nEOT\n"
    );
    assert_eq!(
        edited("a = 1", |d| d.insert_item(
            &[],
            "y = <<EOT\nhi\nEOT",
            None,
            &crate::LayoutOptions::default()
        )),
        "a = 1\ny = <<EOT\nhi\nEOT\n"
    );
    assert_eq!(
        edited("a = 1", |d| d.insert_member(
            &[],
            "y",
            HEREDOC,
            None,
            &crate::LayoutOptions::default()
        )),
        "a = 1\ny = <<EOT\nhi\nEOT\n"
    );
}

#[test]
fn remove_an_item_with_a_multi_line_trailing_comment() {
    let out = edited("a = 1 /* x\ny */\nb = 2\n", |d| d.remove(&[K("a")]));
    assert_eq!(out, "b = 2\n");
    let out = edited("a = 1\nb = 2 /* x\ny */\nc = 3\n", |d| d.remove(&[K("b")]));
    assert_eq!(out, "a = 1\nc = 3\n");
}

#[test]
fn clear_trailing_comment_on_a_multi_line_trailing_comment() {
    let src = "a = 1 /* x\ny */\nb = 2\n";
    let mut d = Document::parse_recover(src);
    d.remove_trailing_comment(&[K("a")]).unwrap();
    assert_eq!(d.text(), src);
    let e = refused(src, |d| d.set_trailing_comment(&[K("a")], "c"));
    assert!(matches!(e, EditError::Comment(_)), "{e:?}");
}

type P = Vec<usize>;

fn paths(doc: &Document) -> Vec<P> {
    let mut out = vec![];
    body_paths(&doc.body(), &mut vec![], &mut out);
    out
}

fn body_paths(body: &crate::ast::Body, at: &mut P, out: &mut Vec<P>) {
    for (i, item) in body.items().enumerate() {
        at.push(i);
        out.push(at.clone());
        match item {
            Item::Attribute(a) => {
                if let Some(raw) = a.value()
                    && let Some(e) = raw.parse().expr()
                {
                    expr_paths(&e, at, out);
                }
            }
            Item::Block(b) => {
                if let Some(inner) = b.body() {
                    body_paths(&inner, at, out);
                }
            }
        }
        at.pop();
    }
}

fn expr_paths(e: &Expr, at: &mut P, out: &mut Vec<P>) {
    match e {
        Expr::Tuple(t) => {
            for (i, x) in t.elements().enumerate() {
                at.push(i);
                out.push(at.clone());
                expr_paths(&x, at, out);
                at.pop();
            }
        }
        Expr::Object(o) => {
            for (i, it) in o.items().enumerate() {
                at.push(i);
                out.push(at.clone());
                if let Some(v) = it.value() {
                    expr_paths(&v, at, out);
                }
                at.pop();
            }
        }
        Expr::Paren(p) => {
            if let Some(i) = p.inner() {
                expr_paths(&i, at, out);
            }
        }
        _ => {}
    }
}

fn segs(p: &P) -> Vec<Seg<'static>> {
    p.iter().map(|i| Seg::Index(*i)).collect()
}

const MAX_FIXTURE: u64 = 1200;

fn fixtures() -> Vec<PathBuf> {
    fn walk(dir: &Path, max: u64, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, max, out);
            } else if matches!(p.extension().and_then(|e| e.to_str()), Some("tf" | "hcl"))
                && std::fs::metadata(&p).is_ok_and(|m| m.len() <= max)
            {
                out.push(p);
            }
        }
    }
    let mut out = vec![];
    walk(Path::new("tests/hcl"), u64::MAX, &mut out);
    walk(Path::new("tests/conformance"), MAX_FIXTURE, &mut out);
    out
}

const FRAGMENTS: &[&str] = &[
    "1",
    "\"x\"",
    "[1, 2]",
    "{ k = 1 }",
    "<<EOT\nhi\nEOT",
    "{\n  k = 1\n  l = <<EOT\nhi\nEOT\n}",
    "[\n  1,\n  2,\n]",
];

type Try = Box<dyn Fn(&mut Document) -> Result<(), EditError>>;

#[derive(Clone, Copy)]
enum OpKind {
    Remove,
    Trailing,
    ClearTrailing,
    Leading,
    Rename,
    Set,
    InsertElement,
    InsertMember,
    InsertItem,
}

fn child_count(doc: &Document, path: &[Seg<'_>]) -> Option<usize> {
    match crate::ast::children(doc.tree(), path).ok()? {
        crate::Children::Paths(paths) => Some(paths.len()),
        _ => None,
    }
}

fn is_internal(r: &Result<(), EditError>) -> Option<String> {
    match r {
        Err(EditError::Internal(crate::Internal { message, .. })) => {
            Some(message.chars().take(300).collect())
        }
        _ => None,
    }
}

pub fn sweep(mut visit: impl FnMut(&str, &str, &Document)) -> (usize, Vec<String>) {
    let mut attempts = 0;
    let mut bugs = vec![];
    for file in fixtures() {
        let Ok(src) = std::fs::read_to_string(&file) else {
            continue;
        };
        let doc = Document::parse_recover(&src);
        if !doc.diagnostics().is_empty() {
            continue;
        }
        let name = file.display().to_string();
        for p in paths(&doc) {
            let mut tries: Vec<(String, OpKind, Try)> = vec![];
            let pp = p.clone();
            tries.push((
                "remove".into(),
                OpKind::Remove,
                Box::new(move |d| d.remove(&segs(&pp))),
            ));
            let pp = p.clone();
            tries.push((
                "trailing".into(),
                OpKind::Trailing,
                Box::new(move |d| d.set_trailing_comment(&segs(&pp), "c")),
            ));
            let pp = p.clone();
            tries.push((
                "clear_trailing".into(),
                OpKind::ClearTrailing,
                Box::new(move |d| d.remove_trailing_comment(&segs(&pp))),
            ));
            let pp = p.clone();
            tries.push((
                "leading".into(),
                OpKind::Leading,
                Box::new(move |d| d.set_leading_comment(&segs(&pp), "note")),
            ));
            let pp = p.clone();
            tries.push((
                "rename".into(),
                OpKind::Rename,
                Box::new(move |d| d.rename_key(&segs(&pp), "renamed")),
            ));
            for f in FRAGMENTS {
                let (pp, f1) = (p.clone(), f.to_string());
                tries.push((
                    format!("set {f:?}"),
                    OpKind::Set,
                    Box::new(move |d| d.set(&segs(&pp), &f1, &crate::LayoutOptions::default())),
                ));
                let (pp, f1) = (p.clone(), f.to_string());
                tries.push((
                    format!("insert_element {f:?}"),
                    OpKind::InsertElement,
                    Box::new(move |d| {
                        d.insert_element(&segs(&pp), &f1, None, &crate::LayoutOptions::default())
                    }),
                ));
                let (pp, f1) = (p.clone(), f.to_string());
                tries.push((
                    format!("insert_element@0 {f:?}"),
                    OpKind::InsertElement,
                    Box::new(move |d| {
                        d.insert_element(&segs(&pp), &f1, Some(0), &crate::LayoutOptions::default())
                    }),
                ));
                let (pp, f1) = (p.clone(), f.to_string());
                tries.push((
                    format!("insert_member {f:?}"),
                    OpKind::InsertMember,
                    Box::new(move |d| {
                        d.insert_member(
                            &segs(&pp),
                            "zz",
                            &f1,
                            None,
                            &crate::LayoutOptions::default(),
                        )
                    }),
                ));
                let (pp, f1) = (p.clone(), f.to_string());
                tries.push((
                    format!("insert_member@0 {f:?}"),
                    OpKind::InsertMember,
                    Box::new(move |d| {
                        d.insert_member(
                            &segs(&pp),
                            "zz",
                            &f1,
                            Some(0),
                            &crate::LayoutOptions::default(),
                        )
                    }),
                ));
            }
            for item in ["zz = <<EOT\nhi\nEOT", "zz { a = <<EOT\nx\nEOT\n}"] {
                let pp = p.clone();
                tries.push((
                    format!("insert_item {item:?}"),
                    OpKind::InsertItem,
                    Box::new(move |d| {
                        d.insert_item(&segs(&pp), item, None, &crate::LayoutOptions::default())
                    }),
                ));
            }
            let target_path = segs(&p);
            let parent_path = target_path[..target_path.len() - 1].to_vec();
            let parent_before = child_count(&doc, &parent_path);
            let target_before = child_count(&doc, &target_path);
            let outer_range = if p.len() > 1 {
                doc.get(&[Seg::Index(p[0])])
                    .ok()
                    .flatten()
                    .map(|n| n.range())
            } else {
                None
            };
            for (what, kind, t) in tries {
                attempts += 1;
                let mut d = doc.clone();
                let r = t(&mut d);
                if let Some(m) = is_internal(&r) {
                    bugs.push(format!("{name} {p:?} {what}: Internal {m}"));
                }
                if r.is_ok() {
                    if !d.diagnostics().is_empty() {
                        bugs.push(format!("{name} {p:?} {what}: left a diagnostic"));
                    }
                    let out = d.text();
                    if let Some(range) = &outer_range
                        && (!out.starts_with(&src[..range.start])
                            || !out.ends_with(&src[range.end..]))
                    {
                        bugs.push(format!(
                            "{name} {p:?} {what}: changed bytes outside the enclosing item"
                        ));
                    }
                    match kind {
                        OpKind::Remove => {
                            let after = child_count(&d, &parent_path);
                            if out == src || after.map(|n| n + 1) != parent_before {
                                bugs.push(format!(
                                    "{name} {p:?} {what}: remove did not remove one child ({parent_before:?} -> {after:?})"
                                ));
                            }
                        }
                        OpKind::Set | OpKind::Rename => {
                            if child_count(&d, &parent_path) != parent_before {
                                bugs.push(format!(
                                    "{name} {p:?} {what}: changed the number of siblings"
                                ));
                            }
                            if d.get(&target_path).ok().flatten().is_none() {
                                bugs.push(format!("{name} {p:?} {what}: target disappeared"));
                            }
                            if matches!(kind, OpKind::Rename) && out == src {
                                bugs.push(format!("{name} {p:?} {what}: rename changed nothing"));
                            }
                        }
                        OpKind::InsertElement | OpKind::InsertMember | OpKind::InsertItem => {
                            let after = child_count(&d, &target_path);
                            if out == src || target_before.map(|n| n + 1) != after {
                                bugs.push(format!(
                                    "{name} {p:?} {what}: insert did not add one child ({target_before:?} -> {after:?})"
                                ));
                            }
                        }
                        OpKind::Trailing | OpKind::ClearTrailing | OpKind::Leading => {
                            if child_count(&d, &parent_path) != parent_before {
                                bugs.push(format!(
                                    "{name} {p:?} {what}: changed the number of siblings"
                                ));
                            }
                            let Some(node) = d.get(&target_path).ok().flatten() else {
                                bugs.push(format!("{name} {p:?} {what}: target disappeared"));
                                visit(&name, &format!("{p:?} {what}"), &d);
                                continue;
                            };
                            match kind {
                                OpKind::Trailing => {
                                    if node.trailing_comment().as_deref() != Some("c") {
                                        bugs.push(format!(
                                            "{name} {p:?} {what}: trailing comment not set"
                                        ));
                                    }
                                }
                                OpKind::Leading => {
                                    if node.leading_comment().as_deref() != Some("note") {
                                        bugs.push(format!(
                                            "{name} {p:?} {what}: leading comment not set"
                                        ));
                                    }
                                }
                                OpKind::ClearTrailing => {
                                    if node.trailing_comment().is_some() {
                                        bugs.push(format!(
                                            "{name} {p:?} {what}: trailing comment still present"
                                        ));
                                    }
                                }
                                _ => unreachable!(),
                            }
                        }
                    }
                    visit(&name, &format!("{p:?} {what}"), &d);
                } else {
                    assert_eq!(d.text(), src, "{name} {p:?} {what}: refusal changed text");
                }
            }
        }

        let mut d = doc.clone();
        let r = d.insert_item(
            &[],
            "zz = <<EOT\nhi\nEOT",
            None,
            &crate::LayoutOptions::default(),
        );
        if let Some(m) = is_internal(&r) {
            bugs.push(format!("{name} top insert_item: {m}"));
        }
        let _ = K("x");
        let _: Option<Value> = None;
    }
    (attempts, bugs)
}

#[test]
fn no_edit_is_ever_an_internal_error() {
    let (n, bugs) = sweep(|_, _, _| {});
    assert!(n > 5_000, "only {n} attempts");
    assert!(
        bugs.is_empty(),
        "{} problems, first ones:\n{}",
        bugs.len(),
        bugs.iter().take(15).cloned().collect::<Vec<_>>().join("\n")
    );
}
