use std::collections::VecDeque;

use crate::tests::common::{Rng, catch, corpus};
use crate::{
    BigNumbers, DecodeOptions, DuplicateKeys, MergeKeys, ParseError, ParseOptions, Seg, SegBuf,
    SyntaxKind, SyntaxTree, UnknownTags, Value,
};
use rowan::WalkEvent;

const MAX_INPUT_CHARS: usize = 2_048;
const MAX_PATHS_PER_TREE: usize = 8;

const HOSTILE_CHARS: &[&str] = &[
    "\u{FEFF}",
    "\0",
    "\u{1}",
    "\u{7F}",
    "\u{80}",
    "\u{85}",
    "\u{9F}",
    "\u{2028}",
    "\u{2029}",
    "\u{200B}",
    "\u{0301}",
    "\u{FEFF}\u{FEFF}",
    "\u{1F600}",
    "é",
    "中",
    "\r",
    "\r\n",
    "\n",
    "\t",
    " ",
    ":",
    "[",
    "]",
    "{",
    "}",
    "#",
    "&a",
    "*a",
    "!",
    "?",
    "-",
    "|",
    ">",
    "'",
    "\"",
    "\\",
    "%",
];

const YAML_TOKENS: &[&str] = &[
    "\n",
    "\r\n",
    "\r",
    " ",
    "  ",
    "\t",
    ":",
    ": ",
    "- ",
    "-",
    "?",
    "? ",
    ",",
    "[",
    "]",
    "{",
    "}",
    "#",
    " #",
    "'",
    "\"",
    "|",
    ">",
    "|-",
    ">+2",
    "|2",
    "&a ",
    "*a",
    "!t ",
    "!!str ",
    "!!int ",
    "!<tag:x>",
    "---",
    "...",
    "---\n",
    "...\n",
    "%YAML 1.2\n",
    "%YAML 1.1\n",
    "%TAG !e! tag:example.com,2000:\n",
    "\\",
    "\\n",
    "\\x41",
    "\\u0041",
    "\\uD800",
    "a",
    "\u{FEFF}",
    "é",
    "\u{85}",
    "\u{2028}",
    "<<: ",
    "--- !!map\n",
];

const HOSTILE_SEEDS: &[&str] = &[
    "a: &a [*a]\n",
    "a: &a\n  b: *a\n",
    "[*a]\na: &a 1\n",
    "a: &a 1\nb: &b [*a, *b]\nc: *b\n",
    "base: &b {a: 1, b: 2}\nchild:\n  <<: *b\n  c: 3\n",
    "base: &b {a: 1}\nother: &o {b: 2}\nchild:\n  <<: [*b, *o]\n",
    "a: &a\n  b: &b\n    c: &c [1, 2]\nd: [*a, *b, *c]\n",
    "--- &a\n- *a\n",
    "{a: 1, a: 2, a: 3}\n",
    "? [a, b]\n: c\n",
    "? - a\n: - b\n",
    "- ? a\n  : b\n",
    "a: |+\n  text\n\n\n",
    "a: >-\n  folded\n  text\n",
    "a: |2-\n    indented\n",
    "\u{FEFF}%YAML 1.2\n---\na: \"\\uD800\"\n",
    "%TAG !e! tag:example.com,2000:\n---\n!e!foo bar\n",
    "a: !!binary abc\nb: !!timestamp 2001-01-01\nc: !!set {a: null}\n",
    "a: 1\r\nb: [1,\r\n  2]\r\n---\r\nc: 3\r\n",
    "a:\n\tb: 1\n",
    "key: 'unterminated\n",
    "key: \"bad \\q escape\"\n",
    "[a: b, c: d, {e: f}: g]\n",
    "&a !t [*a, !u *a]\n",
];

fn mutate_robust(rng: &mut Rng, source: &str, max_ops: usize) -> String {
    let mut text = source.to_string();
    let ops = 1 + rng.below(max_ops);
    for _ in 0..ops {
        text = apply_operation(rng, &text);
    }
    text
}

fn apply_operation(rng: &mut Rng, text: &str) -> String {
    match rng.below(8) {
        0 => edit_chars(rng, text),
        1 => truncate(rng, text),
        2 => splice_lines(rng, text),
        3 => splice_lines(rng, text),
        4 => edit_yaml_token(rng, text),
        5 => edit_yaml_token(rng, text),
        6 => repeat_bounded(rng, text),
        _ => nest_bounded(rng, text),
    }
}

