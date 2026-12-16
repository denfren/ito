use crate::tests::common::*;
use proptest::prelude::*;

fn same(src: &str) -> Result<(), TestCaseError> {
    let (a, b) = (
        tomlito_decode(src.as_bytes()),
        oracle_decode(src.as_bytes()),
    );
    match (&a, &b) {
        (Outcome::Accepted(x), Outcome::Accepted(y)) => {
            prop_assert_eq!(normalize(x), normalize(y), "values differ for {:?}", src)
        }
        (Outcome::Rejected(_), Outcome::Rejected(_)) => {}
        // A nonzero literal that underflows to zero must be rejected, while
        // the oracle parser silently rounds it to zero.
        (Outcome::Rejected(e), Outcome::Accepted(_)) if e.contains("float too small") => {}
        _ => prop_assert!(
            false,
            "disagree on {:?}: tomlito {:?}, toml {:?}",
            src,
            a,
            b
        ),
    }
    Ok(())
}

fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("a".to_string()),
        Just("b".to_string()),
        Just("c".to_string()),
        Just("a.b".to_string()),
        Just("b.c".to_string()),
        Just("a.b.c".to_string()),
        Just("\"a\".b".to_string()),
        Just("a . c".to_string()),
    ]
}

fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("1".to_string()),
        Just("\"x\"".to_string()),
        Just("[1, 2]".to_string()),
        Just("[]".to_string()),
        Just("{}".to_string()),
        Just("{ b = 1 }".to_string()),
        Just("{ b.c = 1 }".to_string()),
        Just("[{ b = 1 }]".to_string()),
        Just("{ c = [1] }".to_string()),
    ]
}

