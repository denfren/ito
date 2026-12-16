use hclito::Value;

fn to_json(v: &Value) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        Value::Null => J::Null,
        Value::Bool(b) => J::Bool(*b),
        Value::Number(n) => n
            .as_i64()
            .map(J::from)
            .unwrap_or_else(|| J::from(n.as_f64())),
        Value::String(s) => J::String(s.clone()),
        Value::Array(a) => J::Array(a.iter().map(to_json).collect()),
        Value::Object(o) => J::Object(o.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()),
    }
}

const VALID_BODIES: &[&str] = &[
    "a = 1\n",
    "a = 1",
    "a = 1\nb = \"x\"\n",
    "a {\n b = 1\n}\n",
    "a { b = 1 }\n",
    "a {}\n",
    "a \"l\" \"m\" {\n}\n",
    "a = [1, 2,]\n",
    "a = [\n 1,\n 2\n]\n",
    "a = {\n b = 1\n c : 2\n}\n",
    "a = {b = 1, c = 2}\n",
    "a = <<EOT\nhi\nEOT\n",
    "a = <<-EOT\n  hi\n  EOT\n",
    "a = \"${b}\"\n",
    "a = b.c[0].d\n",
    "a = b.0.c\n",
    "a = b[*].c\n",
    "a = b.*.c\n",
    "a = f(1, 2...)\n",
    "a = [for x in y : x if x]\n",
    "a = {for k, v in y : k => v...}\n",
    "a = b ? c : d\n",
    "a = -b + !c\n",
    "a = (1 + 2) * 3\n",
    "# c\na = 1 // d\n/* e */\n",
    "a = 1e3\n",
    "a = \"\\u00e9\\U0001F600\\n\"\n",
    "a = \"$${x} %%{y}\"\n",
    "a = \"%{ if x }a%{ else }b%{ endif }\"\n",
    "a = \"%{ for x in y }${x}%{ endfor }\"\n",
    "a = [\n  1, # one\n  2,\n]\n",
    "a = true\nb = null\nc = false\n",
    "a = foo-bar\n",
    "a = 1 == 2 && 3 != 4 || 5 <= 6\n",
];

const INVALID_BODIES: &[&str] = &[
    "a = \n",
    "a = (\n",
    "a = [1, 2\n",
    "a { b = 1 c = 2 }\n",
    "a {\n b = 1 }\n",
    "a = 1 b = 2\n",
    "}\n",
    "a = <<EOT\nnever\n",
    "a { b {} }\n",
    "a = 1 +\n",
    "a = {b = 1 c = 2}\n",
    "a = \"\\q\"\n",
    "a = 1 ?\n",
    "= 1\n",
    "a b\n",
    "a = [1 2]\n",
    "a = f(1 2)\n",
];

#[test]
fn accepts_what_hcl_rs_accepts() {
    for src in VALID_BODIES {
        assert!(
            hcl::parse(src).is_ok(),
            "oracle rejects {src:?}: test corpus is wrong"
        );
        let d = hclito::Document::parse_recover(src);
        assert!(
            d.diagnostics().is_empty(),
            "hclito rejects {src:?}: {:?}",
            d.diagnostics()
        );
    }
}

#[test]
fn rejects_what_hcl_rs_rejects() {
    for src in INVALID_BODIES {
        assert!(
            hcl::parse(src).is_err(),
            "oracle accepts {src:?}: test corpus is wrong"
        );
        assert!(
            !hclito::Document::parse_recover(src)
                .diagnostics()
                .is_empty(),
            "hclito accepts {src:?}"
        );
    }
}

#[test]
fn literal_bodies_decode_like_hcl_rs() {
    for src in [
        "a = 1\nb = \"x\"\nc = [1, 2.5, true, null]\nd = {e = \"f\", g = [1]}\n",
        "a = -1\nb = 1e3\nc = \"\\u00e9\\n\\t\\\\\"\n",
        "a = \"$${x}\"\n",
        "a = <<EOT\nhello\n  world\nEOT\n",
        "a = <<-EOT\n    hello\n      world\n    EOT\n",
        "a {\n b = 1\n}\n",
        "a \"x\" {\n b = 1\n}\na \"y\" {\n b = 2\n}\n",
        "a \"x\" \"z\" {\n b = 1\n}\n",
        "a {\n b = 1\n}\na {\n b = 2\n}\n",
        "a = {\"quoted key\" = 1, bare = 2}\n",
    ] {
        let want: serde_json::Value =
            hcl::from_str(src).unwrap_or_else(|e| panic!("oracle {src:?}: {e}"));
        let got = Value::parse(src).unwrap_or_else(|e| panic!("hclito {src:?}: {e}"));
        assert_eq!(to_json(&got), want, "{src:?}");
    }
}

#[test]
fn non_literals_are_decode_errors_not_guesses() {
    for src in [
        "a = var.x\n",
        "a = 1 + 2\n",
        "a = f(1)\n",
        "a = \"${x}\"\n",
        "a = [for x in y : x]\n",
        "a = b ? 1 : 2\n",
        "a = !true\n",
        "a = <<EOT\n${x}\nEOT\n",
    ] {
        assert!(
            hclito::Document::parse_recover(src)
                .diagnostics()
                .is_empty(),
            "{src:?} is valid HCL"
        );
        assert!(Value::parse(src).is_err(), "{src:?} must not decode");
    }
}

#[test]
fn duplicate_attribute_and_block_clash_are_errors() {
    assert!(Value::parse("a = 1\na = 2\n").is_err());
    assert!(Value::parse("a = 1\na {}\n").is_err());
    assert!(Value::parse("a {}\na \"x\" {}\n").is_err());
}
