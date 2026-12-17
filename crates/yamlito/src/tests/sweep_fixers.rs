use std::collections::BTreeSet;

use crate::ast::{AstNode, Node, Scalar};
use crate::fixers::{self, FixReport, SkipReason};
use crate::syntax::tree_utils::{contains_block_scalar, is_key_position, next_token, prev_token};
use crate::tests::common::Report;
use crate::{BigNumbers, DecodeOptions, LayoutOptions, SyntaxKind, SyntaxToken, SyntaxTree, Value};

#[derive(Clone, Copy)]
enum TargetCheck {
    Trim,
    Reindent {
        indent: Option<usize>,
        seq_indent: Option<usize>,
    },
    Unquote,
    PreferSingleQuotes,
    Hazards,
}

#[derive(Clone, Copy)]
enum Meaning {
    Preserved(TargetCheck),

    Changed,

    Quoted(fn(&str) -> bool),
}

struct Doc {
    source: String,
    tree: SyntaxTree,

    value: Option<Vec<Value>>,

    invalid: bool,
}

const UNRESOLVED: [&str; 8] = [
    "a: *nowhere\nb: \"x\"  \nc: yes\nd: 0755\ne: 1:30\n",
    "&a [*a, yes, 0644, \"q\", 1_000]\n",
    "  k: &a\n      - *a\n      - 1:30\n      - 'plain'\n",
    "a: *x\n---\n  b:   *y # c  \n  c: No\n",
    "- &a\n  k: *a\n  on: \"v\"\n- *b\n- 007\n",
    "? *k\n: \"v\"   \n? 'q'\n: *v\n",
    "{a: *x, b: \"y\", yes: 010, t: 12:30:00}\n",
    "a: &a\n    b: *a\n    c: 2001-01-01\n*z : off\n",
];

fn corpus_docs() -> Vec<Doc> {
    let invalid: BTreeSet<String> = crate::tests::common::suite_cases()
        .into_iter()
        .filter(|case| case.invalid)
        .map(|case| case.input)
        .collect();
    crate::tests::common::corpus()
        .into_iter()
        .chain(UNRESOLVED.map(String::from))
        .filter_map(|source| {
            let tree = crate::parse(&source).ok()?;
            let value = crate::tests::common::structure(&tree).ok();
            let invalid = invalid.contains(&source);
            Some(Doc {
                source,
                tree,
                value,
                invalid,
            })
        })
        .collect()
}

#[test]
fn unresolved_documents_are_swept() {
    let unresolved = |docs: &[Doc]| {
        docs.iter()
            .filter(|doc| doc.value.is_some() && Value::from_stream(&doc.tree).is_err())
            .count()
    };
    for source in UNRESOLVED {
        let tree = crate::parse(source).expect(source);
        let err = Value::from_stream(&tree).expect_err(source).to_string();
        assert!(err.contains("alias"), "{source:?}: {err}");
        crate::tests::common::structure(&tree).expect(source);
    }
    assert!(unresolved(&corpus_docs()) >= UNRESOLVED.len());
    assert!(unresolved(&reindented_docs()) >= UNRESOLVED.len());
    assert!(unresolved(&shifted_docs()) >= UNRESOLVED.len());
    for words in [&OCTALS[..], &SEXAGESIMALS, &BOOL_WORDS, &HAZARDS] {
        assert!(unresolved(&planted_docs(words)) >= UNRESOLVED.len());
    }
}

fn reindented_docs() -> Vec<Doc> {
    let mut out = Vec::new();
    for doc in corpus_docs() {
        let Some(value) = &doc.value else { continue };
        if doc.invalid {
            continue;
        }
        for (mul, add) in [(2, 0), (3, 0), (1, 1), (1, 3), (2, 1)] {
            let source: String = doc
                .source
                .split_inclusive('\n')
                .map(|line| {
                    let indent = line.len() - line.trim_start_matches(' ').len();
                    match indent {
                        0 => line.to_string(),
                        n => format!("{}{}", " ".repeat(n * mul + add), &line[n..]),
                    }
                })
                .collect();
            if source == doc.source {
                continue;
            }
            let Ok(tree) = crate::parse(&source) else {
                continue;
            };
            match crate::tests::common::structure(&tree) {
                Ok(scaled) if crate::tests::common::same_value(&scaled, value) => out.push(Doc {
                    source,
                    tree,
                    value: Some(scaled),
                    invalid: false,
                }),
                _ => {}
            }
        }
    }
    out
}

type Fixer = fn(&mut SyntaxTree) -> FixReport;

