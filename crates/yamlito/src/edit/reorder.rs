use crate::edit::units::{
    BlockUnit, POSITIONS, block_unit, entries_of, flow_unit, same_comments, shape_of,
};
use crate::shared::excerpt;
use crate::value::compare_values;
use std::cmp::Ordering;
use std::ops::Range;

use crate::SyntaxTree;
use crate::ast::{
    AstNode, BlockMappingEntry, BlockSequenceEntry, FlowMappingEntry, FlowSequenceEntry, Node,
};
use crate::edit::collection::ends_with_break;
use crate::edit::reparse::{Compare, Patch, line_ending, replace_text, text_of};
use crate::edit::{EditError, handle};
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Ascending,

    Descending,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SortItem {
    pub key: Option<Value>,

    pub value: Value,
}

pub fn move_entry(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    from: usize,
    to: usize,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "move_entry";
    let target = Target::resolve(tree, collection, OPERATION)?;
    let len = target.entries.len();
    for index in [from, to] {
        if index >= len {
            return Err(EditError::out_of_range(&target.node, index, len));
        }
    }
    let mut order: Vec<usize> = (0..len).filter(|&i| i != from).collect();
    order.insert(to, from);
    target.apply(tree, &order)
}

pub fn reorder_entries(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    order: &[usize],
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "reorder_entries";
    let target = Target::resolve(tree, collection, OPERATION)?;
    let len = target.entries.len();
    let mut seen = vec![false; len];
    let valid = order.len() == len
        && order
            .iter()
            .all(|&i| i < len && !std::mem::replace(&mut seen[i], true));
    if !valid {
        return Err(EditError::InvalidInput(itocore::InvalidInput::new(
            itocore::InputKind::Options,
            format!("the order must name each of the {len} entries once"),
        )));
    }
    target.apply(tree, order)
}

pub fn sort_members(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    order: SortOrder,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "sort_members";
    let target = Target::resolve(tree, collection, OPERATION)?;

    let keys = target.items(OPERATION, target.mapping)?;
    let key = |i: usize| -> &Value {
        let item: &SortItem = &keys[i];
        item.key.as_ref().unwrap_or(&item.value)
    };
    let sorted = stable_order(keys.len(), |a, b| {
        let ordering = compare_values(key(a), key(b));
        match order {
            SortOrder::Ascending => ordering,
            SortOrder::Descending => ordering.reverse(),
        }
    });
    target.apply(tree, &sorted)
}

pub fn sort_members_by(
    tree: &mut SyntaxTree,
    collection: &SyntaxNode,
    mut compare: impl FnMut(&SortItem, &SortItem) -> Ordering,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "sort_members_by";
    let target = Target::resolve(tree, collection, OPERATION)?;
    let items = target.items(OPERATION, false)?;
    let sorted = stable_order(items.len(), |a, b| compare(&items[a], &items[b]));
    target.apply(tree, &sorted)
}

pub fn sort_items(collection: &SyntaxNode) -> Result<Vec<SortItem>, EditError> {
    const OPERATION: &str = "sort_items";
    let (mapping, block) = family_of(collection)?;
    entry_items(
        &entries_of(collection, mapping, block),
        mapping,
        OPERATION,
        false,
    )
}

fn stable_order(len: usize, mut compare: impl FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    let mut buffer = order.clone();
    let mut width = 1;
    while width < len {
        for start in (0..len).step_by(2 * width) {
            let mid = (start + width).min(len);
            let end = (start + 2 * width).min(len);
            let (mut left, mut right) = (start, mid);
            for slot in &mut buffer[start..end] {
                let take_right = right < end
                    && (left >= mid || compare(order[left], order[right]) == Ordering::Greater);
                if take_right {
                    *slot = order[right];
                    right += 1;
                } else {
                    *slot = order[left];
                    left += 1;
                }
            }
        }
        std::mem::swap(&mut order, &mut buffer);
        width *= 2;
    }
    order
}

fn family_of(node: &SyntaxNode) -> Result<(bool, bool), EditError> {
    shape_of(node).ok_or_else(|| {
        EditError::wrong_kind(
            node,
            &[itocore::NodeKind::Mapping, itocore::NodeKind::Sequence],
        )
    })
}

fn entry_nodes(entry: &SyntaxNode) -> (Option<Node>, Option<Node>) {
    let entry = entry.clone();
    match entry.kind() {
        SyntaxKind::BLOCK_MAPPING_ENTRY => {
            BlockMappingEntry::cast(entry).map_or((None, None), |e| (e.key(), e.value()))
        }
        SyntaxKind::FLOW_MAPPING_ENTRY => {
            FlowMappingEntry::cast(entry).map_or((None, None), |e| (e.key(), e.value()))
        }
        SyntaxKind::BLOCK_SEQUENCE_ENTRY => (
            None,
            BlockSequenceEntry::cast(entry).and_then(|e| e.value()),
        ),
        _ => (None, FlowSequenceEntry::cast(entry).and_then(|e| e.value())),
    }
}

