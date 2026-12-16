use crate::ast::{ExprTree, Template};
use crate::{Document, parse_recover};
use proptest::prelude::*;

fn corpus() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/hcl");
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (
                p.file_name().unwrap().to_string_lossy().into(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect()
}

#[test]
fn corpus_round_trips_without_diagnostics() {
    for (name, src) in corpus() {
        let d = Document::parse_recover(&src);
        let diags = d.diagnostics();
        assert!(
            diags.is_empty(),
            "{name}: {:?}",
            diags
                .iter()
                .map(|e| (e.line_col(&src), &e.message))
                .collect::<Vec<_>>()
        );
        assert_eq!(d.tree().emit(), src, "{name}");
    }
}

#[test]
fn invalid_input_is_reported_but_still_round_trips() {
    for src in [
        "a = ",
        "a = (",
        "a = [1, 2",
        "a = \"unterminated\nb = 1",
        "a { b = 1 c = 2 }",
        "a {\n b = 1 }",
        "a = 1 b = 2",
        "}",
        "a = <<EOT\nnever closed",
        "a = \"${\"",
        "a = \"bad \\q escape\"",
        "a = /* never closed",
        "{\"a\": 1}",
        "a = 1 +",
        "a = {b = 1 c = 2}",
        "a = [1 2]",
        "a = ${x}",
        "a \"${x}\" {}",
        "a = \"%{ wat }\"",
        "a = \"${}\"",
        "\u{0}\u{1}",
    ] {
        let d = Document::parse_recover(src);
        assert!(!d.diagnostics().is_empty(), "{src:?} should be reported");
        assert_eq!(d.tree().emit(), src, "{src:?}");
        assert!(Document::parse(src).is_err());
    }
}

#[test]
fn json_is_not_a_document() {
    assert!(
        !Document::parse_recover("{\"a\": 1}")
            .diagnostics()
            .is_empty()
    );
    assert!(!Document::parse_recover("[1, 2]").diagnostics().is_empty());
}

#[test]
fn deep_nesting_does_not_overflow() {
    let src = format!("a = {}1{}", "[".repeat(50_000), "]".repeat(50_000));
    let d = Document::parse_recover(&src);
    assert!(!d.diagnostics().is_empty());
    assert_eq!(d.tree().emit(), src);
    let src = format!("a = {}1", "!".repeat(50_000));
    assert_eq!(Document::parse_recover(&src).tree().emit(), src);
    let src = format!("a = {}x{}", "\"${".repeat(2_000), "}\"".repeat(2_000));
    let d = Document::parse_recover(&src);
    let _ = d.diagnostics();
    assert_eq!(d.tree().emit(), src);
}

const SOUP: &[&str] = &[
    "a", "b", "for", "in", "if", "true", "null", "1", "2.5", "1e3", "\"", "\"x\"", "${", "%{", "}",
    "{", "[", "]", "(", ")", "=", "==", "=>", ":", "::", ",", ".", "...", "*", "?", "!", "-", "+",
    "/", "%", "&&", "||", "<", "<=", "~", "\n", " ", "\t", "\r\n", "#c\n", "//c\n", "/*c*/",
    "<<EOT\n", "<<-EOT\n", "EOT", "$${", "\\n", "\\u12", "é", "\u{0}",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn layer1_round_trips_any_text(s in ".{0,200}") {
        prop_assert_eq!(parse_recover(&s).0.emit(), s);
    }

    #[test]
    fn layer2_round_trips_any_text(s in ".{0,200}") {
        prop_assert_eq!(ExprTree::parse(&s).tree().emit(), s);
    }

    #[test]
    fn layer3_round_trips_any_text(s in ".{0,100}") {
        let q = format!("\"{s}");
        prop_assert_eq!(Template::parse(&q, crate::ast::TemplateKind::Quoted).tree().emit(), q);
        let h = format!("<<EOT\n{s}");
        prop_assert_eq!(Template::parse(&h, crate::ast::TemplateKind::Heredoc).tree().emit(), h);
    }

    #[test]
    fn token_soup_round_trips_and_diagnoses_without_panicking(parts in prop::collection::vec(prop::sample::select(SOUP), 0..60)) {
        let s = parts.concat();
        let d = Document::parse_recover(&s);
        let _ = d.diagnostics();
        let _ = d.value();
        prop_assert_eq!(d.tree().emit(), s);
    }
}
