use std::collections::BTreeSet;

use jsonito::{Value, parse};
use serde_json::{Map, Value as Sv};

fn to_serde(j: &Value) -> Sv {
    match j {
        Value::Null => Sv::Null,
        Value::Bool(b) => Sv::Bool(*b),
        Value::Number(s) => {
            serde_json::from_str(s.spelling()).expect("number spelling is valid JSON")
        }
        Value::String(s) => Sv::String(s.clone()),
        Value::Array(a) => Sv::Array(a.iter().map(to_serde).collect()),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, v) in o {
                m.insert(k.clone(), to_serde(v));
            }
            Sv::Object(m)
        }
    }
}

fn ord(v: &Sv) -> String {
    serde_json::to_string(v).expect("a serde_json value always serializes")
}

fn differences(bytes: &[u8]) -> Option<&'static str> {
    let theirs = serde_json::from_slice::<Sv>(bytes).ok();
    let ours = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| parse(s).ok().map(|t| (s, t)));
    match (ours, theirs) {
        (None, None) => None,
        (Some(_), None) => Some("accept-vs-reject"),
        (None, Some(_)) => Some("reject-vs-accept"),
        (Some((_, tree)), Some(theirs)) => match Value::from_tree(&tree) {
            Ok(j) if ord(&to_serde(&j)) == ord(&theirs) => None,
            _ => Some("value"),
        },
    }
}

#[test]
fn fixtures_match_serde_json() {
    let all = super::common::fixtures();
    let actual = super::common::with_big_stack(move || {
        all.iter()
            .filter_map(|(id, bytes)| differences(bytes).map(|k| format!("{id} {k}")))
            .collect::<BTreeSet<_>>()
    });
    super::common::check_expected(
        "differential-expected-differences.txt",
        "# Fixtures where jsonito and serde_json disagree, as `<fixture> <kind>`.\n\
         # Generated: JSONITO_BLESS=1 cargo test -p jsonito --test conformance\n\
         # Kinds: accept-vs-reject (jsonito accepts), reject-vs-accept, value.\n",
        actual,
    );
}
