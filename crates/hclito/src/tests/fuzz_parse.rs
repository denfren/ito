use std::cell::Cell;

use crate::ast::{ExprTree, Template};
use crate::tests::common::{Report, Rng};
use crate::{Document, ParseOptions, Seg, SyntaxKind, Value, diagnostics, parse, parse_recover};
use rowan::WalkEvent;

const TOKENS: &[&str] = &[
    "\n",
    "\r\n",
    "\r",
    " ",
    "\t",
    "=",
    "==",
    "=>",
    "{",
    "}",
    "[",
    "]",
    "(",
    ")",
    ",",
    ".",
    "...",
    ":",
    "::",
    "?",
    "!",
    "&&",
    "||",
    "+",
    "-",
    "*",
    "/",
    "%",
    "<",
    ">",
    "<=",
    ">=",
    "\"",
    "\\",
    "\\n",
    "\\u00e9",
    "\\uZZZZ",
    "${",
    "}",
    "%{",
    "%{ if x }",
    "%{ else }",
    "%{ endif }",
    "${~",
    "~}",
    "$${",
    "%%{",
    "#",
    "//",
    "/*",
    "*/",
    "<<EOT\n",
    "<<-EOT\n",
    "EOT\n",
    "  EOT\n",
    "a",
    "a.b",
    "true",
    "null",
    "for x in y : x",
    "if",
    "0",
    "1.5e3",
    "9999999999999999999999",
    "0x1",
    "é",
    "\u{FEFF}",
    "\u{0}",
    "\u{2028}",
    "blk \"x\" {",
    "a = ",
    "[for ",
    "{for ",
    "a = \"${\na = \"${\na = \"${\n",
    "a = \"${\"\na = \"${\"\n",
    "<<EOT\n${\n${\nEOT\n",
    "f(x... y)",
    "f(x..., y)",
];

fn mutate(rng: &mut Rng, source: &str) -> String {
    let n = 1 + rng.below(3);
    mutate_n(rng, source, n)
}

fn mutate_n(rng: &mut Rng, source: &str, n: usize) -> String {
    let mut chars: Vec<char> = source.chars().collect();
    for _ in 0..n {
        match rng.below(6) {
            0 if !chars.is_empty() => {
                let from = rng.below(chars.len());
                let len = 1 + rng.below(8.min(chars.len() - from));
                chars.drain(from..from + len);
            }

            1 | 2 => {
                let at = rng.below(chars.len() + 1);
                let token: Vec<char> = TOKENS[rng.below(TOKENS.len())].chars().collect();
                chars.splice(at..at, token);
            }

            3 if !chars.is_empty() => {
                let from = rng.below(chars.len());
                let len = 1 + rng.below(12.min(chars.len() - from));
                let span: Vec<char> = chars[from..from + len].to_vec();
                let at = rng.below(chars.len() + 1);
                chars.splice(at..at, span);
            }

            4 if !chars.is_empty() => {
                let from = rng.below(chars.len());
                let len = 1 + rng.below(12.min(chars.len() - from));
                let span: Vec<char> = chars.drain(from..from + len).collect();
                let at = rng.below(chars.len() + 1);
                chars.splice(at..at, span);
            }

            5 if !chars.is_empty() && rng.below(4) == 0 => {
                let at = rng.below(chars.len());
                chars.truncate(at);
            }
            _ => {}
        }
    }
    chars.into_iter().collect()
}

