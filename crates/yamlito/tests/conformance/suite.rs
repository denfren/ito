use std::collections::BTreeSet;

use yamlito::Value;

fn json_to_yaml(v: &serde_json::Value) -> Value {
    use serde_json::Value as J;
    match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Float(n.as_f64().expect("a JSON number fits in f64")),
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

/// JSON cannot encode tags, so `in.json` comparisons strip only the
/// `Value::Tagged` wrappers; tags themselves are checked against `test.event`
/// and the decoded value tree below.
fn without_tags(v: &Value) -> Value {
    match v {
        Value::Tagged(_, inner) | Value::Anchored(_, inner) => without_tags(inner),
        Value::Array(items) => Value::Array(items.iter().map(without_tags).collect()),
        Value::Object(pairs) => Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (without_tags(k), without_tags(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

const REJECTED_AT_DECODE: &[(&str, &str)] = &[(
    "QLJ7",
    "tag handle !prefix! is not defined by a %TAG directive",
)];

/// Cases where yamlito's decoded value is reviewed as correct even though it
/// differs strictly from `in.json`, usually because the JSON fixture itself
/// lost information. They must keep differing so stale entries are noticed.
const JSON_ORACLE_DIFFERENCES: &[(&str, &str)] = &[
    (
        "RR7F",
        "in.json orders the keys as `d`, `a`; in.yaml and test.event order them `a`, `d`, \
         and the event stream checks mapping order",
    ),
    (
        "UGM3",
        "in.json writes the YAML floats `450.00` and `2392.00` as JSON integers 450 and 2392",
    ),
];

fn decode(tree: &yamlito::SyntaxTree) -> Result<Vec<Value>, yamlito::ValueError> {
    let options = yamlito::DecodeOptions::default().with_unknown_tags(yamlito::UnknownTags::Keep);
    Value::from_stream_with(tree, &options)
}

fn decode_unexpanded(tree: &yamlito::SyntaxTree) -> Result<Vec<Value>, yamlito::ValueError> {
    let options = yamlito::DecodeOptions::default()
        .with_unknown_tags(yamlito::UnknownTags::Keep)
        .with_expand_aliases(false);
    Value::from_stream_with(tree, &options)
}

fn is_core_schema_tag(tag: &str) -> bool {
    matches!(
        tag.strip_prefix("tag:yaml.org,2002:"),
        Some("str" | "int" | "float" | "bool" | "null" | "map" | "seq")
    )
}

/// Expected decoded `Value::Tagged` names in preorder, derived from the test
/// suite event stream. Core-schema tags are consumed by decoding; `!` forces a
/// string and is not kept as a wrapper.
fn expected_event_tags(event: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for line in event.lines() {
        let tag = if let Some(rest) = line.strip_prefix("=VAL ") {
            let mut rest = rest;
            if let Some(anchor) = rest.strip_prefix('&') {
                let Some((_, after)) = anchor.split_once(' ') else {
                    continue;
                };
                rest = after;
            }
            rest.strip_prefix('<')
                .and_then(|rest| rest.split_once("> "))
                .map(|(tag, _)| tag)
        } else if line.starts_with("+MAP") || line.starts_with("+SEQ") {
            line.split_whitespace()
                .skip(1)
                .find_map(|token| token.strip_prefix('<').and_then(|t| t.strip_suffix('>')))
        } else {
            None
        };
        if let Some(tag) = tag
            && tag != "!"
            && !is_core_schema_tag(tag)
        {
            tags.push(tag.to_string());
        }
    }
    tags
}

fn collect_decoded_tags(value: &Value, tags: &mut Vec<String>) {
    match value {
        Value::Tagged(name, inner) => {
            tags.push(name.clone());
            collect_decoded_tags(inner, tags);
        }
        Value::Anchored(_, inner) => collect_decoded_tags(inner, tags),
        Value::Array(items) => {
            for item in items {
                collect_decoded_tags(item, tags);
            }
        }
        Value::Object(pairs) => {
            for (key, value) in pairs {
                collect_decoded_tags(key, tags);
                collect_decoded_tags(value, tags);
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Alias(_) => {}
    }
}

fn first_line_difference(got: &str, expected: &str) -> String {
    let mut got_lines = got.lines();
    let mut expected_lines = expected.lines();
    let mut line = 1;
    loop {
        match (got_lines.next(), expected_lines.next()) {
            (Some(g), Some(e)) if g == e => line += 1,
            (Some(g), Some(e)) => {
                return format!("line {line}: expected {e:?}, got {g:?}");
            }
            (Some(g), None) => {
                return format!("line {line}: expected end of stream, got {g:?}");
            }
            (None, Some(e)) => {
                return format!("line {line}: expected {e:?}, got end of stream");
            }
            (None, None) => return "streams differ".to_string(),
        }
    }
}

fn check(
    case: &super::common::SuiteCase,
    hard: &mut Vec<String>,
    json_differences_seen: &mut BTreeSet<String>,
) -> Option<&'static str> {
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

    let expected_event = case
        .event
        .as_deref()
        .expect("every suite case has a vendored test.event");
    let got_event = super::common::render_events(&tree);
    if got_event != expected_event {
        hard.push(format!(
            "{}: event stream differs at {}",
            case.id,
            first_line_difference(&got_event, expected_event)
        ));
    }

    match super::common::catch(|| decode_unexpanded(&tree)) {
        Ok(Ok(structured)) => {
            let mut actual_tags = Vec::new();
            for value in &structured {
                collect_decoded_tags(value, &mut actual_tags);
            }
            let expected_tags = expected_event_tags(expected_event);
            if actual_tags != expected_tags {
                hard.push(format!(
                    "{}: decoded tags differ: expected {expected_tags:?}, got {actual_tags:?}",
                    case.id
                ));
            }
        }
        Ok(Err(e)) => hard.push(format!(
            "{}: decode with unexpanded aliases failed: {}",
            case.id, e.message
        )),
        Err(panic) => hard.push(format!(
            "{}: decode with unexpanded aliases panicked: {panic}",
            case.id
        )),
    }

    let Some(json) = &case.json else {
        return None;
    };
    let expected: Vec<Value> = serde_json::Deserializer::from_str(json)
        .into_iter::<serde_json::Value>()
        .map(|v| json_to_yaml(&v.expect("valid JSON fixture")))
        .collect();
    let got: Vec<Value> = docs.iter().map(without_tags).collect();
    if got != expected {
        if JSON_ORACLE_DIFFERENCES.iter().any(|(id, _)| *id == case.id) {
            json_differences_seen.insert(case.id.clone());
        } else {
            return Some("value-mismatch");
        }
    }
    None
}

#[test]
fn yaml_test_suite() {
    let list_path = super::common::tests_dir().join("suite-expected-failures.txt");
    let cases = super::common::suite_cases();

    let mut hard = Vec::new();
    let mut actual = BTreeSet::new();
    let mut json_differences_seen = BTreeSet::new();
    let mut invalid_errors = std::collections::BTreeMap::new();
    for case in &cases {
        if case.invalid {
            let (_, errors) = yamlito::parse_recover(&case.input);
            if let Some(error) = errors.first() {
                let (line, col) = error.line_col(&case.input);
                invalid_errors.insert(
                    case.id.clone(),
                    format!(
                        "{line}:{col} {}",
                        super::common::parse_error_kind_name(&error.kind)
                    ),
                );
            }
        }
        if let Some(kind) = check(case, &mut hard, &mut json_differences_seen) {
            actual.insert(format!("{} {kind}", case.id));
        }
    }
    assert!(hard.is_empty(), "{}", hard.join("\n"));
    let invalid_count = cases.iter().filter(|case| case.invalid).count();
    assert_eq!(
        invalid_errors.len() + REJECTED_AT_DECODE.len(),
        invalid_count,
        "every invalid case needs a parse error golden or a REJECTED_AT_DECODE entry"
    );
    super::common::check_error_golden(
        "suite-errors.txt",
        "# Golden first parse error for every invalid yaml-test-suite case rejected\n\
         # by the parser (QLJ7 is pinned in REJECTED_AT_DECODE), as\n\
         # `<id>\\t<line>:<col> <kind>`. Regenerate with YAMLITO_BLESS=1.\n",
        &invalid_errors,
    );
    let stale: Vec<&str> = JSON_ORACLE_DIFFERENCES
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !json_differences_seen.contains(*id))
        .collect();
    assert!(
        stale.is_empty(),
        "JSON_ORACLE_DIFFERENCES entries no longer differ: {stale:?}"
    );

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
         # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test conformance\n\
         # Kinds: false-reject, false-accept, decode-error, value-mismatch.\n",
        &actual,
        title,
        &format!("{} cases", cases.len()),
    );
}

#[test]
fn no_json_cases_have_pinned_values() {
    let path = super::common::tests_dir().join("no-json-values.txt");
    let text = std::fs::read_to_string(&path).expect("no-json-values.txt is checked in");
    let mut expected = std::collections::BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (id, value) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("{}:{}: expected `<id>\\t<value>`", path.display(), n + 1));
        assert!(
            expected.insert(id.to_string(), value.to_string()).is_none(),
            "{}:{}: duplicate case {id}",
            path.display(),
            n + 1
        );
    }

    let mut actual = std::collections::BTreeMap::new();
    for case in super::common::suite_cases() {
        if case.invalid || case.json.is_some() {
            continue;
        }
        let tree = super::common::catch(|| yamlito::parse(&case.input))
            .unwrap_or_else(|panic| panic!("{} parse panicked: {panic}", case.id))
            .unwrap_or_else(|e| panic!("{} did not parse: {}", case.id, e.message));
        let docs =
            decode(&tree).unwrap_or_else(|e| panic!("{} did not decode: {}", case.id, e.message));
        let value = docs
            .iter()
            .map(|v| format!("{v:?}"))
            .collect::<Vec<_>>()
            .join(" | ");
        actual.insert(case.id.clone(), value);
    }

    assert_eq!(
        actual.len(),
        29,
        "expected 29 valid suite cases without in.json"
    );
    assert_eq!(expected.len(), 29, "no-json-values.txt has 29 cases");
    let new: Vec<&String> = actual
        .keys()
        .filter(|id| !expected.contains_key(*id))
        .collect();
    let stale: Vec<&String> = expected
        .keys()
        .filter(|id| !actual.contains_key(*id))
        .collect();
    let changed: Vec<&String> = actual
        .iter()
        .filter(|(id, value)| expected.get(*id).is_some_and(|e| e != *value))
        .map(|(id, _)| id)
        .collect();
    let mut problems = Vec::new();
    if !new.is_empty() {
        problems.push(format!("new cases without pinned values: {new:?}"));
    }
    if !stale.is_empty() {
        problems.push(format!("pinned cases no longer in the suite: {stale:?}"));
    }
    if !changed.is_empty() {
        problems.push(format!("decoded values changed: {changed:?}"));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn synthetic_case(
    id: &str,
    input: &str,
    json: Option<&str>,
    event: Option<String>,
) -> super::common::SuiteCase {
    let event = event.unwrap_or_else(|| {
        let tree = yamlito::parse(input).expect("synthetic input parses");
        super::common::render_events(&tree)
    });
    super::common::SuiteCase {
        id: id.to_string(),
        title: id.to_string(),
        input: input.to_string(),
        invalid: false,
        json: json.map(str::to_string),
        event: Some(event),
    }
}

#[test]
fn suite_oracle_rejects_json_normalisation() {
    // Mapping order is part of the decoded value.
    let mut hard = Vec::new();
    let mut seen = BTreeSet::new();
    let reversed = synthetic_case("order", "a: 1\nb: 2\n", Some(r#"{"b": 2, "a": 1}"#), None);
    assert_eq!(
        check(&reversed, &mut hard, &mut seen),
        Some("value-mismatch")
    );
    assert!(hard.is_empty(), "{hard:?}");
    let ordered = synthetic_case("ordered", "a: 1\nb: 2\n", Some(r#"{"a": 1, "b": 2}"#), None);
    assert_eq!(check(&ordered, &mut hard, &mut seen), None);

    // Integral floats are not integers.
    let float = synthetic_case("float", "k: 450.00\n", Some(r#"{"k": 450}"#), None);
    assert_eq!(check(&float, &mut hard, &mut seen), Some("value-mismatch"));
    let int = synthetic_case("int", "k: 450\n", Some(r#"{"k": 450}"#), None);
    assert_eq!(check(&int, &mut hard, &mut seen), None);

    // Integer and null keys are not stringified.
    let int_key = synthetic_case("int-key", "? 1\n: a\n", Some(r#"{"1": "a"}"#), None);
    assert_eq!(
        check(&int_key, &mut hard, &mut seen),
        Some("value-mismatch")
    );
    let null_key = synthetic_case("null-key", "? \n: a\n", Some(r#"{"": "a"}"#), None);
    assert_eq!(
        check(&null_key, &mut hard, &mut seen),
        Some("value-mismatch")
    );
    assert!(hard.is_empty(), "{hard:?}");
}

#[test]
fn suite_oracle_checks_events_and_decoded_tags() {
    let mut hard = Vec::new();
    let mut seen = BTreeSet::new();

    let tagged = synthetic_case("tagged", "!foo bar\n", Some(r#""bar""#), None);
    assert_eq!(check(&tagged, &mut hard, &mut seen), None);
    assert!(hard.is_empty(), "{hard:?}");

    // The event stream pins mapping order.
    let input = "a: 1\nb: 2\n";
    let reversed_event = Some(
        "+STR\n+DOC\n+MAP\n=VAL :b\n=VAL :2\n=VAL :a\n=VAL :1\n-MAP\n-DOC\n-STR\n".to_string(),
    );
    let event_only = synthetic_case(
        "event-order",
        input,
        Some(r#"{"a": 1, "b": 2}"#),
        reversed_event,
    );
    let _ = check(&event_only, &mut hard, &mut seen);
    assert!(
        hard.iter()
            .any(|message| message.contains("event stream differs")),
        "{hard:?}"
    );
    hard.clear();

    // A wrong resolved tag name in the decoded value is caught even though
    // JSON cannot represent tags.
    let wrong_event =
        Some("+STR\n+DOC\n=VAL <tag:yaml.org,2002:str> :bar\n-DOC\n-STR\n".to_string());
    let wrong_tag = synthetic_case("wrong-tag", "!foo bar\n", Some(r#""bar""#), wrong_event);
    let _ = check(&wrong_tag, &mut hard, &mut seen);
    assert!(
        hard.iter()
            .any(|message| message.contains("decoded tags differ")),
        "{hard:?}"
    );
}
