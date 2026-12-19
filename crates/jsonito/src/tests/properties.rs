use crate::edit::{self, insert_element, insert_member, remove, set};
use crate::{CommentSlot, Seg, SyntaxKind, Value as Jv, parse};
use proptest::prelude::*;
use serde_json::{Map, Value};

fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => prop::sample::select(vec![
            "a",
            "b",
            "c",
            "key",
            "k k",
            "q\"uote",
            "back\\slash",
            "é",
            "🎉",
            "",
            "a/b",
            "\n",
        ])
        .prop_map(String::from),
        1 => prop::collection::vec(any::<char>(), 0..8)
            .prop_map(|chars| chars.into_iter().collect::<String>()),
    ]
}

fn finite_number() -> impl Strategy<Value = f64> {
    prop_oneof![
        -1.0e6..1.0e6f64,
        (-308i32..=308).prop_map(|e| 10f64.powi(e)),
        prop::sample::select(vec![
            f64::MAX,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            -0.0,
            1.0e300,
            1.0e-300,
        ]),
    ]
}

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        finite_number()
            .prop_map(|f| { serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number) }),
        prop_oneof![
            "[ -~é🎉\\n\\t\\\\\"]{0,8}".prop_map(Value::from),
            prop::collection::vec(any::<char>(), 0..12)
                .prop_map(|chars| Value::from(chars.into_iter().collect::<String>())),
        ],
    ]
}

fn value() -> impl Strategy<Value = Value> {
    scalar().prop_recursive(4, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map(key(), inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect::<Map<_, _>>())),
        ]
    })
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

struct Style {
    indent: &'static str,
    nl: &'static str,
    comments: bool,
}

