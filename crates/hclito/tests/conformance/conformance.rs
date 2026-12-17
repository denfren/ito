use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use hclito::{Document, Value};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

fn own_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

const OWN_FIXTURES: [(&str, &str); 2] = [("hcl", "own/hcl/"), ("hcl-errors", "own/hcl-errors/")];

const OWN_INTENT: [(&str, bool); 2] = [("own/hcl/", true), ("own/hcl-errors/", false)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Label {
    Valid,
    Invalid,

    ValidIfOracle,
    Unlabeled,
}

struct Fixture {
    id: String,
    src: String,
    label: Label,

    expected: Option<Value>,
    spec_errors: Vec<usize>,
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn files_under(rel: &str, ext: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    walk(&root().join(rel), &mut v);
    v.retain(|p| p.extension().is_some_and(|e| e == ext));
    v.sort();
    v
}

fn id_of(p: &Path) -> String {
    p.strip_prefix(root())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn unwrap_go_fuzz(src: &str) -> Option<String> {
    let rest = src.strip_prefix("go test fuzz v1\n")?;
    let lit = rest.trim().strip_prefix("[]byte(")?.strip_suffix(')')?;
    let lit = lit.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = Vec::new();
    let b = lit.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match *b.get(i)? {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'x' => {
                out.push(u8::from_str_radix(lit.get(i + 1..i + 3)?, 16).ok()?);
                i += 2;
            }
            _ => return None,
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn expected_result(t: &str) -> Option<Value> {
    let doc = Document::parse_recover(t);
    let attr = doc.body().attributes_named("result").next()?;
    Value::from_raw(&attr.value()?).ok()
}

fn has_diagnostics_block(t: &str) -> bool {
    Document::parse_recover(t)
        .body()
        .blocks_of_type("diagnostics")
        .next()
        .is_some()
}

fn spec_error_bytes(t: &str) -> Vec<usize> {
    let doc = Document::parse_recover(t);
    let mut out = Vec::new();
    for diagnostics in doc.body().blocks_of_type("diagnostics") {
        let Some(body) = diagnostics.body() else {
            continue;
        };
        for error in body.blocks_of_type("error") {
            let Some(body) = error.body() else {
                continue;
            };
            for from in body.blocks_of_type("from") {
                let Some(body) = from.body() else {
                    continue;
                };
                for attr in body.attributes_named("byte") {
                    let raw = attr.value().expect("byte attribute has a value");
                    out.push(
                        raw.text()
                            .trim()
                            .parse::<usize>()
                            .unwrap_or_else(|e| panic!("bad spec byte {:?}: {e}", raw.text())),
                    );
                }
            }
        }
    }
    out
}

const SCHEMA_ONLY_ERRORS: &[&str] = &["hashicorp-hcl/specsuite/structure/attributes/unexpected"];

fn load_specsuite(rel: &str, out: &mut Vec<Fixture>) {
    let is_hashicorp = rel.starts_with("hashicorp-hcl");
    for p in files_under(rel, "hcl") {
        let t = p.with_extension("t");
        if !t.exists() {
            continue;
        }
        let id = id_of(&p.with_extension(""));
        let src = read(&p);
        let t = read(&t);
        let hcldec = std::fs::read_to_string(p.with_extension("hcldec")).unwrap_or_default();
        let ignored = hcldec.contains("ignore = true");
        let (label, expected, spec_errors) = if ignored || SCHEMA_ONLY_ERRORS.contains(&id.as_str())
        {
            (Label::Unlabeled, None, Vec::new())
        } else if has_diagnostics_block(&t) {
            (Label::Invalid, None, spec_error_bytes(&t))
        } else {
            let comparable = !is_hashicorp || hcldec.trim_start().starts_with("object");
            let exp = if comparable {
                expected_result(&t)
            } else {
                None
            };
            (Label::Valid, exp, Vec::new())
        };
        out.push(Fixture {
            id,
            src,
            label,
            expected,
            spec_errors,
        });
    }
}

fn load_tree_sitter(out: &mut Vec<Fixture>) {
    let is_bar = |l: &str, c: char| l.len() >= 3 && l.chars().all(|x| x == c);
    for p in files_under("tree-sitter-hcl/corpus", "txt") {
        let text = read(&p);
        let lines: Vec<&str> = text.lines().collect();
        let (mut i, mut n) = (0, 0);
        while i < lines.len() {
            if !is_bar(lines[i], '=') {
                i += 1;
                continue;
            }
            i += 1;
            let name_start = i;
            while i < lines.len() && !is_bar(lines[i], '=') {
                i += 1;
            }
            let name = lines[name_start..i].join(" ");
            i += 1;
            let input_start = i;
            while i < lines.len() && !is_bar(lines[i], '-') {
                i += 1;
            }
            let mut input = lines[input_start..i.min(lines.len())].join("\n");
            while i < lines.len() && !is_bar(lines[i], '=') {
                i += 1;
            }
            input = input.trim_matches('\n').to_string();
            input.push('\n');
            n += 1;
            let slug: String = name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let slug = slug
                .split('-')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("-");
            let skip = name.contains(":skip");
            out.push(Fixture {
                id: format!("{}#{n:02}-{slug}", id_of(&p)),
                src: input,
                label: if skip {
                    Label::Unlabeled
                } else {
                    Label::ValidIfOracle
                },
                expected: None,
                spec_errors: Vec::new(),
            });
        }
    }
}

fn load_all() -> Vec<Fixture> {
    let mut v = Vec::new();
    load_specsuite("hashicorp-hcl/specsuite", &mut v);
    load_specsuite("hcl-rs/specsuite", &mut v);
    load_tree_sitter(&mut v);
    for rel in ["hcl-rs/testdata", "python-hcl2"] {
        for p in files_under(rel, "tf") {
            v.push(Fixture {
                id: id_of(&p),
                src: read(&p),
                label: Label::ValidIfOracle,
                expected: None,
                spec_errors: Vec::new(),
            });
        }
    }
    for rel in [
        "hashicorp-hcl/fuzz-hclsyntax",
        "hashicorp-hcl/fuzz-hclwrite",
    ] {
        for p in files_under(rel, "hcl") {
            let raw = read(&p);
            let src =
                unwrap_go_fuzz(&raw).unwrap_or_else(|| panic!("{}: not go fuzz", p.display()));
            v.push(Fixture {
                id: id_of(&p),
                src,
                label: Label::Unlabeled,
                expected: None,
                spec_errors: Vec::new(),
            });
        }
    }

    for (dir, prefix) in OWN_FIXTURES {
        let mut files = Vec::new();
        walk(&own_root().join(dir), &mut files);
        files.sort();
        for p in files {
            v.push(Fixture {
                id: format!("{prefix}{}", p.file_name().unwrap().to_string_lossy()),
                src: read(&p),
                label: Label::Unlabeled,
                expected: None,
                spec_errors: Vec::new(),
            });
        }
    }
    v.sort_by(|a, b| a.id.cmp(&b.id));
    let ids: BTreeSet<_> = v.iter().map(|f| &f.id).collect();
    assert_eq!(ids.len(), v.len(), "duplicate fixture ids");
    v
}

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

fn hclito_accepts(src: &str) -> bool {
    Document::parse_recover(src).diagnostics().is_empty()
}

fn expr_is_literal_only(e: &hclito::ast::Expr) -> bool {
    use hclito::ast::Expr;
    match e {
        Expr::Literal(_) => true,
        Expr::Variable(_) => false,
        Expr::String(s) => {
            hclito::value::template_text(&s.template()).is_ok_and(|text| text.is_some())
        }
        Expr::Heredoc(h) => {
            hclito::value::template_text(&h.template()).is_ok_and(|text| text.is_some())
        }
        Expr::Paren(p) => p.inner().is_some_and(|inner| expr_is_literal_only(&inner)),
        Expr::Unary(u) => {
            u.op().kind() == hclito::SyntaxKind::MINUS
                && u.operand()
                    .is_some_and(|operand| expr_is_literal_only(&operand))
        }
        Expr::Tuple(t) => t.elements().all(|element| expr_is_literal_only(&element)),
        Expr::Object(o) => o.items().all(|item| {
            item.key_string().is_some()
                && item
                    .value()
                    .is_some_and(|value| expr_is_literal_only(&value))
        }),
        _ => false,
    }
}

fn body_is_literal_only(body: &hclito::ast::Body) -> bool {
    use hclito::ast::Item;
    body.items().all(|item| match item {
        Item::Attribute(a) => a.value().is_some_and(|raw| {
            let parsed = raw.parse();
            parsed.errors().is_empty()
                && parsed
                    .expr()
                    .is_some_and(|expr| expr_is_literal_only(&expr))
        }),
        Item::Block(b) => b.body().is_some_and(|inner| body_is_literal_only(&inner)),
    })
}

fn is_literal_only(src: &str) -> bool {
    let doc = Document::parse_recover(src);
    doc.diagnostics().is_empty() && body_is_literal_only(&doc.body())
}

fn oracle_accepts(src: &str) -> bool {
    catch_unwind(|| hcl::parse(src).is_ok()).unwrap_or(false)
}

type Failure = (&'static str, String);

fn content_hash(src: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in src.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn verdict_id(base: &str, src: &str) -> String {
    format!("{base}@{}", content_hash(src))
}

fn error_kind_name(kind: hclito::ParseErrorKind) -> &'static str {
    match kind {
        hclito::ParseErrorKind::Syntax => "syntax",
        hclito::ParseErrorKind::DepthLimit { .. } => "depth-limit",
        hclito::ParseErrorKind::TooManyErrors => "too-many-errors",
        hclito::ParseErrorKind::TooLarge => "too-large",
        _ => "unknown",
    }
}

// `single_unclosed.hcl` is `a {\n`: the spec reports the `{` at byte 2,
// while hclito reports the unclosed block at end of input, byte 4.
const SPEC_POSITION_EXCEPTIONS: &[(&str, usize, usize)] = &[(
    "hashicorp-hcl/specsuite/structure/blocks/single_unclosed",
    2,
    4,
)];

fn resolved_label(f: &Fixture, reference: Option<&BTreeMap<String, bool>>) -> (Label, bool) {
    let id = verdict_id(&f.id, &f.src);
    let verdict = reference.and_then(|m| m.get(&id)).copied();
    match (f.label, verdict) {
        (Label::ValidIfOracle | Label::Unlabeled, Some(true)) => (Label::Valid, false),
        (Label::ValidIfOracle | Label::Unlabeled, Some(false)) => (Label::Invalid, false),
        (Label::ValidIfOracle, None) if oracle_accepts(&f.src) => (Label::Valid, false),
        (Label::ValidIfOracle, None) => (Label::Unlabeled, true),
        (l, _) => (l, false),
    }
}

#[derive(Default)]
struct Report {
    failures: BTreeSet<Failure>,

    ran: BTreeMap<&'static str, usize>,
    by_label: BTreeMap<String, usize>,
    demoted: Vec<String>,
    value_not_comparable: usize,
}

impl Report {
    fn fail(&mut self, check: &'static str, id: &str) {
        self.failures.insert((check, id.to_string()));
    }
    fn ran(&mut self, check: &'static str) {
        *self.ran.entry(check).or_default() += 1;
    }
}

fn run_checks(fixtures: &[Fixture]) -> Report {
    let mut r = Report::default();
    let reference = reference_verdicts();
    for f in fixtures {
        let (label, demoted) = resolved_label(f, reference);
        if demoted {
            r.demoted.push(f.id.clone());
        }
        *r.by_label.entry(format!("{label:?}")).or_default() += 1;

        let parsed = catch_unwind(AssertUnwindSafe(|| {
            let d = Document::parse_recover(&f.src);
            let roundtrip = d.tree().emit() == f.src && d.text() == f.src;
            let diags = d.diagnostics();
            let accepts = diags.is_empty();
            let offsets: Vec<usize> = diags.iter().map(|e| usize::from(e.offset)).collect();
            let value = d.value();
            (roundtrip, accepts, value, offsets)
        }));
        let Ok((roundtrip, accepts, value, diag_offsets)) = parsed else {
            r.fail("roundtrip", &f.id);
            continue;
        };

        r.ran("roundtrip");
        if !roundtrip {
            r.fail("roundtrip", &f.id);
        }
        match label {
            Label::Valid => {
                r.ran("valid");
                if !accepts {
                    r.fail("valid", &f.id);
                }
            }
            Label::Invalid => {
                r.ran("invalid");
                if accepts {
                    r.fail("invalid", &f.id);
                }
                for &spec_byte in &f.spec_errors {
                    let expected = SPEC_POSITION_EXCEPTIONS
                        .iter()
                        .find_map(|&(id, spec, actual)| {
                            (id == f.id && spec == spec_byte).then_some(actual)
                        })
                        .unwrap_or(spec_byte);
                    if !diag_offsets.contains(&expected) {
                        r.fail("invalid-position", &f.id);
                    }
                }
            }
            Label::Unlabeled => {
                r.ran("diff");
                if accepts != oracle_accepts(&f.src) {
                    r.fail("diff", &f.id);
                }
            }
            Label::ValidIfOracle => unreachable!(),
        }
        if let Some(want) = &f.expected {
            match value {
                Ok(got) => {
                    r.ran("value");
                    if to_json(&got) != to_json(want) {
                        r.fail("value", &f.id);
                    }
                }

                Err(_) if is_literal_only(&f.src) => r.fail("value", &f.id),
                Err(_) => r.value_not_comparable += 1,
            }
        }
    }
    r
}

fn reference_verdicts() -> Option<&'static BTreeMap<String, bool>> {
    static V: std::sync::OnceLock<Option<BTreeMap<String, bool>>> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        let text = std::fs::read_to_string(root().join("reference-verdicts.txt")).ok()?;
        Some(
            text.lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| {
                    let (id, v) = l.rsplit_once(' ').expect("<id> accept|reject");
                    (id.to_string(), v == "accept")
                })
                .collect(),
        )
    })
    .as_ref()
}

fn mutant_cases(fixtures: &[Fixture]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for f in fixtures {
        if f.label == Label::Invalid || f.src.len() > 4096 {
            continue;
        }
        for (n, m) in mutants(&f.src).into_iter().enumerate() {
            out.push((format!("{}#mutant{n}", f.id), m));
        }
    }
    out
}

#[test]
#[ignore = "input for `just reference`"]
fn dump_reference_cases() {
    let Ok(path) = std::env::var("HCLITO_DUMP_CASES") else {
        eprintln!("SKIPPED: set HCLITO_DUMP_CASES=<file> to write reference cases");
        return;
    };
    let fixtures = load_all();
    let mutants = mutant_cases(&fixtures);
    let mut out = String::new();
    let all = fixtures
        .iter()
        .map(|f| (verdict_id(&f.id, &f.src), f.src.clone()))
        .chain(
            mutants
                .into_iter()
                .map(|(id, src)| (verdict_id(&id, &src), src)),
        );
    for (id, src) in all {
        out.push_str(&serde_json::json!({"id": id, "src": src}).to_string());
        out.push('\n');
    }
    std::fs::write(path, out).unwrap();
}

// Literal-only heredoc cases checked against HashiCorp's HCL parser. The
// expected strings are also recorded by the Go reference (`reference-values.txt`,
// generated by `just reference`) so the expectations do not come from hclito.
const HEREDOC_VALUE_CASES: &[(&str, &str, &str)] = &[
    (
        "flush_blank_line",
        "value = <<-EOT\n    alpha\n\n    beta\n    EOT\n",
        "alpha\n\nbeta\n",
    ),
    (
        "flush_whitespace_line_less",
        "value = <<-EOT\n    alpha\n  \n    beta\n    EOT\n",
        "alpha\n  \nbeta\n",
    ),
    (
        "flush_whitespace_line_tab",
        "value = <<-EOT\n    alpha\n  \t \n    beta\n    EOT\n",
        "alpha\n  \t \nbeta\n",
    ),
    (
        "flush_whitespace_line_more",
        "value = <<-EOT\n    alpha\n      \n    beta\n    EOT\n",
        "alpha\n      \nbeta\n",
    ),
    (
        "flush_tabs_and_spaces",
        "value = <<-EOT\n\tFoo\n  Bar\n  Baz\n  EOT\n",
        "Foo\n Bar\n Baz\n",
    ),
    (
        "flush_tab_only",
        "value = <<-EOT\n\tFoo\n\t\tBar\n\tEOT\n",
        "Foo\n\tBar\n",
    ),
    (
        "flush_mixed_indentation",
        "value = <<-EOT\n \t Foo\n\t  Bar\n    Baz\n    EOT\n",
        "Foo\nBar\n Baz\n",
    ),
    (
        "flush_unicode_whitespace",
        "value = <<-EOT\n   \u{2003}\u{2003}Foo\n    Bar\n    Baz\n    EOT\n",
        "\u{2003}Foo\nBar\nBaz\n",
    ),
    (
        "heredoc_escaped_markers",
        "value = <<EOT\n$${not} and %%{not}\nEOT\n",
        "${not} and %{not}\n",
    ),
    (
        "flush_escaped_markers",
        "value = <<-EOT\n    $${not}\n    %%{not}\n    EOT\n",
        "${not}\n%{not}\n",
    ),
    (
        "heredoc_backslash_kept",
        "value = <<EOT\nkeep \\n and \\t and \\\\ raw\nEOT\n",
        "keep \\n and \\t and \\\\ raw\n",
    ),
    (
        "heredoc_plain_dollar_percent",
        "value = <<EOT\n$5 and 100% and $$ and %%\nEOT\n",
        "$5 and 100% and $$ and %%\n",
    ),
];

#[test]
#[ignore = "input for `just reference`"]
fn dump_value_cases() {
    let Ok(path) = std::env::var("HCLITO_DUMP_VALUES") else {
        eprintln!("SKIPPED: set HCLITO_DUMP_VALUES=<file> to write reference value cases");
        return;
    };
    let mut out = String::new();
    for (id, src, _) in HEREDOC_VALUE_CASES {
        out.push_str(&serde_json::json!({"id": id, "src": src}).to_string());
        out.push('\n');
    }
    std::fs::write(path, out).unwrap();
}

fn reference_values() -> BTreeMap<String, serde_json::Value> {
    let path = root().join("reference-values.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (run `just reference` to regenerate)",
            path.display()
        )
    });
    let mut out = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (id, json) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("reference-values.txt:{}: missing tab", n + 1));
        let value: serde_json::Value = serde_json::from_str(json)
            .unwrap_or_else(|e| panic!("reference-values.txt:{}: {e}", n + 1));
        let prev = out.insert(id.to_string(), value);
        assert!(
            prev.is_none(),
            "reference-values.txt:{}: duplicate id",
            n + 1
        );
    }
    out
}