fn leaf(text: &str) -> Value {
    let tree = crate::parse(text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
    Value::from_tree(&tree).unwrap_or_else(|e| panic!("{text:?}: {e}"))
}

fn quoted_reference(doc: &Doc, targets: fn(&str) -> bool) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut words = Vec::new();
    let mut pos = 0;
    for t in plain_scalars(&doc.tree) {
        let tagged = t
            .parent()
            .and_then(Scalar::cast)
            .is_some_and(|scalar| Node::Scalar(scalar).tag().is_some());
        if tagged || !targets(t.text()) {
            continue;
        }
        let (start, end): (usize, usize) =
            (t.text_range().start().into(), t.text_range().end().into());
        out.push_str(&doc.source[pos..start]);
        out.push('\'');
        out.push_str(t.text());
        out.push('\'');
        pos = end;
        words.push(t.text().to_string());
    }
    out.push_str(&doc.source[pos..]);
    (out, words)
}

fn scalar_of_token(t: &SyntaxToken) -> Option<Scalar> {
    let parent = t.parent()?;
    (parent.kind() == SyntaxKind::SCALAR)
        .then(|| Scalar::cast(parent))
        .flatten()
}

fn plain_trailing_runs(source: &str, start: usize, text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !matches!(bytes[i], b' ' | b'\t') {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let after = source.as_bytes().get(start + i);
        if matches!(after, None | Some(b'\n' | b'\r')) {
            runs.push(start + run_start..start + i);
        }
    }
    runs
}

fn follows_block_scalar_token(t: &SyntaxToken) -> bool {
    let starts_line = prev_token(t).is_some_and(|p| p.text().ends_with(['\n', '\r']));
    let mut cur = prev_token(t);
    while let Some(prev) = cur {
        match prev.kind() {
            SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE => {}
            SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR => return starts_line,
            _ => return false,
        }
        cur = prev_token(&prev);
    }
    false
}

fn trim_targets(tree: &SyntaxTree, source: &str) -> usize {
    let mut count = 0;
    for t in tree
        .root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
    {
        let kind = t.kind();
        if !(matches!(
            kind,
            SyntaxKind::PLAIN_SCALAR
                | SyntaxKind::SINGLE_QUOTED_SCALAR
                | SyntaxKind::DOUBLE_QUOTED_SCALAR
                | SyntaxKind::LITERAL_SCALAR
                | SyntaxKind::FOLDED_SCALAR
                | SyntaxKind::WHITESPACE
                | SyntaxKind::COMMENT
                | SyntaxKind::DIRECTIVE
        )) {
            continue;
        }
        if kind == SyntaxKind::WHITESPACE && follows_block_scalar_token(&t) {
            continue;
        }
        let start: usize = t.text_range().start().into();
        let text = t.text();
        let is_block = kind.is_block_scalar();
        let header_end = text.find(['\n', '\r']).unwrap_or(text.len());
        for mut run in plain_trailing_runs(source, start, text) {
            if is_block && run.start - start > header_end {
                continue;
            }
            if kind == SyntaxKind::DOUBLE_QUOTED_SCALAR {
                let before = &source[start..run.start];
                let backslashes = before.len() - before.trim_end_matches('\\').len();
                if backslashes % 2 == 1 {
                    run.start += 1;
                    if run.is_empty() {
                        continue;
                    }
                }
            }
            count += 1;
        }
    }
    count
}

fn colon_allows_plain_key_token(t: &SyntaxToken, source: &str) -> bool {
    if !t.parent().is_some_and(|scalar| is_key_position(&scalar)) {
        return true;
    }
    let mut same_line = true;
    let mut cur = next_token(t);
    while let Some(next) = cur {
        match next.kind() {
            SyntaxKind::WHITESPACE => {}
            SyntaxKind::NEWLINE | SyntaxKind::COMMENT => same_line = false,
            SyntaxKind::COLON => {
                let explicit = next.parent().is_some_and(|entry| {
                    entry
                        .children_with_tokens()
                        .any(|el| el.kind() == SyntaxKind::QUESTION)
                });
                let after = source.as_bytes().get(usize::from(next.text_range().end()));
                let spaced = matches!(after, None | Some(b' ' | b'\t' | b'\n' | b'\r'));
                return spaced && (same_line || explicit);
            }
            _ => return true,
        }
        cur = next_token(&next);
    }
    true
}

fn plain_unquotable(t: &SyntaxToken, scalar: &Scalar, source: &str) -> bool {
    let Ok(decoded) = crate::quoting::decoded_text(scalar) else {
        return false;
    };
    if !crate::quoting::is_plain_safe(&decoded) {
        return false;
    }
    let in_flow = t.parent_ancestors().any(|n| n.kind().is_flow());
    if in_flow && decoded.contains(['[', ']', '{', '}', ',']) {
        return false;
    }
    if is_key_position(scalar.syntax()) && !colon_allows_plain_key_token(t, source) {
        return false;
    }
    true
}

