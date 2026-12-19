use std::collections::BTreeSet;

use yamlito::Value;

const HEADER: &str = "# Inputs where yamlito and a reference parser disagree, as `<input> <kind>`.\n\
    # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test conformance\n\
    # Kinds: accept-vs-saphyr, reject-vs-saphyr, accept-vs-libyaml,\n\
    # reject-vs-libyaml (yamlito accepts / rejects, the reference does the\n\
    # opposite), value-vs-libyaml (both accept, values differ),\n\
    # decode-vs-libyaml (both parse, libyaml decodes but yamlito's decode fails).\n";

fn saphyr_accepts(text: &str) -> bool {
    use saphyr::LoadableYamlNode;
    super::common::catch(|| saphyr::Yaml::load_from_str(text).is_ok()).unwrap_or(false)
}

fn libyaml_docs(text: &str) -> Option<Vec<serde_yaml_ng::Value>> {
    use serde::Deserialize;
    super::common::catch(|| {
        serde_yaml_ng::Deserializer::from_str(text)
            .map(serde_yaml_ng::Value::deserialize)
            .collect::<Result<Vec<_>, _>>()
            .ok()
    })
    .ok()
    .flatten()
}

fn float_bits(f: f64) -> u64 {
    if f.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        f.to_bits()
    }
}

fn tag_key(tag: &str) -> String {
    tag.strip_prefix('!').unwrap_or(tag).to_string()
}

/// Order-sensitive value tree: mappings are vectors of pairs, integers and
/// floats stay distinct, and tags/non-string keys are represented instead of
/// being dropped.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(u64),
    Str(String),
    Seq(Vec<Val>),
    Map(Vec<(Val, Val)>),
    Tagged(String, Box<Val>),
    Other(String),
}

fn from_yamlito(value: &Value) -> Val {
    match value {
        Value::Null => Val::Null,
        Value::Bool(b) => Val::Bool(*b),
        Value::Integer(i) => Val::Int(*i),
        Value::Float(f) => Val::Float(float_bits(*f)),
        Value::String(s) => Val::Str(s.clone()),
        Value::Array(items) => Val::Seq(items.iter().map(from_yamlito).collect()),
        Value::Object(pairs) => Val::Map(
            pairs
                .iter()
                .map(|(k, v)| (from_yamlito(k), from_yamlito(v)))
                .collect(),
        ),
        Value::Tagged(tag, inner) => Val::Tagged(tag_key(tag), Box::new(from_yamlito(inner))),
        Value::Anchored(_, inner) => from_yamlito(inner),
        Value::Alias(name) => Val::Other(format!("alias {name}")),
    }
}

fn from_serde(value: &serde_yaml_ng::Value) -> Val {
    use serde_yaml_ng::Value as S;
    match value {
        S::Null => Val::Null,
        S::Bool(b) => Val::Bool(*b),
        S::Number(n) => {
            if let Some(i) = n.as_i64() {
                Val::Int(i)
            } else if let Some(u) = n.as_u64() {
                Val::Uint(u)
            } else {
                Val::Float(float_bits(n.as_f64().unwrap_or(f64::NAN)))
            }
        }
        S::String(s) => Val::Str(s.clone()),
        S::Sequence(items) => Val::Seq(items.iter().map(from_serde).collect()),
        S::Mapping(map) => Val::Map(
            map.iter()
                .map(|(k, v)| (from_serde(k), from_serde(v)))
                .collect(),
        ),
        S::Tagged(tagged) => Val::Tagged(
            tag_key(&tagged.tag.to_string()),
            Box::new(from_serde(&tagged.value)),
        ),
    }
}

fn compare(id: &str, text: &str, actual: &mut BTreeSet<String>, hard: &mut Vec<String>) {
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
    if let (true, Some(theirs)) = (accepts, &libyaml) {
        match super::common::catch(|| Value::from_stream(&parsed.0)) {
            Err(panic) => hard.push(format!("{id}: decode panicked: {panic}: {text:?}")),
            Ok(Err(_)) => note("decode-vs-libyaml"),
            Ok(Ok(docs)) => {
                let ours: Vec<Val> = docs.iter().map(from_yamlito).collect();
                let theirs: Vec<Val> = theirs.iter().map(from_serde).collect();
                if ours != theirs {
                    note("value-vs-libyaml");
                }
            }
        }
    }
}

#[test]
fn differential() {
    std::panic::set_hook(Box::new(|_| {}));
    let mut actual = BTreeSet::new();
    let mut hard = Vec::new();
    let mut total = 0;
    for case in super::common::suite_cases() {
        total += 1;
        compare(
            &format!("suite/{}", case.id),
            &case.input,
            &mut actual,
            &mut hard,
        );
    }
    for file in super::common::corpus::corpus_files() {
        if let Some(text) = file.text() {
            total += 1;
            compare(&format!("corpus/{}", file.id), text, &mut actual, &mut hard);
        }
    }
    let _ = std::panic::take_hook();
    assert!(hard.is_empty(), "{}", hard.join("\n"));
    super::common::corpus::check_list("differential-expected.txt", HEADER, &actual, total);
}
