use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use yamlito::Value;

const HEADER: &str = "# Value differences between yamlito and the saphyr/serde_yaml_ng consensus,\n\
# as `<id> <kind> -- <reviewed reason>`.\n\
# A case is compared only when saphyr and serde_yaml_ng both accept it and\n\
# their decoded trees agree exactly (order, integer vs float, keys and tags).\n\
# Kinds: parse-error, decode-error, value-mismatch.\n\
# Regenerate candidates with YAMLITO_VALUE_DIFF_DUMP=/tmp/value-diff.txt, then\n\
# review every entry and supply a reason.\n";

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

fn saphyr_tag(tag: &saphyr::Tag) -> String {
    let name = if tag.handle == "!" {
        format!("!{}", tag.suffix)
    } else if tag.handle.is_empty() {
        tag.suffix.clone()
    } else {
        format!("{}{}", tag.handle, tag.suffix)
    };
    tag_key(&name)
}

fn from_saphyr(yaml: &saphyr::Yaml<'_>) -> Val {
    use saphyr::{Scalar, Yaml};
    match yaml {
        Yaml::Value(scalar) => match scalar {
            Scalar::Null => Val::Null,
            Scalar::Boolean(b) => Val::Bool(*b),
            Scalar::Integer(i) => Val::Int(*i),
            Scalar::FloatingPoint(f) => Val::Float(float_bits(f.0)),
            Scalar::String(s) => Val::Str(s.to_string()),
        },
        Yaml::Sequence(items) => Val::Seq(items.iter().map(from_saphyr).collect()),
        Yaml::Mapping(map) => Val::Map(
            map.iter()
                .map(|(k, v)| (from_saphyr(k), from_saphyr(v)))
                .collect(),
        ),
        Yaml::Tagged(tag, inner) => Val::Tagged(saphyr_tag(tag), Box::new(from_saphyr(inner))),
        Yaml::Representation(text, _, _) => Val::Other(format!("representation {text:?}")),
        Yaml::Alias(id) => Val::Other(format!("alias {id}")),
        Yaml::BadValue => Val::Other("badvalue".into()),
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

fn from_json(value: &serde_json::Value) -> Val {
    use serde_json::Value as J;
    match value {
        J::Null => Val::Null,
        J::Bool(b) => Val::Bool(*b),
        J::Number(n) => {
            if let Some(i) = n.as_i64() {
                Val::Int(i)
            } else if let Some(u) = n.as_u64() {
                Val::Uint(u)
            } else {
                Val::Float(float_bits(n.as_f64().unwrap_or(f64::NAN)))
            }
        }
        J::String(s) => Val::Str(s.clone()),
        J::Array(items) => Val::Seq(items.iter().map(from_json).collect()),
        J::Object(map) => Val::Map(
            map.iter()
                .map(|(k, v)| (Val::Str(k.clone()), from_json(v)))
                .collect(),
        ),
    }
}

fn saphyr_docs(text: &str) -> Option<Vec<Val>> {
    use saphyr::LoadableYamlNode;
    super::common::catch(|| {
        saphyr::Yaml::load_from_str(text)
            .ok()
            .map(|docs| docs.iter().map(from_saphyr).collect())
    })
    .ok()
    .flatten()
}

fn serde_docs(text: &str) -> Option<Vec<Val>> {
    super::common::catch(|| {
        serde_yaml_ng::Deserializer::from_str(text)
            .map(serde_yaml_ng::Value::deserialize)
            .collect::<Result<Vec<_>, _>>()
            .ok()
            .map(|docs| docs.iter().map(from_serde).collect())
    })
    .ok()
    .flatten()
}

fn json_docs(text: &str) -> Option<Vec<Val>> {
    serde_json::Deserializer::from_str(text)
        .into_iter::<serde_json::Value>()
        .map(|doc| doc.ok().map(|v| from_json(&v)))
        .collect()
}

enum Outcome {
    Skipped,

    Agreed,

    Diff(&'static str),

    Panic(String),
}

fn compare(text: &str) -> Outcome {
    let Some(saphyr) = saphyr_docs(text) else {
        return Outcome::Skipped;
    };
    let Some(serde) = serde_docs(text) else {
        return Outcome::Skipped;
    };
    if saphyr != serde {
        return Outcome::Skipped;
    }

    match super::common::catch(|| yamlito::parse_recover(text)) {
        Err(panic) => Outcome::Panic(format!("parse panicked: {panic}")),
        Ok((_tree, errors)) if !errors.is_empty() => Outcome::Diff("parse-error"),
        Ok((tree, _)) => match super::common::catch(|| Value::from_stream(&tree)) {
            Err(panic) => Outcome::Panic(format!("decode panicked: {panic}")),
            Ok(Err(_)) => Outcome::Diff("decode-error"),
            Ok(Ok(docs)) => {
                let ours: Vec<Val> = docs.iter().map(from_yamlito).collect();
                if ours == saphyr {
                    Outcome::Agreed
                } else {
                    Outcome::Diff("value-mismatch")
                }
            }
        },
    }
}

fn normalize_for_json(v: Val) -> Val {
    match v {
        Val::Tagged(_, inner) => normalize_for_json(*inner),
        Val::Seq(items) => Val::Seq(items.into_iter().map(normalize_for_json).collect()),
        Val::Map(pairs) => {
            let mut pairs: Vec<(Val, Val)> = pairs
                .into_iter()
                .map(|(k, v)| (normalize_for_json(k), normalize_for_json(v)))
                .collect();
            pairs.sort_by(|a, b| format!("{:?}", a.0).cmp(&format!("{:?}", b.0)));
            Val::Map(pairs)
        }
        Val::Float(bits) => {
            let f = f64::from_bits(bits);
            if f.fract() == 0.0 && f.abs() < 9e15 {
                Val::Int(f as i64)
            } else {
                Val::Float(bits)
            }
        }
        Val::Uint(u) if u <= i64::MAX as u64 => Val::Int(u as i64),
        other => other,
    }
}
const SAPHYR_ORACLE_GAPS: &[(&str, &str)] = &[(
    "S4JQ",
    "saphyr resolves the non-specific `!` tag on a scalar as untagged, so `! 12` becomes an int \
     instead of the string in.json expects",
)];

fn check_saphyr_matches_in_json() {
    let mut checked = 0usize;
    let mut skipped = 0usize;
    let mut mismatches = Vec::new();
    let mut seen_gaps = BTreeSet::new();
    for case in super::common::suite_cases() {
        let Some(json) = &case.json else {
            continue;
        };
        let Some(expected) = json_docs(json) else {
            mismatches.push(format!("{}: in.json is not JSON", case.id));
            continue;
        };
        let Some(actual) = saphyr_docs(&case.input) else {
            skipped += 1;
            continue;
        };
        checked += 1;
        let actual = normalize_for_json(Val::Seq(actual));
        let expected = normalize_for_json(Val::Seq(expected));
        if actual != expected {
            if let Some((_, reason)) = SAPHYR_ORACLE_GAPS.iter().find(|(id, _)| *id == case.id) {
                let _ = reason;
                seen_gaps.insert(case.id.clone());
            } else {
                mismatches.push(format!(
                    "{}: saphyr {actual:?} != in.json {expected:?}",
                    case.id
                ));
            }
        }
    }
    let stale: Vec<&str> = SAPHYR_ORACLE_GAPS
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !seen_gaps.contains(*id))
        .collect();
    eprintln!(
        "saphyr vs in.json: {checked} checked, {skipped} saphyr-rejected, {} mismatched, \
         {} reviewed saphyr gap(s)",
        mismatches.len(),
        seen_gaps.len()
    );
    assert!(
        mismatches.is_empty(),
        "saphyr does not match the yaml-test-suite in.json oracle:\n{}",
        mismatches.join("\n")
    );
    assert!(
        stale.is_empty(),
        "SAPHYR_ORACLE_GAPS entries no longer apply: {stale:?}"
    );
    assert!(
        checked > 250,
        "only {checked} suite cases were checked against in.json"
    );
}

fn dq_cases() -> Vec<(String, String)> {
    const BODIES: &[(&str, &str)] = &[
        ("plain", "a b"),
        ("quote", "a'b"),
        ("escaped_quote", "a\\\"b"),
        ("double_quotes", "\"a\""),
        ("hash", "a # b"),
        ("hash_start", "#a"),
        ("hash_tight", "a#b"),
        ("tab", "a\tb"),
        ("tab_edges", "\ta\t"),
        ("blank_fold", "a\n\nb"),
        ("blank_fold3", "a\n\n\nb"),
        ("space_blank", "a\n \nb"),
        ("tab_continuation", "a\n\tb"),
        ("escaped_break", "a\\\nb"),
        ("escaped_break_indented", "a\\\n  b"),
        ("escaped_break_blank", "a\\\n\nb"),
        ("escaped_break_blank3", "a\\\n\n\nb"),
        ("escaped_break_tab", "a\\\n\tb"),
        ("escaped_break_space_tab", "a\\\n \tb"),
        ("escaped_break_space_blank", "a\\\n \n b"),
        ("escaped_space", "a\\ b"),
        ("escaped_backslash_break", "a\\\\\nb"),
        ("trailing_space_break", "a  \nb"),
        ("hash_continuation", "a # b\n # c\n d"),
    ];
    let mut out = Vec::new();
    for (name, body) in BODIES {
        out.push((format!("dq/root/{name}"), format!("\"{body}\"\n")));
        out.push((format!("dq/value/{name}"), format!("k: \"{body}\"\n")));
        out.push((format!("dq/flow/{name}"), format!("[\"{body}\"]\n")));
        out.push((
            format!("dq/flow_map/{name}"),
            format!("{{k: \"{body}\"}}\n"),
        ));
    }
    out
}

fn sq_cases() -> Vec<(String, String)> {
    const BODIES: &[(&str, &str)] = &[
        ("plain", "a b"),
        ("doubled", "a''b"),
        ("hash", "a # b"),
        ("hash_start", "#a"),
        ("hash_tight", "a#b"),
        ("tab", "a\tb"),
        ("quote_mix", "'\"x'"),
        ("blank_fold", "a\n\nb"),
        ("blank_fold3", "a\n\n\nb"),
        ("space_blank", "a\n \nb"),
        ("tab_continuation", "a\n\tb"),
        ("trailing_space_break", "a  \nb"),
        ("hash_continuation", "a # b\n # c\n d"),
    ];
    let mut out = Vec::new();
    for (name, body) in BODIES {
        out.push((format!("sq/root/{name}"), format!("'{body}'\n")));
        out.push((format!("sq/value/{name}"), format!("k: '{body}'\n")));
        out.push((format!("sq/flow/{name}"), format!("['{body}']\n")));
        out.push((format!("sq/flow_map/{name}"), format!("{{k: '{body}'}}\n")));
    }
    out
}

fn block_cases() -> Vec<(String, String)> {
    const BODIES: &[(&str, &str)] = &[
        ("plain", "  a\n  b\n"),
        ("hash", "  # not a comment\n  a # not a comment\n"),
        ("quotes", "  'q' \"dq\"\n  it's\n"),
        ("tab_inside", "  a\tb\n  \tc\n"),
        ("blank", "  a\n\n  b\n"),
        ("space_blank", "  a\n   \n  b\n"),
        ("more_indented", "  a\n    b\n  c\n"),
        ("trailing_spaces", "  a  \n  b\t\n"),
        ("empty", ""),
    ];
    let mut out = Vec::new();
    for (name, body) in BODIES {
        for header in ["|", "|-", "|+", "|2", ">", ">-", ">+", ">2"] {
            out.push((
                format!("block/root/{header}/{name}"),
                format!("{header}\n{body}"),
            ));
        }
        for header in ["|", "|-", "|+", "|2", ">", ">-", ">+", ">2"] {
            out.push((
                format!("block/value/{header}/{name}"),
                format!("k: {header}\n{body}"),
            ));
        }
    }
    for (name, doc) in [
        ("literal_header_comment", "k: | # c\n  a # b\n"),
        ("folded_header_comment", "k: > # c\n  a # b\n"),
        ("literal_chomp_comment", "k: |+ # c\n  a\n\n"),
        ("nested_literal", "a:\n  b: |\n    # x\n    y\n"),
        ("nested_folded", "a:\n  - >-\n    # x\n    y\n"),
    ] {
        out.push((format!("block/{name}"), doc.to_string()));
    }
    out
}

fn plain_cases() -> Vec<(String, String)> {
    const FRAGS: &[(&str, &str)] = &[
        ("word", "a"),
        ("words", "a b"),
        ("tab", "a\tb"),
        ("space_tab", "a \t b"),
        ("hash_tight", "a#b"),
        ("hash_space", "a # b"),
        ("hash_start", "#a"),
        ("squote", "a'b"),
        ("dquote", "a\"b"),
        ("single", "'a'"),
        ("double", "\"a\""),
    ];
    let mut out = Vec::new();
    for (name, frag) in FRAGS {
        out.push((format!("plain/root/{name}"), format!("{frag}\n")));
        out.push((format!("plain/value/{name}"), format!("k: {frag}\n")));
        out.push((format!("plain/seq/{name}"), format!("- {frag}\n")));
    }
    for (name, doc) in [
        ("root_multiline", "a\nb\n"),
        ("root_blank", "a\n\nb\n"),
        ("value_multiline", "k: a\n  b\n"),
        ("value_blank", "k: a\n\n  b\n"),
        ("value_blank3", "k: a\n\n\n  b\n"),
        ("seq_multiline", "- a\n  b\n"),
        ("seq_blank", "- a\n\n  b\n"),
        ("comment_only", "# only a comment\n"),
        ("comment_after", "a # comment\n"),
        ("hash_tight", "a#b\n"),
        ("quoted_hash_single", "k: 'a # b'\n"),
        ("quoted_hash_double", "k: \"a # b\"\n"),
        ("tab_before_hash", "k: a\t# comment\n"),
        ("space_tab_trailing", "k: a \t\n"),
        ("value_tab", "k: a\tb\n"),
        ("key_hash", "k#1: v\n"),
    ] {
        out.push((format!("plain/{name}"), doc.to_string()));
    }
    out
}

fn scalar_cases() -> Vec<(String, String)> {
    let mut out = dq_cases();
    out.extend(sq_cases());
    out.extend(block_cases());
    out.extend(plain_cases());
    out
}

fn check_reviewed_list(path: &std::path::Path, log: &Log) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (entry, reason) = line.split_once(" -- ").unwrap_or_else(|| {
            panic!(
                "{}:{}: every reviewed difference needs ` -- <reason>`: {line}",
                path.display(),
                n + 1
            )
        });
        let entry = entry.trim();
        let reason = reason.trim();
        assert!(
            !reason.is_empty(),
            "{}:{}: empty reason for {entry}",
            path.display(),
            n + 1
        );
        assert_eq!(
            entry.split_whitespace().count(),
            2,
            "{}:{}: entry must be `<id> <kind>`: {entry}",
            path.display(),
            n + 1
        );
        assert!(
            expected
                .insert(entry.to_string(), reason.to_string())
                .is_none(),
            "{}:{}: duplicate entry {entry}",
            path.display(),
            n + 1
        );
    }

    let actual_keys: BTreeSet<&String> = log.actual.iter().collect();
    let expected_keys: BTreeSet<&String> = expected.keys().collect();
    let new: Vec<&String> = actual_keys.difference(&expected_keys).copied().collect();
    let stale: Vec<&String> = expected_keys.difference(&actual_keys).copied().collect();
    if !new.is_empty() || !stale.is_empty() {
        let mut msg = String::new();
        if !new.is_empty() {
            msg.push_str(&format!("{} new value difference(s):\n", new.len()));
            for entry in &new {
                let sample = log
                    .samples
                    .get(*entry)
                    .map(|s| format!("   input: {s}"))
                    .unwrap_or_default();
                msg.push_str(&format!("  {entry}\n{sample}\n"));
            }
        }
        if !stale.is_empty() {
            msg.push_str(&format!(
                "{} reviewed entr(ies) no longer apply; remove them from {}:\n",
                stale.len(),
                path.display()
            ));
            for entry in &stale {
                msg.push_str(&format!("  {entry}\n"));
            }
        }
        panic!("{msg}review the differences and update {}", path.display());
    }
}