fn unquote_targets(tree: &SyntaxTree, source: &str) -> usize {
    let mut count = 0;
    for t in tree
        .root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
    {
        if !matches!(
            t.kind(),
            SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR
        ) {
            continue;
        }
        if t.kind() == SyntaxKind::DOUBLE_QUOTED_SCALAR && t.text().contains('\\') {
            continue;
        }
        if t.text().contains(['\n', '\r']) {
            continue;
        }
        let Some(scalar) = scalar_of_token(&t) else {
            continue;
        };
        if plain_unquotable(&t, &scalar, source) {
            count += 1;
        }
    }
    count
}

fn prefer_single_quote_targets(tree: &SyntaxTree) -> usize {
    let mut count = 0;
    for t in tree
        .root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
    {
        if t.kind() != SyntaxKind::DOUBLE_QUOTED_SCALAR
            || t.text().contains('\\')
            || t.text().contains(['\n', '\r'])
        {
            continue;
        }
        let Some(scalar) = scalar_of_token(&t) else {
            continue;
        };
        let Ok(decoded) = crate::quoting::decoded_text(&scalar) else {
            continue;
        };
        if crate::quoting::as_single_quoted(&decoded).is_some() {
            count += 1;
        }
    }
    count
}

fn hazard_targets(tree: &SyntaxTree) -> usize {
    let mut count = 0;
    for t in plain_scalars(tree) {
        let Some(scalar) = scalar_of_token(&t) else {
            continue;
        };
        if Node::Scalar(scalar.clone()).tag().is_some() || t.text().contains(['\n', '\r']) {
            continue;
        }
        let Ok(Value::String(decoded)) = crate::value::decode::untagged_scalar(&scalar) else {
            continue;
        };
        if !crate::quoting::is_yaml_1_1_hazard(&decoded) {
            continue;
        }
        if decoded == "<<" && is_key_position(scalar.syntax()) {
            continue;
        }
        count += 1;
    }
    count
}

fn reindent_targets(
    tree: &SyntaxTree,
    output: &str,
    indent: Option<usize>,
    seq_indent: Option<usize>,
) -> usize {
    let allow_indentless = indent.is_none() && seq_indent.is_none();
    let indent_w = indent.unwrap_or(2);
    let seq_w = seq_indent.or(indent).unwrap_or(2);
    let start = |node: &crate::SyntaxNode| {
        node.descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
            .map(|t| usize::from(t.text_range().start()))
    };
    let mut count = 0;
    for entry in tree
        .root()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY)
    {
        let mut colon = false;
        let mut value = None;
        for el in entry.children_with_tokens() {
            match el {
                rowan::NodeOrToken::Token(t) => colon |= t.kind() == SyntaxKind::COLON,
                rowan::NodeOrToken::Node(n) if colon && n.kind() != SyntaxKind::NODE_PROPERTIES => {
                    value = Some(n);
                    break;
                }
                rowan::NodeOrToken::Node(_) => {}
            }
        }
        let Some(value) = value else { continue };
        if contains_block_scalar(&value) {
            continue;
        }
        let wanted = match value.kind() {
            SyntaxKind::BLOCK_MAPPING => indent_w,
            SyntaxKind::BLOCK_SEQUENCE => seq_w,
            _ => continue,
        };
        let (Some(key), Some(child)) = (start(&entry), start(&value)) else {
            continue;
        };
        let line = output[..child].rfind('\n').map_or(0, |i| i + 1);
        if child <= key || !output[line..child].bytes().all(|b| b == b' ') || line <= key {
            continue;
        }
        let (key, child) = (text_column(output, key), text_column(output, child));
        let ok = child == key + wanted
            || (allow_indentless && value.kind() == SyntaxKind::BLOCK_SEQUENCE && child == key);
        if !ok {
            count += 1;
        }
    }
    count
}

fn targets_left(check: TargetCheck, tree: &SyntaxTree, source: &str) -> usize {
    match check {
        TargetCheck::Trim => trim_targets(tree, source),
        TargetCheck::Reindent { indent, seq_indent } => {
            reindent_targets(tree, source, indent, seq_indent)
        }
        TargetCheck::Unquote => unquote_targets(tree, source),
        TargetCheck::PreferSingleQuotes => prefer_single_quote_targets(tree),
        TargetCheck::Hazards => hazard_targets(tree),
    }
}

fn yaml12_bool_reference(doc: &Doc) -> (String, usize) {
    let mut out = String::new();
    let mut pos = 0;
    let mut count = 0;
    for t in plain_scalars(&doc.tree) {
        let Some(scalar) = scalar_of_token(&t) else {
            continue;
        };
        if Node::Scalar(scalar.clone()).tag().is_some() {
            continue;
        }
        let Some(b) = crate::quoting::as_yaml_1_1_bool(t.text()) else {
            continue;
        };
        let (start, end): (usize, usize) =
            (t.text_range().start().into(), t.text_range().end().into());
        out.push_str(&doc.source[pos..start]);
        if is_key_position(scalar.syntax()) {
            out.push('\'');
            out.push_str(t.text());
            out.push('\'');
        } else {
            out.push_str(if b { "true" } else { "false" });
        }
        pos = end;
        count += 1;
    }
    out.push_str(&doc.source[pos..]);
    (out, count)
}

