use std::cell::Cell;

use crate::tests::common::{Report, Rng};
use crate::{SyntaxKind, Value};
use rowan::WalkEvent;

const TOKENS: &[&str] = &[
    "\n",
    " ",
    "  ",
    "\t",
    ":",
    ": ",
    "- ",
    "-",
    "?",
    "? ",
    ",",
    "[",
    "]",
    "{",
    "}",
    "#",
    " #",
    "'",
    "\"",
    "|",
    ">",
    "|-",
    ">+2",
    "&a ",
    "*a",
    "!t ",
    "!!str ",
    "---",
    "...",
    "---\n",
    "%YAML 1.2\n",
    "\r\n",
    "\r",
    "\\",
    "a",
    "\u{FEFF}",
    "é",
    "\u{85}",
    "<<: ",
];

fn mutate(rng: &mut Rng, source: &str) -> String {
    mutate_n(rng, source, 3)
}

fn mutate_n(rng: &mut Rng, source: &str, max: usize) -> String {
    let mut chars: Vec<char> = source.chars().collect();
    for _ in 0..1 + rng.below(max) {
        let at = rng.below(chars.len() + 1);
        match rng.below(4) {
            0 if at < chars.len() => {
                chars.remove(at);
            }
            1 => {
                let token: Vec<char> = TOKENS[rng.below(TOKENS.len())].chars().collect();
                chars.splice(at..at, token);
            }
            2 if at < chars.len() => {
                let end = (at + 1 + rng.below(8)).min(chars.len());
                chars.drain(at..end);
            }
            3 if at < chars.len() => {
                let end = (at + 1 + rng.below(12)).min(chars.len());
                let segment: Vec<char> = chars[at..end].to_vec();
                let to = rng.below(chars.len() + 1);
                chars.splice(to..to, segment);
            }
            _ => {}
        }
    }
    chars.into_iter().collect()
}

fn iterations(default: usize) -> usize {
    std::env::var("YAMLITO_FUZZ_ITERS")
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
    let (tree, errors) = crate::parse_recover(input);
    if tree.emit() != input {
        return Some("emit() != input".to_string());
    }

    match (crate::parse(input), errors.first()) {
        (Ok(strict), None) => {
            if crate::debug::cst_string(&strict) != crate::debug::cst_string(&tree) {
                return Some("parse and parse_recover build different trees".to_string());
            }
        }
        (Err(strict), Some(first)) if strict == *first => {}
        (Err(_), Some(_)) => return Some("first error differs from parse()".to_string()),
        (Ok(_), Some(_)) => return Some("parse_recover reports errors parse() does not".into()),
        (Err(_), None) => return Some("parse_recover misses the error of parse()".to_string()),
    }
    if !errors.is_sorted_by_key(|e| e.offset) {
        return Some("errors out of source order".to_string());
    }
    if errors.len() > crate::ParseOptions::MAX_ERRORS + 1 {
        return Some("more errors than the limit".to_string());
    }
    if errors
        .iter()
        .any(|e| !input.is_char_boundary(usize::from(e.offset)))
    {
        return Some("error offset outside the input or inside a character".to_string());
    }

    let skipped = tree
        .root()
        .descendants_with_tokens()
        .filter(|el| el.kind() == SyntaxKind::ERROR)
        .count();
    if skipped > errors.len() {
        return Some("more ERROR tokens than errors".to_string());
    }

    let mut depth = 0usize;
    for event in tree.root().preorder() {
        let (node, delta) = match &event {
            WalkEvent::Enter(node) => (node, 1),
            WalkEvent::Leave(node) => (node, -1),
        };
        if matches!(
            node.kind(),
            SyntaxKind::BLOCK_MAPPING
                | SyntaxKind::BLOCK_SEQUENCE
                | SyntaxKind::FLOW_MAPPING
                | SyntaxKind::FLOW_SEQUENCE
        ) {
            depth = depth.wrapping_add_signed(delta);
            if depth > crate::ParseOptions::DEFAULT_MAX_DEPTH {
                return Some("tree deeper than the nesting limit".to_string());
            }
        }
    }

    let _ = Value::from_stream(&tree);
    let _ = crate::value::document_shapes(&tree);
    if errors.len() > 1 {
        multi.set(multi.get() + 1);
    }
    None
}

#[test]
fn parse_never_panics_and_is_lossless() {
    let multi = Cell::new(0);
    fuzz(iterations(20_000), |input| check_recovery(input, &multi));
}

#[test]
fn recovery_keeps_its_contract_on_badly_broken_input() {
    let multi = Cell::new(0);
    let iters = iterations(20_000);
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
fn decoded_values_survive_the_builder() {
    fuzz(iterations(20_000), |input| {
        let tree = crate::parse(input).ok()?;
        let docs = Value::from_stream(&tree).ok()?;
        for doc in &docs {
            let text = doc.to_yaml_string().unwrap();
            let back = match crate::parse(&text) {
                Ok(tree) => tree,
                Err(e) => return Some(format!("builder output unparseable ({})", e.message)),
            };
            match Value::from_tree(&back) {
                Ok(value)
                    if crate::tests::common::same_value(
                        std::slice::from_ref(&value),
                        std::slice::from_ref(doc),
                    ) => {}
                Ok(_) => return Some("builder output decodes to a different value".to_string()),
                Err(e) => return Some(format!("builder output undecodable ({e})")),
            }
        }
        None
    });
}