fn chars_of(text: &str) -> Vec<char> {
    text.chars().take(MAX_INPUT_CHARS).collect()
}

fn from_chars(chars: Vec<char>) -> String {
    chars.into_iter().collect()
}

fn edit_chars(rng: &mut Rng, text: &str) -> String {
    let mut chars = chars_of(text);
    let token: Vec<char> = HOSTILE_CHARS[rng.below(HOSTILE_CHARS.len())]
        .chars()
        .collect();
    match rng.below(3) {
        0 => {
            let at = rng.below(chars.len() + 1);
            chars.splice(at..at, token);
        }
        1 if !chars.is_empty() => {
            let at = rng.below(chars.len());
            chars.remove(at);
        }
        2 if !chars.is_empty() => {
            let at = rng.below(chars.len());
            let end = (at + 1 + rng.below(8)).min(chars.len());
            chars.splice(at..end, token);
        }
        _ => {}
    }
    from_chars(chars)
}

fn truncate(rng: &mut Rng, text: &str) -> String {
    let mut chars = chars_of(text);
    let at = rng.below(chars.len() + 1);
    chars.truncate(at);
    from_chars(chars)
}

fn line_ranges(chars: &[char]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\r' => {
                i += 1;
                if i < chars.len() && chars[i] == '\n' {
                    i += 1;
                }
                lines.push((start, i));
                start = i;
            }
            '\n' => {
                i += 1;
                lines.push((start, i));
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < chars.len() || lines.is_empty() {
        lines.push((start, chars.len()));
    }
    lines
}

fn splice_lines(rng: &mut Rng, text: &str) -> String {
    let mut chars = chars_of(text);
    let lines = line_ranges(&chars);
    let line_count = lines.len();
    let start_line = rng.below(line_count);
    let span = (1 + rng.below(3)).min(line_count - start_line);
    let start = lines[start_line].0;
    let end = lines[start_line + span - 1].1;

    match rng.below(6) {
        0 => {
            // Duplicate a line run at another line boundary.
            let segment: Vec<char> = chars[start..end].to_vec();
            let target_line = rng.below(line_count);
            let target = lines[target_line].0;
            chars.splice(target..target, segment);
        }
        1 => {
            // Delete a line run.
            chars.drain(start..end);
        }
        2 => {
            // Move a line run to another line boundary.
            let segment: Vec<char> = chars[start..end].to_vec();
            chars.drain(start..end);
            let lines_after = line_ranges(&chars);
            let target_line = rng.below(lines_after.len());
            let target = lines_after[target_line].0;
            chars.splice(target..target, segment);
        }
        3 => {
            // Indent a line run by spaces or a tab.
            let prefix = match rng.below(3) {
                0 => vec![' '],
                1 => vec![' ', ' '],
                _ => vec!['\t'],
            };
            let mut insertions = Vec::new();
            for &(line_start, _) in &lines[start_line..start_line + span] {
                if line_start >= start {
                    insertions.push(line_start);
                }
            }
            for at in insertions.into_iter().rev() {
                chars.splice(at..at, prefix.iter().copied());
            }
        }
        4 => {
            // Dedent a line run by up to two spaces or a tab.
            let mut removals = Vec::new();
            for &(line_start, line_end) in &lines[start_line..start_line + span] {
                let mut remove = 0;
                if line_start < line_end && chars[line_start] == '\t' {
                    remove = 1;
                } else {
                    while remove < 2
                        && line_start + remove < line_end
                        && chars[line_start + remove] == ' '
                    {
                        remove += 1;
                    }
                }
                if remove > 0 {
                    removals.push((line_start, line_start + remove));
                }
            }
            for (from, to) in removals.into_iter().rev() {
                chars.drain(from..to);
            }
        }
        _ => {
            // Join two adjacent lines by removing the first line break.
            let line = rng.below(line_count);
            let line_end = lines[line].1;
            if line + 1 < line_count && line_end > lines[line].0 {
                let mut break_start = line_end - 1;
                if chars[break_start] == '\n'
                    && break_start > lines[line].0
                    && chars[break_start - 1] == '\r'
                {
                    break_start -= 1;
                }
                chars.drain(break_start..line_end);
            }
        }
    }
    from_chars(chars)
}