fn sweep(name: &str, fixer: Fixer, meaning: Meaning) {
    sweep_over(corpus_docs(), name, fixer, meaning);
}

fn sweep_over(
    docs: Vec<Doc>,
    name: &str,
    fixer: impl Fn(&mut SyntaxTree) -> FixReport,
    meaning: Meaning,
) {
    let mut report = Report::default();
    let mut targets_before = 0usize;
    for doc in docs {
        report.checked();
        if let Meaning::Preserved(check) = meaning {
            targets_before += targets_left(check, &doc.tree, &doc.source);
        }
        let mut tree = doc.tree.clone();
        let (fixed, output) = match crate::tests::common::catch(|| {
            let fixed = fixer(&mut tree);
            (fixed, tree.emit())
        }) {
            Ok(result) => result,
            Err(panic) => {
                report.fail(
                    format!("{name}: panic: {panic}"),
                    format!("{:?}", doc.source),
                );
                continue;
            }
        };
        let example = format!("{:?} -> {output:?}", doc.source);

        let changed_reference = if matches!(meaning, Meaning::Changed) {
            Some(yaml12_bool_reference(&doc))
        } else {
            None
        };

        let count = fixed.changed;
        if fixed
            .skipped
            .iter()
            .any(|s| s.range.start > s.range.end || s.range.end > doc.source.len())
        {
            report.fail(
                format!("{name}: skipped range outside the source"),
                &example,
            );
        }
        if count == 0 && output != doc.source {
            report.fail(
                format!("{name}: reported 0 changes but changed the text"),
                &example,
            );
        }

        for skipped in &fixed.skipped {
            if matches!(
                skipped.reason,
                SkipReason::Unverified | SkipReason::Unparseable
            ) && !doc.invalid
            {
                report.fail(
                    format!("{name}: a rewrite failed verification"),
                    format!("{:?} at {:?}", doc.source, skipped.range),
                );
            }
        }
        let reparsed = match crate::parse(&output) {
            Ok(tree) => tree,
            Err(e) => {
                report.fail(
                    format!("{name}: output unparseable ({})", e.message),
                    example,
                );
                continue;
            }
        };

        if let Meaning::Quoted(targets) = meaning {
            let (expected, words) = quoted_reference(&doc, targets);

            let stopped = doc.invalid && !fixed.skipped.is_empty();
            if output != expected && !stopped {
                report.fail(
                    format!("{name}: not the input with its targets in single quotes"),
                    format!("{example}, expected {expected:?}"),
                );
            }
            if count != words.len() && !stopped {
                report.fail(
                    format!(
                        "{name}: reported {count} changes for {} targets",
                        words.len()
                    ),
                    &example,
                );
            }
            for word in &words {
                let string = Value::String(word.clone());
                if leaf(word) != string || leaf(&format!("'{word}'")) != string {
                    report.fail(
                        format!("{name}: a target is not the string of its text"),
                        format!("{word:?} in {:?}", doc.source),
                    );
                }
            }
        }
        if let Some((expected, targets)) = &changed_reference {
            let stopped = doc.invalid && !fixed.skipped.is_empty();
            if output != *expected && !stopped {
                report.fail(
                    format!("{name}: not the input with booleans typed or quoted keys"),
                    format!("{example}, expected {expected:?}"),
                );
            }
            if count != *targets && !stopped {
                report.fail(
                    format!(
                        "{name}: reported {count} changes for {} YAML 1.1 booleans",
                        *targets
                    ),
                    &example,
                );
            }
        }
        if let Meaning::Preserved(check) = meaning {
            let left = targets_left(check, &reparsed, &output);
            if left > 0 {
                report.fail(
                    format!("{name}: {left} target(s) left after the fixer"),
                    &example,
                );
            }
        }
        if let Some(before) = &doc.value {
            match crate::tests::common::structure(&reparsed) {
                Ok(after) => {
                    let preserved = !matches!(meaning, Meaning::Changed);
                    if preserved && !crate::tests::common::same_value(&after, before) {
                        report.fail(format!("{name}: changed the decoded value"), &example);
                    }
                    if let Some((expected, _)) = &changed_reference {
                        let stopped = doc.invalid && !fixed.skipped.is_empty();
                        if !stopped {
                            match crate::parse(expected)
                                .ok()
                                .and_then(|tree| crate::tests::common::structure(&tree).ok())
                            {
                                Some(expected_value) => {
                                    if !crate::tests::common::same_value(&after, &expected_value) {
                                        report.fail(
                                            format!(
                                                "{name}: decoded value is not the reference \
                                                 value for the boolean rewrite"
                                            ),
                                            format!("{example}, expected {expected:?}"),
                                        );
                                    }
                                }
                                None => report.fail(
                                    format!("{name}: reference output does not decode"),
                                    format!("{example}, expected {expected:?}"),
                                ),
                            }
                        }
                    }
                }
                Err(e) => {
                    report.fail(format!("{name}: output undecodable ({e})"), &example);
                    continue;
                }
            }
        }
        if !crate::tests::common::same_shape(&tree, &reparsed) {
            report.fail(
                format!("{name}: fixed tree != reparse of its output"),
                &example,
            );
        }
        let mut again = reparsed.clone();
        match crate::tests::common::catch(|| fixer(&mut again).changed) {
            Ok(0) => {}
            Ok(_) => report.fail(format!("{name}: not idempotent"), &example),
            Err(panic) => report.fail(format!("{name}: second run panicked: {panic}"), &example),
        }
    }
    report.finish();
    if matches!(meaning, Meaning::Preserved(_)) {
        assert!(
            targets_before > 0,
            "{name}: the no-targets-left check never saw a target"
        );
    }
}

