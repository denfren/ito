use std::collections::HashMap;

use rowan::{TextRange, TextSize};

use crate::ast::{
    Anchor, AstNode, Node, Tag, TagHandles, bindings, document_of, entries, entry_pair, tag_of,
    tag_of_properties_alone,
};
use crate::path::{Key, KeyBuf};
use crate::quoting::{ScalarStyle, decoded_text};
use crate::schema::{Core, Plain, infer_plain, out_of_range_number, typed};
use crate::syntax::{SyntaxNode, SyntaxToken};

pub(crate) enum Found {
    One(usize, SyntaxNode),

    None,

    Mismatch {
        key: KeyBuf,
        index: usize,
    },

    Two {
        first: (usize, TextRange),
        second: (usize, TextRange),
    },
}

pub(crate) fn find_key(mapping: &SyntaxNode, key: Key<'_>) -> Found {
    let mut reader = Reader::default();
    let mut found: Option<(usize, SyntaxNode, TextRange)> = None;
    let mut alike: Option<(KeyBuf, usize)> = None;
    for (i, entry) in entries(mapping).enumerate() {
        let (resolved, at) = match entry_pair(&entry).0 {
            None => (Some(KeyBuf::Null), entry.text_range()),
            Some(node) => (reader.key(&node), node.syntax().text_range()),
        };
        let Some(resolved) = resolved else { continue };
        if resolved.as_key() == key {
            if let Some((first_index, _, first)) = found {
                return Found::Two {
                    first: (first_index, first),
                    second: (i, at),
                };
            }
            found = Some((i, entry, at));
        } else if alike.is_none() && spelled_alike(key, resolved.as_key()) {
            alike = Some((resolved, i));
        }
    }
    match (found, alike) {
        (Some((i, e, _)), _) => Found::One(i, e),
        (None, Some((key, index))) => Found::Mismatch { key, index },
        (None, None) => Found::None,
    }
}

pub(crate) fn entry_keys(mapping: &SyntaxNode) -> Vec<Option<KeyBuf>> {
    let mut reader = Reader::default();
    entries(mapping)
        .map(|entry| match entry_pair(&entry).0 {
            None => Some(KeyBuf::Null),
            Some(node) => reader.key(&node),
        })
        .collect()
}

pub(crate) fn spelled_alike(wanted: Key<'_>, there: Key<'_>) -> bool {
    match (wanted, there) {
        (Key::String(_), Key::String(_)) => false,
        (Key::String(s), other) | (other, Key::String(s)) => {
            plain_reading(s).is_some_and(|k| k.as_key() == other)
        }
        _ => false,
    }
}

fn plain_reading(s: &str) -> Option<KeyBuf> {
    if out_of_range_number(s).is_some() {
        return None;
    }
    match infer_plain(s) {
        Plain::String(_) => None,
        Plain::Null => Some(KeyBuf::Null),
        Plain::Bool(b) => Some(KeyBuf::Bool(b)),
        Plain::Int(n) => Some(KeyBuf::Integer(n)),
        Plain::Float(f) => Some(KeyBuf::Float(f)),
    }
}

pub(crate) fn key_matches(value: &crate::Value, key: Key<'_>) -> bool {
    value_key(value).is_some_and(|k| k == key)
}

pub(crate) fn value_key(value: &crate::Value) -> Option<Key<'_>> {
    use crate::Value;
    match value.without_anchor() {
        Value::Null => Some(Key::Null),
        Value::Bool(b) => Some(Key::Bool(*b)),
        Value::Integer(n) => Some(Key::Integer(*n)),
        Value::Float(f) => Some(Key::Float(*f)),
        Value::String(s) => Some(Key::String(s)),
        Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => None,
    }
}

pub(crate) fn value_mismatch<'a>(
    keys: impl Iterator<Item = &'a crate::Value>,
    key: Key<'_>,
) -> Option<(KeyBuf, usize)> {
    keys.enumerate().find_map(|(i, k)| {
        let there = value_key(k)?;
        spelled_alike(key, there).then(|| (there.to_buf(), i))
    })
}

#[derive(Default)]
struct Reader {
    scope: Option<SyntaxNode>,
    handles: Option<TagHandles>,

    bindings: Option<HashMap<TextSize, Option<Anchor>>>,
}

impl Reader {
    fn enter(&mut self, node: &SyntaxNode) {
        let scope = document_of(node);
        if self.scope.as_ref() != Some(&scope) {
            *self = Reader {
                scope: Some(scope),
                ..Reader::default()
            };
        }
    }

    fn key(&mut self, node: &Node) -> Option<KeyBuf> {
        match node {
            Node::Scalar(s) => {
                let tag = tag_of(s.syntax());
                let content = if s.is_null() {
                    None
                } else {
                    Some((decoded_text(s).ok()?, s.style() == Some(ScalarStyle::Plain)))
                };
                self.scalar(s.syntax(), tag, content)
            }
            Node::Alias(alias) => {
                self.enter(alias.syntax());
                let scope = self.scope.clone()?;
                let at = alias.alias_token()?.text_range().start();
                let anchor = self
                    .bindings
                    .get_or_insert_with(|| {
                        bindings(&scope)
                            .into_iter()
                            .map(|(alias, anchor)| (alias.text_range().start(), anchor))
                            .collect()
                    })
                    .get(&at)?
                    .clone()?;
                match anchor.node() {
                    Some(target)
                        if target
                            .syntax()
                            .text_range()
                            .contains_range(alias.syntax().text_range()) =>
                    {
                        None
                    }
                    Some(target) => self.key(&target),

                    None => {
                        let parent = anchor.token().parent()?.parent()?;
                        self.scalar(&parent, tag_of_properties_alone(&parent), None)
                    }
                }
            }
            Node::BlockSequence(_)
            | Node::FlowSequence(_)
            | Node::BlockMapping(_)
            | Node::FlowMapping(_) => None,
        }
    }

