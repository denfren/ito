use rowan::{NodeOrToken, WalkEvent};

use crate::ast::{AstNode, Scalar};
use crate::edit::reparse::{Slot, slot_of};
use crate::layout::Widths;
use crate::shared::column;
use crate::style::{Quote, Style};
use crate::syntax::tree_utils::first_content;
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::value::Value;

struct Votes<T> {
    counts: Vec<(T, usize)>,
}

impl<T> Default for Votes<T> {
    fn default() -> Self {
        Self { counts: Vec::new() }
    }
}

impl<T: PartialEq + Copy> Votes<T> {
    fn add(&mut self, value: T) {
        match self.counts.iter_mut().find(|(v, _)| *v == value) {
            Some((_, n)) => *n += 1,
            None => self.counts.push((value, 1)),
        }
    }

    fn winner(&self) -> Option<T> {
        let (value, best) = self.counts.iter().copied().max_by_key(|(_, n)| *n)?;
        let tied = self.counts.iter().filter(|(_, n)| *n == best).count() > 1;
        (!tied).then_some(value)
    }
}

#[derive(Default)]
struct Sampler {
    indent: Votes<usize>,
    seq_indent: Votes<usize>,
    comma_space: Votes<bool>,
    map_padding: Votes<bool>,
    seq_padding: Votes<bool>,
    quote: Votes<Quote>,
    decided: Decided,
}

#[derive(Default)]
struct Decided {
    indent: Option<usize>,
    seq_indent: Option<usize>,
    comma_space: Option<bool>,
    map_padding: Option<bool>,
    seq_padding: Option<bool>,
    quote: Option<Quote>,
}

impl Decided {
    fn all(&self) -> bool {
        self.indent.is_some()
            && self.seq_indent.is_some()
            && self.comma_space.is_some()
            && self.map_padding.is_some()
            && self.seq_padding.is_some()
            && self.quote.is_some()
    }
}
impl Sampler {
    fn decide(&mut self) {
        fn settle<T: PartialEq + Copy>(slot: &mut Option<T>, votes: &Votes<T>) {
            if slot.is_none() {
                *slot = votes.winner();
            }
        }
        settle(&mut self.decided.indent, &self.indent);
        settle(&mut self.decided.seq_indent, &self.seq_indent);
        settle(&mut self.decided.comma_space, &self.comma_space);
        settle(&mut self.decided.map_padding, &self.map_padding);
        settle(&mut self.decided.seq_padding, &self.seq_padding);
        settle(&mut self.decided.quote, &self.quote);
    }

    fn node(&mut self, src: &str, node: &SyntaxNode) {
        match node.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY => self.below_key(src, node),
            SyntaxKind::FLOW_MAPPING | SyntaxKind::FLOW_SEQUENCE => self.flow(node),
            SyntaxKind::SCALAR => {
                let quoted = node.green().children().find_map(|el| match el {
                    NodeOrToken::Token(t) => {
                        match <crate::YamlLang as rowan::Language>::kind_from_raw(t.kind()) {
                            SyntaxKind::SINGLE_QUOTED_SCALAR => Some(Quote::Single),
                            SyntaxKind::DOUBLE_QUOTED_SCALAR => Some(Quote::Double),
                            _ => None,
                        }
                    }
                    NodeOrToken::Node(_) => None,
                });
                if let Some(quote) = quoted {
                    self.quote.add(quote);
                }
            }
            _ => {}
        }
    }

    fn below_key(&mut self, src: &str, entry: &SyntaxNode) {
        let Some((_, value)) = slot_of(entry, Slot::Value) else {
            return;
        };
        let mapping = match value.kind() {
            SyntaxKind::BLOCK_MAPPING => true,
            SyntaxKind::BLOCK_SEQUENCE => false,
            _ => return,
        };
        let (Some(key), Some(child)) = (first_content(entry), first_content(&value)) else {
            return;
        };
        let key = usize::from(key.text_range().start());
        let child = usize::from(child.text_range().start());
        if key > child || !src[key..child].contains(['\n', '\r']) {
            return;
        }
        let Some(offset) = column(src, child).checked_sub(column(src, key)) else {
            return;
        };
        if mapping {
            if offset > 0 {
                self.indent.add(offset);
            }
        } else {
            self.seq_indent.add(offset);
        }
    }

    fn flow(&mut self, node: &SyntaxNode) {
        let mapping = node.kind() == SyntaxKind::FLOW_MAPPING;
        let mut children = node.children_with_tokens().peekable();
        let mut entries = false;
        let mut padding = None;
        let mut comma = None;
        while let Some(el) = children.next() {
            let next_kind = children.peek().map(|n| n.kind());
            match el.kind() {
                SyntaxKind::NEWLINE | SyntaxKind::COMMENT => return,
                SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET => {
                    padding = Some(next_kind == Some(SyntaxKind::WHITESPACE));
                }
                SyntaxKind::COMMA if comma.is_none() => {
                    comma = Some(next_kind == Some(SyntaxKind::WHITESPACE));
                }
                SyntaxKind::FLOW_MAPPING_ENTRY | SyntaxKind::FLOW_SEQUENCE_ENTRY => {
                    if el.as_node().is_some_and(|n| {
                        n.text().contains_char('\n') || n.text().contains_char('\r')
                    }) {
                        return;
                    }
                    entries = true;
                }
                _ => {}
            }
        }
        if !entries {
            return;
        }
        if let Some(padding) = padding {
            if mapping {
                self.map_padding.add(padding);
            } else {
                self.seq_padding.add(padding);
            }
        }
        if let Some(comma) = comma {
            self.comma_space.add(comma);
        }
    }
}

