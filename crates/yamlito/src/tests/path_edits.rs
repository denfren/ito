use crate::{LayoutOptions, Seg, Value, edit};
use proptest::prelude::*;

const KEYS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "1", "true"];
const WORDS: [&str; 12] = [
    "x", "y z", "", "123", "true", "null", "a: b", "- c", "# d", "é", "'q'", "tail ",
];

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (-1000i64..1000).prop_map(Value::Integer),
        prop::sample::select(WORDS.to_vec()).prop_map(|w| Value::String(w.to_string())),
    ]
}

fn value(depth: u32) -> BoxedStrategy<Value> {
    if depth == 0 {
        return scalar().boxed();
    }
    prop_oneof![
        3 => scalar(),
        2 => prop::collection::vec(value(depth - 1), 0..4).prop_map(Value::Array),
        2 => prop::collection::vec(
            (prop::sample::select(KEYS.to_vec()), value(depth - 1)),
            0..4
        )
        .prop_map(|pairs| {
            let mut seen = Vec::new();
            let mut out = Vec::new();
            for (k, v) in pairs {
                if !seen.contains(&k) {
                    seen.push(k);

                    let key = match k {
                        "1" => Value::Integer(1),
                        "true" => Value::Bool(true),
                        _ => Value::String(k.to_string()),
                    };
                    out.push((key, v));
                }
            }
            Value::Object(out)
        }),
    ]
    .boxed()
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Key(String),
    Index(usize),
}

fn segs(path: &[Step]) -> Vec<Seg<'_>> {
    path.iter()
        .map(|s| match s {
            Step::Key(k) => Seg::key(k),
            Step::Index(i) => Seg::Index(*i),
        })
        .collect()
}

fn paths(value: &Value, here: &mut Vec<Step>, out: &mut Vec<Vec<Step>>) {
    out.push(here.clone());
    match value {
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                here.push(Step::Index(i));
                paths(item, here, out);
                here.pop();
            }
        }
        Value::Object(pairs) => {
            for (i, (k, v)) in pairs.iter().enumerate() {
                here.push(match k {
                    Value::String(k) => Step::Key(k.clone()),
                    _ => Step::Index(i),
                });
                paths(v, here, out);
                here.pop();
            }
        }
        _ => {}
    }
}