fn char_boundary_at_or_before(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn edit_yaml_token(rng: &mut Rng, text: &str) -> String {
    let token = YAML_TOKENS[rng.below(YAML_TOKENS.len())];
    let mut occurrences = Vec::new();
    for (at, _) in text.match_indices(token) {
        occurrences.push(at);
        if occurrences.len() >= 32 {
            break;
        }
    }
    if occurrences.is_empty() {
        let insertion = YAML_TOKENS[rng.below(YAML_TOKENS.len())];
        let at = char_boundary_at_or_before(text, rng.below(text.len() + 1));
        let mut out = String::with_capacity(text.len() + insertion.len());
        out.push_str(&text[..at]);
        out.push_str(insertion);
        out.push_str(&text[at..]);
        return out;
    }
    let found = occurrences[rng.below(occurrences.len())];
    let replacement = YAML_TOKENS[rng.below(YAML_TOKENS.len())];
    let mut out = String::with_capacity(text.len() - token.len() + replacement.len());
    out.push_str(&text[..found]);
    out.push_str(replacement);
    out.push_str(&text[found + token.len()..]);
    out
}

fn repeat_bounded(rng: &mut Rng, text: &str) -> String {
    let chars = chars_of(text);
    if chars.is_empty() {
        return text.to_string();
    }
    let at = rng.below(chars.len());
    let len = (1 + rng.below(40)).min(chars.len() - at);
    let segment: Vec<char> = chars[at..at + len].to_vec();
    let room = MAX_INPUT_CHARS.saturating_sub(chars.len());
    let max_repeat = if segment.is_empty() {
        0
    } else {
        (1 + rng.below(8)).min(room / segment.len())
    };
    if max_repeat == 0 {
        return from_chars(chars);
    }
    let mut out: Vec<char> = chars[..at].to_vec();
    for _ in 0..=max_repeat {
        out.extend_from_slice(&segment);
    }
    out.extend_from_slice(&chars[at + len..]);
    from_chars(out)
}

fn nest_bounded(rng: &mut Rng, text: &str) -> String {
    let chars = chars_of(text);
    let room = MAX_INPUT_CHARS.saturating_sub(chars.len());
    if room == 0 {
        return from_chars(chars);
    }
    let levels = (1 + rng.below(8)).min(room / 2);
    let mut out = String::new();
    match rng.below(4) {
        0 => {
            out.push_str(&"[".repeat(levels));
            out.push_str(text);
            out.push_str(&"]".repeat(levels));
        }
        1 => {
            out.push_str(&"{a: ".repeat(levels));
            out.push_str(text);
            out.push_str(&"}".repeat(levels));
        }
        2 => {
            out.push_str(&"- ".repeat(levels));
            out.push_str(text);
        }
        _ => {
            let indent = " ".repeat(levels);
            for (i, line) in text.split_inclusive('\n').enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(&indent);
                out.push_str(line);
            }
            if text.is_empty() {
                out.push_str(&indent);
            }
        }
    }
    from_chars(chars_of(&out))
}

fn seed_corpus() -> Vec<String> {
    let mut seeds = corpus();
    seeds.extend(HOSTILE_SEEDS.iter().map(|s| (*s).to_string()));
    let depth = 140;
    seeds.push(format!("{}{}\n", "[".repeat(depth), "]".repeat(depth)));
    seeds.push(format!("{}a\n", "- ".repeat(depth)));
    let mut mapping = String::new();
    for level in 0..30 {
        mapping.push_str(&" ".repeat(level));
        mapping.push_str("k:\n");
    }
    seeds.push(mapping);
    let mut alias_chain = String::from("a0: &a0 1\n");
    for i in 1..8 {
        alias_chain.push_str(&format!("a{i}: &a{i} [*a{}]\n", i - 1));
    }
    seeds.push(alias_chain);
    let mut laughs = String::new();
    for i in 0..4 {
        laughs.push_str(&format!("l{i}: &l{i}\n"));
        if i == 0 {
            laughs.push_str("  - x\n");
        } else {
            laughs.push_str(&format!("  - *l{}\n", i - 1));
            laughs.push_str(&format!("  - *l{}\n", i - 1));
        }
    }
    seeds.push(laughs);
    seeds.sort();
    seeds.dedup();
    seeds
}