struct Log {
    actual: BTreeSet<String>,
    samples: BTreeMap<String, String>,
    hard: Vec<String>,
    checked: usize,
    agreed: usize,
}

impl Log {
    fn new() -> Self {
        Self {
            actual: BTreeSet::new(),
            samples: BTreeMap::new(),
            hard: Vec::new(),
            checked: 0,
            agreed: 0,
        }
    }

    fn run(&mut self, id: String, text: &str) {
        self.checked += 1;
        match compare(text) {
            Outcome::Skipped => {}
            Outcome::Agreed => self.agreed += 1,
            Outcome::Diff(kind) => {
                let entry = format!("{id} {kind}");
                let sample: String = format!("{text:?}");
                self.samples.entry(entry.clone()).or_insert(sample);
                self.actual.insert(entry);
            }
            Outcome::Panic(message) => {
                self.hard.push(format!("{id}: {message}: {text:?}"));
            }
        }
    }
}

#[test]
fn value_differential() {
    check_saphyr_matches_in_json();

    let mut log = Log::new();
    for case in super::common::suite_cases() {
        log.run(format!("suite/{}", case.id), &case.input);
    }
    for file in super::common::corpus::corpus_files() {
        if let Some(text) = file.text() {
            log.run(format!("corpus/{}", file.id), text);
        }
    }
    let scalar_agreed_before = log.agreed;
    for (name, doc) in scalar_cases() {
        log.run(format!("scalar/{name}"), &doc);
    }
    let scalar_agreed = log.agreed - scalar_agreed_before;
    for name in [
        "dq/root/escaped_break_blank",
        "dq/root/escaped_break_blank3",
        "dq/root/escaped_break_tab",
        "dq/value/escaped_break_space_tab",
        "dq/flow/escaped_break_tab",
    ] {
        let (_, doc) = scalar_cases()
            .into_iter()
            .find(|(case, _)| case == name)
            .expect(name);
        assert!(
            matches!(compare(&doc), Outcome::Agreed),
            "saphyr and serde_yaml_ng do not agree on {name}"
        );
    }

    let corpus_agreed_before = log.agreed;
    let corpus = super::common::corpus();
    let iters = ito_testkit::env_iters("YAMLITO_VALUE_DIFF_ITERS", 3_000);
    let mut rng = super::common::Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..iters {
        let base = rng.below(corpus.len());
        let input = super::common::fuzz_mutate_n(&mut rng, &corpus[base], 3);
        log.run(format!("mutant/{i:05}"), &input);
    }
    let mutant_agreed = log.agreed - corpus_agreed_before;
    assert!(
        scalar_agreed >= 100,
        "only {scalar_agreed} scalar fragments were agreed by both references"
    );
    assert!(
        mutant_agreed >= 500,
        "only {mutant_agreed} fuzz mutants were agreed by both references"
    );

    assert!(
        log.hard.is_empty(),
        "{} panic(s):\n{}",
        log.hard.len(),
        log.hard.join("\n")
    );
    eprintln!(
        "value differential: {} checked, {} agreed by both references ({scalar_agreed} scalar fragments, {mutant_agreed} mutants), {} differences",
        log.checked,
        log.agreed,
        log.actual.len()
    );
    assert!(
        log.agreed > 1_500,
        "only {} inputs were agreed by saphyr and serde_yaml_ng",
        log.agreed
    );

    if let Some(path) = std::env::var_os("YAMLITO_VALUE_DIFF_DUMP") {
        let mut out = String::from(HEADER);
        for entry in &log.actual {
            let sample = log.samples.get(entry).map(String::as_str).unwrap_or("");
            out.push_str(&format!("{entry}\n#   {sample}\n"));
        }
        std::fs::write(path, out).expect("write dump");
        return;
    }

    let path = super::common::tests_dir().join("value-differential-expected.txt");
    check_reviewed_list(&path, &log);
}