#[test]
fn trim_trailing_whitespace() {
    sweep(
        "trim_trailing_whitespace",
        fixers::trim_trailing_whitespace,
        Meaning::Preserved(TargetCheck::Trim),
    );
}

#[test]
fn reindent() {
    sweep(
        "reindent",
        fixers::reindent,
        Meaning::Preserved(TargetCheck::Reindent {
            indent: None,
            seq_indent: None,
        }),
    );
}

fn shifted_docs() -> Vec<Doc> {
    let mut out = Vec::new();
    for doc in corpus_docs() {
        let Some(value) = &doc.value else { continue };
        if doc.invalid {
            continue;
        }
        for by in [1, 3] {
            let source: String = doc
                .source
                .split_inclusive('\n')
                .map(|line| match line.trim_end_matches(['\n', '\r']) {
                    "" => line.to_string(),
                    _ => format!("{}{line}", " ".repeat(by)),
                })
                .collect();
            let Ok(tree) = crate::parse(&source) else {
                continue;
            };
            match crate::tests::common::structure(&tree) {
                Ok(shifted) if crate::tests::common::same_value(&shifted, value) => out.push(Doc {
                    source,
                    tree,
                    value: Some(shifted),
                    invalid: false,
                }),
                _ => {}
            }
        }
    }

    for source in [
        " '%matches %': 20\n",
        "  a: 1\n  \"%b\":\n      '%c'\n",
        "  - '%a'\n  -   \"%b\"\n",
        "  a: x\n   %y\n  b:\n    - z\n      %w\n",
        "  a: \"x\n   %y\"\n  b: 'x\n   %z'\n",
        " --- : 1\n",
        " a:\n     b: 1\n ... : 2\n",
        "a: 1\n---\n   --- :\n         - c\n",
        "  a: \"x\n   ... y\"\n  b: 'x\n   --- z'\n",
        "  a: [x\n   %y]\n  b: [x,\n   ---\n  ]\n",
        "  - {a: 1,\n   ... : 2}\n",
    ] {
        let tree = crate::parse(source).expect(source);
        let value = crate::tests::common::structure(&tree).expect(source);
        out.push(Doc {
            source: source.to_string(),
            tree,
            value: Some(value),
            invalid: false,
        });
    }
    out
}

fn column_0_markers(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            line.starts_with('%')
                || ["---", "..."].iter().any(|marker| {
                    line.strip_prefix(marker)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
                })
        })
        .count()
}

#[test]
fn reindent_shifted_documents() {
    let docs = shifted_docs();
    assert!(docs.len() > 300, "only {} shifted documents", docs.len());

    let mut report = Report::default();
    let (mut moved, mut kept) = (0, 0);
    for doc in &docs {
        report.checked();
        let mut tree = doc.tree.clone();
        let fixed = fixers::reindent(&mut tree);
        moved += usize::from(fixed.changed > 0);
        kept += fixed
            .skipped
            .iter()
            .filter(|s| s.reason == SkipReason::ColumnZero)
            .count();
        if column_0_markers(&tree.emit()) != column_0_markers(&doc.source) {
            report.fail(
                "reindent: a line became a directive or a document marker",
                format!("{:?} -> {:?}", doc.source, tree.emit()),
            );
        }
    }
    report.finish();
    assert!(moved > 200, "only {moved} documents were re-indented");
    assert!(kept > 0, "no document had to stay off column 0");

    sweep_over(
        docs,
        "reindent",
        fixers::reindent,
        Meaning::Preserved(TargetCheck::Reindent {
            indent: None,
            seq_indent: None,
        }),
    );
}

