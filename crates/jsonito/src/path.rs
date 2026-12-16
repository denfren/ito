use itocore::Occurrence;

pub use itocore::{DisplayPath, Seg, SegBuf, describe, describe_buf, segs, to_bufs};

use crate::error::{
    AmbiguousKey, IndexOutOfRange, InvalidInput, NodeKind, NotFound, PathError, WrongKind,
    node_kind,
};
use crate::quoting::decode_string;
use crate::syntax::SyntaxKind::{self, ARRAY, DOCUMENT, MEMBER, OBJECT};
use crate::syntax::{SyntaxNode, SyntaxToken};

pub(crate) const FORMAT: &str = "JSON";

pub(crate) fn key_token(member: &SyntaxNode) -> Option<SyntaxToken> {
    member
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == SyntaxKind::STRING)
}

pub(crate) fn key_matches(member: &SyntaxNode, key: &str) -> bool {
    key_token(member).is_some_and(|t| decode_string(t.text()).as_deref() == Some(key))
}

pub(crate) fn members(object: &SyntaxNode) -> impl Iterator<Item = SyntaxNode> + use<> {
    object.children().filter(|m| m.kind() == MEMBER)
}

pub(crate) fn elements(array: &SyntaxNode) -> impl Iterator<Item = SyntaxNode> + use<> {
    array.children().filter(|c| c.kind().is_value())
}

pub(crate) fn value_node(parent: &SyntaxNode) -> Option<SyntaxNode> {
    parent.children().find(|c| c.kind().is_value())
}

fn key_range(member: &SyntaxNode) -> rowan::TextRange {
    key_token(member).map_or_else(|| member.text_range(), |t| t.text_range())
}

pub(crate) fn find_member(
    object: &SyntaxNode,
    key: &str,
    at: &[Seg<'_>],
) -> Result<Option<(usize, SyntaxNode)>, AmbiguousKey> {
    let mut found = members(object)
        .enumerate()
        .filter(|(_, m)| key_matches(m, key));
    let Some(first) = found.next() else {
        return Ok(None);
    };
    match found.next() {
        None => Ok(Some(first)),
        Some(second) => Err(AmbiguousKey::new(
            to_bufs(at),
            key,
            Occurrence::new(first.0, key_range(&first.1)),
            Occurrence::new(second.0, key_range(&second.1)),
        )),
    }
}

pub(crate) fn validate(path: &[Seg<'_>]) -> Result<(), PathError> {
    for (i, seg) in path.iter().enumerate() {
        match seg.str_step(FORMAT)? {
            Some(_) => {}
            None if matches!(seg, Seg::Document(_)) && i == 0 => {}
            None if matches!(seg, Seg::Document(_)) => {
                return Err(InvalidInput::path(format!(
                    "{}: a document step is only valid as the first step",
                    describe(&path[..=i])
                ))
                .into());
            }
            None => {
                return Err(InvalidInput::path(format!(
                    "{}: not a step a JSON path can take",
                    describe(&path[..=i])
                ))
                .into());
            }
        }
    }
    Ok(())
}

pub(crate) fn document_of(
    root: &SyntaxNode,
    path: &[Seg<'_>],
) -> Result<(SyntaxNode, usize), PathError> {
    let mut docs = root.children().filter(|n| n.kind() == DOCUMENT);
    match path.first() {
        Some(Seg::Document(i)) => {
            let len = docs.clone().count();
            docs.nth(*i)
                .map(|d| (d, 1))
                .ok_or_else(|| IndexOutOfRange::new(vec![], *i, len).into())
        }
        _ => docs
            .next()
            .map(|d| (d, 0))
            .ok_or_else(|| NotFound::new(vec![]).into()),
    }
}

pub(crate) struct Resolved {
    pub(crate) value: SyntaxNode,

    pub(crate) item: SyntaxNode,
}

pub(crate) fn step(cur: &SyntaxNode, path: &[Seg<'_>], at: usize) -> Result<SyntaxNode, PathError> {
    let here = &path[..at];
    match (path[at], cur.kind()) {
        (Seg::Key(k), OBJECT) => {
            let k = k.require_string(FORMAT)?;
            match find_member(cur, k, here)? {
                Some((_, m)) => Ok(m),
                None => Err(NotFound::new(to_bufs(&path[..=at])).into()),
            }
        }
        (Seg::Index(n), OBJECT) => {
            let len = members(cur).count();
            members(cur)
                .nth(n)
                .ok_or_else(|| IndexOutOfRange::new(to_bufs(here), n, len).into())
        }
        (Seg::Index(n), ARRAY) => {
            let len = elements(cur).count();
            elements(cur)
                .nth(n)
                .ok_or_else(|| IndexOutOfRange::new(to_bufs(here), n, len).into())
        }
        (Seg::Key(_), found) => {
            Err(WrongKind::new(to_bufs(here), &[NodeKind::Mapping], node_kind(found)).into())
        }
        (Seg::Index(_), found) => Err(WrongKind::new(
            to_bufs(here),
            &[NodeKind::Sequence, NodeKind::Mapping],
            node_kind(found),
        )
        .into()),
        _ => Err(InvalidInput::path(format!(
            "{}: a document step is only valid as the first step",
            describe(&path[..=at])
        ))
        .into()),
    }
}

fn item_value(item: &SyntaxNode, path: &[Seg<'_>]) -> Result<SyntaxNode, PathError> {
    if item.kind() == MEMBER {
        value_node(item).ok_or_else(|| NotFound::new(to_bufs(path)).into())
    } else {
        Ok(item.clone())
    }
}

pub(crate) fn resolve(root: &SyntaxNode, path: &[Seg<'_>]) -> Result<Resolved, PathError> {
    validate(path)?;
    let (doc, skipped) = document_of(root, path)?;
    let mut value = value_node(&doc)
        .ok_or_else(|| PathError::from(NotFound::new(to_bufs(&path[..skipped]))))?;
    let mut item = value.clone();
    for at in skipped..path.len() {
        item = step(&value, path, at)?;
        value = item_value(&item, &path[..=at])?;
    }
    Ok(Resolved { value, item })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Key;
    use crate::parse;

    fn err(src: &str, path: &[Seg<'_>]) -> String {
        let t = parse(src).unwrap();
        match resolve(t.root(), path) {
            Ok(_) => panic!("resolved"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn errors_name_the_path() {
        assert_eq!(err(r#"{"a": 1}"#, &["b".into()]), "nothing at $.\"b\"");
        assert_eq!(
            err(r#"{"a": [1]}"#, &["a".into(), Seg::Index(3)]),
            "index 3 is out of range for 1 items at $.\"a\""
        );
        assert_eq!(
            err(r#"{"a": 1}"#, &["a".into(), "b".into()]),
            "$.\"a\": expected a mapping, found a scalar"
        );
        assert_eq!(
            err(r#"{"a": 1, "a": 2}"#, &["a".into()]),
            "key \"a\" occurs more than once at $ (entry 0 (byte 1) and entry 1 (byte 9)); \
             address one by position"
        );
        assert!(err("[1]", &[Seg::Index(0), Seg::Document(0)]).contains("only valid as the first"));
        assert!(err("{}", &[Seg::Key(Key::Integer(1))]).contains("JSON keys are strings"));
    }

    #[test]
    fn index_reaches_members_of_an_object() {
        let t = parse(r#"{"a": 1, "a": 2}"#).unwrap();
        let r = resolve(t.root(), &[Seg::Index(1)]).unwrap();
        assert_eq!(r.value.text(), "2");
        assert_eq!(r.item.kind(), MEMBER);
    }
}
