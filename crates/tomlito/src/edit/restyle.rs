use super::*;
use crate::comments::{lead, trail};

pub fn restyle(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    style: TableStyle,
    layout: &LayoutOptions,
) -> Result<(), EditError> {
    let unsupported = |reason: String| EditError::unrepresentable("restyle", reason);
    layout.check()?;
    let p = to_p(path)?;
    let doc = Doc::new(tree, layout)?;
    let loc = doc.resolve(&p)?;

    let (current, node) = match &loc {
        Loc::Section(i) => {
            if matches!(p.last(), Some(P::Index(_))) {
                return Err(unsupported(
                    "it is an element of an array of tables".to_string(),
                ));
            }
            let IKind::Table { node } = &doc.items[*i].kind else {
                unreachable!("a section item is a table")
            };
            (TableStyle::Section, Some(node.clone()))
        }
        Loc::Virtual => {
            let has_section = doc
                .items
                .iter()
                .any(|i| matches!(i.kind, IKind::Table { .. }) && i.path.starts_with(&p));
            let direct_entries = doc
                .items
                .iter()
                .filter(|i| {
                    matches!(i.kind, IKind::Entry { section: None, .. })
                        && i.path.len() == p.len() + 1
                        && i.path.starts_with(&p)
                })
                .count();
            if has_section || direct_entries < 2 {
                return Err(unsupported(
                    "the table has no node of its own (it exists only as dotted keys or as \
                     the parent of deeper sections)"
                        .to_string(),
                ));
            }
            (TableStyle::Dotted, None)
        }
        Loc::Member(e) => match loc.inline_table() {
            Some(_) => {
                if e.parent().is_some_and(|n| n.kind() == INLINE_TABLE) {
                    return Err(unsupported("it is inside an inline table".to_string()));
                }
                (TableStyle::Inline, Some(e.clone()))
            }
            _ => {
                return Err(Doc::wrong_kind(&p, &loc, &[NodeKind::Mapping]));
            }
        },
        Loc::Aot(_) => {
            return Err(Doc::wrong_kind(&p, &loc, &[NodeKind::Mapping]));
        }
        Loc::Root => {
            return Err(Doc::wrong_kind(&p, &loc, &[NodeKind::Mapping]));
        }
        Loc::Element(_) | Loc::InlineVirtual(..) => {
            return Err(unsupported(
                "it is inside an inline table or an array".to_string(),
            ));
        }
    };
    if current == style {
        return Ok(());
    }
    let parent_ok = matches!(
        doc.resolve(&p[..p.len() - 1]),
        Ok(Loc::Root | Loc::Section(_) | Loc::Virtual)
    );
    if !parent_ok {
        return Err(unsupported(
            "its parent is not written as sections or entries".to_string(),
        ));
    }
    let value = Value::from_tree(tree)
        .map_err(|e| unsupported(format!("the document has no value ({e})")))?
        .get_path(path)
        .cloned()
        .ok_or_else(|| not_found(&p))?;
    if !value.is_table() {
        return Err(Doc::wrong_kind(&p, &loc, &[NodeKind::Mapping]));
    }

    let (carried_lead, carried_trail, carried) = match &node {
        Some(n) => {
            let l: Vec<String> = lead(n)
                .comments
                .iter()
                .map(|t| t.text().to_string())
                .collect();
            let anchor = if n.kind() == TABLE {
                n.children().find(|c| c.kind() == HEADER).expect("a header")
            } else {
                n.clone()
            };
            let t = trail(&anchor).comment;
            let mut tokens: Vec<_> = lead(n).comments;
            tokens.extend(t.clone());
            (l, t.map(|t| t.text().to_string()), tokens)
        }
        None => (Vec::new(), None, Vec::new()),
    };
    let mut inside: Vec<crate::syntax::SyntaxToken> = Vec::new();
    fn comments_in(n: &SyntaxNode) -> impl Iterator<Item = crate::syntax::SyntaxToken> {
        n.descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind() == COMMENT)
    }
    for item in &doc.items {
        if !item.path.starts_with(&p) {
            continue;
        }
        match &item.kind {
            IKind::Table { node } => inside.extend(comments_in(node)),
            IKind::Entry { node, section } => {
                let in_section = section.is_some_and(|s| doc.items[s].path.starts_with(&p));
                if !in_section {
                    inside.extend(comments_in(node));
                    inside.extend(lead(node).comments);
                    inside.extend(trail(node).comment);
                }
            }
        }
    }
    if let Loc::Member(e) = &loc {
        inside.extend(comments_in(e));
    }
    if inside.iter().any(|t| !carried.contains(t)) {
        return Err(unsupported(
            "it has comments inside it that would be lost".to_string(),
        ));
    }
    if style == TableStyle::Dotted && !carried.is_empty() {
        return Err(unsupported(
            "dotted keys have no node of their own to carry the table's comments".into(),
        ));
    }

    let old_class = if current == TableStyle::Section {
        Class::Section
    } else {
        Class::Entry
    };
    let new_class = if style == TableStyle::Section {
        Class::Section
    } else {
        Class::Entry
    };
    let at = if old_class == new_class {
        doc.run_index(&p, old_class)
    } else {
        None
    };

    let layout = &doc.pinned(layout);
    let backup = tree.clone();
    let result = (|| {
        remove_p(tree, &p)?;
        let doc = Doc::new(tree, layout)?;
        let splices = doc.upsert(&p, New::Styled(&value, style), at)?;
        doc.commit(tree, splices)?;
        let doc = Doc::new(tree, layout)?;
        if !carried_lead.is_empty() {
            let splices = doc.set_leading_raw(&p, &carried_lead)?;
            doc.commit(tree, splices)?;
        }
        if let Some(c) = &carried_trail {
            let doc = Doc::new(tree, layout)?;
            let splices = doc.set_trailing_raw(&p, c)?;
            doc.commit(tree, splices)?;
        }
        Ok(())
    })();
    if result.is_err() {
        *tree = backup;
    }
    result
}