#[test]
fn reindent_other_indent_widths() {
    let mut moved = 0;
    for doc in reindented_docs() {
        let mut tree = doc.tree.clone();
        moved += usize::from(fixers::reindent(&mut tree).changed > 0);
    }
    assert!(moved > 100, "only {moved} documents were re-indented");
    sweep_over(
        reindented_docs(),
        "reindent",
        fixers::reindent,
        Meaning::Preserved(TargetCheck::Reindent {
            indent: None,
            seq_indent: None,
        }),
    );
    sweep_over(
        reindented_docs(),
        "trim_trailing_whitespace",
        fixers::trim_trailing_whitespace,
        Meaning::Preserved(TargetCheck::Trim),
    );
    sweep_over(
        reindented_docs(),
        "unquote_scalars",
        fixers::unquote_scalars,
        Meaning::Preserved(TargetCheck::Unquote),
    );
}

struct Asked {
    options: LayoutOptions,
    indent: usize,
    seq_indent: usize,
}

fn explicit_layouts() -> Vec<Asked> {
    let mut out = Vec::new();
    for indent in 1..=8 {
        let options = LayoutOptions::default().with_indent(indent);
        out.push(Asked {
            options: options.clone(),
            indent,
            seq_indent: indent,
        });
        for seq_indent in [0, 9 - indent] {
            out.push(Asked {
                options: options.clone().with_seq_indent(seq_indent),
                indent,
                seq_indent,
            });
        }
    }

    for seq_indent in [0, 3] {
        out.push(Asked {
            options: LayoutOptions::default().with_seq_indent(seq_indent),
            indent: 2,
            seq_indent,
        });
    }
    out
}

fn text_column(source: &str, offset: usize) -> usize {
    let start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    source[start..offset]
        .chars()
        .filter(|c| *c != '\u{FEFF}')
        .count()
}

fn misplaced(tree: &SyntaxTree, output: &str, asked: &Asked) -> Option<(usize, usize, usize)> {
    let start = |node: &crate::SyntaxNode| {
        node.descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
            .map(|t| usize::from(t.text_range().start()))
    };
    for entry in tree
        .root()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::BLOCK_MAPPING_ENTRY)
    {
        let mut colon = false;
        let mut value = None;
        for el in entry.children_with_tokens() {
            match el {
                rowan::NodeOrToken::Token(t) => colon |= t.kind() == SyntaxKind::COLON,
                rowan::NodeOrToken::Node(n) if colon && n.kind() != SyntaxKind::NODE_PROPERTIES => {
                    value = Some(n);
                    break;
                }
                rowan::NodeOrToken::Node(_) => {}
            }
        }
        let Some(value) = value else { continue };
        let wanted = match value.kind() {
            SyntaxKind::BLOCK_MAPPING => asked.indent,
            SyntaxKind::BLOCK_SEQUENCE => asked.seq_indent,
            _ => continue,
        };
        let (Some(key), Some(child)) = (start(&entry), start(&value)) else {
            continue;
        };
        let line = output[..child].rfind('\n').map_or(0, |i| i + 1);
        if child <= key || !output[line..child].bytes().all(|b| b == b' ') || line <= key {
            continue;
        }
        let (key, child) = (text_column(output, key), text_column(output, child));
        if child != key + wanted {
            return Some((key, child, wanted));
        }
    }
    None
}

#[test]
fn reindent_with_explicit_widths() {
    for asked in explicit_layouts() {
        let name = format!("reindent_with {:?}", asked.options);
        let fixer = |tree: &mut SyntaxTree| {
            fixers::reindent_with(tree, &asked.options).expect("good widths")
        };
        sweep_over(
            corpus_docs(),
            &name,
            fixer,
            Meaning::Preserved(TargetCheck::Reindent {
                indent: asked.options.indent,
                seq_indent: asked.options.seq_indent,
            }),
        );
    }

    for options in [
        LayoutOptions::default().with_indent(4),
        LayoutOptions::default().with_indent(1).with_seq_indent(0),
        LayoutOptions::default().with_indent(3).with_seq_indent(5),
    ] {
        let name = format!("reindent_with {options:?} (rescaled)");
        let fixer =
            |tree: &mut SyntaxTree| fixers::reindent_with(tree, &options).expect("good widths");
        sweep_over(
            reindented_docs(),
            &name,
            fixer,
            Meaning::Preserved(TargetCheck::Reindent {
                indent: options.indent,
                seq_indent: options.seq_indent,
            }),
        );
    }
}

#[test]
fn reindent_with_nothing_is_reindent() {
    let mut report = Report::default();
    for doc in corpus_docs().into_iter().chain(reindented_docs()) {
        report.checked();
        let (mut plain, mut with) = (doc.tree.clone(), doc.tree.clone());
        let a = fixers::reindent(&mut plain);
        let b = fixers::reindent_with(&mut with, &LayoutOptions::default()).expect("no widths");
        if plain.emit() != with.emit() || a != b {
            report.fail(
                "reindent_with without options is not reindent",
                format!("{:?}", doc.source),
            );
        }
    }
    report.finish();
}

