#![allow(dead_code)]

use serde_json::{Map, Value as Json, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

pub const SPEC_LIST: &str = "files-toml-1.1.0";

pub fn corpus_dir() -> PathBuf {
    ito_testkit::tests_dir!().join("fixtures/toml-test")
}

#[derive(Debug, Clone)]
pub struct Case {
    pub id: String,
    pub valid: bool,
    pub toml: Vec<u8>,

    pub expected: Option<Json>,
}

pub fn cases() -> Vec<Case> {
    let dir = corpus_dir();
    let list = std::fs::read_to_string(dir.join(SPEC_LIST)).unwrap();
    let mut out = Vec::new();
    for line in list.lines().map(str::trim).filter(|l| l.ends_with(".toml")) {
        let valid = line.starts_with("valid/");
        assert!(
            valid || line.starts_with("invalid/"),
            "unexpected entry {line}"
        );
        let toml = std::fs::read(dir.join(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
        let expected = valid.then(|| {
            let p = dir.join(line.replace(".toml", ".json"));
            let s = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"));
            serde_json::from_str(&s).unwrap_or_else(|e| panic!("{p:?}: {e}"))
        });
        out.push(Case {
            id: line.to_string(),
            valid,
            toml,
            expected,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(out.len(), 681, "toml-test 1.1 fixture count changed");
    assert_eq!(out.iter().filter(|c| c.valid).count(), 214);
    assert_eq!(out.iter().filter(|c| !c.valid).count(), 467);
    out
}

#[derive(Debug)]
pub enum Outcome {
    Accepted(Json),

    Rejected(String),

    Unimplemented,
}

pub fn tomlito_decode(src: &[u8]) -> Outcome {
    let Ok(s) = std::str::from_utf8(src) else {
        return Outcome::Rejected("invalid UTF-8".into());
    };
    let tree = match tomlito::parse(s) {
        Ok(t) => t,
        Err(e) => return Outcome::Rejected(e.to_string()),
    };
    assert_eq!(tree.emit(), s, "round-trip");
    match tomlito::Value::from_tree(&tree) {
        Ok(v) => Outcome::Accepted(tag_tomlito(&v)),
        Err(e) => Outcome::Rejected(e.to_string()),
    }
}

pub fn tag_tomlito(v: &tomlito::Value) -> Json {
    use tomlito::{DatetimeKind as K, Value as V};
    match v {
        V::String(s) => json!({"type": "string", "value": s}),
        V::Integer(i) => json!({"type": "integer", "value": i.value().to_string()}),
        V::Float(f) => {
            let x = f.value();
            let s = if x.is_nan() {
                "nan".to_string()
            } else {
                format!("{x:?}")
            };
            json!({"type": "float", "value": s})
        }
        V::Bool(b) => json!({"type": "bool", "value": b.to_string()}),
        V::Datetime(d) => {
            let ty = match d.kind() {
                K::OffsetDateTime => "datetime",
                K::LocalDateTime => "datetime-local",
                K::LocalDate => "date-local",
                K::LocalTime => "time-local",
            };
            json!({"type": ty, "value": d.to_string()})
        }
        V::Array(a) => Json::Array(a.iter().map(tag_tomlito).collect()),
        V::Table(t) => Json::Object(
            t.iter()
                .map(|(k, v)| (k.to_string(), tag_tomlito(v)))
                .collect(),
        ),
    }
}

pub fn known_failures_path(file: &str) -> std::path::PathBuf {
    ito_testkit::tests_dir!().join("known-failures").join(file)
}

pub fn check_known_failures(
    file: &str,
    header: &str,
    actual: &BTreeSet<String>,
    checked: usize,
    expected_min: usize,
) {
    ito_testkit::check_list_checked(
        "TOMLITO_BLESS",
        &known_failures_path(file),
        header,
        actual,
        checked,
        expected_min,
    );
}

pub fn oracle_decode(src: &[u8]) -> Outcome {
    let Ok(s) = std::str::from_utf8(src) else {
        return Outcome::Rejected("invalid UTF-8".into());
    };
    match s.parse::<toml::Table>() {
        Ok(t) => Outcome::Accepted(tag_table(&t)),
        Err(e) => Outcome::Rejected(e.to_string()),
    }
}

fn tag_table(t: &toml::Table) -> Json {
    Json::Object(
        t.iter()
            .map(|(k, v)| (k.clone(), tag(v)))
            .collect::<Map<_, _>>(),
    )
}

fn tag(v: &toml::Value) -> Json {
    use toml::Value as V;
    match v {
        V::String(s) => json!({"type": "string", "value": s}),
        V::Integer(i) => json!({"type": "integer", "value": i.to_string()}),
        V::Float(f) => json!({"type": "float", "value": f.to_string()}),
        V::Boolean(b) => json!({"type": "bool", "value": b.to_string()}),
        V::Datetime(d) => {
            let ty = match (d.date.is_some(), d.time.is_some(), d.offset.is_some()) {
                (true, true, true) => "datetime",
                (true, true, false) => "datetime-local",
                (true, false, _) => "date-local",
                _ => "time-local",
            };
            json!({"type": ty, "value": d.to_string()})
        }
        V::Array(a) => Json::Array(a.iter().map(tag).collect()),
        V::Table(t) => tag_table(t),
    }
}

pub fn normalize(v: &Json) -> Json {
    match v {
        Json::Object(m)
            if m.len() == 2
                && m.get("type").is_some_and(Json::is_string)
                && m.contains_key("value") =>
        {
            let ty = m["type"].as_str().unwrap_or_default();
            let val = m["value"].as_str().unwrap_or_default();
            let val = match ty {
                "float" => match val.parse::<f64>() {
                    Ok(f) if f.is_nan() => "nan".to_string(),
                    Ok(f) => format!("{f:?}"),
                    Err(_) => val.to_string(),
                },
                "datetime" | "datetime-local" | "date-local" | "time-local" => {
                    normalize_datetime(val)
                }
                _ => val.to_string(),
            };
            json!({"type": ty, "value": val})
        }
        Json::Object(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
        Json::Array(a) => Json::Array(a.iter().map(normalize).collect()),
        other => other.clone(),
    }
}

pub fn judge(case: &Case, outcome: &Outcome) -> Option<String> {
    match (case.valid, outcome) {
        (_, Outcome::Unimplemented) => Some("unimplemented".into()),
        (true, Outcome::Rejected(e)) => Some(format!("valid input rejected: {e}")),
        (true, Outcome::Accepted(got)) => {
            let want = case.expected.as_ref().unwrap();
            (normalize(got) != normalize(want))
                .then(|| "decoded value differs from expected".into())
        }
        (false, Outcome::Accepted(_)) => Some("invalid input accepted".into()),
        (false, Outcome::Rejected(_)) => None,
    }
}

pub fn run_corpus(name: &str, decode: impl Fn(&[u8]) -> Outcome) {
    let known = ito_testkit::read_list(&known_failures_path(name));
    let all = cases();
    let mut failing = BTreeSet::new();
    for c in &all {
        if let Some(why) = judge(c, &decode(&c.toml)) {
            if !known.contains(&c.id) {
                eprintln!("NEW FAILURE {}: {why}", c.id);
            }
            failing.insert(c.id.clone());
        }
    }
    let total = all.len();
    assert_eq!(total, 681, "toml-test 1.1 fixture count changed");
    let valid = all.iter().filter(|c| c.valid).count();
    eprintln!(
        "{name}: {} of {total} cases pass ({valid} valid, {} invalid); {} known failures",
        total - failing.len(),
        total - valid,
        known.len()
    );
    check_known_failures(
        name,
        &format!(
            "# Known failures for `{name}` against toml-test ({SPEC_LIST}).\n\
             # One corpus-relative path per line. Regenerate: TOMLITO_BLESS=1 cargo test --test conformance\n"
        ),
        &failing,
        total,
        681,
    );
}

fn normalize_datetime(v: &str) -> String {
    let v = v.replace([' ', 't'], "T").replace('z', "Z");
    let (date, rest) = match v.split_once('T') {
        Some((d, r)) => (format!("{d}T"), r.to_string()),
        None if v.contains(':') => (String::new(), v),
        None => return v,
    };

    let at = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
    let (time, offset) = rest.split_at(at);
    let (hms, frac) = match time.split_once('.') {
        Some((h, f)) => (h.to_string(), f.trim_end_matches('0').to_string()),
        None => (time.to_string(), String::new()),
    };
    let hms = if hms.len() == 5 {
        format!("{hms}:00")
    } else {
        hms
    };
    let frac = if frac.is_empty() {
        frac
    } else {
        format!(".{frac}")
    };
    format!("{date}{hms}{frac}{offset}")
}