    fn scalar(
        &mut self,
        at: &SyntaxNode,
        tag: Option<SyntaxToken>,
        content: Option<(String, bool)>,
    ) -> Option<KeyBuf> {
        let name = match tag {
            None => None,
            Some(token) => {
                self.enter(at);
                let scope = self.scope.clone()?;
                let handles = self.handles.get_or_insert_with(|| TagHandles::of(&scope));
                Some(handles.resolve(&Tag::parse(token.text())).ok()?)
            }
        };
        let text = || content.as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
        match name {
            Some(None) => Some(KeyBuf::String(text())),
            Some(Some(name)) => match Core::of(&name) {
                Some(Core::Str) => Some(KeyBuf::String(text())),

                Some(core @ (Core::Null | Core::Bool | Core::Int | Core::Float)) => {
                    let Some((t, _)) = &content else {
                        return (core == Core::Null).then_some(KeyBuf::Null);
                    };
                    match typed(core, t)? {
                        Plain::Null => Some(KeyBuf::Null),
                        Plain::Bool(b) => Some(KeyBuf::Bool(b)),
                        Plain::Int(n) => Some(KeyBuf::Integer(n)),

                        Plain::Float(f) if f.is_infinite() && !t.contains(['i', 'I']) => None,
                        Plain::Float(f) => Some(KeyBuf::Float(f)),
                        Plain::String(_) => None,
                    }
                }

                _ => None,
            },
            None => match content {
                None => Some(KeyBuf::Null),
                Some((text, false)) => Some(KeyBuf::String(text)),
                Some((text, true)) => {
                    if out_of_range_number(&text).is_some() {
                        return None;
                    }
                    Some(match infer_plain(&text) {
                        Plain::String(t) => KeyBuf::String(t),
                        Plain::Null => KeyBuf::Null,
                        Plain::Bool(b) => KeyBuf::Bool(b),
                        Plain::Int(n) => KeyBuf::Integer(n),
                        Plain::Float(f) => KeyBuf::Float(f),
                    })
                }
            },
        }
    }
}

pub(crate) fn scalar_key_id(node: &Node) -> Option<KeyBuf> {
    match node {
        Node::Scalar(_) => Reader::default().key(node),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Stream;

    fn root(src: &str) -> SyntaxNode {
        let tree = crate::parse(src).unwrap();
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        doc.root_node().unwrap().syntax().clone()
    }

    fn index(src: &str, key: Key<'_>) -> Option<usize> {
        match find_key(&root(src), key) {
            Found::One(i, _) => Some(i),
            _ => None,
        }
    }

    #[test]
    fn huge_decimal_integer_under_float_is_a_float_key() {
        let src = "!!float 9223372036854775808: a\n";
        assert_eq!(index(src, Key::Float(9223372036854775808.0)), Some(0));

        let big = format!("!!float 1{}: a\n", "0".repeat(400));
        assert_eq!(index(&big, Key::Float(f64::INFINITY)), None);
    }

    #[test]
    fn typed_keys_match_their_type_only() {
        let src = "200: a\n'201': b\n~: c\ntrue: d\n1.5: e\n0x10: f\n!!int '7': g\n";
        assert_eq!(index(src, Key::Integer(200)), Some(0));
        assert_eq!(index(src, Key::String("201")), Some(1));
        assert_eq!(index(src, Key::Null), Some(2));
        assert_eq!(index(src, Key::Bool(true)), Some(3));
        assert_eq!(index(src, Key::Float(1.5)), Some(4));
        assert_eq!(index(src, Key::Integer(16)), Some(5));
        assert_eq!(index(src, Key::Integer(7)), Some(6));
        assert_eq!(index(src, Key::Integer(201)), None);
    }

    #[test]
    fn a_key_spelled_alike_is_a_mismatch() {
        let m = root("200: a\n'x': b\n0x10: c\n~: d\n");
        assert!(matches!(
            find_key(&m, Key::String("200")),
            Found::Mismatch {
                key: KeyBuf::Integer(200),
                index: 0
            }
        ));
        assert!(matches!(
            find_key(&m, Key::String("0x10")),
            Found::Mismatch {
                key: KeyBuf::Integer(16),
                index: 2
            }
        ));
        assert!(matches!(
            find_key(&m, Key::String("~")),
            Found::Mismatch {
                key: KeyBuf::Null,
                index: 3
            }
        ));
        assert!(matches!(find_key(&m, Key::String("y")), Found::None));
        let m = root("'200': a\n");
        assert!(matches!(
            find_key(&m, Key::Integer(200)),
            Found::Mismatch {
                key: KeyBuf::String(_),
                index: 0
            }
        ));
    }

    #[test]
    fn values_follow_the_same_rule() {
        use crate::Value;
        assert!(key_matches(&Value::Integer(200), Key::Integer(200)));
        assert!(!key_matches(&Value::Integer(200), Key::String("200")));
        let anchored = Value::Anchored("a".into(), Box::new("k".into()));
        assert!(key_matches(&anchored, Key::String("k")));
        let tagged = Value::Tagged("!t".into(), Box::new("k".into()));
        assert!(!key_matches(&tagged, Key::String("k")));
    }
}