#[test]
fn reindent_with_puts_collections_at_the_widths() {
    let mut report = Report::default();
    let layouts = explicit_layouts();
    let (mut placed, mut converted) = (0usize, 0usize);
    let docs: Vec<Doc> = corpus_docs()
        .into_iter()
        .chain(reindented_docs().into_iter().step_by(7))
        .filter(|doc| !doc.invalid)
        .collect();
    for doc in &docs {
        for (i, asked) in layouts.iter().enumerate() {
            let mut tree = doc.tree.clone();
            let fixed = fixers::reindent_with(&mut tree, &asked.options).expect("good widths");
            if !fixed.skipped.is_empty() {
                continue;
            }
            report.checked();
            let output = tree.emit();
            let example = format!("{:?} {:?} -> {output:?}", doc.source, asked.options);
            let Ok(reparsed) = crate::parse(&output) else {
                report.fail("reindent_with: output unparseable", example);
                continue;
            };
            if let Some((key, child, wanted)) = misplaced(&reparsed, &output, asked) {
                report.fail(
                    "reindent_with: a collection is not at the width asked for",
                    format!(
                        "{example}: at column {child} below a key at {key}, asked for {wanted}"
                    ),
                );
                continue;
            }
            placed += 1;

            let property_line = doc.source.lines().any(|line| {
                let line = line.split(" #").next().unwrap_or(line).trim();
                !line.is_empty() && line.split(' ').all(|word| word.starts_with(['&', '!']))
            });
            if property_line {
                continue;
            }
            let other = &layouts[(i + 7) % layouts.len()];
            let mut direct = doc.tree.clone();
            if !fixers::reindent_with(&mut direct, &other.options)
                .expect("good widths")
                .skipped
                .is_empty()
            {
                continue;
            }
            report.checked();
            let second = fixers::reindent_with(&mut tree, &other.options).expect("good widths");
            if !second.skipped.is_empty() || tree.emit() != direct.emit() {
                report.fail(
                    "reindent_with: a second pass with another width is not that width",
                    format!(
                        "{:?} {:?} then {:?} -> {:?}, directly {:?}",
                        doc.source,
                        asked.options,
                        other.options,
                        tree.emit(),
                        direct.emit()
                    ),
                );
                continue;
            }
            converted += 1;
        }
    }
    assert!(
        placed > 5_000 && converted > 5_000,
        "{placed} documents placed, {converted} converted"
    );
    report.finish();
}

#[test]
fn unquote_scalars() {
    sweep(
        "unquote_scalars",
        fixers::unquote_scalars,
        Meaning::Preserved(TargetCheck::Unquote),
    );
}

#[test]
fn prefer_single_quotes() {
    sweep(
        "prefer_single_quotes",
        fixers::prefer_single_quotes,
        Meaning::Preserved(TargetCheck::PreferSingleQuotes),
    );
}

#[test]
fn yaml11_bool_to_yaml12() {
    sweep(
        "yaml11_bool_to_yaml12",
        fixers::yaml11_bool_to_yaml12,
        Meaning::Changed,
    );
}

const OCTALS: [&str; 4] = ["0755", "007", "00", "0644"];
const SEXAGESIMALS: [&str; 4] = ["1:30", "190:20:30", "-12:34:56.78", "0:0"];
const BOOL_WORDS: [&str; 5] = ["yes", "No", "OFF", "on", "YES"];

const OCTAL: Meaning = Meaning::Quoted(crate::quoting::is_yaml_1_1_octal);
const SEXAGESIMAL: Meaning = Meaning::Quoted(crate::quoting::is_yaml_1_1_sexagesimal);
const BOOL_WORD: Meaning = Meaning::Quoted(|s| crate::quoting::as_yaml_1_1_bool(s).is_some());

fn sweep_quoting(name: &str, fixer: Fixer, meaning: Meaning, words: &[&str], least: usize) {
    sweep(name, fixer, meaning);
    let docs = planted_docs(words);
    let Meaning::Quoted(targets) = meaning else {
        unreachable!()
    };
    let (mut quoted, mut tagged) = (0, 0);
    for doc in &docs {
        quoted += quoted_reference(doc, targets).1.len();
        tagged += plain_scalars(&doc.tree)
            .iter()
            .filter(|t| targets(t.text()))
            .filter_map(|t| t.parent().and_then(Scalar::cast))
            .filter(|scalar| Node::Scalar(scalar.clone()).tag().is_some())
            .count();
    }
    assert!(quoted > least, "{name}: only {quoted} scalars to quote");
    assert!(
        tagged > 50,
        "{name}: only {tagged} tagged scalars to leave alone"
    );
    sweep_over(docs, name, fixer, meaning);
}

#[test]
fn yaml11_octal_to_quoted() {
    assert_eq!(leaf("0755"), Value::String("0755".into()));
    assert_eq!(leaf("755"), Value::Integer(755));
    sweep_quoting(
        "yaml11_octal_to_quoted",
        fixers::yaml11_octal_to_quoted,
        OCTAL,
        &OCTALS,
        4000,
    );
}