fn iterations(default: usize) -> usize {
    std::env::var("YAMLITO_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn truncate_message(message: &str, max: usize) -> String {
    message.chars().take(max).collect()
}

fn guard<T>(label: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    catch(f).map_err(|panic| format!("panic in {label}: {}", truncate_message(&panic, 120)))
}

fn parse_options() -> Vec<(&'static str, ParseOptions)> {
    vec![
        ("parse::default", ParseOptions::default()),
        (
            "parse::max_depth=0",
            ParseOptions::default().with_max_depth(0),
        ),
        (
            "parse::max_depth=2",
            ParseOptions::default().with_max_depth(2),
        ),
        (
            "parse::max_depth=256",
            ParseOptions::default().with_max_depth(256),
        ),
    ]
}

fn decode_options() -> Vec<(&'static str, DecodeOptions)> {
    vec![
        ("decode::default", DecodeOptions::default()),
        (
            "decode::no_aliases",
            DecodeOptions::default().with_expand_aliases(false),
        ),
        (
            "decode::duplicate_error",
            DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error),
        ),
        (
            "decode::merge_on",
            DecodeOptions::default().with_merge_keys(MergeKeys::On),
        ),
        (
            "decode::unknown_error",
            DecodeOptions::default().with_unknown_tags(UnknownTags::Error),
        ),
        (
            "decode::big_numbers",
            DecodeOptions::default().with_big_numbers(BigNumbers::Str),
        ),
        (
            "decode::small_limits",
            DecodeOptions::default()
                .with_max_alias_depth(1)
                .with_max_expanded_nodes(8),
        ),
    ]
}

fn check_parse_errors(input: &str, errors: &[ParseError]) -> Result<(), String> {
    if !errors.is_sorted_by_key(|e| e.offset) {
        return Err("errors out of source order".to_string());
    }
    if errors.len() > ParseOptions::MAX_ERRORS + 1 {
        return Err("more errors than the limit".to_string());
    }
    for error in errors {
        if usize::from(error.offset) > input.len()
            || !input.is_char_boundary(usize::from(error.offset))
        {
            return Err("error offset outside the input or inside a character".to_string());
        }
        guard("ParseError::line_col", || error.line_col(input))?;
        guard("ParseError::position", || error.position(input))?;
        guard("ParseError::text_range", || error.text_range(input))?;
        guard("ParseError::display", || error.to_string())?;
        guard("ParseError::debug", || format!("{error:?}"))?;
    }
    Ok(())
}

fn check_value_error(input: &str, error: &crate::ValueError) -> Result<(), String> {
    let offset = usize::from(error.offset);
    if offset > input.len() || !input.is_char_boundary(offset) {
        return Err("value error offset outside the input or inside a character".to_string());
    }
    guard("ValueError::line_col", || error.line_col(input))?;
    guard("ValueError::position", || error.position(input))?;
    guard("ValueError::text_range", || error.text_range())?;
    guard("ValueError::display", || error.to_string())?;
    guard("ValueError::debug", || format!("{error:?}"))?;
    Ok(())
}

fn check_tree_depth(tree: &SyntaxTree, max_depth: usize) -> Result<(), String> {
    let mut depth = 0usize;
    for event in tree.root().preorder() {
        let (node, delta) = match &event {
            WalkEvent::Enter(node) => (node, 1isize),
            WalkEvent::Leave(node) => (node, -1isize),
        };
        if matches!(
            node.kind(),
            SyntaxKind::BLOCK_MAPPING
                | SyntaxKind::BLOCK_SEQUENCE
                | SyntaxKind::FLOW_MAPPING
                | SyntaxKind::FLOW_SEQUENCE
        ) {
            depth = depth.wrapping_add_signed(delta);
            if depth > max_depth {
                return Err(format!("tree deeper than max_depth {max_depth}"));
            }
        }
    }
    Ok(())
}

fn check_error_tokens(tree: &SyntaxTree, errors: &[ParseError]) -> Result<(), String> {
    let skipped = tree
        .root()
        .descendants_with_tokens()
        .filter(|el| el.kind() == SyntaxKind::ERROR)
        .count();
    if skipped > errors.len() {
        return Err("more ERROR tokens than errors".to_string());
    }
    Ok(())
}