#[test]
fn heredoc_values_decode_like_the_go_parser() {
    let reference = reference_values();
    for (id, src, expected) in HEREDOC_VALUE_CASES {
        let want = serde_json::json!({"value": expected});
        let theirs = reference.get(*id).unwrap_or_else(|| {
            panic!("reference-values.txt is missing {id}; run `just reference`")
        });
        assert_eq!(theirs, &want, "Go oracle disagrees with the table for {id}");

        let doc = Document::parse_recover(src);
        assert!(
            doc.diagnostics().is_empty(),
            "{id}: fixture does not parse cleanly: {:?}",
            doc.diagnostics()
        );
        let got = doc
            .value()
            .unwrap_or_else(|e| panic!("{id}: hclito failed to decode the literal heredoc: {e}"));
        assert_eq!(to_json(&got), want, "{id}");
    }
}

struct Known {
    entries: BTreeMap<Failure, String>,
    ratchets: BTreeMap<String, usize>,
}

fn intern(check: &str) -> &'static str {
    [
        "roundtrip",
        "valid",
        "invalid",
        "invalid-position",
        "value",
        "diff",
        "ref_false_accept",
        "ref_false_reject",
    ]
    .into_iter()
    .find(|c| *c == check)
    .unwrap_or_else(|| panic!("known-failures.txt: unknown check {check:?}"))
}

