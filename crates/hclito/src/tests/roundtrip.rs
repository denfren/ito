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

mod template_writer_properties {
    use super::*;
    use crate::ast::{Expr, Item, Template};
    use crate::value::{TemplatePiece, template_parts, template_text};
    use crate::{BuildError, LayoutOptions, Number, Value};

    fn escape_markers(s: &str) -> String {
        if !s.contains("${") && !s.contains("%{") {
            return s.to_string();
        }
        let mut out = String::with_capacity(s.len() + 4);
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < s.len() {
            let ch = s[i..].chars().next().expect("valid char boundary");
            if ch == '$' || ch == '%' {
                let marker = ch as u8;
                let mut run = 0;
                while bytes.get(i + run) == Some(&marker) {
                    run += 1;
                }
                if bytes.get(i + run) == Some(&b'{') {
                    let n = match run {
                        1 => 2,
                        2 => 1,
                        n => n,
                    };
                    for _ in 0..n {
                        out.push(ch);
                    }
                    out.push('{');
                    i += run + 1;
                    continue;
                }
            }
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn template_spec_string(t: &Template, src: &str) -> Result<String, String> {
        if let Some(e) = t.errors().first() {
            return Err(e.message.clone());
        }
        if let Some(lit) = template_text(t).map_err(|e| e.message)? {
            return Ok(escape_markers(&lit));
        }
        let mut out = String::new();
        for piece in template_parts(t).map_err(|e| e.message)? {
            match piece {
                TemplatePiece::Text(s) => out.push_str(&escape_markers(&s)),
                TemplatePiece::Interpolation(seq) | TemplatePiece::Directive(seq) => {
                    let r = seq.range();
                    out.push_str(&src[r]);
                }
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        Ok(out)
    }

    fn template_expr(expr: &Expr, src: &str) -> Result<Value, String> {
        match expr {
            Expr::String(s) => Ok(Value::String(template_spec_string(&s.template(), src)?)),
            Expr::Tuple(t) => t
                .elements()
                .map(|e| template_expr(&e, src))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            Expr::Object(o) => {
                let mut entries = Vec::new();
                for item in o.items() {
                    let key = match item.key() {
                        Some(Expr::Variable(v)) => v.name(),
                        Some(Expr::String(s)) => template_spec_string(&s.template(), src)?,
                        _ => return Err("non-literal object key".into()),
                    };
                    let value = item.value().ok_or_else(|| "missing value".to_string())?;
                    entries.push((key, template_expr(&value, src)?));
                }
                Ok(Value::Object(entries))
            }
            Expr::Heredoc(h) => Ok(Value::String(template_spec_string(&h.template(), src)?)),
            _ => Value::from_expr(expr).map_err(|e| e.message),
        }
    }

    fn template_body(doc: &crate::Document) -> Result<Value, String> {
        let mut entries = Vec::new();
        for item in doc.body().items() {
            let Item::Attribute(a) = item else {
                return Err("not an attribute".into());
            };
            let raw = a.value().ok_or_else(|| "missing value".to_string())?;
            let tree = raw.parse();
            if let Some(e) = tree.errors().first() {
                return Err(e.message.clone());
            }
            let expr = tree.expr().ok_or_else(|| "missing expr".to_string())?;
            entries.push((a.name(), template_expr(&expr, doc.text())?));
        }
        Ok(Value::Object(entries))
    }

    fn check_expr(value: &Value, result: Result<String, BuildError>) -> Result<(), TestCaseError> {
        match result {
            Err(e) => prop_assert!(matches!(e, BuildError::InvalidTemplate { .. }), "{e:?}"),
            Ok(text) => {
                let src = format!("x = {text}\n");
                let doc = crate::Document::parse(&src)
                    .unwrap_or_else(|e| panic!("{text:?} did not parse: {e}"));
                prop_assert!(doc.diagnostics().is_empty());
                let literal = Value::parse(&src)
                    .ok()
                    .and_then(|v| v.get("x").ok().flatten().cloned());
                if literal.as_ref() != Some(value) {
                    prop_assert_eq!(template_expr_tree(&doc).unwrap(), value.clone());
                }
            }
        }
        Ok(())
    }

    fn template_expr_tree(doc: &crate::Document) -> Result<Value, String> {
        let attr = doc
            .body()
            .attributes_named("x")
            .next()
            .ok_or_else(|| "no x".to_string())?;
        let raw = attr.value().ok_or_else(|| "no value".to_string())?;
        let tree = raw.parse();
        if let Some(e) = tree.errors().first() {
            return Err(e.message.clone());
        }
        let expr = tree.expr().ok_or_else(|| "no expr".to_string())?;
        template_expr(&expr, doc.text())
    }

    fn check_body(value: &Value, result: Result<String, BuildError>) -> Result<(), TestCaseError> {
        match result {
            Err(e) => prop_assert!(matches!(e, BuildError::InvalidTemplate { .. }), "{e:?}"),
            Ok(text) => {
                let doc = crate::Document::parse(&text)
                    .unwrap_or_else(|e| panic!("{text:?} did not parse: {e}"));
                prop_assert!(doc.diagnostics().is_empty());
                let literal = Value::from_tree(doc.tree()).ok();
                if literal.as_ref() != Some(value) {
                    prop_assert_eq!(template_body(&doc).unwrap(), value.clone());
                }
            }
        }
        Ok(())
    }

    fn strings() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            prop::collection::vec(
                prop::sample::select(vec![
                    "${", "%{", "}", "{", "$${", "%%{", "if ", "endif", "x", " ", "\n", "\"", "\\",
                    "~",
                ]),
                0..10,
            )
            .prop_map(|p| p.concat()),
        ]
    }

    fn values() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            (-1000i64..1000).prop_map(|i| Value::Number(Number::from_i64(i))),
            strings().prop_map(Value::String),
        ];
        leaf.prop_recursive(3, 24, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                prop::collection::vec((strings(), inner), 0..4).prop_map(Value::Object),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(600))]

        #[test]
        fn template_writers_produce_clean_round_tripping_text(value in values()) {
            let layout = LayoutOptions::default();
            check_expr(&value, value.to_expr_template_string_with(&layout))?;
            let body = Value::Object(vec![
                ("a".into(), value.clone()),
                ("b".into(), Value::Array(vec![value.clone()])),
            ]);
            check_body(&body, body.to_hcl_template_string_with(&layout))?;
        }
    }
}
