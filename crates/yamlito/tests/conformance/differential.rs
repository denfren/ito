use std::collections::BTreeSet;

use serde_json::Value as Json;
use yamlito::Value;

const HEADER: &str = "# Inputs where yamlito and a reference parser disagree, as `<input> <kind>`.\n\
    # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test conformance\n\
    # Kinds: accept-vs-saphyr, reject-vs-saphyr, accept-vs-libyaml,\n\
    # reject-vs-libyaml (yamlito accepts / rejects, the reference does the\n\
    # opposite), value-vs-libyaml (both accept, values differ).\n";

fn saphyr_accepts(text: &str) -> bool {
    use saphyr::LoadableYamlNode;
    super::common::catch(|| saphyr::Yaml::load_from_str(text).is_ok()).unwrap_or(false)
}

fn libyaml_docs(text: &str) -> Option<Vec<Json>> {
    use serde::Deserialize;
    super::common::catch(|| {
        serde_yaml_ng::Deserializer::from_str(text)
            .map(Json::deserialize)
            .collect::<Result<Vec<_>, _>>()
            .ok()
    })
    .ok()
    .flatten()
}

fn to_json(v: &Value) -> Option<Json> {
    Some(match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Integer(i) => Json::from(*i),
        Value::Float(f) => Json::Number(serde_json::Number::from_f64(*f)?),
        Value::String(s) => Json::String(s.clone()),
        Value::Array(items) => Json::Array(items.iter().map(to_json).collect::<Option<_>>()?),
        Value::Object(pairs) => {
            let mut map = serde_json::Map::new();
            for (k, v) in pairs {
                let Value::String(k) = k else { return None };

                if map.insert(k.clone(), to_json(v)?).is_some() {
                    return None;
                }
            }
            Json::Object(map)
        }
        _ => return None,
    })
}

fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn compare(id: &str, text: &str, actual: &mut BTreeSet<String>) {
    let parsed = super::common::catch(|| yamlito::parse_recover(text))
        .expect("parse does not panic (see suite, corpus)");
    let accepts = parsed.1.is_empty();
    let mut note = |kind: &str| {
        actual.insert(format!("{id} {kind}"));
    };

    let saphyr = saphyr_accepts(text);
    if accepts != saphyr {
        note(if accepts {
            "accept-vs-saphyr"
        } else {
            "reject-vs-saphyr"
        });
    }
    let libyaml = libyaml_docs(text);
    if accepts != libyaml.is_some() {
        note(if accepts {
            "accept-vs-libyaml"
        } else {
            "reject-vs-libyaml"
        });
    }
    if let (true, Some(theirs)) = (accepts, &libyaml)
        && let Ok(Ok(docs)) = super::common::catch(|| Value::from_stream(&parsed.0))
        && let Some(ours) = docs.iter().map(to_json).collect::<Option<Vec<_>>>()
        && (ours.len() != theirs.len() || !ours.iter().zip(theirs).all(|(a, b)| same(a, b)))
    {
        note("value-vs-libyaml");
    }
}

#[test]
fn differential() {
    std::panic::set_hook(Box::new(|_| {}));
    let mut actual = BTreeSet::new();
    let mut total = 0;
    for case in super::common::suite_cases() {
        total += 1;
        compare(&format!("suite/{}", case.id), &case.input, &mut actual);
    }
    for file in super::common::corpus::corpus_files() {
        if let Some(text) = file.text() {
            total += 1;
            compare(&format!("corpus/{}", file.id), text, &mut actual);
        }
    }
    let _ = std::panic::take_hook();
    super::common::corpus::check_list("differential-expected.txt", HEADER, &actual, total);
}
