use hclito::ast::{Block, ExprTree, Item, Template};
use hclito::{Document, LayoutOptions, Seg, SyntaxKind, SyntaxNode, Value};
use insta::assert_snapshot;

fn dump(node: &SyntaxNode) -> String {
    format!("{node:#?}")
}

fn layers(body: &hclito::ast::Body, path: &str, out: &mut String) {
    for item in body.items() {
        match item {
            Item::Attribute(a) => {
                let Some(raw) = a.value() else { continue };
                let et = raw.parse();
                out.push_str(&format!(
                    "== {path}{} (layer 2)\n{}\n",
                    a.name(),
                    dump(et.tree().root())
                ));
                for e in et.errors() {
                    out.push_str(&format!(
                        "   error at {}: {}\n",
                        usize::from(e.offset),
                        e.message
                    ));
                }
                for tok in et
                    .tree()
                    .root()
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                {
                    let heredoc = match tok.kind() {
                        SyntaxKind::STRING => false,
                        SyntaxKind::HEREDOC => true,
                        _ => continue,
                    };
                    let t = Template::parse(
                        tok.text(),
                        if heredoc {
                            hclito::ast::TemplateKind::Heredoc
                        } else {
                            hclito::ast::TemplateKind::Quoted
                        },
                    );
                    out.push_str(&format!(
                        "-- {path}{} (layer 3)\n{}\n",
                        a.name(),
                        dump(t.tree().root())
                    ));
                    for e in t.errors() {
                        out.push_str(&format!(
                            "   error at {}: {}\n",
                            usize::from(e.offset),
                            e.message
                        ));
                    }
                }
            }
            Item::Block(b) => {
                if let Some(inner) = b.body() {
                    layers(&inner, &format!("{path}{}.", block_name(&b)), out);
                }
            }
        }
    }
}

fn block_name(b: &Block) -> String {
    b.ident()
}

#[test]
fn trees_of_every_layer() {
    insta::glob!("hcl/*", |path| {
        let src = std::fs::read_to_string(path).unwrap();
        let doc = Document::parse_recover(&src);
        assert_eq!(doc.tree().emit(), src);
        let mut out = format!("== layer 1\n{}\n", dump(doc.tree().root()));
        layers(&doc.body(), "", &mut out);
        assert_snapshot!(out);
    });
}

fn line_col_of(e: &hclito::Error, src: &str) -> (u32, u32) {
    match e {
        hclito::Error::Parse(p) => p.line_col(src),
        hclito::Error::Value(v) => v.line_col(src),
        _ => (0, 0),
    }
}

#[test]
fn decoded_values() {
    insta::glob!("hcl/*", |path| {
        let src = std::fs::read_to_string(path).unwrap();
        let out = match Value::parse(&src) {
            Ok(v) => format!("{v:#?}"),
            Err(e) => format!(
                "error: {e} (line {}, column {})",
                line_col_of(&e, &src).0,
                line_col_of(&e, &src).1
            ),
        };
        assert_snapshot!(out);
    });
}

#[test]
fn written_values_read_back() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let written = AtomicUsize::new(0);
    let refused = AtomicUsize::new(0);
    insta::glob!("hcl/*", |path| {
        let src = std::fs::read_to_string(path).unwrap();
        match Value::parse(&src) {
            Ok(v) => {
                written.fetch_add(1, Ordering::Relaxed);
                let layout = LayoutOptions::default();
                let text = v.to_hcl_string_with(&layout).unwrap();
                assert_eq!(Value::parse(&text).unwrap(), v);
                assert_snapshot!(text);
            }
            Err(hclito::Error::Value(e)) => {
                refused.fetch_add(1, Ordering::Relaxed);
                assert!(
                    matches!(
                        e.kind,
                        hclito::ValueErrorKind::NeedsEvaluation | hclito::ValueErrorKind::Template
                    ),
                    "unexpected value error in {}: {e:?}",
                    path.display()
                );
            }
            Err(other) => panic!("unexpected error in {}: {other:?}", path.display()),
        }
    });
    assert_eq!(
        written.load(Ordering::Relaxed),
        9,
        "literal fixtures written"
    );
    assert_eq!(
        refused.load(Ordering::Relaxed),
        4,
        "non-literal fixtures refused"
    );
}