fn entry_items(
    entries: &[SyntaxNode],
    mapping: bool,
    operation: &'static str,
    keys_only: bool,
) -> Result<Vec<SortItem>, EditError> {
    let read = |what: &str, node: Option<Node>| match node {
        None => Ok(Value::Null),
        Some(node) => crate::value::decode::shape_of_node(&node).map_err(|e| {
            EditError::unrepresentable(
                operation,
                format!(
                    "the {what} {:?} cannot be read ({})",
                    excerpt(node.syntax()),
                    e.without_setting()
                ),
            )
        }),
    };
    entries
        .iter()
        .map(|entry| {
            let (key, value) = entry_nodes(entry);
            Ok(SortItem {
                key: match mapping {
                    true => Some(read("key", key)?),
                    false => None,
                },
                value: match keys_only {
                    true => Value::Null,
                    false => read(if mapping { "value" } else { "item" }, value)?,
                },
            })
        })
        .collect()
}

struct Target {
    node: SyntaxNode,
    mapping: bool,
    block: bool,
    operation: &'static str,
    src: String,

    nl: &'static str,
    entries: Vec<SyntaxNode>,
}

impl Target {
    fn resolve(
        tree: &SyntaxTree,
        node: &SyntaxNode,
        operation: &'static str,
    ) -> Result<Self, EditError> {
        let (mapping, block) = family_of(node)?;
        let node = handle::live(tree, node)?;
        let entries = entries_of(&node, mapping, block);
        let src = text_of(tree);
        let nl = line_ending(&src);
        Ok(Self {
            node,
            mapping,
            block,
            operation,
            src,
            nl,
            entries,
        })
    }

    fn items(&self, operation: &'static str, keys_only: bool) -> Result<Vec<SortItem>, EditError> {
        entry_items(&self.entries, self.mapping, operation, keys_only)
    }

    fn layout(&self, what: &str) -> EditError {
        EditError::layout(self.operation, what)
    }

    fn apply(&self, tree: &mut SyntaxTree, order: &[usize]) -> Result<SyntaxNode, EditError> {
        if order.iter().enumerate().all(|(j, &i)| i == j) {
            return Ok(self.node.clone());
        }
        if !self.block {
            let (patches, commented) = self.flow_patches(order)?;
            return self.commit(tree, order, patches, &commented);
        }

        let (patches, commented, trimmed) = self.block_patches(order, true)?;
        match self.commit(tree, order, patches, &commented) {
            Err(EditError::Internal(_)) if trimmed => {
                let (patches, commented, _) = self.block_patches(order, false)?;
                self.commit(tree, order, patches, &commented)
            }
            result => result,
        }
    }

    fn commit(
        &self,
        tree: &mut SyntaxTree,
        order: &[usize],
        patches: Vec<Patch>,
        commented: &[bool],
    ) -> Result<SyntaxNode, EditError> {
        let (mapping, block) = (self.mapping, self.block);
        replace_text(tree, patches, |old, new| {
            let live = Compare::reorder(old, new, &self.node, order)?.live;
            let entries = entries_of(&live, mapping, block);
            if entries.len() != self.entries.len() {
                return Err("the reordered collection has other entries".to_string());
            }

            for (j, entry) in entries.iter().enumerate() {
                if commented[j] {
                    same_comments(&self.entries[order[j]], entry, &POSITIONS)?;
                }
            }
            Ok(live)
        })
    }

    fn block_patches(
        &self,
        order: &[usize],
        trim: bool,
    ) -> Result<(Vec<Patch>, Vec<bool>, bool), EditError> {
        let src = &self.src;
        let units = self
            .entries
            .iter()
            .map(|entry| block_unit(src, entry, |what| self.layout(what)))
            .collect::<Result<Vec<_>, _>>()?;
        let len = units.len();

        let mut gaps: Vec<&str> = vec![""];
        for pair in units.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            if below.compact {
                return Err(self.layout("an entry does not start its line"));
            }
            match above.next {
                Some(next) if next <= below.lead.start => gaps.push(&src[next..below.lead.start]),
                _ => return Err(self.layout("two entries share a line")),
            }
        }
        let (first, last) = (&units[0], &units[len - 1]);

        let column = units
            .get(1)
            .map_or("", |unit| &src[unit.line..unit.content]);
        let indent = |unit: &BlockUnit| match unit.compact {
            true => column,
            false => &src[unit.line..unit.content],
        };
        let ends_with_line_break = last.next.is_some();

