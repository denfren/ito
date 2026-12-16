use std::collections::HashMap;

use rowan::NodeOrToken;

use crate::ast::nodes::{AstNode, Directives, Node, Tag};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

pub(crate) const CORE_PREFIX: &str = "tag:yaml.org,2002:";

impl Node {
    pub fn tag(&self) -> Option<SyntaxToken> {
        match self {
            Node::Alias(_) => None,
            Node::BlockMapping(_)
            | Node::BlockSequence(_)
            | Node::FlowMapping(_)
            | Node::FlowSequence(_)
            | Node::Scalar(_) => tag_of(self.syntax()),
        }
    }

    pub fn tag_value(&self) -> Option<Tag> {
        self.tag().map(|t| Tag::parse(t.text()))
    }
}

pub(crate) fn property_before(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    let mut prev = node.prev_sibling_or_token();
    while let Some(el) = prev {
        match el {
            NodeOrToken::Token(t) if t.kind().is_trivia() => prev = t.prev_sibling_or_token(),
            NodeOrToken::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => {
                let found = property_in(&n, kind);
                if found.is_some() {
                    return found;
                }
                prev = n.prev_sibling_or_token();
            }
            NodeOrToken::Node(_) | NodeOrToken::Token(_) => return None,
        }
    }
    None
}

fn property_in(properties: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    properties
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| t.kind() == kind)
}

pub(crate) fn property_alone(parent: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    parent
        .children_with_tokens()
        .take_while(|el| el.kind() != SyntaxKind::COLON)
        .filter_map(NodeOrToken::into_node)
        .filter(|n| n.kind() == SyntaxKind::NODE_PROPERTIES)
        .find_map(|n| property_in(&n, kind))
}

pub(crate) fn tag_of(node: &SyntaxNode) -> Option<SyntaxToken> {
    property_before(node, SyntaxKind::TAG)
}

pub(crate) fn tag_of_properties_alone(parent: &SyntaxNode) -> Option<SyntaxToken> {
    property_alone(parent, SyntaxKind::TAG)
}

#[derive(Debug)]
pub(crate) struct TagHandles(HashMap<String, String>);

impl TagHandles {
    pub(crate) fn of(scope: &SyntaxNode) -> Self {
        let mut handles = HashMap::new();
        let directives = scope
            .children()
            .find_map(Directives::cast)
            .into_iter()
            .flat_map(|d| d.directives());
        for directive in directives {
            let mut words = directive.text().split_whitespace();
            if words.next() != Some("%TAG") {
                continue;
            }
            if let (Some(handle), Some(prefix)) = (words.next(), words.next()) {
                handles
                    .entry(handle.to_string())
                    .or_insert_with(|| prefix.to_string());
            }
        }
        Self(handles)
    }