fn iterations(default: usize) -> usize {
    std::env::var("HCLITO_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn fuzz(iters: usize, check: impl Fn(&str) -> Option<String>) {
    fuzz_with(iters, mutate, check)
}

fn fuzz_with(
    iters: usize,
    mutate: impl Fn(&mut Rng, &str) -> String,
    check: impl Fn(&str) -> Option<String>,
) {
    let corpus = crate::tests::common::corpus();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut report = Report::default();
    for _ in 0..iters {
        let base = rng.below(corpus.len());
        let input = mutate(&mut rng, &corpus[base]);
        report.checked();
        match crate::tests::common::catch(|| check(&input)) {
            Ok(None) => {}
            Ok(Some(category)) => report.fail(category, format!("{input:?}")),
            Err(panic) => {
                let panic: String = panic.chars().take(120).collect();
                report.fail(format!("panic: {panic}"), format!("{input:?}"));
            }
        }
    }
    report.finish();
}

fn check_recovery(input: &str, multi: &Cell<usize>) -> Option<String> {
    let (tree, errors) = parse_recover(input);
    if tree.emit() != input {
        return Some("emit() != input".into());
    }

    let all = diagnostics(&tree);
    match (parse(input), all.first()) {
        (Ok(strict), None) => {
            if format!("{:#?}", strict.root()) != format!("{:#?}", tree.root()) {
                return Some("parse and parse_recover build different trees".into());
            }
        }
        (Err(strict), Some(first)) if strict == *first => {}
        (Err(_), Some(_)) => return Some("first error differs from parse()".into()),
        (Ok(_), Some(_)) => return Some("diagnostics report errors parse() does not".into()),
        (Err(_), None) => return Some("diagnostics miss the error of parse()".into()),
    }
    if !errors.is_sorted_by_key(|e| e.offset) {
        return Some("errors out of source order".into());
    }
    if errors.len() > ParseOptions::MAX_ERRORS + 1 {
        return Some("more errors than the limit".into());
    }
    if errors
        .iter()
        .any(|e| !input.is_char_boundary(usize::from(e.offset)))
    {
        return Some("error offset outside the input or inside a character".into());
    }

    let mut depth = 0usize;
    for event in tree.root().preorder() {
        let (node, delta) = match &event {
            WalkEvent::Enter(node) => (node, 1),
            WalkEvent::Leave(node) => (node, -1),
        };
        if node.kind() == SyntaxKind::BLOCK {
            depth = depth.wrapping_add_signed(delta);
            if depth > ParseOptions::DEFAULT_MAX_DEPTH {
                return Some("tree deeper than the nesting limit".into());
            }
        }
    }

    if ExprTree::parse(input).tree().emit() != input {
        return Some("layer 2 does not round-trip".into());
    }
    for heredoc in [false, true] {
        if Template::parse(
            input,
            if heredoc {
                crate::ast::TemplateKind::Heredoc
            } else {
                crate::ast::TemplateKind::Quoted
            },
        )
        .tree()
        .emit()
            != input
        {
            return Some("layer 3 does not round-trip".into());
        }
    }
    let all = diagnostics(&tree);
    if !all.is_sorted_by_key(|e| e.offset) {
        return Some("diagnostics out of source order".into());
    }
    if all.len() > ParseOptions::MAX_ERRORS + 1 {
        return Some("more diagnostics than the limit".into());
    }
    if all.is_empty() != Document::parse_recover(input).diagnostics().is_empty() {
        return Some("Document and diagnostics() disagree".into());
    }
    let _ = Value::from_tree(&tree);
    if errors.len() > 1 {
        multi.set(multi.get() + 1);
    }
    None
}

#[test]
fn parse_never_panics_and_is_lossless() {
    let multi = Cell::new(0);
    fuzz(iterations(6_000), |input| check_recovery(input, &multi));
}

#[test]
fn recovery_keeps_its_contract_on_badly_broken_input() {
    let multi = Cell::new(0);
    let iters = iterations(6_000);
    fuzz_with(
        iters,
        |rng, source| mutate_n(rng, source, 24),
        |input| check_recovery(input, &multi),
    );
    assert!(
        multi.get() * 20 > iters,
        "only {} of {iters} inputs had more than one error",
        multi.get()
    );
}

#[test]
fn decoded_values_survive_the_writer() {
    let checked = Cell::new(0usize);
    fuzz(iterations(6_000), |input| {
        let Ok(value) = Value::parse(input) else {
            return None;
        };
        checked.set(checked.get() + 1);
        let text = match value.to_hcl_string() {
            Ok(t) => t,

            Err(crate::BuildError::InvalidKey { .. }) => return None,
            Err(e) => return Some(format!("writer refused a decoded value: {e}")),
        };
        match Value::parse(&text) {
            Ok(back) if back == value => None,
            Ok(_) => Some("writer output decodes to a different value".into()),
            Err(e) => Some(format!("writer output undecodable ({e})")),
        }
    });
    assert!(
        checked.get() > 100,
        "only {} decodable inputs",
        checked.get()
    );
}

type Try = Box<dyn Fn(&mut Document) -> Result<(), crate::EditError>>;

#[test]
fn edits_never_panic_never_add_errors_and_refusals_change_nothing() {
    fuzz(iterations(1_500), |input| {
        let doc = Document::parse_recover(input);
        let before = doc.diagnostics().len();
        let keys: Vec<String> = doc
            .body()
            .items()
            .map(|i| match i {
                crate::ast::Item::Attribute(a) => a.name(),
                crate::ast::Item::Block(b) => b.ident(),
            })
            .take(4)
            .collect();
        let mut tries: Vec<Try> = vec![
            Box::new(|d| {
                d.insert_member(&[], "zz_new", "1", None, &crate::LayoutOptions::default())
            }),
            Box::new(|d| {
                d.insert_item(
                    &[],
                    "zz_item { a = 1 }",
                    Some(0),
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                d.set(
                    &[Seg::key("zz_new2")],
                    "[1, 2]",
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                d.insert_item(
                    &[],
                    "zz_h = <<EOT\nbody\nEOT",
                    Some(0),
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                d.insert_item(
                    &[],
                    "zz_b {\n  a = 1\n}",
                    None,
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                d.sort_members(
                    &[],
                    crate::edit::SortOrder::Ascending,
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                d.sort_members(
                    &[],
                    crate::edit::SortOrder::Descending,
                    &crate::LayoutOptions::default(),
                )
            }),
            Box::new(|d| {
                let v = crate::Value::parse("k = [1, { a = \"x\" }]\n").unwrap();
                d.insert_member(&[], "zz_v", &v, Some(0), &crate::LayoutOptions::default())
            }),
            Box::new(|d| {
                d.insert_element(
                    &[Seg::key("zz"), Seg::Index(0)],
                    "<<EOT\nx\nEOT",
                    None,
                    &crate::LayoutOptions::default(),
                )
            }),
        ];
        for k in keys {
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.set(&[Seg::key(&k2)], "\"x\"", &crate::LayoutOptions::default())
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| d.remove(&[Seg::key(&k2)])));
            let k2 = k.clone();
            tries.push(Box::new(move |d| d.rename_key(&[Seg::key(&k2)], "renamed")));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.move_member(&[Seg::key(&k2)], 0, &crate::LayoutOptions::default())
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.move_member(&[Seg::key(&k2)], 99, &crate::LayoutOptions::default())
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.set_trailing_comment(&[Seg::key(&k2)], "tail")
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                let v = crate::Value::parse("o = { a = [1, 2] }\n").unwrap();
                d.set(&[Seg::key(&k2)], &v, &crate::LayoutOptions::default())
            }));

            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.set(
                    &[Seg::key(&k2), Seg::Index(0)],
                    "<<EOT\nh\nEOT",
                    &crate::LayoutOptions::default(),
                )
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.remove(&[Seg::key(&k2), Seg::Index(0), Seg::Index(0)])
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.move_element(
                    &[Seg::key(&k2), Seg::Index(0)],
                    0,
                    &crate::LayoutOptions::default(),
                )
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.insert_element(
                    &[Seg::key(&k2)],
                    "<<EOT\nx\nEOT",
                    Some(0),
                    &crate::LayoutOptions::default(),
                )
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.set_leading_comment(&[Seg::key(&k2)], "note")
            }));
            let k2 = k.clone();
            tries.push(Box::new(move |d| {
                d.remove_trailing_comment(&[Seg::key(&k2)])
            }));
        }
        for (ti, t) in tries.iter().enumerate() {
            let mut d = doc.clone();
            match t(&mut d) {
                Ok(()) => {
                    if d.diagnostics().len() > before {
                        return Some("an edit added an error".into());
                    }
                    if Document::parse_recover(d.text()).text() != d.text() {
                        return Some("the edited document does not re-parse to itself".into());
                    }
                }
                Err(crate::EditError::Internal(crate::Internal { message, .. })) => {
                    return Some(format!(
                        "internal error in try {ti}: {}",
                        message.chars().take(100).collect::<String>()
                    ));
                }
                Err(_) => {
                    if d.text() != input {
                        return Some("a refused edit changed the document".into());
                    }
                }
            }
        }
        None
    });
}