#[test]
fn diagnostics_of_invalid_files() {
    insta::glob!("hcl-errors/*", |path| {
        let src = std::fs::read_to_string(path).unwrap();
        let doc = Document::parse_recover(&src);
        let all = doc.diagnostics();
        assert!(!all.is_empty(), "{} has no diagnostics", path.display());
        assert_eq!(doc.tree().emit(), src);
        let mut out = String::new();
        for e in &all {
            let (line, col) = e.line_col(&src);
            out.push_str(&format!("{line}:{col} {:?} {}\n", e.kind, e.message));
        }
        out.push_str(&format!(
            "-- value: {}\n",
            match Value::parse(&src) {
                Ok(_) => "ok".to_string(),
                Err(hclito::Error::Value(e)) => format!(
                    "{:?} at byte {}: {}",
                    e.kind,
                    u32::from(e.offset),
                    e.message
                ),
                Err(hclito::Error::Parse(e)) => format!(
                    "{:?} at byte {}: {}",
                    hclito::ValueErrorKind::Syntax,
                    u32::from(e.offset),
                    e.message
                ),
                Err(e) => panic!("{e:?}"),
            }
        ));
        assert_snapshot!(out);
    });
}

#[test]
fn a_script_of_edits() {
    insta::glob!("hcl/*", |path| {
        let src = std::fs::read_to_string(path).unwrap();
        let doc = Document::parse_recover(&src);
        assert!(doc.diagnostics().is_empty());
        let names: Vec<String> = doc
            .body()
            .items()
            .map(|i| match i {
                Item::Attribute(a) => a.name(),
                Item::Block(b) => b.ident(),
            })
            .collect();
        let first = names.first().cloned();
        let middle = names.get(names.len() / 2).cloned();
        let last = names.last().cloned();
        let end = names.len().saturating_sub(1);
        let mut out = String::new();
        let mut step = |name: &str, f: &dyn Fn(&mut Document) -> Result<(), hclito::EditError>| {
            let mut d = doc.clone();
            match f(&mut d) {
                Ok(()) => {
                    assert!(d.diagnostics().is_empty(), "{name}: {}", d.text());
                    out.push_str(&format!("=== {name}\n{}\n", d.text()));
                }
                Err(e) => out.push_str(&format!("=== {name}\nrefused: {e}\n")),
            }
        };
        step("insert_member (end)", &|d| {
            d.insert_member(
                &[],
                "added",
                "\"v\"",
                None,
                &hclito::LayoutOptions::default(),
            )
        });
        step("insert_member (front)", &|d| {
            d.insert_member(
                &[],
                "added",
                "[1, 2]",
                Some(0),
                &hclito::LayoutOptions::default(),
            )
        });
        step("insert_item (block)", &|d| {
            d.insert_item(
                &[],
                "added_block \"l\" {\n  k = 1\n}",
                None,
                &hclito::LayoutOptions::default(),
            )
        });
        if let Some(k) = &first {
            step("set (first)", &|d| {
                d.set(
                    &[Seg::key(k)],
                    "{ x = 1 }",
                    &hclito::LayoutOptions::default(),
                )
            });
            step("remove (first)", &|d| d.remove(&[Seg::key(k)]));
            step("rename (first)", &|d| {
                d.rename_key(&[Seg::key(k)], "renamed")
            });
            step("leading comment (first)", &|d| {
                d.set_leading_comment(&[Seg::key(k)], "a note")
            });
            step("trailing comment (first)", &|d| {
                d.set_trailing_comment(&[Seg::key(k)], "a note")
            });
            step("move (first to end)", &|d| {
                d.move_member(&[Seg::key(k)], end, &hclito::LayoutOptions::default())
            });
        }
        if let Some(k) = &middle {
            step("remove (middle)", &|d| d.remove(&[Seg::key(k)]));
            step("remove, keeping comments (middle)", &|d| {
                d.remove_with(
                    &[Seg::key(k)],
                    &hclito::RemoveOptions {
                        comment: false,
                        ..Default::default()
                    },
                )
            });
            step("move (middle to front)", &|d| {
                d.move_member(&[Seg::key(k)], 0, &hclito::LayoutOptions::default())
            });
            step("leading comment (middle)", &|d| {
                d.set_leading_comment(&[Seg::key(k)], "a note")
            });
            step("clear leading comment (middle)", &|d| {
                d.remove_leading_comment(&[Seg::key(k)])
            });
        }
        if let Some(k) = &last {
            step("remove (last)", &|d| d.remove(&[Seg::key(k)]));
            step("insert after last, then set last", &|d| {
                d.insert_member(&[], "added", "1", None, &hclito::LayoutOptions::default())?;
                d.set(&[Seg::key(k)], "0", &hclito::LayoutOptions::default())
            });
        }
        assert_snapshot!(out);
    });
    let _ = ExprTree::parse("");
}