    pub(crate) fn resolve(&self, tag: &Tag) -> Result<Option<String>, TagError> {
        let prefix_of = |handle: &str, default: Option<&str>| {
            self.0
                .get(handle)
                .map(String::as_str)
                .or(default)
                .map(str::to_string)
                .ok_or_else(|| {
                    TagError::UndefinedHandle(format!(
                        "tag handle {handle} is not defined by a %TAG directive"
                    ))
                })
        };
        let (prefix, suffix) = match tag {
            Tag::NonSpecific => return Ok(None),
            Tag::Unknown(raw) => return Err(TagError::Invalid(format!("{raw} is not a tag"))),
            Tag::Verbatim(name) => (String::new(), name),
            Tag::Secondary(suffix) => (prefix_of("!!", Some(CORE_PREFIX))?, suffix),
            Tag::Primary(suffix) => (prefix_of("!", Some("!"))?, suffix),
            Tag::Handle { handle, suffix } => (prefix_of(&format!("!{handle}!"), None)?, suffix),
        };
        if suffix.is_empty() {
            return Err(TagError::Invalid("the tag has no name".to_string()));
        }
        let name = percent_decode(&format!("{prefix}{suffix}")).map_err(TagError::Invalid)?;
        if !is_verbatim_name(&name) {
            return Err(TagError::Invalid(format!(
                "the tag stands for {name:?}, which is neither a local tag (`!name`) nor a URI \
                 (`scheme:...`), as YAML 1.2 requires (example 6.25)"
            )));
        }
        Ok(Some(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TagError {
    UndefinedHandle(String),

    Invalid(String),
}

impl std::fmt::Display for TagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TagError::UndefinedHandle(reason) | TagError::Invalid(reason) => f.write_str(reason),
        }
    }
}

pub(crate) fn is_verbatim_name(name: &str) -> bool {
    if let Some(local) = name.strip_prefix('!') {
        return !local.is_empty();
    }
    let Some((scheme, _)) = name.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn percent_decode(text: &str) -> Result<String, String> {
    if !text.contains('%') {
        return Ok(text.to_string());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let byte = text
            .get(i + 1..i + 3)
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .ok_or("a `%` in the tag is not followed by two hex digits")?;
        out.push(byte);
        i += 3;
    }
    String::from_utf8(out).map_err(|_| "the `%` escapes of the tag are not UTF-8".to_string())
}

pub(crate) fn tag_text(name: &str) -> Option<String> {
    if !is_verbatim_name(name) {
        return None;
    }
    if let Some(suffix) = name.strip_prefix(CORE_PREFIX)
        && is_shorthand_suffix(suffix)
    {
        return Some(format!("!!{suffix}"));
    }
    if let Some(suffix) = name.strip_prefix('!')
        && is_shorthand_suffix(suffix)
    {
        return Some(format!("!{suffix}"));
    }
    let mut out = String::from("!<");
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || "-_.~/:@+=$;?&#*'()!,".contains(c) {
            out.push(c);
        } else {
            let mut utf8 = [0; 4];
            for byte in c.encode_utf8(&mut utf8).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out.push('>');
    Some(out)
}

fn is_shorthand_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Document, Stream};

    fn documents(src: &str) -> Vec<Document> {
        let tree = crate::parse(src).expect("parse");
        Stream::cast(tree.root().clone())
            .unwrap()
            .documents()
            .collect()
    }

    fn root(src: &str) -> Node {
        documents(src)[0].root_node().expect("root")
    }

    fn value_of(src: &str) -> Node {
        let Node::BlockMapping(map) = root(src) else {
            panic!("not a block mapping: {src:?}");
        };
        map.entries().next().unwrap().value().unwrap()
    }

    #[test]
    fn a_tag_is_found_on_either_side_of_the_anchor_and_across_lines() {
        for src in [
            "k: !!map &a\n  x: 1\n",
            "k: &a !!map\n  x: 1\n",
            "k: &a\n !!map\n  x: 1\n",
            "k: !!map\n &a\n  x: 1\n",
            "k: !!map\n  x: 1\n",
        ] {
            let node = value_of(src);
            assert_eq!(node.tag().expect(src).text(), "!!map", "{src:?}");
            assert_eq!(node.tag_value(), Some(Tag::Secondary("map".into())));
        }

        let node = value_of("k: !!map\n &a\n  x: 1\n");
        assert!(node.properties().unwrap().tag().is_none());
        assert!(value_of("k: &a\n  x: 1\n").tag().is_none());
        assert!(value_of("k: v\n").tag().is_none());

        let map = root("!t k: v\n");
        assert!(map.tag().is_none());
        let map = root("!t\nk: v\n");
        assert_eq!(map.tag().unwrap().text(), "!t");
    }

    #[test]
    fn the_tag_of_properties_alone_is_found_from_their_parent() {
        let doc = &documents("--- !!str\n")[0];
        assert_eq!(
            tag_of_properties_alone(doc.syntax()).unwrap().text(),
            "!!str"
        );
        let Node::BlockMapping(map) = root("? &a !t\n: !u\n") else {
            panic!()
        };
        let entry = map.entries().next().unwrap();
        assert_eq!(
            tag_of_properties_alone(entry.syntax()).unwrap().text(),
            "!t"
        );
        let Node::FlowSequence(seq) = root("[&a !t]\n") else {
            panic!()
        };
        let entry = seq.entries().next().unwrap();
        assert_eq!(
            tag_of_properties_alone(entry.syntax()).unwrap().text(),
            "!t"
        );
    }

    fn resolved(src: &str) -> Vec<Result<Option<String>, String>> {
        resolved_typed(src)
            .into_iter()
            .map(|r| r.map_err(|e| e.to_string()))
            .collect()
    }

    fn resolved_typed(src: &str) -> Vec<Result<Option<String>, TagError>> {
        let doc = &documents(src)[0];
        let handles = TagHandles::of(doc.syntax());
        doc.syntax()
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .filter(|t| t.kind() == SyntaxKind::TAG)
            .map(|t| handles.resolve(&Tag::parse(t.text())))
            .collect()
    }

    fn names(src: &str) -> Vec<String> {
        resolved(src)
            .into_iter()
            .map(|r| r.unwrap().unwrap_or_else(|| "<non-specific>".into()))
            .collect()
    }

    #[test]
    fn default_handles() {
        assert_eq!(
            names("- !!str a\n- !local b\n- !<tag:example.com,2000:x> c\n- !<!v> d\n- ! e\n"),
            [
                "tag:yaml.org,2002:str",
                "!local",
                "tag:example.com,2000:x",
                "!v",
                "<non-specific>"
            ]
        );
    }

    #[test]
    fn tag_directives_define_handles() {
        assert_eq!(
            names(
                "%TAG ! tag:example.com,2000:app/\n%TAG !! tag:example.com,2000:core/\n\
                 %TAG !e! tag:e.example,2000:\n---\n- !a 1\n- !!int 2\n- !e!c 3\n- !<!a> 4\n"
            ),
            [
                "tag:example.com,2000:app/a",
                "tag:example.com,2000:core/int",
                "tag:e.example,2000:c",
                "!a"
            ]
        );

        assert_eq!(names("%TAG !m! !my-\n---\n!m!light x\n"), ["!my-light"]);
    }

    #[test]
    fn an_undefined_handle_and_a_nameless_tag_do_not_resolve() {
        assert_eq!(
            resolved("!e!x 1\n"),
            [Err(
                "tag handle !e! is not defined by a %TAG directive".to_string()
            )]
        );
        assert_eq!(
            resolved("!<> 1\n"),
            [Err("the tag has no name".to_string())]
        );
        assert_eq!(resolved("!! 1\n"), [Err("the tag has no name".to_string())]);

        let docs = documents("%TAG !e! tag:e,2000:\n---\n!e!a 1\n...\n---\n!e!a 2\n");
        let second = TagHandles::of(docs[1].syntax());
        assert!(
            second
                .resolve(&docs[1].root_node().unwrap().tag_value().unwrap())
                .is_err()
        );
    }

    #[test]
    fn percent_escapes_stand_for_bytes() {
        assert_eq!(
            names(
                "%TAG !e! tag:example.com,2000:app/\n---\n- !e!tag%21 a\n- !<urn:a%20b%C3%A4> b\n"
            ),
            ["tag:example.com,2000:app/tag!", "urn:a bä"]
        );
        assert_eq!(
            resolved("!a%2 x\n"),
            [Err(
                "a `%` in the tag is not followed by two hex digits".to_string()
            )]
        );
        assert_eq!(
            resolved("!a%FF x\n"),
            [Err("the `%` escapes of the tag are not UTF-8".to_string())]
        );
    }

    #[test]
    fn a_name_is_written_in_the_shortest_form_that_reads_back() {
        for (name, text) in [
            ("tag:yaml.org,2002:str", "!!str"),
            ("tag:yaml.org,2002:python/object", "!!python/object"),
            ("tag:yaml.org,2002:a:b", "!<tag:yaml.org,2002:a:b>"),
            ("tag:yaml.org,2002:", "!<tag:yaml.org,2002:>"),
            ("!Ref", "!Ref"),
            ("!a!b", "!<!a!b>"),
            ("tag:example.com,2000:x", "!<tag:example.com,2000:x>"),
            ("urn:a b>ä%", "!<urn:a%20b%3E%C3%A4%25>"),
        ] {
            assert_eq!(tag_text(name).as_deref(), Some(text));
            let src = format!("{text} v\n");
            assert_eq!(names(&src), [name], "{src:?}");
        }

        for name in ["", "!", "x", "a b", "$:?"] {
            assert_eq!(tag_text(name), None, "{name:?}");
        }
    }

    #[test]
    fn verbatim_tags_that_are_neither_local_nor_a_uri_are_invalid() {
        for src in ["!<!> foo\n", "!<$:?> bar\n", "!<x> v\n"] {
            assert!(resolved(src)[0].is_err(), "{src:?}");
        }
        assert!(resolved("!<!bar> baz\n")[0].is_ok());
        assert!(resolved("!<tag:yaml.org,2002:str> foo\n")[0].is_ok());
    }
}
