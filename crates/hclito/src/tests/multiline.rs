use crate::{Document, ParseOptions, Value};

const TECTONIC: &str = "output \"id\" {\n  value = \"${sha1(\"\n  ${join(\" \",\n    a.*.id,\n    b.*.id,\n  )}\n  \")}\"\n}\n";

fn on() -> ParseOptions {
    ParseOptions::default().with_multiline_strings(true)
}

#[test]
fn strict_by_default() {
    assert!(Document::parse(TECTONIC).is_err());
    assert!(!Document::parse_recover(TECTONIC).diagnostics().is_empty());
}

#[test]
fn accepted_when_enabled_at_every_layer() {
    let d = Document::parse_with(TECTONIC, &on()).expect("layer 1");
    assert_eq!(d.diagnostics(), vec![], "layers 2 and 3");
    assert_eq!(d.tree().emit(), TECTONIC);
}

#[test]
fn plain_string_keeps_its_line_break() {
    let src = "a = \"x\ny\"\nb = 1\n";
    assert!(Document::parse(src).is_err());
    let d = Document::parse_with(src, &on()).unwrap();
    assert_eq!(d.diagnostics(), vec![]);
    let v = d.value().unwrap();
    assert_eq!(
        v.get_path(&[crate::Seg::key("a")]),
        Ok(Some(&Value::from("x\ny")))
    );
}

#[test]
fn unclosed_string_still_an_error_and_swallows_the_rest() {
    let src = "a = \"x\nb = 1\n";
    let d = Document::parse_recover_with(src, &on());
    assert!(!d.diagnostics().is_empty());
    assert!(d.diagnostics()[0].message.contains("unterminated string"));
}