fn at<'a>(value: &'a mut Value, path: &[Step]) -> Option<&'a mut Value> {
    let Some((first, rest)) = path.split_first() else {
        return Some(value);
    };
    match (first, value) {
        (Step::Key(k), Value::Object(pairs)) => {
            let (_, v) = pairs
                .iter_mut()
                .find(|(key, _)| matches!(key, Value::String(s) if s == k))?;
            at(v, rest)
        }
        (Step::Index(i), Value::Array(items)) => at(items.get_mut(*i)?, rest),
        (Step::Index(i), Value::Object(pairs)) => at(&mut pairs.get_mut(*i)?.1, rest),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum Op {
    SetValue {
        target: prop::sample::Index,
        value: Value,
    },
    SetText {
        target: prop::sample::Index,
        value: Value,
    },

    SetBlock {
        target: prop::sample::Index,
        lines: Vec<usize>,
    },
    InsertMember {
        target: prop::sample::Index,
        key: usize,
        value: Value,
        at: Option<prop::sample::Index>,
        text: bool,
    },
    InsertElement {
        target: prop::sample::Index,
        value: Value,
        at: Option<prop::sample::Index>,
        text: bool,
    },
    Remove {
        target: prop::sample::Index,
    },
    MoveMember {
        target: prop::sample::Index,
        to: prop::sample::Index,
    },
    MoveElement {
        target: prop::sample::Index,
        to: prop::sample::Index,
    },
    Wide(Box<Op>),
}

fn op() -> impl Strategy<Value = Op> {
    let idx = || any::<prop::sample::Index>();
    let plain = prop_oneof![
        (idx(), value(2)).prop_map(|(target, value)| Op::SetValue { target, value }),
        (idx(), value(2)).prop_map(|(target, value)| Op::SetText { target, value }),
        (idx(), prop::collection::vec(0..LINES.len(), 1..4))
            .prop_map(|(target, lines)| Op::SetBlock { target, lines }),
        (
            idx(),
            0..KEYS.len(),
            value(2),
            prop::option::of(idx()),
            any::<bool>()
        )
            .prop_map(|(target, key, value, at, text)| Op::InsertMember {
                target,
                key,
                value,
                at,
                text
            }),
        (idx(), value(2), prop::option::of(idx()), any::<bool>()).prop_map(
            |(target, value, at, text)| Op::InsertElement {
                target,
                value,
                at,
                text
            }
        ),
        idx().prop_map(|target| Op::Remove { target }),
        (idx(), idx()).prop_map(|(target, to)| Op::MoveMember { target, to }),
        (idx(), idx()).prop_map(|(target, to)| Op::MoveElement { target, to }),
    ];
    prop_oneof![4 => plain.clone(), 1 => plain.prop_map(|o| Op::Wide(Box::new(o)))]
}

const LINES: [&str; 4] = ["line one", "two: words", "  indented", "# not a comment"];

fn block_of(lines: &[usize]) -> (String, Value) {
    let mut lines = lines.to_vec();
    if LINES[lines[0]].starts_with(' ') {
        lines[0] = 0;
    }
    let lines = &lines[..];
    let mut text = String::from("|\n");
    for &l in lines {
        text.push_str("  ");
        text.push_str(LINES[l]);
        text.push('\n');
    }

    let first_indent = LINES[lines[0]].len() - LINES[lines[0]].trim_start().len();
    let mut string = String::new();
    for &l in lines {
        let line = LINES[l];
        let strip = (line.len() - line.trim_start().len()).min(first_indent);
        string.push_str(&line[strip..]);
        string.push('\n');
    }
    (text, Value::String(string))
}

fn text_of(value: &Value) -> Option<String> {
    use std::fmt::Write;
    let mut out = String::new();
    write!(out, "{value}").ok()?;
    Some(out)
}

fn apply(model: &mut Value, op: &Op) -> Option<()> {
    let mut all = Vec::new();
    paths(model, &mut Vec::new(), &mut all);
    let pick = |i: &prop::sample::Index| all[i.index(all.len())].clone();
    match op {
        Op::Wide(inner) => apply(model, inner),
        Op::SetValue { target, value } | Op::SetText { target, value } => {
            let path = pick(target);
            *at(model, &path)? = value.clone();
            Some(())
        }
        Op::SetBlock { target, lines } => {
            let path = pick(target);
            *at(model, &path)? = block_of(lines).1;
            Some(())
        }
        Op::InsertMember {
            target,
            key,
            value,
            at: position,
            ..
        } => {
            let path = pick(target);
            let Value::Object(pairs) = at(model, &path)? else {
                return None;
            };
            let key = KEYS[*key];
            if pairs
                .iter()
                .any(|(k, _)| matches!(k, Value::String(s) if s == key))
            {
                return None;
            }
            let index = position
                .as_ref()
                .map_or(pairs.len(), |i| i.index(pairs.len() + 1));
            pairs.insert(index, (Value::String(key.to_string()), value.clone()));
            Some(())
        }
        Op::InsertElement {
            target,
            value,
            at: position,
            ..
        } => {
            let path = pick(target);
            let Value::Array(items) = at(model, &path)? else {
                return None;
            };
            let index = position
                .as_ref()
                .map_or(items.len(), |i| i.index(items.len() + 1));
            items.insert(index, value.clone());
            Some(())
        }
        Op::Remove { target } => {
            let path = pick(target);
            let (last, parent) = path.split_last()?;
            match (last, at(model, parent)?) {
                (Step::Key(k), Value::Object(pairs)) => {
                    pairs.retain(|(key, _)| !matches!(key, Value::String(s) if s == k));
                }
                (Step::Index(i), Value::Array(items)) => {
                    items.remove(*i);
                }
                (Step::Index(i), Value::Object(pairs)) => {
                    pairs.remove(*i);
                }
                _ => return None,
            }
            Some(())
        }
        Op::MoveMember { target, to } => {
            let path = pick(target);
            let (last, parent) = path.split_last()?;
            let Value::Object(pairs) = at(model, parent)? else {
                return None;
            };
            let from = match last {
                Step::Key(k) => pairs
                    .iter()
                    .position(|(key, _)| matches!(key, Value::String(s) if s == k))?,
                Step::Index(i) => *i,
            };
            let to = to.index(pairs.len());
            let pair = pairs.remove(from);
            pairs.insert(to, pair);
            Some(())
        }
        Op::MoveElement { target, to } => {
            let path = pick(target);
            let (Step::Index(from), parent) = path.split_last()? else {
                return None;
            };
            let Value::Array(items) = at(model, parent)? else {
                return None;
            };
            let to = to.index(items.len());
            let item = items.remove(*from);
            items.insert(to, item);
            Some(())
        }
    }
}

fn layout_of(wide: bool) -> LayoutOptions {
    if wide {
        LayoutOptions::default().with_indent(4)
    } else {
        LayoutOptions::default()
    }
}

fn run(tree: &mut crate::SyntaxTree, before: &Value, op: &Op) -> Result<(), crate::EditError> {
    let wide = matches!(op, Op::Wide(_));
    run_with_layout(tree, before, op, &layout_of(wide))
}

fn run_with_layout(
    tree: &mut crate::SyntaxTree,
    before: &Value,
    op: &Op,
    layout: &LayoutOptions,
) -> Result<(), crate::EditError> {
    let mut all = Vec::new();
    paths(before, &mut Vec::new(), &mut all);
    let pick = |i: &prop::sample::Index| all[i.index(all.len())].clone();
    fn go(
        tree: &mut crate::SyntaxTree,
        before: &Value,
        op: &Op,
        pick: &dyn Fn(&prop::sample::Index) -> Vec<Step>,
        layout: &LayoutOptions,
    ) -> Result<(), crate::EditError> {
        match op {
            Op::Wide(inner) => go(tree, before, inner, pick, layout),
            Op::SetValue { target, value } => {
                let path = pick(target);
                edit::set(tree, &segs(&path), value, layout)
            }
            Op::SetText { target, value } => {
                let path = pick(target);
                let text = text_of(value).unwrap();
                edit::set(tree, &segs(&path), &text, layout)
            }
            Op::SetBlock { target, lines } => {
                let path = pick(target);
                edit::set(tree, &segs(&path), &block_of(lines).0, layout)
            }
            Op::InsertMember {
                target,
                key,
                value,
                at,
                text,
            } => {
                let path = pick(target);
                let len = pairs_len(before, &path);
                let at = at.as_ref().map(|i| i.index(len + 1));
                if *text {
                    edit::insert_member(
                        tree,
                        &segs(&path),
                        KEYS[*key],
                        &text_of(value).unwrap(),
                        at,
                        layout,
                    )
                } else {
                    edit::insert_member(
                        tree,
                        &segs(&path),
                        Value::String(KEYS[*key].into()),
                        value,
                        at,
                        layout,
                    )
                }
            }
            Op::InsertElement {
                target,
                value,
                at,
                text,
            } => {
                let path = pick(target);
                let len = pairs_len(before, &path);
                let at = at.as_ref().map(|i| i.index(len + 1));
                if *text {
                    edit::insert_element(tree, &segs(&path), &text_of(value).unwrap(), at, layout)
                } else {
                    edit::insert_element(tree, &segs(&path), value, at, layout)
                }
            }
            Op::Remove { target } => edit::remove(tree, &segs(&pick(target))),
            Op::MoveMember { target, to } => {
                let path = pick(target);
                let parent_len = pairs_len(before, &path[..path.len().saturating_sub(1)]);
                edit::move_member(tree, &segs(&path), to.index(parent_len.max(1)))
            }
            Op::MoveElement { target, to } => {
                let path = pick(target);
                let parent_len = pairs_len(before, &path[..path.len().saturating_sub(1)]);
                edit::move_element(tree, &segs(&path), to.index(parent_len.max(1)))
            }
        }
    }
    go(tree, before, op, &pick, layout)
}

fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn check_wide_layout(wide: &str, default: &str) -> Result<(), String> {
    if wide == default {
        return Ok(());
    }
    let wide_lines: Vec<&str> = wide.lines().collect();
    let default_lines: Vec<&str> = default.lines().collect();
    if wide_lines.len() != default_lines.len() {
        return Err(format!(
            "Op::Wide changed the line count: wide={wide:?} default={default:?}"
        ));
    }
    let mut saw = false;
    for (wide_line, default_line) in wide_lines.iter().zip(&default_lines) {
        if wide_line == default_line {
            continue;
        }
        let (wide_indent, default_indent) =
            (leading_spaces(wide_line), leading_spaces(default_line));
        if wide_indent <= default_indent
            || (wide_indent - default_indent) % 2 != 0
            || wide_line.trim_start_matches(' ') != default_line.trim_start_matches(' ')
        {
            return Err(format!(
                "Op::Wide line {wide_line:?} is not wider than default line {default_line:?} by an even step"
            ));
        }
        saw = true;
    }
    if !saw {
        return Err("Op::Wide was identical to default layout".to_string());
    }
    Ok(())
}

fn pairs_len(value: &Value, path: &[Step]) -> usize {
    let mut v = value.clone();
    match at(&mut v, path) {
        Some(Value::Object(p)) => p.len(),
        Some(Value::Array(i)) => i.len(),
        _ => 0,
    }
}

fn plain(value: &Value) -> Value {
    match value {
        Value::Anchored(_, v) | Value::Tagged(_, v) => plain(v),
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(pairs) => {
            Value::Object(pairs.iter().map(|(k, v)| (plain(k), plain(v))).collect())
        }
        other => other.clone(),
    }
}

fn decorate(text: &str, dice: &[u8], expected: &Value) -> String {
    let mut out = String::new();
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        let die = dice.get(n).copied().unwrap_or(0);
        n += 1;
        let dash = body.trim_start().starts_with("- ");

        let split = body.find(": ").map(|i| i + 2).or_else(|| {
            let at = body.find("- ")? + 2;
            (dash && !body[at..].contains(':')).then_some(at)
        });
        let decorated = match (split, die % 6) {
            (Some(at), 1) if !body[at..].starts_with(['[', '{', '|', '>', '&', '!', '*']) => {
                format!("{}&a{n} {}", &body[..at], &body[at..])
            }
            (Some(at), 2) if !body[at..].starts_with(['[', '{', '|', '>', '&', '!', '*']) => {
                format!("{}!t {}", &body[..at], &body[at..])
            }
            (Some(_), 3) | (None, 3) if body.ends_with(':') || !body.contains('"') => {
                format!("{body} # c{n}")
            }
            (_, 4) if body.ends_with(':') => format!("{body} &b{n}"),
            _ => body.to_string(),
        };
        out.push_str(&decorated);
        out.push('\n');
    }
    if !text.ends_with('\n') {
        out.pop();
    }
    match crate::parse(&out)
        .ok()
        .and_then(|t| Value::from_tree(&t).ok())
    {
        Some(v) if plain(&v) == *expected => out,
        _ => text.to_string(),
    }
}