impl Style {
    pub(crate) const SCOPE_BUDGET: usize = 4096;

    pub(crate) const TOTAL_BUDGET: usize = 16384;

    pub(crate) const SIBLING_BUDGET: usize = 256;

    pub(crate) fn for_edit(src: &str, at: &SyntaxNode, layout: Widths) -> Style {
        layout.over(Style::sample(src, at))
    }

    fn sample(src: &str, at: &SyntaxNode) -> Style {
        let mut sampler = Sampler::default();
        let mut total = 0;
        let mut seen: Option<SyntaxNode> = None;
        let scopes = at.ancestors().filter(|n| {
            n.parent().is_none()
                || matches!(
                    n.kind(),
                    SyntaxKind::BLOCK_MAPPING
                        | SyntaxKind::BLOCK_SEQUENCE
                        | SyntaxKind::FLOW_MAPPING
                        | SyntaxKind::FLOW_SEQUENCE
                        | SyntaxKind::DOCUMENT
                )
        });
        for scope in scopes {
            let mut read = 0;
            let mut walk = scope.preorder();
            while let Some(event) = walk.next() {
                let WalkEvent::Enter(node) = event else {
                    continue;
                };
                if seen.as_ref() == Some(&node) {
                    walk.skip_subtree();
                    continue;
                }
                if read == Style::SCOPE_BUDGET || total == Style::TOTAL_BUDGET {
                    break;
                }
                read += 1;
                total += 1;
                sampler.node(src, &node);
            }
            sampler.decide();
            if sampler.decided.all() || total == Style::TOTAL_BUDGET {
                break;
            }
            seen = Some(scope);
        }
        let decided = sampler.decided;
        let default = Style::DEFAULT;

        let indent = decided
            .indent
            .or(decided.seq_indent.filter(|n| *n > 0))
            .unwrap_or(default.indent);
        Style {
            indent,
            seq_indent: decided.seq_indent.unwrap_or(indent),
            flow_comma_space: decided.comma_space.unwrap_or(default.flow_comma_space),
            flow_map_padding: decided.map_padding.unwrap_or(default.flow_map_padding),
            flow_seq_padding: decided.seq_padding.unwrap_or(default.flow_seq_padding),
            quote: decided.quote.unwrap_or(default.quote),
            key_quote: None,
            value_quote: None,
            newline: None,
        }
    }

    pub(crate) fn with_sibling_quotes(
        mut self,
        collection: &SyntaxNode,
        key: Option<&Value>,
        value: &Value,
    ) -> Style {
        let single_line = |v: &Value| matches!(v, Value::String(s) if !s.contains('\n'));
        if key.is_some_and(single_line) {
            self.key_quote = sibling_quote(collection, Slot::Key);
        }
        if single_line(value) {
            self.value_quote = sibling_quote(collection, Slot::Value);
        }
        self
    }
}