fn check_parse_variant(
    input: &str,
    label: &str,
    options: &ParseOptions,
) -> Result<(SyntaxTree, Vec<ParseError>), String> {
    let (tree, errors) = guard(label, || crate::parse_recover_with(input, options))?;
    if tree.emit() != input {
        return Err(format!("{label}: emit() != input"));
    }
    check_parse_errors(input, &errors)?;
    check_error_tokens(&tree, &errors)?;
    check_tree_depth(&tree, options.max_depth)?;

    let strict = guard(label, || crate::parse_with(input, options))?;
    match (&strict, errors.first()) {
        (Ok(strict_tree), None) => {
            let strict_dump = guard("debug::cst_string", || {
                crate::debug::cst_string(strict_tree)
            })?;
            let recovered_dump = guard("debug::cst_string", || crate::debug::cst_string(&tree))?;
            if strict_dump != recovered_dump {
                return Err(format!(
                    "{label}: parse and parse_recover build different trees"
                ));
            }
        }
        (Err(strict_error), Some(first)) if strict_error == first => {}
        (Err(_), Some(_)) => return Err(format!("{label}: first error differs from parse()")),
        (Ok(_), Some(_)) => {
            return Err(format!(
                "{label}: parse_recover reports errors parse() does not"
            ));
        }
        (Err(_), None) => {
            return Err(format!(
                "{label}: parse_recover misses the error of parse()"
            ));
        }
    }
    Ok((tree, errors))
}

fn check_tree_api(tree: &SyntaxTree, max_paths: usize, probes: bool) -> Result<(), String> {
    guard("debug::cst_string", || crate::debug::cst_string(tree))?;
    guard("debug::ast_string", || crate::debug::ast_string(tree))?;
    guard("ast::duplicates", || crate::ast::duplicates(tree))?;
    guard("ast::stream walk", || {
        let stream = crate::ast::root(tree);
        let _ = stream.len();
        let _ = stream.is_empty();
        for doc in stream.documents() {
            let _ = doc.leading_comment();
            let _ = doc.root_node();
            if let Some(directives) = doc.directives() {
                for token in directives.directives() {
                    let _ = token.text();
                }
            }
        }
    })?;

    guard("ast path sweep", || {
        let mut visited = 0usize;
        let mut queue: VecDeque<Vec<SegBuf>> = VecDeque::new();
        queue.push_back(Vec::new());
        while let Some(path) = queue.pop_front() {
            if visited >= max_paths {
                break;
            }
            visited += 1;
            let segs: Vec<Seg<'_>> = path.iter().map(SegBuf::as_seg).collect();
            let _ = crate::ast::get(tree, &segs);
            let _ = crate::ast::leading_comment(tree, &segs);
            let _ = crate::ast::key_comment(tree, &segs);
            let _ = crate::ast::trailing_comment(tree, &segs);
            let _ = crate::ast::trivia_before(tree, &segs);
            let _ = crate::ast::trivia_after(tree, &segs);
            let _ = crate::ast::trivia_inside(tree, &segs);
            if let Ok(crate::Children::Paths(paths)) = crate::ast::children(tree, &segs) {
                for child in paths {
                    if queue.len() + visited >= max_paths * 2 {
                        break;
                    }
                    queue.push_back(child);
                }
            }
        }

        // Also probe a few out-of-range paths, which callers can pass to any reader.
        if probes {
            let probes: [Vec<SegBuf>; 3] = [
                vec![SegBuf::Document(usize::MAX)],
                vec![SegBuf::Index(usize::MAX)],
                vec![SegBuf::Key("__missing__".into())],
            ];
            for path in probes {
                let segs: Vec<Seg<'_>> = path.iter().map(SegBuf::as_seg).collect();
                let _ = crate::ast::get(tree, &segs);
                let _ = crate::ast::children(tree, &segs);
                let _ = crate::ast::leading_comment(tree, &segs);
                let _ = crate::ast::key_comment(tree, &segs);
                let _ = crate::ast::trailing_comment(tree, &segs);
                let _ = crate::ast::trivia_before(tree, &segs);
                let _ = crate::ast::trivia_after(tree, &segs);
                let _ = crate::ast::trivia_inside(tree, &segs);
            }
        }
    })?;
    Ok(())
}

fn check_decode(
    input: &str,
    tree: &SyntaxTree,
    options: &[(&str, DecodeOptions)],
) -> Result<(), String> {
    for (label, decode_options) in options {
        let stream = guard(label, || Value::from_stream_with(tree, decode_options))?;
        match stream {
            Ok(values) => {
                if *label == "decode::default" {
                    for value in &values {
                        guard("Value::debug", || format!("{value:?}"))?;
                        guard("Value::pairs", || {
                            let _ = value.pairs();
                            let _ = value.items();
                            let _ = value.as_str();
                        })?;
                    }
                }
            }
            Err(error) => check_value_error(input, &error)?,
        }
        let single = guard(label, || Value::from_tree_with(tree, decode_options))?;
        if let Err(error) = single {
            check_value_error(input, &error)?;
        }
    }
    Ok(())
}