        let mut start = first.lead.start;
        let mut out = String::with_capacity(last.end - start + self.nl.len());
        let mut commented = Vec::with_capacity(len);
        let mut trimmed = false;
        for (j, &from) in order.iter().enumerate() {
            let unit = &units[from];
            let gap = gaps[j];
            out.push_str(gap);
            let lead = &src[unit.lead.clone()];
            if j == 0 && first.compact {
                if !lead.is_empty() {
                    let spaces = src[..first.content].len()
                        - src[..first.content].trim_end_matches(' ').len();
                    start = first.content - spaces;
                    out.push_str(self.nl);
                    out.push_str(lead);
                    out.push_str(indent(unit));
                }
            } else {
                out.push_str(lead);
                out.push_str(indent(unit));
            }
            let mut body = &src[unit.content..unit.end];
            if trim && j + 1 == len && !ends_with_line_break && ends_with_break(body) {
                let without = body.strip_suffix('\n').unwrap_or(body);
                body = without.strip_suffix('\r').unwrap_or(without);
                trimmed = true;
                out.push_str(body);
                commented.push(true);
                continue;
            }
            out.push_str(body);

            let own = unit.next.map_or("", |next| &src[unit.end..next]);
            if !ends_with_break(body) && (j + 1 < len || ends_with_line_break) {
                out.push_str(if own.is_empty() { self.nl } else { own });
            }
            let next_gap = gaps.get(j + 1).copied().unwrap_or("");
            commented.push(
                lead.contains('#')
                    || body.contains('#')
                    || gap.contains('#')
                    || next_gap.contains('#'),
            );
        }
        let end = last.next.unwrap_or(last.end);
        Ok((
            vec![Patch::replace_range(start..end, out)],
            commented,
            trimmed,
        ))
    }

    fn flow_patches(&self, order: &[usize]) -> Result<(Vec<Patch>, Vec<bool>), EditError> {
        let src = &self.src;
        let units = self
            .entries
            .iter()
            .map(|entry| flow_unit(entry, |what| self.layout(what)))
            .collect::<Result<Vec<_>, _>>()?;
        let text = |range: &Option<Range<usize>>| range.clone().map_or("", |r| &src[r]);
        let no_room = |from: usize, j: usize, what: &str, why: &str| {
            EditError::unrepresentable(
                self.operation,
                format!(
                    "the entry {:?} has a {what} comment, and where {:?} stands in the \
                 flow collection there is no place for one ({why})",
                    excerpt(&self.entries[from]),
                    excerpt(&self.entries[j]),
                ),
            )
        };
        let any_comment = src[usize::from(self.node.text_range().start())
            ..usize::from(self.node.text_range().end())]
            .contains('#');
        let mut patches = Vec::new();
        for (j, &from) in order.iter().enumerate() {
            if from == j {
                continue;
            }
            let (place, unit) = (&units[j], &units[from]);
            patches.push(Patch::replace_range(
                place.core.clone(),
                &src[unit.core.clone()],
            ));
            let lead = text(&unit.lead);
            match &place.lead {
                Some(range) => patches.push(Patch::replace_range(range.clone(), lead)),
                None if lead.is_empty() => {}
                None => {
                    return Err(no_room(
                        from,
                        j,
                        "leading",
                        "the entry there does not start its line",
                    ));
                }
            }
            let trail = text(&unit.trail);
            match &place.trail {
                Some(range) => patches.push(Patch::replace_range(range.clone(), trail)),
                None if !trail.contains('#') => {}
                None => {
                    return Err(no_room(
                        from,
                        j,
                        "trailing",
                        "more content follows the entry there on its line",
                    ));
                }
            }
        }
        Ok((patches, vec![any_comment; order.len()]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::SyntaxKind::*;

    fn nth(tree: &SyntaxTree, mapping: bool, nth: usize) -> SyntaxNode {
        tree.root()
            .descendants()
            .filter(|n| match n.kind() {
                BLOCK_MAPPING | FLOW_MAPPING => mapping,
                BLOCK_SEQUENCE | FLOW_SEQUENCE => !mapping,
                _ => false,
            })
            .nth(nth)
            .expect("collection exists")
    }

    fn run(
        which: &str,
        source: &str,
        op: impl FnOnce(&mut SyntaxTree, &SyntaxNode) -> Result<SyntaxNode, EditError>,
    ) -> Result<String, EditError> {
        let mut tree = crate::parse(source).expect("source parses");
        let index: usize = which[1..].parse().expect("an index");
        let node = nth(&tree, which.starts_with('m'), index);
        match op(&mut tree, &node) {
            Ok(live) => {
                assert!(
                    live.ancestors().any(|n| &n == tree.root()),
                    "returned node is live"
                );
                let reparsed = crate::parse(&tree.emit()).expect("result parses");
                assert_eq!(
                    crate::debug::cst_string(&tree),
                    crate::debug::cst_string(&reparsed),
                    "edited tree has the parser's shape"
                );
                Ok(tree.emit())
            }
            Err(e) => {
                assert_eq!(tree.emit(), source, "a refused edit leaves the tree alone");
                Err(e)
            }
        }
    }

    fn mv(which: &str, from: usize, to: usize, source: &str) -> Result<String, EditError> {
        run(which, source, |tree, node| move_entry(tree, node, from, to))
    }

    #[track_caller]
    fn there_and_back(which: &str, from: usize, to: usize, source: &str, expected: &str) {
        assert_eq!(
            mv(which, from, to, source).as_deref(),
            Ok(expected),
            "{from} -> {to} on {source:?}"
        );
        assert_eq!(
            mv(which, to, from, expected).as_deref(),
            Ok(source),
            "{to} -> {from} on {expected:?}"
        );
    }

    #[track_caller]
    fn one_way(which: &str, from: usize, to: usize, source: &str, expected: &str) {
        assert_eq!(
            mv(which, from, to, source).as_deref(),
            Ok(expected),
            "{from} -> {to} on {source:?}"
        );
    }

    #[track_caller]
    fn refused(which: &str, from: usize, to: usize, source: &str, reason: &str) {
        match mv(which, from, to, source) {
            Err(EditError::Internal(itocore::Internal { message: why, .. }))
            | Err(EditError::Unrepresentable(itocore::Unrepresentable { reason: why, .. })) => {
                assert!(why.contains(reason), "{why}")
            }
            other => panic!("{source:?}: expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn an_entry_moves_with_its_lines() {
        there_and_back("m0", 0, 2, "a: 1\nb: 2\nc: 3\n", "b: 2\nc: 3\na: 1\n");
        there_and_back("m0", 2, 0, "a: 1\nb: 2\nc: 3\n", "c: 3\na: 1\nb: 2\n");
        there_and_back("m0", 0, 1, "a: 1\nb: 2\nc: 3\n", "b: 2\na: 1\nc: 3\n");
        there_and_back("s0", 0, 2, "- a\n- b\n- c\n", "- b\n- c\n- a\n");

        there_and_back(
            "m0",
            0,
            1,
            "a:\n  x: 1\n  y:\n    - 1\n    - 2\nb: 2\n",
            "b: 2\na:\n  x: 1\n  y:\n    - 1\n    - 2\n",
        );

        there_and_back(
            "m1",
            0,
            1,
            "k:\n    a: 1\n    b: 2\nz: 0\n",
            "k:\n    b: 2\n    a: 1\nz: 0\n",
        );
        there_and_back("s0", 1, 0, "k:\n- a\n- b\nz: 0\n", "k:\n- b\n- a\nz: 0\n");

        there_and_back(
            "m0",
            0,
            1,
            "? a\n: 1\n&x b: !!str 2\n",
            "&x b: !!str 2\n? a\n: 1\n",
        );
        there_and_back(
            "m0",
            0,
            1,
            "a: one\n  two\nb: \"x\n  y\"\n",
            "b: \"x\n  y\"\na: one\n  two\n",
        );
    }

    #[test]
    fn same_place_and_wrong_input() {
        let source = "a: 1\nb: 2\n";
        assert_eq!(mv("m0", 1, 1, source).as_deref(), Ok(source));
        assert_eq!(mv("m0", 0, 0, "a: 1").as_deref(), Ok("a: 1"));
        assert_eq!(
            mv("m0", 2, 0, source),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                2,
                2
            )))
        );
        assert_eq!(
            mv("m0", 0, 2, source),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                2,
                2
            )))
        );

        assert!(matches!(
            mv("m0", 0, 0, "{}\n"),
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange {
                len: 0,
                ..
            }))
        ));

        let mut tree = crate::parse(source).unwrap();
        let scalar = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SCALAR)
            .unwrap();
        assert!(matches!(
            move_entry(&mut tree, &scalar, 0, 1),
            Err(EditError::WrongKind(itocore::WrongKind {
                found: itocore::NodeKind::Scalar,
                ..
            }))
        ));

        let map = nth(&tree, true, 0);
        let live = move_entry(&mut tree, &map, 0, 1).unwrap();
        assert_ne!(live, map);
        move_entry(&mut tree, &map, 0, 1).unwrap();
        assert_eq!(tree.emit(), source);
    }

    #[test]
    fn comments_travel_with_the_entry() {
        there_and_back(
            "m0",
            1,
            0,
            "a: 1 # one\n# about b\n# more\nb: # key\n  # inner\n  x: 1 # x\nc: 3\n",
            "# about b\n# more\nb: # key\n  # inner\n  x: 1 # x\na: 1 # one\nc: 3\n",
        );
        there_and_back(
            "s0",
            0,
            1,
            "# first\n- a # one\n# second\n- b # two\n",
            "# second\n- b # two\n# first\n- a # one\n",
        );

        there_and_back(
            "m0",
            0,
            1,
            "# about a\na: 1\nb: 2\n",
            "b: 2\n# about a\na: 1\n",
        );

        there_and_back(
            "m0",
            1,
            0,
            "a:\n  x: 1\n  # indented\nb: 2\n",
            "  # indented\nb: 2\na:\n  x: 1\n",
        );
    }

    #[test]
    fn blank_lines_and_detached_comments_stay() {
        there_and_back("m0", 2, 0, "a: 1\n\nb: 2\nc: 3\n", "c: 3\n\na: 1\nb: 2\n");
        there_and_back("m0", 0, 2, "a: 1\n\nb: 2\nc: 3\n", "b: 2\n\nc: 3\na: 1\n");
        there_and_back(
            "m0",
            1,
            2,
            "a: 1\n\n\nb: 2\n\nc: 3\n",
            "a: 1\n\n\nc: 3\n\nb: 2\n",
        );

        there_and_back(
            "m0",
            1,
            2,
            "a: 1\n# detached\n\nb: 2\nc: 3\n",
            "a: 1\n# detached\n\nc: 3\nb: 2\n",
        );
        there_and_back(
            "m0",
            0,
            2,
            "a: 1\n\n# detached\n\n# about b\nb: 2\nc: 3\n",
            "# about b\nb: 2\n\n# detached\n\nc: 3\na: 1\n",
        );

        there_and_back(
            "m0",
            0,
            1,
            "# header\n\na: 1\nb: 2\n\n# footer\n",
            "# header\n\nb: 2\na: 1\n\n# footer\n",
        );
        there_and_back(
            "m1",
            0,
            1,
            "k:\n\n  a: 1\n  b: 2\n\nz: 0\n",
            "k:\n\n  b: 2\n  a: 1\n\nz: 0\n",
        );
    }

    #[test]
    fn compact_collections() {
        there_and_back(
            "m0",
            0,
            1,
            "- a: 1\n  b: 2\n  c: 3\n- x\n",
            "- b: 2\n  a: 1\n  c: 3\n- x\n",
        );
        there_and_back(
            "m0",
            2,
            0,
            "- a: 1\n  b: 2\n  c: 3\n",
            "- c: 3\n  a: 1\n  b: 2\n",
        );
        there_and_back("s1", 0, 1, "- - a\n  - b\n", "- - b\n  - a\n");
        there_and_back(
            "m0",
            0,
            1,
            "-   a:\n      x: 1\n    b: 2\n",
            "-   b: 2\n    a:\n      x: 1\n",
        );

        there_and_back(
            "m0",
            0,
            1,
            "- a: 1 # one\n\n  b: 2 # two\n",
            "- b: 2 # two\n\n  a: 1 # one\n",
        );

        one_way(
            "m0",
            1,
            0,
            "- a: 1\n  # about b\n  b: 2\n",
            "-\n  # about b\n  b: 2\n  a: 1\n",
        );
        one_way(
            "m0",
            0,
            1,
            "-\n  # about b\n  b: 2\n  a: 1\n",
            "-\n  a: 1\n  # about b\n  b: 2\n",
        );
        one_way(
            "s1",
            1,
            0,
            "k:\n  - - a\n    # c\n    - b\n",
            "k:\n  -\n    # c\n    - b\n    - a\n",
        );
    }

    #[test]
    fn no_final_line_break() {
        there_and_back("m0", 0, 1, "a: 1\nb: 2", "b: 2\na: 1");
        there_and_back("m0", 2, 0, "a: 1\nb: 2\nc: 3 # c", "c: 3 # c\na: 1\nb: 2");
        there_and_back("s0", 0, 1, "- a\n- b", "- b\n- a");
        there_and_back("m0", 0, 1, "- a: 1\n  b: 2", "- b: 2\n  a: 1");

        there_and_back("m1", 0, 1, "k:\n  a: 1\n  b: 2", "k:\n  b: 2\n  a: 1");
    }

    #[test]
    fn block_scalars() {
        there_and_back("m0", 0, 1, "a: |\n  text\nb: 2\n", "b: 2\na: |\n  text\n");

        there_and_back(
            "m0",
            0,
            1,
            "a: |+\n  text\n\n\nb: 2\n",
            "b: 2\na: |+\n  text\n\n\n",
        );
        there_and_back(
            "m0",
            0,
            2,
            "a: |+\n  x\n\nb: >-\n  y\nc: 3\n",
            "b: >-\n  y\nc: 3\na: |+\n  x\n\n",
        );

        there_and_back(
            "m0",
            0,
            1,
            "a: |\n  text\n\nb: 2\n",
            "b: 2\na: |\n  text\n\n",
        );

        there_and_back(
            "s0",
            1,
            0,
            "- x\n- | # c\n  text\n",
            "- | # c\n  text\n- x\n",
        );

        there_and_back("m0", 1, 0, "a: 1\nb: |-\n  x", "b: |-\n  x\na: 1");
        there_and_back("m0", 0, 1, "a: |\n  x\nb: 2", "b: 2\na: |\n  x");

        one_way("m0", 0, 1, "a: |+\n  x\n\nb: 2", "b: 2\na: |+\n  x\n\n");

        refused("m0", 2, 0, "a: 1\n\nb: 2\nc: |+\n  x\n", "the scalar");
    }

    #[test]
    fn line_breaks_are_kept() {
        there_and_back(
            "m0",
            0,
            1,
            "a: 1\r\n# c\r\nb: 2\r\n",
            "# c\r\nb: 2\r\na: 1\r\n",
        );
        there_and_back("m0", 0, 1, "a: 1\r\nb: 2", "b: 2\r\na: 1");
        there_and_back("m0", 0, 1, "a: 1\rb: 2\r", "b: 2\ra: 1\r");
        there_and_back(
            "s0",
            0,
            2,
            "[\r\n  a, # one\r\n  b,\r\n  c\r\n]\r\n",
            "[\r\n  b,\r\n  c,\r\n  a # one\r\n]\r\n",
        );
    }

    #[test]
    fn flow_collections_on_one_line() {
        there_and_back("s0", 0, 2, "[a, b, c]\n", "[b, c, a]\n");
        there_and_back("s0", 2, 0, "[a,b,c]\n", "[c,a,b]\n");
        there_and_back("m0", 0, 1, "{a: 1, b: 2}\n", "{b: 2, a: 1}\n");
        there_and_back(
            "m0",
            0,
            1,
            "{ a: 1 , b: [x, y], }\n",
            "{ b: [x, y] , a: 1, }\n",
        );
        there_and_back("s0", 0, 1, "k: [a: 1, {b: 2}]\n", "k: [{b: 2}, a: 1]\n");

        there_and_back("m0", 0, 2, "{a, b: , c: 3}\n", "{b:, c: 3 , a}\n");
        there_and_back("s0", 0, 1, "[&x a, *x]\n", "[*x, &x a]\n");
    }

    #[test]
    fn flow_collections_on_several_lines() {
        there_and_back(
            "s0",
            0,
            2,
            "[\n  # about a\n  a, # one\n  b,\n  c, # three\n]\n",
            "[\n  b,\n  c, # three\n  # about a\n  a, # one\n]\n",
        );

        there_and_back(
            "m0",
            2,
            0,
            "{\n  a: 1,\n  b: 2, # two\n  c: 3 # three\n}\n",
            "{\n  c: 3, # three\n  a: 1,\n  b: 2 # two\n}\n",
        );

        there_and_back(
            "m0",
            0,
            2,
            "{ a: 1\n, b: 2\n, c: 3 }\n",
            "{ b: 2\n, c: 3\n, a: 1 }\n",
        );

        there_and_back(
            "s0",
            0,
            1,
            "[\n  {a: 1,\n   b: 2},\n  c,\n]\n",
            "[\n  c,\n  {a: 1,\n   b: 2},\n]\n",
        );

        there_and_back(
            "s0",
            0,
            1,
            "[\n  a,\n\n  # detached\n\n  b,\n]\n",
            "[\n  b,\n\n  # detached\n\n  a,\n]\n",
        );

        refused("s0", 0, 1, "[\n  a, # one\n  b, c\n]\n", "no place for one");
        refused(
            "s0",
            1,
            0,
            "[ a,\n  # about b\n  b,\n]\n",
            "no place for one",
        );

        there_and_back("s0", 0, 1, "[\n  a,\n  b, c\n]\n", "[\n  b,\n  a, c\n]\n");
    }

    #[test]
    fn references_are_not_checked() {
        there_and_back("m0", 0, 1, "a: &x 1\nb: *x\n", "b: *x\na: &x 1\n");
        there_and_back("s0", 1, 0, "- &x\n  k: 1\n- *x\n", "- *x\n- &x\n  k: 1\n");

        there_and_back("m0", 0, 1, "a: *nope\nb: 1\n", "b: 1\na: *nope\n");
        there_and_back("m0", 0, 1, "*k : 1\nb: 2\n", "b: 2\n*k : 1\n");
    }

    fn sorted(which: &str, order: SortOrder, source: &str) -> Result<String, EditError> {
        run(which, source, |tree, node| sort_members(tree, node, order))
    }

    #[test]
    fn sort_by_key_and_by_item() {
        use SortOrder::*;
        assert_eq!(
            sorted(
                "m0",
                Ascending,
                "c: 3\n# about a\na: 1 # one\n\nb:\n  - x\n"
            )
            .as_deref(),
            Ok("# about a\na: 1 # one\nb:\n  - x\n\nc: 3\n")
        );
        assert_eq!(
            sorted("m0", Descending, "a: 1\nc: 3\nb: 2\n").as_deref(),
            Ok("c: 3\nb: 2\na: 1\n")
        );
        assert_eq!(
            sorted("s0", Ascending, "- b\n- 10\n- a\n- 9\n- ~\n- true\n- 1.5\n").as_deref(),
            Ok("- ~\n- true\n- 1.5\n- 9\n- 10\n- a\n- b\n")
        );
        assert_eq!(
            sorted("s0", Ascending, "[c, a, b]\n").as_deref(),
            Ok("[a, b, c]\n")
        );
        assert_eq!(
            sorted("m0", Descending, "{a: 1, c: 3, b: 2}\n").as_deref(),
            Ok("{c: 3, b: 2, a: 1}\n")
        );

        let source = "a: 1\nb: 2\n";
        let mut tree = crate::parse(source).unwrap();
        let map = nth(&tree, true, 0);
        assert_eq!(sort_members(&mut tree, &map, Ascending).unwrap(), map);

        assert_eq!(
            sorted("m0", Ascending, "b:\n  z: 1\n  y: 2\na: 0\n").as_deref(),
            Ok("a: 0\nb:\n  z: 1\n  y: 2\n")
        );
    }

    #[test]
    fn sort_is_stable() {
        assert_eq!(
            sorted(
                "m0",
                SortOrder::Ascending,
                "b: 1\na: first\nb: 2\na: second\n"
            )
            .as_deref(),
            Ok("a: first\na: second\nb: 1\nb: 2\n")
        );
        assert_eq!(
            sorted(
                "m0",
                SortOrder::Descending,
                "b: 1\na: first\nb: 2\na: second\n"
            )
            .as_deref(),
            Ok("b: 1\nb: 2\na: first\na: second\n")
        );

        assert_eq!(
            sorted("m0", SortOrder::Ascending, "'1': s\n0x1: hex\n1: dec\n").as_deref(),
            Ok("0x1: hex\n1: dec\n'1': s\n")
        );
    }

    #[test]
    fn the_order_of_values() {
        let alias = |name: &str| Value::Alias(name.into());
        let anchored = |value: Value| Value::Anchored("x".into(), Box::new(value));
        let tagged = |tag: &str, value: Value| Value::Tagged(tag.into(), Box::new(value));

        let ascending = [
            Value::Null,
            Value::Bool(false),
            Value::Bool(true),
            Value::Float(f64::NEG_INFINITY),
            Value::Integer(i64::MIN),
            Value::Integer(-1),
            Value::Float(-0.5),
            Value::Integer(0),
            Value::Float(-0.0),
            Value::Float(0.0),
            Value::Integer(1),
            Value::Float(1.0),
            Value::Float(1.5),
            Value::Integer(9_007_199_254_740_992),
            Value::Float(9_007_199_254_740_992.0),
            Value::Integer(9_007_199_254_740_993),
            Value::Float(f64::INFINITY),
            Value::Float(f64::NAN),
            Value::String(String::new()),
            Value::String("10".into()),
            Value::String("9".into()),
            Value::String("B".into()),
            Value::String("a".into()),
            tagged("!t", Value::String("a".into())),
            tagged("!u", Value::String("a".into())),
            Value::String("ab".into()),
            Value::String("é".into()),
            Value::String("\u{1F600}".into()),
            Value::Array(vec![]),
            Value::Array(vec![Value::Integer(1)]),
            Value::Array(vec![Value::Integer(1), Value::Null]),
            Value::Array(vec![Value::Integer(2)]),
            Value::Object(vec![]),
            Value::Object(vec![("a".into(), Value::Integer(1))]),
            Value::Object(vec![("a".into(), Value::Integer(2))]),
            Value::Object(vec![("b".into(), Value::Integer(0))]),
            alias("a"),
            alias("b"),
        ];
        for (i, a) in ascending.iter().enumerate() {
            for (j, b) in ascending.iter().enumerate() {
                assert_eq!(compare_values(a, b), i.cmp(&j), "{a:?} against {b:?}");
            }
        }

        assert_eq!(
            compare_values(&anchored(Value::Integer(1)), &Value::Integer(1)),
            Ordering::Equal
        );
        assert_eq!(
            compare_values(&anchored(Value::Integer(2)), &Value::Integer(1)),
            Ordering::Greater
        );
    }

    #[test]
    fn sort_keys_of_every_kind() {
        assert_eq!(
            sorted(
                "m0",
                SortOrder::Ascending,
                "*al : 1\n? [b]\n: 2\nz: 3\n? {k: v}\n: 4\n10: 5\n9: 6\n~: 7\n&anc a: 8\n"
            )
            .as_deref(),
            Ok("~: 7\n9: 6\n10: 5\n&anc a: 8\nz: 3\n? [b]\n: 2\n? {k: v}\n: 4\n*al : 1\n")
        );
    }

    #[test]
    fn sort_with_a_comparator() {
        let by_value = |source: &str| {
            run("m0", source, |tree, node| {
                sort_members_by(tree, node, |a, b| compare_values(&b.value, &a.value))
            })
        };
        assert_eq!(
            by_value("a: 1\nb: 3\nc: 2\n").as_deref(),
            Ok("b: 3\nc: 2\na: 1\n")
        );

        let mut flip = false;
        let chaos = run("s0", "- 1\n- 2\n- 3\n- 4\n- 5\n", |tree, node| {
            sort_members_by(tree, node, |_, _| {
                flip = !flip;
                if flip {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            })
        })
        .unwrap();
        let mut lines: Vec<&str> = chaos.lines().collect();
        lines.sort();
        assert_eq!(lines, ["- 1", "- 2", "- 3", "- 4", "- 5"]);

        let tree = crate::parse("a: 1\n? [k]\n: {x: *y}\nc:\n").unwrap();
        assert_eq!(
            sort_items(&nth(&tree, true, 0)).unwrap(),
            vec![
                SortItem {
                    key: Some("a".into()),
                    value: Value::Integer(1)
                },
                SortItem {
                    key: Some(Value::Array(vec!["k".into()])),
                    value: Value::Object(vec![("x".into(), Value::Alias("y".into()))])
                },
                SortItem {
                    key: Some("c".into()),
                    value: Value::Null
                },
            ]
        );
        let tree = crate::parse("- 1\n-\n").unwrap();
        assert_eq!(
            sort_items(&nth(&tree, false, 0)).unwrap(),
            vec![
                SortItem {
                    key: None,
                    value: Value::Integer(1)
                },
                SortItem {
                    key: None,
                    value: Value::Null
                },
            ]
        );
    }

    #[test]
    fn reorder_takes_a_permutation() {
        let reorder = |order: &[usize]| {
            run("m0", "a: 1\n\nb: 2\nc: 3\n", |tree, node| {
                reorder_entries(tree, node, order)
            })
        };
        assert_eq!(reorder(&[2, 0, 1]).as_deref(), Ok("c: 3\n\na: 1\nb: 2\n"));
        assert_eq!(reorder(&[0, 1, 2]).as_deref(), Ok("a: 1\n\nb: 2\nc: 3\n"));
        for order in [&[0, 1][..], &[0, 1, 1], &[0, 1, 3], &[0, 1, 2, 2]] {
            assert!(
                matches!(reorder(order), Err(EditError::InvalidInput(_))),
                "{order:?}"
            );
        }
    }

    #[test]
    fn a_key_that_cannot_be_read_is_an_error() {
        let err = sorted(
            "m0",
            SortOrder::Ascending,
            "b: 1\n99999999999999999999999999: 2\n",
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("the key \"99999999999999999999999999\" cannot be read"),
            "{err}"
        );

        assert_eq!(
            sorted(
                "m0",
                SortOrder::Ascending,
                "b: 99999999999999999999999999\na: 2\n"
            )
            .as_deref(),
            Ok("a: 2\nb: 99999999999999999999999999\n")
        );
    }

    #[test]
    fn sort_of_a_large_mapping() {
        let count = 32_000;
        let mut source = String::new();
        for i in 0..count {
            let key = (i * 7919) % count;
            if i % 1000 == 0 {
                source.push_str(&format!("# about key{key:05}\n"));
            }
            source.push_str(&format!("key{key:05}: {i}\n"));
        }
        let mut tree = crate::parse(&source).unwrap();
        let map = nth(&tree, true, 0);
        let started = std::time::Instant::now();
        sort_members(&mut tree, &map, SortOrder::Ascending).unwrap();
        let elapsed = started.elapsed();
        let text = tree.emit();
        assert!(text.starts_with("# about key00000\nkey00000: 0\nkey00001: "));
        assert_eq!(text.len(), source.len());
        let keys: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| &l[..8])
            .collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]));

        eprintln!("sort_members on {count} entries: {elapsed:?}");
        assert!(elapsed < std::time::Duration::from_secs(20), "{elapsed:?}");
    }
}