fn load_known() -> Known {
    let mut k = Known {
        entries: BTreeMap::new(),
        ratchets: BTreeMap::new(),
    };
    for (n, line) in read(&root().join("known-failures.txt")).lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (head, reason) = line
            .split_once(" -- ")
            .unwrap_or_else(|| panic!("known-failures.txt:{}: missing ` -- reason`", n + 1));
        let (check, id) = head
            .split_once(' ')
            .unwrap_or_else(|| panic!("known-failures.txt:{}: want `<check> <id>`", n + 1));
        if check == "ratchet" {
            let (name, count) = id.rsplit_once(' ').expect("ratchet <name> <count>");
            k.ratchets.insert(name.to_string(), count.parse().unwrap());
        } else {
            let prev = k.entries.insert(
                (intern(check), id.trim().to_string()),
                reason.trim().to_string(),
            );
            assert!(prev.is_none(), "known-failures.txt:{}: duplicate", n + 1);
        }
    }
    k
}

fn blessing() -> bool {
    std::env::var_os("HCLITO_BLESS").is_some_and(|v| v == "1")
}

fn bless_file(edit: impl FnOnce(&mut Vec<String>)) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = root().join("known-failures.txt");
    let mut lines: Vec<String> = read(&path).lines().map(String::from).collect();
    edit(&mut lines);
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
}