fn legitimate_refusal(tree: &crate::SyntaxTree, model: &Value, op: &Op) -> Option<&'static str> {
    let op = match op {
        Op::Wide(inner) => inner,
        other => other,
    };
    let (Op::SetBlock { target, .. } | Op::SetValue { target, .. } | Op::SetText { target, .. }) =
        op
    else {
        return None;
    };
    let mut all = Vec::new();
    paths(model, &mut Vec::new(), &mut all);
    let path = all[target.index(all.len())].clone();
    let node = crate::ast::get(tree, &segs(&path)).ok()??;
    let in_flow = node.syntax().ancestors().any(|a| {
        matches!(
            a.kind(),
            crate::SyntaxKind::FLOW_MAPPING | crate::SyntaxKind::FLOW_SEQUENCE
        )
    });
    if matches!(op, Op::SetBlock { .. }) && in_flow {
        return Some("a block scalar cannot be written inside a flow collection");
    }

    let text = node.syntax().text().to_string();
    if path.is_empty() && text.starts_with(['|', '>']) && text.lines().next()?.contains('#') {
        return Some("the header comment of a root block scalar has nowhere to go");
    }
    None
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
    ))]

    #[test]
    fn edits_by_path_follow_the_model(
        start in value(3),
        dice in prop::collection::vec(any::<u8>(), 0..40),
        ops in prop::collection::vec(op(), 1..8),
    ) {
        let mut model = start.clone();
        let Ok(text) = start.to_yaml_string() else { return Ok(()) };
        let text = decorate(&text, &dice, &start);
        let mut tree = crate::parse(&text).unwrap();
        for op in &ops {
            let before_text = tree.emit();
            let before = plain(&Value::from_tree(&tree).unwrap());
            prop_assert_eq!(&before, &model, "the tree drifted from the model: {:?}", before_text);
            let mut next = model.clone();
            let accepted = apply(&mut next, op);
            let before_tree = tree.clone();
            let result = run(&mut tree, &model, op);
            match (accepted, result) {
                (Some(()), Ok(())) => {
                    let before_model = model.clone();
                    model = next;
                    let after = tree.emit();
                    let reparsed = crate::parse(&after)
                        .map_err(|e| TestCaseError::fail(format!("{op:?} left {after:?}: {e}")))?;
                    prop_assert_eq!(reparsed.emit(), after.clone());
                    let decoded = Value::from_tree(&tree)
                        .map(|v| plain(&v))
                        .map_err(|e| TestCaseError::fail(format!("{op:?} left {after:?}: {e}")))?;
                    prop_assert_eq!(&decoded, &model, "{:?} on {:?} gave {:?}", op, before_text, after);
                    if matches!(op, Op::Wide(_)) {
                        let mut default_tree = before_tree.clone();
                        if run_with_layout(
                            &mut default_tree,
                            &before_model,
                            op,
                            &LayoutOptions::default(),
                        )
                        .is_ok()
                        {
                            let default_after = default_tree.emit();
                            check_wide_layout(&after, &default_after)
                                .map_err(|e| TestCaseError::fail(format!("{op:?}: {e}")))?;
                        }
                    }
                }
                (Some(()), Err(e)) => {

                    prop_assert_eq!(tree.emit(), before_text.clone());
                    prop_assert!(
                        legitimate_refusal(&before_tree, &model, op).is_some(),
                        "{op:?} was refused ({e}) on {before_text:?}"
                    );
                }
                (None, Err(_)) => {

                    prop_assert_eq!(tree.emit(), before_text);
                }
                (None, Ok(())) => {
                    prop_assert!(
                        false,
                        "the model refused {op:?} on {before_text:?} but the editor accepted it as {:?}",
                        tree.emit()
                    );
                }
            }
        }
    }
}

