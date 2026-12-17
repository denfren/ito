use std::ops::Range;

use super::*;
use crate::scalar::format_key;

fn permute(src: &str, slots: &[Range<usize>], order: &[usize], tidy: bool) -> Vec<Splice> {
    const WS: [char; 4] = [' ', '\t', '\r', '\n'];
    let tail = |r: &Range<usize>| {
        let t = &src[r.clone()];
        t[t.trim_end_matches(WS).len()..].to_string()
    };
    let mut out = Vec::new();
    for (j, slot) in slots.iter().enumerate() {
        if order[j] == j {
            continue;
        }
        let from = &slots[order[j]];
        let text = if tidy {
            format!("{}{}", src[from.clone()].trim_end_matches(WS), tail(slot))
        } else {
            src[from.clone()].to_string()
        };
        out.push(splice(slot.clone(), text));
    }
    out
}

fn moved(len: usize, from: usize, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    let item = order.remove(from);
    order.insert(to, item);
    order
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SortOrder {
    #[default]
    Ascending,

    Descending,
}

pub fn move_member(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.move_member(p, to)
    })
}

pub fn move_element(tree: &mut SyntaxTree, path: &[Seg<'_>], to: usize) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.move_element(p, to)
    })
}

pub fn sort_members(
    tree: &mut SyntaxTree,
    parent: &[Seg<'_>],
    order: SortOrder,
) -> Result<(), EditError> {
    match order {
        SortOrder::Ascending => sort_members_by(tree, parent, |a, b| a.cmp(b)),
        SortOrder::Descending => sort_members_by(tree, parent, |a, b| b.cmp(a)),
    }
}

pub fn sort_members_by(
    tree: &mut SyntaxTree,
    parent: &[Seg<'_>],
    mut compare: impl FnMut(&str, &str) -> std::cmp::Ordering,
) -> Result<(), EditError> {
    apply(tree, parent, &LayoutOptions::default(), |doc, p| {
        doc.sort_members(p, &mut compare)
    })
}

pub fn rename_key(tree: &mut SyntaxTree, path: &[Seg<'_>], new_key: &str) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.rename_key(p, new_key)
    })
}

enum Members {
    Text(Vec<P>),

    Inline(SyntaxNode),
}

impl Doc {
    fn members_of(&self, p: &[P]) -> Result<Members, EditError> {
        let loc = self.resolve(p)?;
        match &loc {
            Loc::Root | Loc::Section(_) | Loc::Virtual => Ok(Members::Text(p.to_vec())),
            Loc::Member(_) | Loc::Element(_) => match loc.inline_table() {
                Some(t) => Ok(Members::Inline(t.syntax().clone())),
                None => Err(Doc::wrong_kind(p, &loc, &[NodeKind::Mapping])),
            },
            Loc::Aot(_) => Err(Doc::wrong_kind(p, &loc, &[NodeKind::Mapping])),
            Loc::InlineVirtual(..) => Err(EditError::unrepresentable(
                "reorder",
                "the table is made of dotted keys inside an inline table",
            )),
        }
    }

    fn move_member(&self, full: &[P], to: usize) -> Result<Vec<Splice>, EditError> {
        let Some((P::Key(key), pp)) = full.split_last() else {
            return Err(match full.last() {
                None => EditError::RemoveRoot,
                Some(_) => EditError::InvalidInput(InvalidInput::path(
                    "a table member is moved, so the path must end in a key, not an index",
                )),
            });
        };
        let out_of_range = |len: usize| out_of_range(pp, to, len);
        match self.members_of(pp)? {
            Members::Text(base) => {
                let entries = self.runs(&base, Class::Entry);
                let sections = self.runs(&base, Class::Section);
                let in_entries: Vec<usize> = (0..entries.len())
                    .filter(|&i| entries[i].key == *key)
                    .collect();
                let in_sections: Vec<usize> = (0..sections.len())
                    .filter(|&i| sections[i].key == *key)
                    .collect();
                let (runs, at) = match (in_entries.as_slice(), in_sections.as_slice()) {
                    ([], []) => return Err(not_found(full)),
                    ([i], []) => (&entries, *i),
                    ([], [i]) => (&sections, *i),
                    _ => {
                        return Err(EditError::unrepresentable(
                            "move_member",
                            "the member is written in several places or in both ways",
                        ));
                    }
                };
                if to >= runs.len() {
                    return Err(out_of_range(runs.len()));
                }
                let slots: Vec<Range<usize>> = runs.iter().map(|r| r.range.clone()).collect();
                Ok(permute(&self.src, &slots, &moved(runs.len(), at, to), true))
            }
            Members::Inline(t) => {
                let entries: Vec<SyntaxNode> = t.children().filter(|n| n.kind() == ENTRY).collect();
                let hits: Vec<usize> = (0..entries.len())
                    .filter(|&i| entry_keys(&entries[i]).first().is_some_and(|k| k == key))
                    .collect();
                let [at] = hits.as_slice() else {
                    return if hits.is_empty() {
                        Err(not_found(full))
                    } else {
                        Err(EditError::unrepresentable(
                            "move_member",
                            "the member is written in several places",
                        ))
                    };
                };
                if to >= entries.len() {
                    return Err(out_of_range(entries.len()));
                }
                self.permute_items(&entries, &moved(entries.len(), *at, to))
            }
        }
    }

    fn move_element(&self, full: &[P], to: usize) -> Result<Vec<Splice>, EditError> {
        let Some((P::Index(from), ap)) = full.split_last() else {
            return Err(match full.last() {
                None => EditError::RemoveRoot,
                Some(_) => EditError::InvalidInput(InvalidInput::path(
                    "an array element is moved, so the path must end in an index, not a key",
                )),
            });
        };
        let from = *from;
        let out_of_range = |index: usize, len: usize| out_of_range(ap, index, len);
        let loc = self.resolve(ap)?;
        match &loc {
            &Loc::Aot(count) => {
                for index in [from, to] {
                    if index >= count {
                        return Err(out_of_range(index, count));
                    }
                }
                let slots = self.aot_slots(ap, count)?;
                Ok(permute(&self.src, &slots, &moved(count, from, to), true))
            }
            Loc::Member(_) | Loc::Element(_) => {
                let Some(a) = loc.array() else {
                    return Err(Doc::wrong_kind(ap, &loc, &[NodeKind::Sequence]));
                };
                let els: Vec<SyntaxNode> = a
                    .syntax()
                    .children()
                    .filter(|n| n.kind().is_value())
                    .collect();
                for index in [from, to] {
                    if index >= els.len() {
                        return Err(out_of_range(index, els.len()));
                    }
                }
                self.permute_items(&els, &moved(els.len(), from, to))
            }
            _ => Err(Doc::wrong_kind(ap, &loc, &[NodeKind::Sequence])),
        }
    }

    fn permute_items(
        &self,
        items: &[SyntaxNode],
        order: &[usize],
    ) -> Result<Vec<Splice>, EditError> {
        struct Part {
            comments: Vec<String>,
            indent: String,
            at_line_start: bool,
            trail: crate::comments::Trail,
        }
        let parts: Vec<Part> = items
            .iter()
            .map(|n| {
                let l = crate::comments::lead(n);
                Part {
                    comments: l.comments.iter().map(|c| c.text().to_string()).collect(),
                    indent: l.indent,
                    at_line_start: l.at_line_start,
                    trail: crate::comments::trail(n),
                }
            })
            .collect();
        let unsupported = |reason: &str| EditError::unrepresentable("reorder", reason);
        let mut out = Vec::new();
        for (j, &i) in order.iter().enumerate() {
            if i == j {
                continue;
            }
            let (slot, from) = (&parts[j], &parts[i]);

            let start = comment_start(&items[j]);
            let mut text = String::new();
            if !from.comments.is_empty() {
                if !slot.at_line_start {
                    return Err(unsupported(
                        "an item with comments above it would land where no line starts",
                    ));
                }
                for c in &from.comments {
                    text.push_str(c);
                    text.push_str(self.nl);
                    text.push_str(&slot.indent);
                }
            }
            text.push_str(&self.src[rng(&items[i])]);
            out.push(splice(start..rng(&items[j]).end, text));

            match (&from.trail.comment, &slot.trail.comment) {
                (Some(c), Some(old)) => {
                    out.push(splice(erng(&old.clone().into()), c.text().to_string()));
                }
                (Some(c), None) => match &slot.trail.insert {
                    Some(r) => out.push(splice(r.clone(), format!(" {}", c.text()))),
                    None => {
                        return Err(unsupported(
                            "an item with a comment after it would land where more content follows on the line",
                        ));
                    }
                },
                (None, Some(old)) => {
                    let end = usize::from(old.text_range().end());
                    let start = slot
                        .trail
                        .gap
                        .as_ref()
                        .map_or(usize::from(old.text_range().start()), |g| g.start);
                    out.push(splice(start..end, String::new()));
                }
                (None, None) => {}
            }
        }
        Ok(out)
    }

    fn aot_slots(&self, array: &[P], count: usize) -> Result<Vec<Range<usize>>, EditError> {
        let mut slots: Vec<Range<usize>> = Vec::new();
        for i in 0..count {
            let mut prefix = array.to_vec();
            prefix.push(P::Index(i));
            let mut range: Option<Range<usize>> = None;
            for item in &self.items {
                let IKind::Table { node } = &item.kind else {
                    continue;
                };
                if !item.path.starts_with(&prefix) {
                    continue;
                }
                let r = rng(node);
                match &mut range {
                    None => range = Some(r),
                    Some(cur)
                        if r.start >= cur.end && self.src[cur.end..r.start].trim().is_empty() =>
                    {
                        cur.end = r.end
                    }
                    Some(_) => {
                        return Err(EditError::unrepresentable(
                            "move_element",
                            "an element of the array is written in several places",
                        ));
                    }
                }
            }
            slots.push(range.ok_or_else(|| not_found(&prefix))?);
        }
        Ok(slots)
    }

    fn sort_members(
        &self,
        parent: &[P],
        compare: &mut dyn FnMut(&str, &str) -> std::cmp::Ordering,
    ) -> Result<Vec<Splice>, EditError> {
        let mut sorted = |keys: &[String]| -> Vec<usize> {
            let mut order: Vec<usize> = (0..keys.len()).collect();
            order.sort_by(|&a, &b| compare(&keys[a], &keys[b]));
            order
        };
        match self.members_of(parent)? {
            Members::Text(base) => {
                let mut out = Vec::new();
                for class in [Class::Entry, Class::Section] {
                    let runs = self.runs(&base, class);
                    let keys: Vec<String> = runs.iter().map(|r| r.key.clone()).collect();
                    let slots: Vec<Range<usize>> = runs.iter().map(|r| r.range.clone()).collect();
                    out.extend(permute(&self.src, &slots, &sorted(&keys), true));
                }
                Ok(out)
            }
            Members::Inline(t) => {
                let entries: Vec<SyntaxNode> = t.children().filter(|n| n.kind() == ENTRY).collect();
                let keys: Vec<String> = entries
                    .iter()
                    .map(|e| entry_keys(e).into_iter().next().unwrap_or_default())
                    .collect();
                self.permute_items(&entries, &sorted(&keys))
            }
        }
    }

    fn rename_key(&self, p: &[P], new_key: &str) -> Result<Vec<Splice>, EditError> {
        let Some((P::Key(old), parent)) = p.split_last() else {
            return Err(match p.last() {
                None => EditError::RemoveRoot,
                Some(_) => EditError::InvalidInput(InvalidInput::path(
                    "a key is renamed, so the path must end in a key, not an index",
                )),
            });
        };
        let new_text = format_key(new_key);
        let loc = self.resolve(p)?;
        if old == new_key {
            return Ok(Vec::new());
        }
        let mut sibling = parent.to_vec();
        sibling.push(P::Key(new_key.to_string()));
        match self.resolve(&sibling) {
            Ok(_) => {
                return Err(KeyExists::new(bufs(parent), new_key).into());
            }
            Err(EditError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }

        if let Loc::Member(e) = &loc
            && e.parent().is_some_and(|n| n.kind() == INLINE_TABLE)
        {
            let key = ast::Entry(e.clone()).key().expect("an entry has a key");
            let part = key.parts().last().expect("a key has a part");
            return Ok(vec![splice(erng(&part.into()), new_text)]);
        }
        if matches!(loc, Loc::Root | Loc::InlineVirtual(..) | Loc::Element(_)) {
            return Err(EditError::unrepresentable(
                "rename_key",
                "the path does not end in the key of an entry or a section",
            ));
        }

        let part_index = p.iter().filter(|s| matches!(s, P::Key(_))).count() - 1;
        let mut out = Vec::new();
        for item in &self.items {
            if !item.path.starts_with(p) {
                continue;
            }
            match &item.kind {
                IKind::Table { node } => {
                    let key = ast::Table(node.clone()).key().expect("a section has a key");
                    if let Some(part) = key.parts().nth(part_index) {
                        out.push(splice(erng(&part.into()), new_text.clone()));
                    }
                }
                IKind::Entry { node, section } => {
                    let header_parts = section.map_or(0, |s| {
                        self.items[s]
                            .path
                            .iter()
                            .filter(|x| matches!(x, P::Key(_)))
                            .count()
                    });
                    if part_index < header_parts {
                        continue;
                    }
                    let key = ast::Entry(node.clone()).key().expect("an entry has a key");
                    if let Some(part) = key.parts().nth(part_index - header_parts) {
                        out.push(splice(erng(&part.into()), new_text.clone()));
                    }
                }
            }
        }
        if out.is_empty() {
            return Err(not_found(p));
        }
        Ok(out)
    }
}