fn check_contract(
    input: &str,
    parse_opts: &[(&str, ParseOptions)],
    decode_opts: &[(&str, DecodeOptions)],
) -> Option<String> {
    let (tree, errors) =
        match check_parse_variant(input, "parse::default", &ParseOptions::default()) {
            Ok(value) => value,
            Err(category) => return Some(category),
        };

    if let Err(category) = check_tree_api(&tree, MAX_PATHS_PER_TREE, true) {
        return Some(category);
    }
    if let Err(category) = check_decode(input, &tree, decode_opts) {
        return Some(category);
    }

    let strict = match guard("parse", || crate::parse(input)) {
        Ok(value) => value,
        Err(category) => return Some(category),
    };
    match strict {
        Ok(strict_tree) => {
            // Reparsing emitted text must be stable.
            if let Err(category) = fixed_point(&strict_tree) {
                return Some(category);
            }
        }
        Err(error) => {
            if let Err(category) = check_parse_errors(input, std::slice::from_ref(&error)) {
                return Some(category);
            }
        }
    }

    for (label, options) in parse_opts {
        if *label == "parse::default" {
            continue;
        }
        let (variant_tree, _) = match check_parse_variant(input, label, options) {
            Ok(value) => value,
            Err(category) => return Some(category),
        };
        if let Err(category) = check_tree_api(&variant_tree, 2, false) {
            return Some(category);
        }
        if let Err(category) = check_decode(input, &variant_tree, &decode_opts[..1]) {
            return Some(category);
        }
    }

    // Determinism: a second default parse must produce the same errors and tree.
    let (again, again_errors) = match guard("parse_recover(second)", || crate::parse_recover(input))
    {
        Ok(value) => value,
        Err(category) => return Some(category),
    };
    if again.emit() != input || again_errors != errors {
        return Some("parse_recover is not deterministic".to_string());
    }
    let second_dump = match guard("debug::cst_string(second)", || {
        crate::debug::cst_string(&again)
    }) {
        Ok(value) => value,
        Err(category) => return Some(category),
    };
    let first_dump = match guard("debug::cst_string(first)", || {
        crate::debug::cst_string(&tree)
    }) {
        Ok(value) => value,
        Err(category) => return Some(category),
    };
    if second_dump != first_dump {
        return Some("parse_recover tree differs between runs".to_string());
    }
    None
}

fn fixed_point(tree: &SyntaxTree) -> Result<(), String> {
    let text = tree.emit();
    let reparsed = guard("parse(tree.emit())", || crate::parse(&text))?;
    let reparsed = match reparsed {
        Ok(tree) => tree,
        Err(error) => {
            return Err(format!("reparse of emitted tree failed: {}", error.message));
        }
    };
    let first = guard("debug::cst_string", || crate::debug::cst_string(tree))?;
    let second = guard("debug::cst_string", || crate::debug::cst_string(&reparsed))?;
    if first != second {
        return Err("reparse of emitted tree built a different CST".to_string());
    }
    Ok(())
}

fn fuzz(
    iters: usize,
    max_ops: usize,
    parse_opts: &[(&str, ParseOptions)],
    decode_opts: &[(&str, DecodeOptions)],
) {
    let seeds = seed_corpus();
    let mut rng = Rng(0xF00D_5EED_1234_5678);
    let mut report = crate::tests::common::Report::default();
    for _ in 0..iters {
        let base = rng.below(seeds.len());
        let input = mutate_robust(&mut rng, &seeds[base], max_ops);
        report.checked();
        match catch(|| check_contract(&input, parse_opts, decode_opts)) {
            Ok(None) => {}
            Ok(Some(category)) => report.fail(category, format!("{input:?}")),
            Err(panic) => report.fail(
                format!("harness panic: {}", truncate_message(&panic, 120)),
                format!("{input:?}"),
            ),
        }
    }
    report.finish();
}

#[test]
fn mutations_preserve_crash_and_contract_invariants() {
    let parse_opts = parse_options();
    let decode_opts = decode_options();
    fuzz(iterations(20_000), 8, &parse_opts, &decode_opts);
}