#[test]
fn wide_layout_uses_four_spaces() {
    assert_eq!(
        layout_of(true),
        LayoutOptions::default().with_indent(4),
        "Op::Wide selects the four-space layout"
    );
    let mut tree = crate::parse("a:\n  b: 1\n").unwrap();
    edit::insert_member(
        &mut tree,
        &[],
        "new",
        &Value::Object(vec![("c".into(), Value::Integer(2))]),
        None,
        &layout_of(true),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a:\n  b: 1\nnew:\n    c: 2\n");
    let mut default_tree = crate::parse("a:\n  b: 1\n").unwrap();
    edit::insert_member(
        &mut default_tree,
        &[],
        "new",
        &Value::Object(vec![("c".into(), Value::Integer(2))]),
        None,
        &layout_of(false),
    )
    .unwrap();
    assert_eq!(default_tree.emit(), "a:\n  b: 1\nnew:\n  c: 2\n");
}

#[test]
fn text_beyond_64_bits_is_placed_and_read_by_the_value_layer() {
    use crate::{BigNumbers, DecodeOptions, Seg, Value};
    let layout = crate::LayoutOptions::default();
    let mut tree = crate::parse("n: 1\n").unwrap();
    crate::edit::set(&mut tree, &[Seg::key("n")], "12345678901234567890", &layout).unwrap();
    crate::edit::insert_member(&mut tree, &[], "m", "12345678901234567891", None, &layout).unwrap();
    assert_eq!(
        tree.emit(),
        "n: 12345678901234567890\nm: 12345678901234567891\n"
    );
    assert!(Value::from_tree(&tree).is_err());
    let keep = DecodeOptions::default().with_big_numbers(BigNumbers::Str);
    assert_eq!(
        Value::from_tree_with(&tree, &keep).unwrap(),
        Value::Object(vec![
            ("n".into(), "12345678901234567890".into()),
            ("m".into(), "12345678901234567891".into()),
        ])
    );
}