fn line() -> impl Strategy<Value = String> {
    prop_oneof![
        key().prop_map(|k| format!("[{k}]")),
        key().prop_map(|k| format!("[[{k}]]")),
        (key(), value()).prop_map(|(k, v)| format!("{k} = {v}")),
        (key(), value()).prop_map(|(k, v)| format!("{k} = {v}")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn table_rules_agree_with_toml(lines in prop::collection::vec(line(), 1..7)) {
        let src = lines.join("\n") + "\n";
        same(&src)?;
    }

    #[test]
    fn recover_tiles_any_text(src in "[a-z0-9 =.\\[\\]{}\",'#\\n\\r\\t\\\\+:_-]{0,80}") {
        let (tree, errors) = crate::parse_recover(&src);
        prop_assert_eq!(tree.emit(), src.clone());
        prop_assert_eq!(crate::parse(&src).is_err(), !errors.is_empty());
        let _ = crate::Value::from_tree(&tree);
    }

    #[test]
    fn arbitrary_text_agrees_with_toml(src in "[a-z0-9 =.\\[\\]{}\",#\\n:_+-]{0,40}") {
        same(&src)?;
    }

    #[test]
    fn scalars_agree_with_toml(v in "[0-9a-zA-Z_.:+ TZ-]{1,24}") {
        same(&format!("k = {v}\n"))?;
    }

    #[test]
    fn floats_agree_with_toml(v in "[+-]?[0-9]{1,3}(\\.[0-9]{1,3})?([eE][+-]?[0-9]{1,4})?") {
        same(&format!("k = {v}\n"))?;
    }

    #[test]
    fn strings_agree_with_toml(body in "[a-zA-Z0-9 \\\\'\"\\nuUxet]{0,20}", q in 0usize..4) {
        let src = match q {
            0 => format!("k = \"{body}\"\n"),
            1 => format!("k = '{body}'\n"),
            2 => format!("k = \"\"\"{body}\"\"\"\n"),
            _ => format!("k = '''{body}'''\n"),
        };
        same(&src)?;
    }
}

#[test]
fn table_rule_generator_is_not_vacuous() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let strat = prop::collection::vec(line(), 1..7);
    let (mut ok, n) = (0, 2000);
    for _ in 0..n {
        let lines = strat.new_tree(&mut runner).unwrap().current();
        let src = lines.join("\n") + "\n";
        if matches!(oracle_decode(src.as_bytes()), Outcome::Accepted(_)) {
            ok += 1;
        }
    }
    assert!(ok * 5 > n, "only {ok} of {n} generated documents are valid");
}

mod edit_model {
    use super::*;
    use crate::Seg;
    use crate::edit;
    use crate::{Table, Value};

    fn format_key(s: &str) -> String {
        if !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            s.to_string()
        } else {
            Value::from(s).to_inline_string()
        }
    }

    use ito_testkit::Rng;

    const KEYS: &[&str] = &["a", "b", "c", "k e y", "x.y", "d-1", "e"];
    const STRINGS: &[&str] = &[
        "",
        "x",
        "a b",
        "q\"uote",
        "back\\slash",
        "tab\there",
        "line\nbreak",
        "é日本",
    ];

    #[derive(Clone, Copy, PartialEq)]
    enum Style {
        Sections,
        Dotted,
        Inline,
    }

    fn scalar(r: &mut Rng) -> Value {
        match r.below(5) {
            0 => Value::from(r.below(1000) as i64 - 500),
            1 => Value::from(STRINGS[r.below(STRINGS.len())]),
            2 => Value::from(r.chance(50)),
            3 => Value::from(r.below(1000) as f64 / 8.0),
            _ => Value::from(r.below(50) as i64),
        }
    }

    fn array_of_scalars(r: &mut Rng) -> Value {
        Value::Array((0..r.below(4)).map(|_| scalar(r)).collect())
    }

    fn table(r: &mut Rng, depth: usize, style: Style, nonempty: bool) -> Table {
        let mut t = Table::new();
        let n = if nonempty { 1 + r.below(3) } else { r.below(4) };
        for _ in 0..n {
            let k = KEYS[r.below(KEYS.len())];
            let v = match r.below(10) {
                0..=4 => scalar(r),
                5 => array_of_scalars(r),
                6 | 7 if depth < 3 => {
                    Value::Table(table(r, depth + 1, style, style == Style::Dotted))
                }
                8 if depth < 3 => Value::Array(
                    (0..1 + r.below(3))
                        .map(|_| Value::Table(table(r, depth + 1, style, false)))
                        .collect(),
                ),
                _ => scalar(r),
            };
            t.insert(k, v);
        }
        t
    }

    fn is_aot(v: &Value) -> bool {
        matches!(v, Value::Array(a) if !a.is_empty() && a.iter().all(|e| matches!(e, Value::Table(_))))
    }

    fn keypath(path: &[String]) -> String {
        path.iter()
            .map(|k| format_key(k))
            .collect::<Vec<_>>()
            .join(".")
    }

    fn render_sections(path: &mut Vec<String>, t: &Table, out: &mut String) {
        for (k, v) in t
            .iter()
            .filter(|(_, v)| !matches!(v, Value::Table(_)) && !is_aot(v))
        {
            out.push_str(&format!("{} = {}\n", format_key(k), v.to_inline_string()));
        }
        for (k, v) in t.iter() {
            path.push(k.to_string());
            match v {
                Value::Table(sub) => {
                    out.push_str(&format!("\n[{}]\n", keypath(path)));
                    render_sections(path, sub, out);
                }
                v if is_aot(v) => {
                    for e in v.as_array().unwrap() {
                        out.push_str(&format!("\n[[{}]]\n", keypath(path)));
                        render_sections(path, e.as_table().unwrap(), out);
                    }
                }
                _ => {}
            }
            path.pop();
        }
    }

    fn render_dotted(path: &mut Vec<String>, t: &Table, out: &mut String) {
        for (k, v) in t.iter() {
            path.push(k.to_string());
            match v {
                Value::Table(sub) => render_dotted(path, sub, out),
                v => out.push_str(&format!("{} = {}\n", keypath(path), v.to_inline_string())),
            }
            path.pop();
        }
    }

    fn render(v: &Table, style: Style) -> String {
        let mut out = String::new();
        match style {
            Style::Sections => render_sections(&mut Vec::new(), v, &mut out),
            Style::Dotted => render_dotted(&mut Vec::new(), v, &mut out),
            Style::Inline => {
                for (k, v) in v.iter() {
                    out.push_str(&format!("{} = {}\n", format_key(k), v.to_inline_string()));
                }
            }
        }
        out
    }

    #[derive(Clone, Debug, PartialEq)]
    enum PS {
        K(String),
        I(usize),
    }

    fn segs(p: &[PS]) -> Vec<Seg<'_>> {
        p.iter()
            .map(|s| match s {
                PS::K(k) => Seg::key(k),
                PS::I(i) => Seg::Index(*i),
            })
            .collect()
    }

    fn walk(v: &Value, path: &mut Vec<PS>, out: &mut Vec<(Vec<PS>, Value)>) {
        out.push((path.clone(), v.clone()));
        match v {
            Value::Table(t) => {
                for (k, c) in t.iter() {
                    path.push(PS::K(k.to_string()));
                    walk(c, path, out);
                    path.pop();
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    path.push(PS::I(i));
                    walk(c, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    fn model_get_mut<'a>(v: &'a mut Value, path: &[PS]) -> &'a mut Value {
        let mut cur = v;
        for s in path {
            cur = match (cur, s) {
                (Value::Table(t), PS::K(k)) => t.get_mut(k).unwrap(),
                (Value::Array(a), PS::I(i)) => &mut a[*i],
                _ => unreachable!(),
            };
        }
        cur
    }

    pub fn random_value(seed: u64) -> Value {
        let mut r = Rng(seed | 1);
        for _ in 0..3 {
            r.next();
        }
        Value::Table(table(&mut r, 0, Style::Sections, false))
    }

    pub fn run(seed: u64) -> Result<usize, TestCaseError> {
        let mut done = 0;
        let mut r = Rng(seed | 1);
        for _ in 0..3 {
            r.next();
        }
        let style = [Style::Sections, Style::Dotted, Style::Inline][r.below(3)];
        let mut model = Value::Table(table(&mut r, 0, style, style == Style::Dotted));
        let src = render(model.as_table().unwrap(), style);
        let mut tree = crate::parse(&src)
            .map_err(|e| TestCaseError::fail(format!("generated doc: {e}\n{src}")))?;
        prop_assert_eq!(
            Value::from_tree(&tree).unwrap(),
            model.clone(),
            "generator/decoder disagree:\n{}",
            src
        );
        let mut log = vec![src.clone()];
        for _ in 0..10 {
            let mut all = Vec::new();
            walk(&model, &mut Vec::new(), &mut all);
            let (path, held) = all[r.below(all.len())].clone();
            let before = tree.emit();
            let (res, expect): (Result<(), crate::EditError>, Option<Value>);
            match r.below(4) {
                0 if !matches!(held, Value::Table(_)) && !is_aot(&held) && !path.is_empty() => {
                    let v = if r.chance(70) {
                        scalar(&mut r)
                    } else {
                        array_of_scalars(&mut r)
                    };
                    log.push(format!("set {path:?} = {}", v.to_inline_string()));
                    res = edit::set(
                        &mut tree,
                        &segs(&path),
                        &v.to_inline_string(),
                        &Default::default(),
                    );
                    let mut m = model.clone();
                    *model_get_mut(&mut m, &path) = v;
                    expect = Some(m);
                }

                1 if matches!(held, Value::Table(_)) => {
                    let t = held.as_table().unwrap();
                    let free: Vec<_> = KEYS.iter().filter(|k| !t.contains_key(k)).collect();
                    if free.is_empty() {
                        continue;
                    }
                    let k = free[r.below(free.len())].to_string();
                    let v = if r.chance(15) && style != Style::Dotted {
                        {
                            let mut t = Table::new();
                            t.insert(KEYS[r.below(KEYS.len())], scalar(&mut r));
                            Value::Table(t)
                        }
                    } else {
                        scalar(&mut r)
                    };
                    let mut p = path.clone();
                    p.push(PS::K(k.clone()));
                    log.push(format!("set {p:?} = {}", v.to_inline_string()));
                    res = edit::set(&mut tree, &segs(&p), &v, &Default::default());
                    let mut m = model.clone();
                    if let Value::Table(t) = model_get_mut(&mut m, &path) {
                        t.insert(k, v);
                    }
                    expect = Some(m);
                }

                2 if !path.is_empty() => {
                    let (parent, last) = path.split_at(path.len() - 1);
                    let mut m = model.clone();
                    match (&last[0], model_get_mut(&mut m, parent)) {
                        (PS::K(k), Value::Table(t)) => {
                            if style == Style::Dotted && t.len() == 1 && !parent.is_empty() {
                                continue;
                            }
                            t.remove(k);
                        }
                        (PS::I(i), Value::Array(a)) if !matches!(a[*i], Value::Table(_)) => {
                            a.remove(*i);
                        }
                        _ => continue,
                    }
                    log.push(format!("remove {path:?}"));
                    res = edit::remove(&mut tree, &segs(&path));
                    expect = Some(m);
                }

                3 if matches!(&held, Value::Array(a) if !is_aot(&held) && a.iter().all(|e| !matches!(e, Value::Table(_)))) =>
                {
                    let n = held.as_array().unwrap().len();
                    let at = r.below(n + 1);
                    let v = scalar(&mut r);
                    log.push(format!("insert {path:?}[{at}] = {}", v.to_inline_string()));
                    res = edit::insert_element(
                        &mut tree,
                        &segs(&path),
                        &v.to_inline_string(),
                        Some(at),
                        &Default::default(),
                    );
                    let mut m = model.clone();
                    if let Value::Array(a) = model_get_mut(&mut m, &path) {
                        a.insert(at, v);
                    }
                    expect = Some(m);
                }
                _ => continue,
            }
            match res {
                Ok(()) => {
                    done += 1;
                    model = expect.unwrap();
                    let got = Value::from_tree(&tree);
                    prop_assert!(
                        got.is_ok(),
                        "decode failed after {:?}\nbefore:\n{}\nafter:\n{}",
                        log,
                        before,
                        tree.emit()
                    );
                    prop_assert_eq!(
                        got.unwrap(),
                        model.clone(),
                        "after {:?}\nbefore:\n{}\nafter:\n{}",
                        log,
                        before,
                        tree.emit()
                    );
                }
                Err(e) => {
                    prop_assert!(
                        !matches!(e, crate::EditError::Internal(_)),
                        "internal error {e} after {:?}\nbefore:\n{}",
                        log,
                        before
                    );
                    prop_assert_eq!(
                        tree.emit(),
                        before.clone(),
                        "a refused edit changed the tree: {} ({:?})",
                        e,
                        log
                    );
                    return Err(TestCaseError::fail(format!(
                        "edit refused: {e}; {:?}\n{}",
                        log, before
                    )));
                }
            }
        }
        Ok(done)
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn random_edits_match_the_model(seed in any::<u64>()) {
        edit_model::run(seed)?;
    }
}

#[test]
fn edit_model_seed() {
    if let Some(seed) = std::env::var("EDIT_SEED").ok().and_then(|s| s.parse().ok()) {
        edit_model::run(seed).unwrap();
    }
}

#[test]
fn edit_model_applies_many_edits() {
    let total: usize = (1..400u64)
        .map(|s| edit_model::run(s.wrapping_mul(0x9E3779B97F4A7C15)).unwrap())
        .sum();
    assert!(total > 400 * 2, "only {total} edits applied");
}

mod build {
    use super::*;
    use crate::{LayoutOptions, Newline, Value};

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
        #[test]
        fn to_toml_string_round_trips(seed in any::<u64>(), crlf in any::<bool>(), blank in any::<bool>()) {
            let model = edit_model::random_value(seed);
            let layout = LayoutOptions::default()
                .with_newline(if crlf { Newline::CrLf } else { Newline::Lf })
                .with_blank_lines(blank);
            let text = model.to_toml_string_with(&layout).unwrap();
            let tree = crate::parse(&text).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
            prop_assert_eq!(tree.emit(), text.clone());
            prop_assert_eq!(Value::from_tree(&tree).unwrap(), model, "{}", text);
            same(&text)?;
            prop_assert_eq!(text.contains("\r\n"), crlf && !text.is_empty());
        }
    }
}

mod hardening {
    use crate::{ParseErrorKind, ParseOptions, parse, parse_with};

    #[test]
    fn hostile_nesting_is_an_error_not_a_crash() {
        let deep = format!("a = {}", "[".repeat(200_000));
        let e = parse(&deep).unwrap_err();
        assert!(
            matches!(e.kind, ParseErrorKind::DepthLimit { max_depth: 128 }),
            "{e:?}"
        );
        let deep = format!("a = {}", "{ b = ".repeat(200_000));
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn the_default_depth_decodes_and_drops_on_a_small_stack() {
        ito_testkit::with_stack(1 << 20, || {
            let n = ParseOptions::DEFAULT_MAX_DEPTH;
            let src = format!("a = {}1{}\n", "[".repeat(n), "]".repeat(n));
            let tree = parse(&src).unwrap();
            let v = crate::Value::from_tree(&tree).unwrap();
            assert!(v.to_inline_string().starts_with("{ a = [[["));
            let src = format!("a = {}1{}\n", "[".repeat(n + 1), "]".repeat(n + 1));
            assert!(parse(&src).is_err());
            assert!(parse_with(&src, &ParseOptions::default().with_max_depth(n + 1)).is_ok());
        });
    }

    #[test]
    fn many_errors_are_capped() {
        let src = "= 1\n".repeat(1000);
        let (tree, errors) = crate::parse_recover(&src);
        assert_eq!(tree.emit(), src);
        assert_eq!(errors.len(), ParseOptions::MAX_ERRORS + 1);
        assert_eq!(errors.last().unwrap().kind, ParseErrorKind::TooManyErrors);
    }
}