fn sibling_quote(collection: &SyntaxNode, slot: Slot) -> Option<Quote> {
    let mut found: Option<Quote> = None;
    let mut count = 0;
    let entries = collection.children().filter(|c| c.kind().is_entry());
    for entry in entries.take(Style::SIBLING_BUDGET) {
        let Some((_, node)) = slot_of(&entry, slot) else {
            continue;
        };
        if node.kind() != SyntaxKind::SCALAR {
            continue;
        }
        let Some(token) = first_content(&node) else {
            continue;
        };
        let quote = match token.kind() {
            SyntaxKind::SINGLE_QUOTED_SCALAR => Quote::Single,
            SyntaxKind::DOUBLE_QUOTED_SCALAR => Quote::Double,
            SyntaxKind::PLAIN_SCALAR => {
                let plain_string = Scalar::cast(node.clone())
                    .and_then(|s| crate::value::decode::untagged_scalar(&s).ok())
                    .is_none_or(|v| matches!(v, Value::String(_)));
                if plain_string {
                    return None;
                }
                continue;
            }
            _ => continue,
        };
        if found.is_some_and(|f| f != quote) {
            return None;
        }
        found = Some(quote);
        count += 1;
    }
    found.filter(|_| count >= 2)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::LayoutOptions;
    use crate::SyntaxTree;

    fn sampled(src: &str, nth: usize) -> Style {
        let tree: SyntaxTree = crate::parse(src).expect("parses");
        let node = tree
            .root()
            .descendants()
            .filter(|n| n.kind().is_collection())
            .nth(nth)
            .expect("collection exists");
        Style::sample(src, &node)
    }

    #[test]
    fn nothing_to_sample_is_the_default() {
        assert_eq!(sampled("a: 1\n", 0), Style::DEFAULT);
        assert_eq!(sampled("- a\n- b\n", 0), Style::DEFAULT);
        assert_eq!(sampled("[]\n", 0), Style::DEFAULT);
    }

    #[test]
    fn indent_is_the_offset_of_a_mapping_below_its_key() {
        assert_eq!(sampled("a:\n    b: 1\n", 0).indent, 4);
        assert_eq!(sampled("a:\n b: 1\n", 0).indent, 1);

        assert_eq!(sampled("- a: 1\n  b: 2\n", 0).indent, 2);
        assert_eq!(sampled("- a:\n      b: 2\n", 0).indent, 4);

        assert_eq!(sampled("a: {b: 1}\n", 0).indent, 2);
    }

    #[test]
    fn sequence_indent_is_sampled_apart_from_the_width() {
        let style = sampled("a:\n- x\nb:\n    c: 1\n", 0);
        assert_eq!((style.indent, style.seq_indent), (4, 0));
        let style = sampled("a:\n  - x\nb:\n    c: 1\n", 0);
        assert_eq!((style.indent, style.seq_indent), (4, 2));

        let style = sampled("b:\n    c: 1\n", 0);
        assert_eq!((style.indent, style.seq_indent), (4, 4));

        let style = sampled("a:\n   - x\n", 0);
        assert_eq!((style.indent, style.seq_indent), (3, 3));
        let style = sampled("a:\n- x\n", 0);
        assert_eq!((style.indent, style.seq_indent), (2, 0));
    }

    #[test]
    fn the_nearest_scope_with_a_majority_decides() {
        let src = "a:\n  b:\n      c: 1\n  d:\n      e: 1\nf:\n  g: 1\nh:\n  i: 1\nj:\n  k: 1\n";

        assert_eq!(sampled(src, 1).indent, 4);
        assert_eq!(sampled(src, 0).indent, 2);

        assert_eq!(sampled(src, 4).indent, 2);
    }

    #[test]
    fn a_tie_is_passed_on_and_ends_in_the_default() {
        assert_eq!(sampled("a:\n    b: 1\nc:\n   d: 1\n", 0).indent, 2);

        let src = "a:\n  b:\n      c: 1\n  d:\n     e: 1\nf:\n      g: 1\nh:\n      i: 1\n";
        assert_eq!(sampled(src, 1).indent, 6);
    }

    #[test]
    fn the_stream_is_the_last_scope() {
        let src = "a:\n    b: 1\n---\nc: 1\n";
        assert_eq!(sampled(src, 2).indent, 4);
    }

    #[test]
    fn flow_spacing() {
        let style = sampled("a: [1,2]\nb: {x: 1,y: 2}\n", 0);
        assert!(!style.flow_comma_space);
        assert!(!style.flow_map_padding && !style.flow_seq_padding);
        let style = sampled("a: [ 1, 2 ]\nb: { x: 1 }\n", 0);
        assert!(style.flow_comma_space && style.flow_map_padding && style.flow_seq_padding);
        let style = sampled("a: [1, 2]\nb: { x: 1 }\n", 0);
        assert!(style.flow_map_padding && !style.flow_seq_padding);

        let style = sampled("a: [\n  1,2\n]\nb: [ ]\nc: {}\n", 0);
        assert_eq!(style, Style::DEFAULT);
    }

    #[test]
    fn quote_preference() {
        assert_eq!(
            sampled("a: \"x\"\nb: \"y\"\nc: 'z'\n", 0).quote,
            Quote::Double
        );
        assert_eq!(sampled("a: \"x\"\nc: 'z'\n", 0).quote, Quote::Single);
        assert_eq!(sampled("a: 'z'\n", 0).quote, Quote::Single);
        let double = Style {
            quote: Quote::Double,
            ..Style::DEFAULT
        };
        assert_eq!(double.string("a: b", None, false), "\"a: b\"");
        assert_eq!(double.string("plain", None, false), "plain");
        assert_eq!(Style::DEFAULT.string("a: b", None, false), "'a: b'");
        assert_eq!(
            Style::DEFAULT.string("a\tb", Some(Quote::Single), false),
            "\"a\\tb\""
        );
    }

    #[test]
    fn sibling_convention() {
        let quotes = |src: &str| {
            let tree = crate::parse(src).expect("parses");
            let node = tree.root().descendants().find(|n| n.kind().is_collection());
            let style = Style::DEFAULT.with_sibling_quotes(
                &node.expect("collection"),
                Some(&Value::String("k".into())),
                &Value::String("v".into()),
            );
            (style.key_quote, style.value_quote)
        };
        assert_eq!(quotes("a: \"x\"\nb: \"y\"\n"), (None, Some(Quote::Double)));
        assert_eq!(
            quotes("a: 'x'\nb: 'y'\nc: 3\nd: [1]\n"),
            (None, Some(Quote::Single))
        );

        assert_eq!(quotes("a: \"x\"\nb: 1\n"), (None, None));
        assert_eq!(quotes("a: \"x\"\nb: 'y'\nc: \"z\"\n"), (None, None));
        assert_eq!(quotes("a: \"x\"\nb: \"y\"\nc: z\n"), (None, None));
        assert_eq!(
            quotes("{\"a\": \"x\", \"b\": 2}\n"),
            (Some(Quote::Double), None)
        );
        assert_eq!(quotes("- 'a'\n- 'b'\n"), (None, Some(Quote::Single)));
    }

    use crate::edit::node::{insert_member, push_element, push_member, rename_key, replace_value};

    fn nth(tree: &SyntaxTree, nth: usize) -> SyntaxNode {
        tree.root()
            .descendants()
            .filter(|n| n.kind().is_collection())
            .nth(nth)
            .expect("collection exists")
    }

    fn map(pairs: &[(&str, Value)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), v.clone()))
                .collect(),
        )
    }

    fn seq(items: &[Value]) -> Value {
        Value::Array(items.to_vec())
    }

    #[track_caller]
    fn push(src: &str, at: usize, key: Option<&str>, value: Value, expected: &str) {
        let mut tree = crate::parse(src).expect("parses");
        let node = nth(&tree, at);
        match key {
            Some(key) => push_member(&mut tree, &node, key, &value, &LayoutOptions::default())
                .expect("pushed"),
            None => {
                push_element(&mut tree, &node, &value, &LayoutOptions::default()).expect("pushed")
            }
        };
        assert_eq!(tree.emit(), expected, "into {src:?}");
        let reparsed = crate::parse(&tree.emit()).expect("result parses");
        assert_eq!(
            crate::debug::cst_string(&tree),
            crate::debug::cst_string(&reparsed)
        );
    }

    fn nested() -> Value {
        map(&[
            ("x", map(&[("w", Value::Integer(1))])),
            (
                "l",
                seq(&[Value::Integer(1), map(&[("m", seq(&[Value::Integer(2)]))])]),
            ),
        ])
    }

    #[test]
    fn an_insert_follows_the_indent_width() {
        push(
            "a:\n    b: 1\n",
            0,
            Some("new"),
            nested(),
            "a:\n    b: 1\nnew:\n    x:\n        w: 1\n    l:\n        - 1\n        - m:\n              - 2\n",
        );
        push(
            "a:\n b: 1\n",
            1,
            Some("new"),
            map(&[("x", Value::Integer(1))]),
            "a:\n b: 1\n new:\n  x: 1\n",
        );

        push(
            "a: 1\n",
            0,
            Some("new"),
            nested(),
            "a: 1\nnew:\n  x:\n    w: 1\n  l:\n    - 1\n    - m:\n        - 2\n",
        );

        push(
            "a:\n    - b\n",
            1,
            None,
            map(&[
                ("x", map(&[("w", Value::Integer(1))])),
                ("z", Value::Integer(2)),
            ]),
            "a:\n    - b\n    - x:\n          w: 1\n      z: 2\n",
        );
    }

    #[test]
    fn an_insert_follows_the_sequence_indentation() {
        push(
            "a:\n- b\nc:\n  d: 1\n",
            0,
            Some("new"),
            seq(&[Value::Integer(1), Value::Integer(2)]),
            "a:\n- b\nc:\n  d: 1\nnew:\n- 1\n- 2\n",
        );
        push(
            "a:\n  - b\nc:\n    d: 1\n",
            0,
            Some("new"),
            map(&[("k", seq(&[Value::Integer(1)]))]),
            "a:\n  - b\nc:\n    d: 1\nnew:\n    k:\n      - 1\n",
        );
    }

    #[test]
    fn a_block_scalar_follows_the_indent_width() {
        push(
            "a:\n    b: 1\n",
            0,
            Some("new"),
            Value::String("x\ny\n".into()),
            "a:\n    b: 1\nnew: |\n    x\n    y\n",
        );

        push(
            "a:\n    b: 1\n",
            0,
            Some("new"),
            Value::String(" x\ny\n".into()),
            "a:\n    b: 1\nnew: |4\n     x\n    y\n",
        );
        push(
            "a:\n  b: 1\n",
            0,
            Some("new"),
            Value::String(" x\ny\n".into()),
            "a:\n  b: 1\nnew: |2\n   x\n  y\n",
        );
    }

    #[test]
    fn flow_text_follows_the_spacing() {
        let value = seq(&[
            Value::Integer(1),
            map(&[("x", Value::Integer(2)), ("w", Value::Integer(3))]),
        ]);
        push(
            "a: [1,2]\n",
            1,
            None,
            value.clone(),
            "a: [1,2,[1,{x: 2,w: 3}]]\n",
        );
        push(
            "a: [ 1, 2 ]\nb: { c: 1 }\n",
            1,
            None,
            value.clone(),
            "a: [ 1, 2, [ 1, { x: 2, w: 3 } ] ]\nb: { c: 1 }\n",
        );
        push(
            "a: [1, 2]\n",
            1,
            None,
            value,
            "a: [1, 2, [1, {x: 2, w: 3}]]\n",
        );

        push(
            "a: [1,2]\nb: [x]\n",
            2,
            None,
            Value::Integer(7),
            "a: [1,2]\nb: [x,7]\n",
        );
        push("b: [x]\n", 1, None, Value::Integer(7), "b: [x, 7]\n");

        push(
            "a: { x: 1 }\nb: {}\n",
            2,
            Some("k"),
            Value::Integer(7),
            "a: { x: 1 }\nb: { k: 7 }\n",
        );
        push("b: {}\n", 1, Some("k"), Value::Integer(7), "b: {k: 7}\n");

        let mut tree = crate::parse("a: [1,2]\n").unwrap();
        let node = nth(&tree, 0);
        insert_member(
            &mut tree,
            &node,
            1,
            seq(&[Value::Integer(1), Value::Integer(2)]),
            &Value::Null,
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: [1,2]\n? [1,2]\n: null\n");
    }

    #[test]
    fn a_string_that_needs_quotes_takes_the_quotes_of_the_document() {
        push(
            "a: \"x\"\nb: 1\n",
            0,
            Some("new"),
            Value::String("a: b".into()),
            "a: \"x\"\nb: 1\nnew: \"a: b\"\n",
        );
        push(
            "a: 'x'\nb: 1\n",
            0,
            Some("new"),
            Value::String("a: b".into()),
            "a: 'x'\nb: 1\nnew: 'a: b'\n",
        );
        push(
            "b: 1\n",
            0,
            Some("new"),
            Value::String("a: b".into()),
            "b: 1\nnew: 'a: b'\n",
        );

        push(
            "a: \"x\"\nb: 1\n",
            0,
            Some("new"),
            Value::String("plain".into()),
            "a: \"x\"\nb: 1\nnew: plain\n",
        );

        push(
            "a: \"x\"\nb: 1\n",
            0,
            Some("1"),
            seq(&[Value::String("true".into())]),
            "a: \"x\"\nb: 1\n\"1\":\n  - \"true\"\n",
        );
    }

    #[test]
    fn a_convention_among_siblings_quotes_a_plain_string() {
        push(
            "a: \"x\"\nb: \"y\"\n",
            0,
            Some("new"),
            Value::String("z".into()),
            "a: \"x\"\nb: \"y\"\nnew: \"z\"\n",
        );
        push(
            "{\"a\": 'x', \"b\": 'y'}\n",
            0,
            Some("new"),
            Value::String("z".into()),
            "{\"a\": 'x', \"b\": 'y', \"new\": 'z'}\n",
        );
        push(
            "- 'a'\n- 'b'\n",
            0,
            None,
            Value::String("c".into()),
            "- 'a'\n- 'b'\n- 'c'\n",
        );

        push(
            "a: \"x\"\nb: \"y\"\n",
            0,
            Some("new"),
            map(&[("k", Value::String("z".into()))]),
            "a: \"x\"\nb: \"y\"\nnew:\n  k: z\n",
        );
        push(
            "a: \"x\"\nb: \"y\"\n",
            0,
            Some("new"),
            Value::Integer(1),
            "a: \"x\"\nb: \"y\"\nnew: 1\n",
        );
        push(
            "a: \"x\"\nb: \"y\"\n",
            0,
            Some("new"),
            Value::String("p\nq\n".into()),
            "a: \"x\"\nb: \"y\"\nnew: |\n  p\n  q\n",
        );
    }

    #[test]
    fn a_replacement_and_a_rename_follow_the_style() {
        let value_of = |tree: &SyntaxTree, at: usize, index: usize| {
            let node = crate::ast::Node::cast(nth(tree, at)).unwrap();
            let pairs: Vec<_> = node.as_mapping().unwrap().pairs().collect();
            pairs[index].1.as_ref().unwrap().syntax().clone()
        };
        let mut tree = crate::parse("a:\n    b: 1\nc: [1,2]\nd: x\n").unwrap();
        let d = value_of(&tree, 0, 2);
        replace_value(&mut tree, &d, &nested(), &LayoutOptions::default()).unwrap();
        assert_eq!(
            tree.emit(),
            "a:\n    b: 1\nc: [1,2]\nd:\n    x:\n        w: 1\n    l:\n        - 1\n        - m:\n              - 2\n"
        );

        let mut tree = crate::parse("a:\n    b:\n        c: 1\n").unwrap();
        let b = value_of(&tree, 1, 0);
        replace_value(
            &mut tree,
            &b,
            &Value::String("p\nq\n".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a:\n    b: |\n        p\n        q\n");

        let mut tree = crate::parse("c: [1,2]\nd: {k: v}\n").unwrap();
        let v = value_of(&tree, 2, 0);
        replace_value(
            &mut tree,
            &v,
            &seq(&[Value::Integer(1), Value::Integer(2)]),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "c: [1,2]\nd: {k: [1,2]}\n");

        let mut tree = crate::parse("a: \"x\"\nb: \"y\"\nc: 3\n").unwrap();
        let c = value_of(&tree, 0, 2);
        replace_value(
            &mut tree,
            &c,
            &Value::String("a: b".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: \"x\"\nb: \"y\"\nc: \"a: b\"\n");

        let mut tree = crate::parse("a: [1,2]\nb: 1\n").unwrap();
        let root = nth(&tree, 0);
        rename_key(
            &mut tree,
            &root,
            &"b".into(),
            seq(&[Value::Integer(1), Value::Integer(2)]),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: [1,2]\n[1,2]: 1\n");
    }

    #[test]
    fn a_scope_reads_a_bounded_number_of_nodes() {
        let mut src = String::new();
        for i in 0..Style::TOTAL_BUDGET {
            src.push_str(&format!("k{i}: 1\n"));
        }
        src.push_str("z:\n    w: 1\n");
        assert_eq!(sampled(&src, 0).indent, 2);
        assert_eq!(sampled(&format!("z:\n    w: 1\n{src}"), 0).indent, 4);
    }
}