fn bless_and_fail(edit: impl FnOnce(&mut Vec<String>)) -> ! {
    bless_file(edit);
    panic!("known-failures.txt rewritten; review the diff and re-run without HCLITO_BLESS");
}

fn check_golden(name: &str, header: &str, actual: BTreeSet<String>) {
    let path = root().join(name);
    if blessing() {
        let mut text = String::from(header);
        for line in &actual {
            text.push_str(line);
            text.push('\n');
        }
        std::fs::write(&path, text).unwrap();
        panic!("{name} rewritten; review the diff and re-run without HCLITO_BLESS");
    }
    let expected: BTreeSet<String> = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run with HCLITO_BLESS=1 to create it)",
                path.display()
            )
        })
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    let new: Vec<_> = actual.difference(&expected).collect();
    let stale: Vec<_> = expected.difference(&actual).collect();
    let render = |v: Vec<&String>| {
        v.into_iter()
            .map(|s| format!("  {s}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        new.is_empty() && stale.is_empty(),
        "{name}:\nnew:\n{}\nstale:\n{}",
        render(new),
        render(stale)
    );
}

#[test]
fn invalid_fixtures_report_golden_errors() {
    let fixtures = load_all();
    let reference = reference_verdicts();
    let mut actual = BTreeSet::new();
    for f in &fixtures {
        let (label, _) = resolved_label(f, reference);
        if label != Label::Invalid {
            continue;
        }
        let doc = Document::parse_recover(&f.src);
        let diags = doc.diagnostics();
        let line = match diags.first() {
            Some(e) => {
                let (line, col) = e.line_col(&f.src);
                format!("{} {line}:{col} {}", f.id, error_kind_name(e.kind))
            }
            None => format!("{} - missing-error", f.id),
        };
        actual.insert(line);
    }
    check_golden(
        "invalid-errors.txt",
        "# Expected first diagnostic for every invalid conformance fixture,\n\
         # as `<fixture-id> <line>:<col> <kind>`.\n\
         # Generated: HCLITO_BLESS=1 cargo test -p hclito --test conformance invalid_fixtures_report_golden_errors\n",
        actual,
    );
}

#[test]
fn fixtures_match_labels() {
    let fixtures = load_all();
    let report = run_checks(&fixtures);
    let known = load_known();

    if std::env::var("CONFORMANCE_REPORT").is_ok() {
        println!("fixtures: {}", fixtures.len());
        println!("labels (after oracle confirmation): {:?}", report.by_label);
        println!(
            "demoted to unlabeled (hcl-rs rejects): {}",
            report.demoted.len()
        );
        for d in &report.demoted {
            println!("  demoted {d}");
        }
        println!("checks run: {:?}", report.ran);
        println!(
            "expected values not comparable (need evaluation): {}",
            report.value_not_comparable
        );
        if let Some(r) = reference_verdicts() {
            let mut n = 0;
            for f in &fixtures {
                if let Some(&go) = r.get(&verdict_id(&f.id, &f.src)) {
                    n += 1;
                    if go != hclito_accepts(&f.src) {
                        println!(
                            "  fixture disagrees with the Go parser: {} (Go accepts: {go})",
                            f.id
                        );
                    }
                }
            }
            println!("fixtures with a reference verdict: {n}");
        }
        println!(
            "known failures: {} / actual failures: {}",
            known.entries.len(),
            report.failures.len()
        );
        let mut by_check: BTreeMap<&str, usize> = BTreeMap::new();
        for (c, _) in &report.failures {
            *by_check.entry(c).or_default() += 1;
        }
        println!("failures by check: {by_check:?}");
    }

    let value_checks = report.ran.get("value").copied().unwrap_or(0);
    assert!(
        value_checks >= 6,
        "expected at least 6 conformance value checks, ran {value_checks}: {:?}",
        report.ran
    );
    let actual = &report.failures;
    let expected: BTreeSet<_> = known
        .entries
        .keys()
        .filter(|(c, _)| !c.starts_with("ref_"))
        .cloned()
        .collect();
    let new: Vec<_> = actual.difference(&expected).collect();
    let stale: Vec<_> = expected.difference(actual).collect();
    if blessing() {
        bless_and_fail(|lines| {
            lines.retain(|l| {
                !stale
                    .iter()
                    .any(|(c, i)| l.starts_with(&format!("{c} {i} -- ")))
            });
            for (c, i) in &new {
                lines.push(format!("{c} {i} -- TODO triage"));
            }
        });
    }
    assert!(
        new.is_empty(),
        "new conformance failures (fix them, or list them in known-failures.txt with a reason):\n{}",
        new.iter()
            .map(|(c, i)| format!("  {c} {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        stale.is_empty(),
        "known failures that now pass (delete them from known-failures.txt):\n{}",
        stale
            .iter()
            .map(|(c, i)| format!("  {c} {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn mutants(src: &str) -> Vec<String> {
    let chars: Vec<char> = src.chars().collect();
    if chars.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    for k in 1..=8usize {
        let at = chars.len() * k / 9;
        out.push(chars[..at].iter().collect());
        let mut del = chars.clone();
        del.remove(at.min(chars.len() - 1));
        out.push(del.into_iter().collect());
        for ins in ['}', '"', '(', ']', '$', '\n'] {
            let mut v = chars.clone();
            v.insert(at, ins);
            out.push(v.into_iter().collect());
        }
    }
    out
}

fn reference_disagreements(
    reference: &BTreeMap<String, bool>,
    mutants: &[(String, String)],
    panics: &mut Vec<String>,
    missing: &mut Vec<String>,
) -> BTreeSet<Failure> {
    let mut out = BTreeSet::new();
    for (id, m) in mutants {
        let key = verdict_id(id, m);
        let Some(&theirs) = reference.get(&key) else {
            missing.push(id.clone());
            continue;
        };
        match catch_unwind(AssertUnwindSafe(|| hclito_accepts(m))) {
            Ok(true) if !theirs => {
                out.insert(("ref_false_accept", id.clone()));
            }
            Ok(false) if theirs => {
                out.insert(("ref_false_reject", id.clone()));
            }
            Ok(_) => {}
            Err(_) => panics.push(id.clone()),
        }
    }
    out
}

fn skipped(why: &str) {
    assert!(
        std::env::var_os("ITO_FULL").is_none(),
        "ITO_FULL is set but data is missing: {why}"
    );
    println!("SKIPPED: {why}");
}

#[test]
fn mutants_agree_with_the_reference_parser() {
    let Some(reference) = reference_verdicts() else {
        skipped("no reference-verdicts.txt");
        return;
    };
    let known = load_known();
    let fixtures = load_all();
    let mutants = mutant_cases(&fixtures);
    let expected_ids: BTreeSet<String> = fixtures
        .iter()
        .map(|f| verdict_id(&f.id, &f.src))
        .chain(mutants.iter().map(|(id, src)| verdict_id(id, src)))
        .collect();
    let reference_ids: BTreeSet<String> = reference.keys().cloned().collect();
    let missing_ids: Vec<_> = expected_ids.difference(&reference_ids).cloned().collect();
    let extra_ids: Vec<_> = reference_ids.difference(&expected_ids).cloned().collect();
    if std::env::var("CONFORMANCE_REPORT").is_ok() {
        println!(
            "reference coverage: {} current cases, {} missing, {} stale",
            expected_ids.len(),
            missing_ids.len(),
            extra_ids.len()
        );
    }
    assert!(
        missing_ids.is_empty(),
        "reference-verdicts.txt is missing {} current case(s), e.g. {:?} (run `just reference`)",
        missing_ids.len(),
        &missing_ids[..missing_ids.len().min(5)]
    );
    assert!(
        extra_ids.is_empty(),
        "reference-verdicts.txt has {} stale case(s), e.g. {:?} (run `just reference`)",
        extra_ids.len(),
        &extra_ids[..extra_ids.len().min(5)]
    );
    let mut panics = Vec::new();
    let mut missing_lookup = Vec::new();
    let actual = reference_disagreements(reference, &mutants, &mut panics, &mut missing_lookup);
    assert!(
        missing_lookup.is_empty(),
        "reference lookup skipped {} mutant(s), e.g. {:?}",
        missing_lookup.len(),
        &missing_lookup[..missing_lookup.len().min(5)]
    );
    assert!(
        panics.is_empty(),
        "hclito panicked on {} mutants, e.g. {:?}",
        panics.len(),
        &panics[..panics.len().min(5)]
    );
    let expected: BTreeSet<_> = known
        .entries
        .keys()
        .filter(|(c, _)| c.starts_with("ref_"))
        .cloned()
        .collect();
    let new: Vec<_> = actual.difference(&expected).collect();
    let stale: Vec<_> = expected.difference(&actual).collect();
    if std::env::var("CONFORMANCE_REPORT").is_ok() {
        println!(
            "against the Go reference parser: {} disagreements",
            actual.len()
        );
        for (c, id) in &actual {
            println!("  {c} {id}");
        }
    }
    if blessing() {
        bless_and_fail(|lines| {
            lines.retain(|l| {
                !stale
                    .iter()
                    .any(|(c, i)| l.starts_with(&format!("{c} {i} -- ")))
            });
            for (c, i) in &new {
                lines.push(format!("{c} {i} -- TODO triage"));
            }
        });
    }
    assert!(
        new.is_empty(),
        "new disagreements with the reference parser (fix them, or list them in known-failures.txt with a reason):\n{}",
        new.iter()
            .map(|(c, i)| format!("  {c} {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        stale.is_empty(),
        "disagreements that are gone (delete them from known-failures.txt):\n{}",
        stale
            .iter()
            .map(|(c, i)| format!("  {c} {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn own_fixtures_agree_with_the_reference_parser() {
    let Some(reference) = reference_verdicts() else {
        skipped("no reference-verdicts.txt");
        return;
    };
    let mut problems = Vec::new();
    let mut n = 0;
    for f in load_all() {
        let Some(&(_, want)) = OWN_INTENT.iter().find(|(p, _)| f.id.starts_with(p)) else {
            continue;
        };
        n += 1;
        match reference.get(&verdict_id(&f.id, &f.src)) {
            None => problems.push(format!(
                "{}: no reference verdict (run `just reference`)",
                f.id
            )),
            Some(&go) if go != want => problems.push(format!(
                "{}: HashiCorp's parser {} it",
                f.id,
                if go { "accepts" } else { "rejects" }
            )),
            Some(_) => {
                if hclito_accepts(&f.src) != want {
                    problems.push(format!("{}: hclito disagrees with the intent", f.id));
                }
            }
        }
    }
    assert!(n > 20, "only {n} own fixtures found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn mutants_agree_with_hcl_rs() {
    let known = load_known();
    let (mut total, mut false_accept, mut false_reject) = (0usize, 0usize, 0usize);
    let (mut fa_ids, mut fr_ids) = (Vec::new(), Vec::new());
    let mut panics = Vec::new();
    for (id, m) in mutant_cases(&load_all()) {
        let Ok(mine) = catch_unwind(AssertUnwindSafe(|| hclito_accepts(&m))) else {
            panics.push(id);
            continue;
        };
        let Ok(theirs) = catch_unwind(AssertUnwindSafe(|| hcl::parse(&m).is_ok())) else {
            continue;
        };
        total += 1;
        if mine && !theirs {
            false_accept += 1;
            fa_ids.push(id);
        } else if !mine && theirs {
            false_reject += 1;
            fr_ids.push(id);
        }
    }

    assert!(
        panics.is_empty(),
        "hclito panicked on {} mutants, e.g. {:?}",
        panics.len(),
        &panics[..panics.len().min(5)]
    );
    if std::env::var("CONFORMANCE_REPORT").is_ok() {
        println!(
            "mutants: {total}, hclito accepts but hcl-rs rejects: {false_accept}, hclito rejects but hcl-rs accepts: {false_reject}"
        );
        for id in fa_ids.iter().take(5).chain(fr_ids.iter().take(5)) {
            println!("  e.g. {id}");
        }
    }
    let counts = vec![
        ("mutant_false_accept", false_accept),
        ("mutant_false_reject", false_reject),
    ];
    if blessing() {
        bless_and_fail(|lines| {
            for (name, got) in &counts {
                let prefix = format!("ratchet {name} ");
                let line = |reason: &str| format!("{prefix}{got} -- {reason}");
                match lines.iter_mut().find(|l| l.starts_with(&prefix)) {
                    Some(l) => {
                        let reason = l.split_once(" -- ").map_or("", |(_, r)| r).to_string();
                        *l = line(&reason);
                    }
                    None => lines.push(line("TODO describe")),
                }
            }
        });
    }
    let limit = |name: &str| *known.ratchets.get(name).unwrap_or(&0);
    for (name, got) in counts {
        let want = limit(name);
        assert!(
            got <= want,
            "{name}: {got} > baseline {want}: a regression (see CONFORMANCE_REPORT=1)"
        );
        assert!(
            got >= want,
            "{name}: {got} < baseline {want}: lower `ratchet {name}` in known-failures.txt"
        );
    }
}