#[test]
fn yaml11_sexagesimal_to_quoted() {
    sweep_quoting(
        "yaml11_sexagesimal_to_quoted",
        fixers::yaml11_sexagesimal_to_quoted,
        SEXAGESIMAL,
        &SEXAGESIMALS,
        4000,
    );
}

#[test]
fn yaml11_bool_to_quoted() {
    sweep_quoting(
        "yaml11_bool_to_quoted",
        fixers::yaml11_bool_to_quoted,
        BOOL_WORD,
        &BOOL_WORDS,
        4000,
    );
}

#[test]
fn yaml11_bool_to_yaml12_bool_planted() {
    sweep_over(
        planted_docs(&BOOL_WORDS),
        "yaml11_bool_to_yaml12",
        fixers::yaml11_bool_to_yaml12,
        Meaning::Changed,
    );
}

#[test]
fn yaml11_hazards_to_quoted() {
    sweep(
        "yaml11_hazards_to_quoted",
        fixers::yaml11_hazards_to_quoted,
        Meaning::Preserved(TargetCheck::Hazards),
    );
}

fn plain_scalars(tree: &SyntaxTree) -> Vec<SyntaxToken> {
    tree.root()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| t.kind() == SyntaxKind::PLAIN_SCALAR)
        .collect()
}

const HAZARDS: [&str; 12] = [
    "y",
    "N",
    "1_000",
    "0b11",
    "2001-01-01",
    "<<",
    "=",
    "0x_1",
    "yes",
    "1:30",
    "-010",
    "2001-12-14t21:59:43.10-05:00",
];

fn planted_docs(words: &[&str]) -> Vec<Doc> {
    let mut out = Vec::new();
    for doc in corpus_docs() {
        if doc.invalid || doc.value.is_none() {
            continue;
        }
        let plain: Vec<std::ops::Range<usize>> = plain_scalars(&doc.tree)
            .iter()
            .filter(|t| !t.text().contains(['\n', '\r']))
            .map(|t| t.text_range().start().into()..t.text_range().end().into())
            .collect();
        if plain.is_empty() {
            continue;
        }
        for hazard in words {
            let mut source = String::new();
            let mut pos = 0;
            for r in &plain {
                source.push_str(&doc.source[pos..r.start]);
                source.push_str(hazard);
                pos = r.end;
            }
            source.push_str(&doc.source[pos..]);
            let Ok(tree) = crate::parse(&source) else {
                continue;
            };
            let Ok(value) = crate::tests::common::structure(&tree) else {
                continue;
            };
            out.push(Doc {
                source,
                tree,
                value: Some(value),
                invalid: false,
            });
        }
    }

    for word in words {
        for source in [
            format!("k: !!str\n  &a {word}\nl: &b\n  !t {word}\nm: &c {word}\n"),
            format!("- !t &a {word}\n- &b !t {word}\n-\n  !t\n  # c\n  &c {word}\n- {word}\n"),
        ] {
            let tree = crate::parse(&source).expect(&source);
            let value = crate::tests::common::structure(&tree).expect(&source);
            out.push(Doc {
                source,
                tree,
                value: Some(value),
                invalid: false,
            });
        }
    }
    out
}

#[test]
fn quote_yaml_1_1_hazards_planted() {
    let docs = planted_docs(&HAZARDS);
    assert!(docs.len() > 1000, "only {} planted documents", docs.len());

    let mut report = Report::default();
    let mut quoted = 0;
    for doc in &docs {
        report.checked();
        let mut tree = doc.tree.clone();
        let fixed = fixers::yaml11_hazards_to_quoted(&mut tree);
        quoted += fixed.changed;
        let left = plain_scalars(&tree)
            .into_iter()
            .filter(|t| {
                let Some(scalar) = t.parent().and_then(Scalar::cast) else {
                    return false;
                };
                let node = Node::Scalar(scalar);
                if node.tag().is_some() {
                    return false;
                }
                let options = DecodeOptions {
                    big_numbers: BigNumbers::Str,
                    ..DecodeOptions::default()
                };
                match Value::from_node_with(&node, &options) {
                    Ok(Value::String(s)) => crate::quoting::is_yaml_1_1_hazard(&s),
                    _ => false,
                }
            })
            .count();
        let reported = fixed
            .skipped
            .iter()
            .filter(|s| matches!(s.reason, SkipReason::MergeKey | SkipReason::MultiLine))
            .count();
        if left != reported {
            report.fail(
                format!("yaml11_hazards_to_quoted: {left} hazards left, {reported} reported"),
                format!("{:?} -> {:?}", doc.source, tree.emit()),
            );
        }
    }
    report.finish();
    assert!(quoted > 5000, "only {quoted} scalars were quoted");

    sweep_over(
        docs,
        "yaml11_hazards_to_quoted",
        fixers::yaml11_hazards_to_quoted,
        Meaning::Preserved(TargetCheck::Hazards),
    );
}
