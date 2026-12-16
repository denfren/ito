use std::collections::BTreeSet;

use yamlito::Value;

fn json_to_yaml(v: &serde_json::Value) -> Value {
    use serde_json::Value as J;
    match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Float(n.as_f64().unwrap()),
        },
        J::String(s) => Value::String(s.clone()),
        J::Array(items) => Value::Array(items.iter().map(json_to_yaml).collect()),
        J::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (Value::String(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

fn json_key(key: &Value) -> String {
    match key {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(_) | Value::Integer(_) | Value::Float(_) => {
            key.canonical_scalar_text().unwrap()
        }
        Value::Array(_) | Value::Object(_) => format!("{key:?}"),

        Value::Tagged(..) | Value::Anchored(..) | Value::Alias(_) => format!("{key:?}"),
    }
}

fn sort_keys(v: &Value) -> Value {
    match v {
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => Value::Integer(*f as i64),
        Value::Array(items) => Value::Array(items.iter().map(sort_keys).collect()),
        Value::Object(pairs) => {
            let mut sorted: Vec<(String, Value)> = pairs
                .iter()
                .map(|(k, v)| (json_key(k), sort_keys(v)))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(sorted.into_iter().map(|(k, v)| (k.into(), v)).collect())
        }
        other => other.clone(),
    }
}

const REJECTED_AT_DECODE: &[(&str, &str)] = &[(
    "QLJ7",
    "tag handle !prefix! is not defined by a %TAG directive",
)];

fn decode(tree: &yamlito::SyntaxTree) -> Result<Vec<Value>, yamlito::ValueError> {
    let mut options = yamlito::DecodeOptions::default();
    options.unknown_tags = yamlito::UnknownTags::Ignore;
    Value::from_stream_with(tree, &options)
}

fn check(case: &super::common::SuiteCase, hard: &mut Vec<String>) -> Option<&'static str> {
    let parsed = super::common::catch(|| yamlito::parse_recover(&case.input));
    let (tree, errors) = match parsed {
        Ok(result) => result,
        Err(panic) => {
            hard.push(format!("{}: parse panicked: {panic}", case.id));
            return None;
        }
    };
    if tree.emit() != case.input {
        hard.push(format!("{}: emit() != input", case.id));
    }

    let at_decode = REJECTED_AT_DECODE.iter().find(|(id, _)| *id == case.id);
    match (case.invalid, errors.is_empty()) {
        (true, false) => {
            if at_decode.is_some() {
                hard.push(format!(
                    "{}: rejected by the parser; remove it from REJECTED_AT_DECODE",
                    case.id
                ));
            }
            return None;
        }
        (true, true) => {
            let Some((_, message)) = at_decode else {
                return Some("false-accept");
            };
            return match super::common::catch(|| decode(&tree)) {
                Ok(Err(e)) if e.message.contains(message) => None,
                Ok(_) => Some("false-accept"),
                Err(panic) => {
                    hard.push(format!("{}: decode panicked: {panic}", case.id));
                    None
                }
            };
        }
        (false, false) => return Some("false-reject"),
        (false, true) => {}
    }

    let docs = match super::common::catch(|| decode(&tree)) {
        Ok(Ok(docs)) => docs,
        Ok(Err(_)) => return Some("decode-error"),
        Err(panic) => {
            hard.push(format!("{}: decode panicked: {panic}", case.id));
            return None;
        }
    };
    let Some(json) = &case.json else {
        return None;
    };
    let expected: Vec<Value> = serde_json::Deserializer::from_str(json)
        .into_iter::<serde_json::Value>()
        .map(|v| sort_keys(&json_to_yaml(&v.expect("valid JSON fixture"))))
        .collect();
    let got: Vec<Value> = docs.iter().map(sort_keys).collect();
    if super::common::same_value(&expected, &got) {
        None
    } else {
        Some("value-mismatch")
    }
}

#[test]
fn yaml_test_suite() {
    let list_path = super::common::tests_dir().join("suite-expected-failures.txt");
    let cases = super::common::suite_cases();

    let mut hard = Vec::new();
    let mut actual = BTreeSet::new();
    for case in &cases {
        if let Some(kind) = check(case, &mut hard) {
            actual.insert(format!("{} {kind}", case.id));
        }
    }
    assert!(hard.is_empty(), "{}", hard.join("\n"));

    let title = |entry: &str| {
        let id = entry.split(' ').next().unwrap();
        let case = cases.iter().find(|c| c.id == id);
        format!(
            "{entry}  [{}]",
            case.map(|c| c.title.as_str()).unwrap_or("unknown case")
        )
    };
    ito_testkit::check_list_with(
        "YAMLITO_BLESS",
        &list_path,
        "# yaml-test-suite cases that fail today, as `<id> <kind>`.\n\
         # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test suite\n\
         # Kinds: false-reject, false-accept, decode-error, value-mismatch.\n",
        &actual,
        title,
        &format!("{} cases", cases.len()),
    );
}