fn quote_json(s: &str, rng: &mut Rng) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if rng.chance(40) => {
                let cp = c as u32;
                if cp <= 0xFFFF {
                    out.push_str(&format!("\\u{cp:04x}"));
                } else {
                    let n = cp - 0x10000;
                    let hi = 0xD800 + (n >> 10);
                    let lo = 0xDC00 + (n & 0x3FF);
                    out.push_str(&format!("\\u{hi:04x}\\u{lo:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render(v: &Value, rng: &mut Rng, st: &Style, depth: usize, out: &mut String) {
    let items: Vec<(Option<&String>, &Value)> = match v {
        Value::Array(a) => a.iter().map(|x| (None, x)).collect(),
        Value::Object(o) => o.iter().map(|(k, x)| (Some(k), x)).collect(),
        scalar => {
            match scalar {
                Value::String(text) => out.push_str(&quote_json(text, rng)),
                _ => out.push_str(&serde_json::to_string(scalar).unwrap()),
            }
            return;
        }
    };
    let (open, close) = if v.is_array() { ('[', ']') } else { ('{', '}') };
    out.push(open);
    let mixed = rng.chance(35);
    let multi = !items.is_empty() && (mixed || rng.chance(50));
    let pad = st.indent.repeat(depth + 1);

    let mut open_comment = false;
    for (i, (k, x)) in items.iter().enumerate() {
        let own = (multi && (!mixed || rng.chance(55))) || open_comment;
        if own {
            out.push_str(st.nl);
            if st.comments && rng.chance(25) {
                out.push_str(&format!("{pad}// lead {i}{}", st.nl));
            }
            out.push_str(&pad);
        } else if i > 0 && rng.chance(80) {
            out.push(' ');
        }
        open_comment = false;
        if st.comments && rng.chance(15) {
            out.push_str("/* b */ ");
        }
        if let Some(k) = k {
            out.push_str(&quote_json(k, rng));
            if st.comments && rng.chance(10) {
                out.push_str(" /* k */");
            }
            out.push(':');
            if rng.chance(80) {
                out.push(' ');
            }
        }
        render(x, rng, st, depth + 1, out);
        if i + 1 < items.len() {
            out.push(',');
        }
        if (multi || mixed) && st.comments && rng.chance(25) {
            out.push_str(&format!(" // trail {i}"));
            open_comment = true;
        }
    }
    if multi || open_comment {
        out.push_str(st.nl);
        out.push_str(&st.indent.repeat(depth));
    } else if !items.is_empty() && rng.chance(20) {
        out.push(' ');
    }
    out.push(close);
}

fn styled(v: &Value, seed: u64, comments: bool) -> String {
    let mut rng = Rng(seed);
    let st = Style {
        indent: ["  ", "    ", "\t"][(seed % 3) as usize],
        nl: if seed.is_multiple_of(5) { "\r\n" } else { "\n" },
        comments,
    };
    let mut out = String::new();
    if comments && rng.chance(40) {
        out.push_str(&format!("// header{}", st.nl));
    }
    render(v, &mut rng, &st, 0, &mut out);
    if comments && rng.chance(40) {
        out.push_str(&format!(" // footer{}", st.nl));
    } else if rng.chance(50) {
        out.push_str(st.nl);
    }
    out
}

fn comments_of(tree: &crate::SyntaxTree) -> Vec<String> {
    let mut v: Vec<String> = tree
        .root()
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind().is_comment())
        .map(|t| t.text().to_string())
        .collect();
    v.sort();
    v
}

fn ord(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

fn canonical(tree: &crate::SyntaxTree, multiple: bool) -> Result<(), String> {
    let text = tree.emit();
    let opts = crate::ParseOptions::default().with_multiple_documents(multiple);
    let (again, _) = crate::parse_recover_with(&text, &opts);
    let (a, b) = (crate::debug::dump(tree), crate::debug::dump(&again));
    if a == b {
        Ok(())
    } else {
        Err(format!(
            "tree disagrees with its text {text:?}:\n{a}\nvs\n{b}"
        ))
    }
}

fn as_serde(tree: &crate::SyntaxTree) -> Value {
    serde_json::from_str(&Jv::from_tree(tree).unwrap().to_compact()).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn agrees_with_serde_json_on_mutated_text(
        v in value(), seed in any::<u64>(),
        edits in prop::collection::vec((any::<prop::sample::Index>(), prop::sample::select(
            vec!['{','}','[',']',',',':','"','\\',' ','\n','0','1','7','8','9','-','+','.','e','E','t','r','u','f','a','l','s','n','x','c','d','é'])), 0..4),
    ) {
        let mut chars: Vec<char> = styled(&v, seed, false).chars().collect();
        for (idx, c) in edits {
            if chars.is_empty() { break; }
            let i = idx.index(chars.len());
            match seed.wrapping_add(i as u64) % 3 {
                0 => { chars.remove(i); }
                1 => chars.insert(i, c),
                _ => chars[i] = c,
            }
        }
        let src: String = chars.into_iter().collect();
        let theirs = serde_json::from_str::<Value>(&src);
        let ours = parse(&src);

        if let Ok(theirs) = &theirs {
            let theirs = theirs.clone();
            let tree = ours.unwrap_or_else(|e| panic!("rejected valid {src:?}: {e}"));
            prop_assert_eq!(tree.emit(), src.clone());
            prop_assert_eq!(ord(&as_serde(&tree)), ord(&theirs));
        } else if let Err(e) = theirs {
            let msg = e.to_string();
            prop_assume!(!msg.contains("number out of range"));
            match ours {
                Err(_) => {}
                Ok(tree) => {
                    // jsonito deliberately accepts lone-surrogate escapes as
                    // syntax and refuses them only when decoding the value.
                    let decoded = Jv::from_tree(&tree);
                    prop_assert!(
                        matches!(decoded, Err(ref err) if err.kind == crate::ValueErrorKind::LoneSurrogate),
                        "accepted invalid {:?} (serde_json: {msg}; decode: {decoded:?})",
                        src
                    );
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    #[test]
    fn layout_and_comments_round_trip(v in value(), seed in any::<u64>()) {
        let src = styled(&v, seed, true);
        let tree = parse(&src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        prop_assert_eq!(tree.emit(), src.clone());
        prop_assert_eq!(ord(&as_serde(&tree)), ord(&v));
    }

    #[test]
    fn multi_document_streams_tile_and_split(
        vs in prop::collection::vec(value(), 1..5), seed in any::<u64>(),
    ) {

        let texts: Vec<String> = vs.iter().enumerate()
            .map(|(i, v)| styled(v, seed.wrapping_add(i as u64), true))
            .map(|t| if t.ends_with('\n') { t } else { t + "\n" })
            .collect();
        let src = texts.concat();
        let opts = crate::ParseOptions::default().with_multiple_documents(true);
        let tree = crate::parse_with(&src, &opts).unwrap();
        prop_assert_eq!(tree.emit(), src.clone());
        let docs: Vec<_> = crate::ast::documents(&tree).collect();
        prop_assert_eq!(docs.len(), vs.len());
        let mut cursor = 0usize;
        let values = Jv::from_stream(&tree).unwrap();
        for ((d, v), jv) in docs.iter().zip(&vs).zip(&values) {
            use crate::ast::AstNode;
            let range = d.text_range();
            prop_assert_eq!(usize::from(range.start()), cursor);
            cursor = usize::from(range.end());
            prop_assert_eq!(ord(&serde_json::from_str::<Value>(&jv.to_compact()).unwrap()), ord(v));
        }
        prop_assert_eq!(cursor, src.len());

        if docs.len() > 1 {
            let mut edited = tree.clone();
            let mut model: Vec<Value> = vs.clone();
            for (i, m) in model.iter_mut().enumerate() {
                if let Value::Object(o) = m {
                    insert_member(&mut edited, &[Seg::Document(i)], "zz_new", "1", None, &Default::default()).unwrap();
                    o.insert("zz_new".into(), Value::from(1));
                }
            }
            let after = Jv::from_stream(&edited).unwrap();
            for (a, m) in after.iter().zip(&model) {
                prop_assert_eq!(ord(&serde_json::from_str::<Value>(&a.to_compact()).unwrap()), ord(m));
            }
        }
    }
}

#[derive(Clone, Debug)]
enum P {
    K(String),
    I(usize),
}

fn all_paths(v: &Value, prefix: &mut Vec<P>, out: &mut Vec<Vec<P>>) {
    out.push(prefix.clone());
    match v {
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                prefix.push(P::I(i));
                all_paths(x, prefix, out);
                prefix.pop();
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                prefix.push(P::K(k.clone()));
                all_paths(x, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

fn segs(p: &[P]) -> Vec<Seg<'_>> {
    p.iter()
        .map(|s| match s {
            P::K(k) => Seg::key(k),
            P::I(i) => Seg::Index(*i),
        })
        .collect()
}

fn model_at<'a>(v: &'a mut Value, p: &[P]) -> &'a mut Value {
    let mut cur = v;
    for s in p {
        cur = match s {
            P::K(k) => cur.get_mut(k.as_str()).unwrap(),
            P::I(i) => cur.get_mut(*i).unwrap(),
        };
    }
    cur
}

#[derive(Clone, Debug)]
enum Action {
    Set(prop::sample::Index, Value),
    InsertMember(prop::sample::Index, Option<prop::sample::Index>, Value),
    InsertElement(prop::sample::Index, Option<prop::sample::Index>, Value),
    Remove(prop::sample::Index),

    Move(
        prop::sample::Index,
        prop::sample::Index,
        prop::sample::Index,
    ),
    Sort(prop::sample::Index),

    Comment(prop::sample::Index, bool, Option<String>),
}

fn action(scalars_only: bool, structural: bool, commenting: bool) -> impl Strategy<Value = Action> {
    let val = if scalars_only {
        scalar().boxed()
    } else {
        value().boxed()
    };
    let idx = || any::<prop::sample::Index>();
    let at = || prop::option::of(any::<prop::sample::Index>());
    let mut options: Vec<(u32, BoxedStrategy<Action>)> = vec![
        (
            1,
            (idx(), val.clone())
                .prop_map(|(i, v)| Action::Set(i, v))
                .boxed(),
        ),
        (
            1,
            (idx(), at(), val.clone())
                .prop_map(|(i, a, v)| Action::InsertMember(i, a, v))
                .boxed(),
        ),
        (
            1,
            (idx(), at(), val)
                .prop_map(|(i, a, v)| Action::InsertElement(i, a, v))
                .boxed(),
        ),
        (1, idx().prop_map(Action::Remove).boxed()),
    ];
    if structural {
        options.push((
            2,
            (idx(), idx(), idx())
                .prop_map(|(i, f, t)| Action::Move(i, f, t))
                .boxed(),
        ));
        options.push((1, idx().prop_map(Action::Sort).boxed()));
    }
    if commenting {
        options.push((
            2,
            (idx(), any::<bool>(), prop::option::of("[ -~]{1,10}"))
                .prop_map(|(i, t, c)| Action::Comment(i, t, c))
                .boxed(),
        ));
    }
    proptest::strategy::Union::new_weighted(options)
}

fn map_insert_at(o: &mut Map<String, Value>, at: usize, key: String, v: Value) {
    let mut entries: Vec<(String, Value)> = std::mem::take(o).into_iter().collect();
    entries.insert(at, (key, v));
    *o = entries.into_iter().collect();
}

fn map_reorder(o: &mut Map<String, Value>, order: &[usize]) {
    let entries: Vec<(String, Value)> = std::mem::take(o).into_iter().collect();
    *o = order.iter().map(|&i| entries[i].clone()).collect();
}

fn moved_order(n: usize, from: usize, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let x = order.remove(from);
    order.insert(to, x);
    order
}

fn pretty_or_compact(v: &Value, n: usize) -> String {
    if n.is_multiple_of(2) {
        serde_json::to_string(v).unwrap()
    } else {
        serde_json::to_string_pretty(v).unwrap()
    }
}

fn apply(tree: &mut crate::SyntaxTree, model: &mut Value, a: &Action, n: usize) -> bool {
    let mut paths = Vec::new();
    all_paths(model, &mut Vec::new(), &mut paths);
    match a {
        Action::Set(i, v) => {
            let p = &paths[i.index(paths.len())];
            set(
                tree,
                &segs(p),
                &pretty_or_compact(v, n),
                &Default::default(),
            )
            .unwrap();
            *model_at(model, p) = v.clone();
            false
        }
        Action::InsertMember(i, at, v) => {
            let objs: Vec<_> = paths
                .iter()
                .filter(|p| model_at(&mut model.clone(), p).is_object())
                .collect();
            if objs.is_empty() {
                return false;
            }
            let p = objs[i.index(objs.len())];
            let obj = model_at(model, p).as_object_mut().unwrap();
            let key = format!("new{n}");
            let at_pos = at.as_ref().map(|a| a.index(obj.len() + 1));
            insert_member(
                tree,
                &segs(p),
                &key,
                &pretty_or_compact(v, n),
                at_pos,
                &Default::default(),
            )
            .unwrap();
            let len = obj.len();
            map_insert_at(obj, at_pos.unwrap_or(len), key, v.clone());
            false
        }
        Action::InsertElement(i, at, v) => {
            let arrs: Vec<_> = paths
                .iter()
                .filter(|p| model_at(&mut model.clone(), p).is_array())
                .collect();
            if arrs.is_empty() {
                return false;
            }
            let p = arrs[i.index(arrs.len())];
            let arr = model_at(model, p).as_array_mut().unwrap();
            let at_pos = at.as_ref().map(|a| a.index(arr.len() + 1));
            insert_element(
                tree,
                &segs(p),
                &pretty_or_compact(v, n),
                at_pos,
                &Default::default(),
            )
            .unwrap();
            arr.insert(at_pos.unwrap_or(arr.len()), v.clone());
            false
        }
        Action::Remove(i) => {
            let nonroot: Vec<_> = paths.iter().filter(|p| !p.is_empty()).collect();
            if nonroot.is_empty() {
                return false;
            }
            let p = nonroot[i.index(nonroot.len())];
            remove(tree, &segs(p)).unwrap();
            let (last, parent) = p.split_last().unwrap();
            match (last, model_at(model, parent)) {
                (P::K(k), Value::Object(o)) => {
                    let entries: Vec<(String, Value)> = std::mem::take(o)
                        .into_iter()
                        .filter(|(key, _)| key != k)
                        .collect();
                    *o = entries.into_iter().collect();
                }
                (P::I(i), Value::Array(a)) => {
                    a.remove(*i);
                }
                _ => unreachable!(),
            }
            true
        }
        Action::Move(i, from, to) => {
            let cs: Vec<_> = paths
                .iter()
                .filter(|p| {
                    let m = model_at(&mut model.clone(), p).clone();
                    m.as_object().is_some_and(|o| o.len() > 1)
                        || m.as_array().is_some_and(|a| a.len() > 1)
                })
                .collect();
            if cs.is_empty() {
                return false;
            }
            let p = cs[i.index(cs.len())];
            match model_at(model, p) {
                Value::Object(o) => {
                    let (f, t) = (from.index(o.len()), to.index(o.len()));
                    edit::move_member(tree, &[&segs(p)[..], &[Seg::Index(f)]].concat(), t).unwrap();
                    map_reorder(o, &moved_order(o.len(), f, t));
                }
                Value::Array(a) => {
                    let (f, t) = (from.index(a.len()), to.index(a.len()));
                    edit::move_element(tree, &[&segs(p)[..], &[Seg::Index(f)]].concat(), t)
                        .unwrap();
                    let x = a.remove(f);
                    a.insert(t, x);
                }
                _ => unreachable!(),
            }
            false
        }
        Action::Sort(i) => {
            let objs: Vec<_> = paths
                .iter()
                .filter(|p| model_at(&mut model.clone(), p).is_object())
                .collect();
            if objs.is_empty() {
                return false;
            }
            let p = objs[i.index(objs.len())];
            let obj = model_at(model, p).as_object_mut().unwrap();
            edit::sort_members(tree, &segs(p), crate::edit::SortOrder::Ascending).unwrap();
            let keys: Vec<String> = obj.keys().cloned().collect();
            let mut order: Vec<usize> = (0..keys.len()).collect();
            order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
            map_reorder(obj, &order);
            false
        }
        Action::Comment(i, trailing, text) => {
            let p = &paths[i.index(paths.len())];
            let pos = if *trailing {
                CommentSlot::Trailing
            } else {
                CommentSlot::Leading
            };

            let r = match text {
                Some(t) => crate::tests::common::set_comment(tree, &segs(p), pos, t),
                None => crate::tests::common::remove_comment(tree, &segs(p), pos),
            };
            if let Err(e) = r {
                assert!(
                    matches!(
                        &e,
                        crate::EditError::Comment(c)
                            if matches!(c.kind, crate::CommentErrorKind::NoSlot { .. })
                    ),
                    "{e}"
                );
            }

            true
        }
    }
}

proptest! {

    #![proptest_config(ProptestConfig { cases: 500, max_global_rejects: 100_000, ..ProptestConfig::default() })]

    #[test]
    fn edits_stay_valid_and_match_the_model(
        v in value(), seed in any::<u64>(),
        actions in prop::collection::vec(action(false, true, true), 1..10),
    ) {
        let src = styled(&v, seed, true);
        let mut tree = parse(&src).unwrap();
        let mut model = v;
        for (n, a) in actions.iter().enumerate() {
            apply(&mut tree, &mut model, a, n);
            let text = tree.emit();
            let reparsed = parse(&text).unwrap_or_else(|e| panic!("invalid after {a:?}: {text:?}: {e}"));

            prop_assert_eq!(ord(&as_serde(&reparsed)), ord(&model), "after {:?} -> {:?}", a, text);
            prop_assert_eq!(ord(&as_serde(&tree)), ord(&model), "after {:?} -> {:?}", a, text);
            if let Err(e) = canonical(&tree, false) {
                prop_assert!(false, "after {:?}: {}", a, e);
            }
        }
    }

    #[test]
    fn insertions_and_scalar_sets_never_lose_comments(
        v in value(), seed in any::<u64>(),
        actions in prop::collection::vec(action(true, true, false), 1..8),
    ) {
        let src = styled(&v, seed, true);
        let mut tree = parse(&src).unwrap();
        let before = comments_of(&tree);
        let mut model = v;
        for (n, a) in actions.iter().enumerate() {
            if matches!(a, Action::Remove(_) | Action::Comment(..)) { continue; }

            if let Action::Set(i, _) = a {
                let mut paths = Vec::new();
                all_paths(&model, &mut Vec::new(), &mut paths);
                if model_at(&mut model.clone(), &paths[i.index(paths.len())]).is_array()
                    || model_at(&mut model.clone(), &paths[i.index(paths.len())]).is_object() {
                    continue;
                }
            }
            apply(&mut tree, &mut model, a, n);
        }
        prop_assert_eq!(comments_of(&tree), before);
    }

    #[test]
    fn scalar_set_changes_only_its_own_bytes(
        v in value(), seed in any::<u64>(), pick in any::<prop::sample::Index>(), new in scalar(),
    ) {
        let src = styled(&v, seed, true);
        let mut tree = parse(&src).unwrap();
        let scalars: Vec<_> = tree.root().descendants()
            .filter(|n| n.kind() == SyntaxKind::SCALAR).collect();
        prop_assume!(!scalars.is_empty());
        let target = &scalars[pick.index(scalars.len())];
        let range: std::ops::Range<usize> =
            usize::from(target.text_range().start())..usize::from(target.text_range().end());

        let mut path = Vec::new();
        let mut cur = target.clone();
        while let Some(parent) = cur.parent() {
            match parent.kind() {
                SyntaxKind::MEMBER => {
                    use crate::ast::AstNode;
                    let m = crate::ast::Member::cast(parent.clone()).unwrap();
                    let k = crate::quoting::decode_string(&m.key_text().unwrap()).unwrap();
                    path.push(P::K(k));
                    cur = parent.parent().unwrap();
                    continue;
                }
                SyntaxKind::ARRAY => {
                    let i = parent.children().filter(|c| c.kind().is_value())
                        .position(|c| c == cur).unwrap();
                    path.push(P::I(i));
                }
                _ => {}
            }
            cur = parent;
        }
        path.reverse();
        let new_text = serde_json::to_string(&new).unwrap();
        set(&mut tree, &segs(&path), &new_text, &Default::default()).unwrap();
        prop_assert_eq!(tree.emit(), format!("{}{}{}", &src[..range.start], new_text, &src[range.end..]));
    }
}

fn jv_paths(v: &Jv, prefix: &mut Vec<P>, out: &mut Vec<Vec<P>>) {
    out.push(prefix.clone());
    match v {
        Jv::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                prefix.push(P::I(i));
                jv_paths(x, prefix, out);
                prefix.pop();
            }
        }
        Jv::Object(o) => {
            for (k, x) in o {
                prefix.push(P::K(k.clone()));
                jv_paths(x, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

fn junk_text(v: &Value, seed: u64, cuts: &[(prop::sample::Index, char)]) -> String {
    let mut chars: Vec<char> = styled(v, seed, true).chars().collect();
    for (idx, c) in cuts {
        if chars.is_empty() {
            break;
        }
        let i = idx.index(chars.len());
        match seed.wrapping_add(i as u64) % 3 {
            0 => {
                chars.remove(i);
            }
            1 => chars.insert(i, *c),
            _ => chars[i] = *c,
        }
    }
    chars.into_iter().collect()
}

const JUNK: &[char] = &[
    '{', '}', '[', ']', ',', ':', '"', '\\', ' ', '\n', '0', '1', '7', '8', '9', '-', '.', 'e',
    'E', 't', 'n', 'u', 'c', 'd', '/', '*', '@', 'é', '\r',
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn recovery_is_lossless_and_agrees_with_strict_parse(
        v in value(), seed in any::<u64>(),
        cuts in prop::collection::vec(
            (any::<prop::sample::Index>(), prop::sample::select(JUNK.to_vec())), 0..6),
        multi in any::<bool>(),
    ) {
        let src = junk_text(&v, seed, &cuts);
        let opts = crate::ParseOptions::default().with_multiple_documents(multi);
        let strict = crate::parse_with(&src, &opts);
        let (tree, errors) = crate::parse_recover_with(&src, &opts);
        prop_assert_eq!(tree.emit(), src.clone());
        prop_assert_eq!(errors.is_empty(), strict.is_ok());
        prop_assert!(errors.len() <= crate::ParseOptions::MAX_ERRORS + 1);
        if let Err(e) = strict {
            prop_assert_eq!(&errors[0], &e);
        }

        for e in &errors {
            prop_assert!(usize::from(e.offset) <= src.len());
        }
    }

    #[test]
    fn recovery_holds_arbitrary_text(src in "\\PC{0,200}") {
        let (tree, errors) = crate::parse_recover(&src);
        prop_assert_eq!(tree.emit(), src.clone());
        prop_assert_eq!(errors.is_empty(), parse(&src).is_ok());
    }

    #[test]
    fn edits_never_worsen_a_broken_tree(
        v in value(), seed in any::<u64>(),
        cuts in prop::collection::vec(
            (any::<prop::sample::Index>(), prop::sample::select(JUNK.to_vec())), 1..4),
        picks in prop::collection::vec(any::<prop::sample::Index>(), 6),
    ) {
        let src = junk_text(&v, seed, &cuts);
        let (mut tree, errors) = crate::parse_recover(&src);
        let mut budget = errors.len();
        for (n, pick) in picks.iter().enumerate() {

            let mut paths: Vec<Vec<P>> = Vec::new();
            let lenient = crate::DecodeOptions::default().with_skip_errors(true);
            match Jv::from_tree_with(&tree, &lenient) {
                Ok(val) => jv_paths(&val, &mut Vec::new(), &mut paths),
                Err(_) => paths.push(Vec::new()),
            }
            let p = &paths[pick.index(paths.len())];
            let segs = segs(p);
            let before = tree.emit();
            let _ = match n % 6 {
                0 => set(&mut tree, &segs, "[1, {\"k\": null}]", &Default::default()),
                1 => insert_member(&mut tree, &segs, &format!("n{n}"), "1", None, &Default::default()),
                2 => insert_element(&mut tree, &segs, "2", Some(0), &Default::default()),
                3 => remove(&mut tree, &segs),
                4 => crate::edit::sort_members(&mut tree, &segs, crate::edit::SortOrder::Ascending),
                _ => crate::edit::move_element(&mut tree, &[&segs[..], &[Seg::Index(0)]].concat(), 1),
            };
            let _ = crate::tests::common::set_comment(&mut tree, &segs, crate::CommentSlot::Leading, "c");
            let _ = crate::tests::common::set_comment(&mut tree, &segs, crate::CommentSlot::Trailing, "t");
            let after = tree.emit();
            let now = crate::parse_recover(&after).1.len();
            prop_assert!(now <= budget, "{before:?} -> {after:?}: {now} errors > {budget}");
            budget = budget.max(now).min(budget);
            let _ = before;
        }
    }
}

fn to_jv(v: &Value) -> Jv {
    Jv::parse(&serde_json::to_string(v).unwrap()).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    #[test]
    fn written_values_round_trip(v in value(), indent in prop::option::of(0usize..9), crlf in any::<bool>(), tail in any::<bool>()) {
        let jv = to_jv(&v);
        let mut layout = crate::LayoutOptions::default().with_trailing_newline(tail);
        if let Some(i) = indent { layout = layout.with_indent(i); }
        if crlf { layout = layout.with_newline(crate::Newline::CrLf); }
        let text = jv.to_json_string_with(&layout).unwrap();
        prop_assert_eq!(Jv::parse(&text).unwrap(), jv.clone());
        let tree = jv.build_with(&layout).unwrap();
        prop_assert_eq!(tree.emit(), text);
        prop_assert_eq!(Jv::from_tree(&tree).unwrap(), jv);
    }

    #[test]
    fn value_edits_match_text_edits(v in value(), seed in any::<u64>(), new in value(), pick in any::<prop::sample::Index>()) {
        let src = styled(&v, seed, true);
        let mut by_value = parse(&src).unwrap();
        let mut by_text = parse(&src).unwrap();
        let mut paths = Vec::new();
        all_paths(&v, &mut Vec::new(), &mut paths);
        let p = &paths[pick.index(paths.len())];
        crate::edit::set(&mut by_value, &segs(p), &to_jv(&new), &Default::default()).unwrap();
        set(&mut by_text, &segs(p), &serde_json::to_string(&new).unwrap(), &Default::default()).unwrap();
        let mut model = v.clone();
        *model_at(&mut model, p) = new;
        prop_assert_eq!(ord(&as_serde(&by_value)), ord(&model));
        prop_assert_eq!(ord(&as_serde(&by_text)), ord(&model));
    }

    #[test]
    fn reordering_keeps_values_and_comments(
        v in value(), seed in any::<u64>(), pick in any::<prop::sample::Index>(),
        from in any::<prop::sample::Index>(), to in any::<prop::sample::Index>(),
    ) {
        let src = styled(&v, seed, true);
        let mut tree = parse(&src).unwrap();
        let before = comments_of(&tree);
        let mut paths = Vec::new();
        all_paths(&v, &mut Vec::new(), &mut paths);
        let p = &paths[pick.index(paths.len())];
        let target = { let mut m = v.clone(); model_at(&mut m, p).clone() };
        let mut model = v.clone();
        match &target {
            Value::Object(o) => {
                crate::edit::sort_members(&mut tree, &segs(p), crate::edit::SortOrder::Ascending).unwrap();
                let mut keys: Vec<_> = o.keys().cloned().collect();
                keys.sort();
                let obj = model_at(&mut model, p).as_object_mut().unwrap();
                let mut entries: Vec<(String, Value)> = std::mem::take(obj).into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                *obj = entries.into_iter().collect();
                prop_assert_eq!(ord(&as_serde(&tree)), ord(&model));
                if !keys.is_empty() {
                    let (f, t) = (from.index(keys.len()), to.index(keys.len()));
                    edit::move_member(&mut tree, &[&segs(p)[..], &[Seg::Index(f)]].concat(), t).unwrap();
                    let obj = model_at(&mut model, p).as_object_mut().unwrap();
                    map_reorder(obj, &moved_order(keys.len(), f, t));
                }
            }
            Value::Array(a) if !a.is_empty() => {
                let (f, t) = (from.index(a.len()), to.index(a.len()));
                edit::move_element(&mut tree, &[&segs(p)[..], &[Seg::Index(f)]].concat(), t).unwrap();
                let arr = model_at(&mut model, p).as_array_mut().unwrap();
                let x = arr.remove(f);
                arr.insert(t, x);
            }
            _ => return Ok(()),
        }
        prop_assert_eq!(ord(&as_serde(&tree)), ord(&model));
        prop_assert_eq!(comments_of(&tree), before);
    }

    #[test]
    fn comment_writes_touch_only_comments(
        v in value(), seed in any::<u64>(), pick in any::<prop::sample::Index>(),
        text in "[ -~]{0,12}", trailing in any::<bool>(),
    ) {
        use crate::CommentSlot::{Leading, Trailing};
        let src = styled(&v, seed, true);
        let mut tree = parse(&src).unwrap();
        let mut paths = Vec::new();
        all_paths(&v, &mut Vec::new(), &mut paths);
        let p = &paths[pick.index(paths.len())];
        let pos = if trailing { Trailing } else { Leading };
        let non_comment = |t: &crate::SyntaxTree| -> String {
            t.root().descendants_with_tokens().filter_map(|e| e.into_token())
                .filter(|t| !t.kind().is_trivia()).map(|t| t.text().to_string()).collect()
        };
        let before = non_comment(&tree);
        if crate::tests::common::set_comment(&mut tree, &segs(p), pos, &text).is_ok() {
            prop_assert_eq!(non_comment(&tree), before.clone());
            prop_assert_eq!(ord(&as_serde(&tree)), ord(&v));
            let got = crate::tests::common::comment(&tree, &segs(p), pos).unwrap();

            prop_assert_eq!(got.trim_end(), text.trim_end());
            crate::tests::common::remove_comment(&mut tree, &segs(p), pos).unwrap();
            prop_assert_eq!(crate::tests::common::comment(&tree, &segs(p), pos).unwrap(), "");
            prop_assert_eq!(non_comment(&tree), before);
        }
    }
}

fn regression_index(raw: usize, len: usize) -> usize {
    (((len as u128) * (raw as u128)) >> usize::BITS) as usize
}

#[test]
fn regression_seed_d978_edits_never_worsen_a_broken_tree() {
    let v: Value = serde_json::from_str(r#"{"a":{"a":""},"key":null}"#).unwrap();
    let seed = 9586946901641742244u64;
    let cuts = [
        (3398084434630706877usize, '{'),
        (6886784454184899270usize, '{'),
    ];
    let picks = [6148914691236517206usize, 0, 0, 15372286728091293014, 0, 0];
    let mut chars: Vec<char> = styled(&v, seed, true).chars().collect();
    for (raw, c) in cuts {
        if chars.is_empty() {
            break;
        }
        let i = regression_index(raw, chars.len());
        match seed.wrapping_add(i as u64) % 3 {
            0 => {
                chars.remove(i);
            }
            1 => chars.insert(i, c),
            _ => chars[i] = c,
        }
    }
    let src: String = chars.into_iter().collect();
    let (mut tree, errors) = crate::parse_recover(&src);
    assert_eq!(tree.emit(), src);
    let mut budget = errors.len();
    for (n, raw) in picks.iter().enumerate() {
        let mut paths: Vec<Vec<P>> = Vec::new();
        let lenient = crate::DecodeOptions::default().with_skip_errors(true);
        match Jv::from_tree_with(&tree, &lenient) {
            Ok(val) => jv_paths(&val, &mut Vec::new(), &mut paths),
            Err(_) => paths.push(Vec::new()),
        }
        let p = &paths[regression_index(*raw, paths.len())];
        let segs = segs(p);
        let before = tree.emit();
        let _ = match n % 6 {
            0 => set(&mut tree, &segs, "[1, {\"k\": null}]", &Default::default()),
            1 => insert_member(
                &mut tree,
                &segs,
                &format!("n{n}"),
                "1",
                None,
                &Default::default(),
            ),
            2 => insert_element(&mut tree, &segs, "2", Some(0), &Default::default()),
            3 => remove(&mut tree, &segs),
            4 => crate::edit::sort_members(&mut tree, &segs, crate::edit::SortOrder::Ascending),
            _ => edit::move_element(&mut tree, &[&segs[..], &[Seg::Index(0)]].concat(), 1),
        };
        let _ =
            crate::tests::common::set_comment(&mut tree, &segs, crate::CommentSlot::Leading, "c");
        let _ =
            crate::tests::common::set_comment(&mut tree, &segs, crate::CommentSlot::Trailing, "t");
        let after = tree.emit();
        let now = crate::parse_recover(&after).1.len();
        assert!(
            now <= budget,
            "{before:?} -> {after:?}: {now} errors > {budget}"
        );
        budget = budget.max(now).min(budget);
    }
}

fn valid_utf16(units: &[u16]) -> bool {
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        if (0xD800..=0xDBFF).contains(&u) {
            if i + 1 < units.len() && (0xDC00..=0xDFFF).contains(&units[i + 1]) {
                i += 2;
                continue;
            }
            return false;
        }
        if (0xDC00..=0xDFFF).contains(&u) {
            return false;
        }
        i += 1;
    }
    true
}

fn code_unit() -> impl Strategy<Value = u16> {
    prop_oneof![any::<u16>(), 0xD800u16..=0xDBFF, 0xDC00u16..=0xDFFF,]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    #[test]
    fn unicode_escapes_and_surrogates_match_serde_json(
        units in prop::collection::vec(code_unit(), 0..6),
    ) {
        let body: String = units.iter().map(|u| format!("\\u{u:04x}")).collect();
        let src = format!("\"{body}\"");
        let tree = parse(&src).unwrap_or_else(|e| panic!("jsonito rejected {src:?}: {e}"));
        let ours = Jv::from_tree(&tree);
        let theirs = serde_json::from_str::<Value>(&src);
        if valid_utf16(&units) {
            let ours = ours.unwrap_or_else(|e| panic!("jsonito rejected valid {src:?}: {e}"));
            let theirs = theirs.unwrap_or_else(|e| panic!("serde_json rejected valid {src:?}: {e}"));
            prop_assert_eq!(ours.as_str(), theirs.as_str());
        } else {
            prop_assert!(matches!(ours, Err(e) if e.kind == crate::ValueErrorKind::LoneSurrogate));
            prop_assert!(theirs.is_err());
        }
    }

    #[test]
    fn big_exponents_match_serde_json(
        int in prop::sample::select(vec![
            "0",
            "1",
            "5",
            "9",
            "12",
            "123",
            "999999999999999999999999999999999999",
        ]),
        frac in prop::option::of("[0-9]{1,20}"),
        include_exp in any::<bool>(),
        upper in any::<bool>(),
        exp in 0u32..=400,
        exp_neg in any::<bool>(),
        neg in any::<bool>(),
    ) {
        let mut src = String::new();
        if neg {
            src.push('-');
        }
        src.push_str(int);
        if let Some(frac) = frac {
            src.push('.');
            src.push_str(&frac);
        }
        if include_exp {
            src.push(if upper { 'E' } else { 'e' });
            if exp_neg {
                src.push('-');
            }
            src.push_str(&exp.to_string());
        }
        let tree = parse(&src).unwrap_or_else(|e| panic!("jsonito rejected {src:?}: {e}"));
        let ours = Jv::from_tree(&tree).unwrap_or_else(|e| panic!("jsonito rejected {src:?}: {e}"));
        match serde_json::from_str::<Value>(&src) {
            Ok(theirs) => {
                let ours_as_serde: Value = serde_json::from_str(&ours.to_compact()).unwrap();
                prop_assert_eq!(ord(&ours_as_serde), ord(&theirs));
            }
            Err(e) => {
                prop_assert!(
                    e.to_string().contains("number out of range"),
                    "unexpected serde_json error for {src:?}: {e}"
                );
                prop_assert_eq!(ours.to_compact(), src);
            }
        }
    }
}
