use std::ops::Range;

use itocore::trivia::{attached_run_len, is_blank, tidy_after_removal};
use itocore::{BlankPolicy, RemoveOptions};

use crate::SyntaxTree;
use crate::ast::{GapSlot, gap_of};
use crate::edit::reparse::{Change, Compare, Patch, line_ending, replace_text, text_of};
use crate::edit::units::{entries_of, eof_break_start, introducer, shape_of};
use crate::edit::written::{Written, indent_rest};
use crate::edit::{EditError, handle};
use crate::layout::Widths;
use crate::shared::break_len;
use crate::style::Style;
pub(crate) use crate::syntax::tree_utils::{first_content, last_content, line_start};
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::value::Value;

pub(crate) struct Fragment {
    pub(crate) lines: Vec<String>,

    pub(crate) entry: SyntaxNode,
}

impl Fragment {
    pub(crate) fn map_entry(key: &Value, value: &Value, style: &Style) -> Result<Self, EditError> {
        Self::new(
            Value::Object(vec![(key.clone(), value.clone())]),
            SyntaxKind::BLOCK_MAPPING_ENTRY,
            style,
        )
    }

    pub(crate) fn seq_item(value: &Value, style: &Style) -> Result<Self, EditError> {
        Self::new(
            Value::Array(vec![value.clone()]),
            SyntaxKind::BLOCK_SEQUENCE_ENTRY,
            style,
        )
    }

    fn new(wrapper: Value, entry_kind: SyntaxKind, style: &Style) -> Result<Self, EditError> {
        let written = Written::new(&wrapper, style)?;
        let entry = written
            .tree
            .root()
            .descendants()
            .find(|n| n.kind() == entry_kind)
            .ok_or_else(|| EditError::internal("the value cannot be written faithfully"))?;
        let lines = written.lines().into_iter().map(str::to_string).collect();
        Ok(Self { lines, entry })
    }

    fn render(&self, indent: &str, nl: &str) -> String {
        indent_rest(self.lines.iter().map(String::as_str), indent, nl)
    }
}

pub(crate) struct Target {
    pub(crate) node: SyntaxNode,

    mapping: bool,

    block: bool,
    operation: &'static str,
    src: String,

    pub(crate) nl: &'static str,
    entries: Vec<SyntaxNode>,
}

impl Target {
    pub(crate) fn resolve(
        tree: &SyntaxTree,
        node: &SyntaxNode,
        mapping: bool,
        operation: &'static str,
    ) -> Result<Self, EditError> {
        let block = match shape_of(node) {
            Some((is_mapping, block)) if is_mapping == mapping => block,
            _ => {
                return Err(EditError::wrong_kind(
                    node,
                    if mapping {
                        &[itocore::NodeKind::Mapping]
                    } else {
                        &[itocore::NodeKind::Sequence]
                    },
                ));
            }
        };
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

    pub(crate) fn with_layout(mut self, layout: Widths) -> Self {
        self.nl = layout.nl(self.nl);
        self
    }

    pub(crate) fn is_block(&self) -> bool {
        self.block
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn style(&self, key: Option<&Value>, value: &Value, layout: Widths) -> Style {
        Style::for_edit(&self.src, &self.node, layout).with_sibling_quotes(&self.node, key, value)
    }

    pub(crate) fn flow_insert(
        &self,
        kind: crate::edit::flow::FlowKind,
        index: usize,
        core: &str,
        style: &Style,
    ) -> Result<Vec<Patch>, EditError> {
        use crate::edit::flow::{Flow, Refusal};
        let flow = Flow {
            node: &self.node,
            kind,
            src: &self.src,
            nl: self.nl,
            style,
        };
        flow.insert(index, core, &[], None, &|why| match why {
            Refusal::NoLine => EditError::unrepresentable(
                self.operation,
                "the flow collection has no line of its own for a comment",
            ),
            Refusal::Layout(what) => EditError::layout(self.operation, what),
        })
    }

    pub(crate) fn insert_index(&self, index: Option<usize>) -> Result<usize, EditError> {
        match index {
            None => Ok(self.len()),
            Some(index) if index <= self.len() => Ok(index),
            Some(index) => Err(self.out_of_range(index)),
        }
    }

    pub(crate) fn remove_index(&self, index: usize) -> Result<usize, EditError> {
        if index < self.len() {
            Ok(index)
        } else {
            Err(self.out_of_range(index))
        }
    }

    fn out_of_range(&self, index: usize) -> EditError {
        EditError::out_of_range(&self.node, index, self.len())
    }

    pub(crate) fn commit_insert(
        &self,
        tree: &mut SyntaxTree,
        index: usize,
        patches: Vec<Patch>,
        fragment: &Fragment,
    ) -> Result<SyntaxNode, EditError> {
        replace_text(tree, patches, |old, new| {
            let edited = Compare::edit(old, new, &self.node, Change::Insert(index), &[])?;
            let inserted = edited.inserted.ok_or("the new entry is missing")?;
            Compare::default()
                .nodes(&fragment.entry, &inserted)
                .map_err(|e| format!("the new entry does not read back as written: {e}"))?;
            Ok(edited.live)
        })
    }

    pub(crate) fn commit_remove(
        &self,
        tree: &mut SyntaxTree,
        index: usize,
        patches: Vec<Patch>,
    ) -> Result<SyntaxNode, EditError> {
        let dropped: Vec<Range<usize>> = patches.iter().map(|p| p.range()).collect();
        replace_text(tree, patches, |old, new| {
            Compare::edit(old, new, &self.node, Change::Remove(index), &dropped).map(|e| e.live)
        })
    }

    pub(crate) fn block_insert(
        &self,
        index: usize,
        fragment: &Fragment,
    ) -> Result<Vec<Patch>, EditError> {
        let first = self.line_of(0)?;

        let col = match self.entries.get(1) {
            Some(_) => self.line_of(1)?.col(),
            None => first.col(),
        };
        let indent = " ".repeat(col);
        let body = fragment.render(&indent, self.nl);
        let nl = self.nl;

        if index == 0 && first.compact() {
            return Ok(vec![Patch::insert(
                first.content,
                format!("{body}{nl}{indent}"),
            )]);
        }
        if index < self.len() {
            let line = self.line_of(index)?;
            if line.compact() {
                return Err(self.layout("an entry does not start its line"));
            }
            return Ok(vec![Patch::insert(
                line.start,
                format!("{indent}{body}{nl}"),
            )]);
        }
        Ok(vec![match self.end_of(self.len() - 1)? {
            Some(next_line) => Patch::insert(next_line, format!("{indent}{body}{nl}")),

            None => Patch::insert(self.src.len(), format!("{nl}{indent}{body}")),
        }])
    }

    pub(crate) fn block_remove(
        &self,
        index: usize,
        opts: &RemoveOptions,
    ) -> Result<Vec<Patch>, EditError> {
        if self.len() == 1 {
            return self.block_collapse();
        }
        let line = self.line_of(index)?;
        let end = self.end_of(index)?;
        if !line.compact()
            && let Some(patches) = self.tidy_remove(index, opts)
        {
            return Ok(patches);
        }

        if line.compact() {
            let mut end = end.ok_or_else(|| self.layout("a compact entry ends the file"))?;
            loop {
                let rest = &self.src[end..];
                let after_spaces = rest.trim_start_matches(' ');
                end += rest.len() - after_spaces.len();
                match break_len(after_spaces) {
                    Some(len) => end += len,
                    None => break,
                }
            }
            return Ok(vec![Patch::replace_range(line.content..end, "")]);
        }

        let range = match end {
            Some(end) => line.start..end,
            None => eof_break_start(&self.node, line.start).unwrap_or(line.start)..self.src.len(),
        };
        Ok(vec![Patch::replace_range(range, "")])
    }

    fn tidy_remove(&self, index: usize, opts: &RemoveOptions) -> Option<Vec<Patch>> {
        let entry = &self.entries[index];
        let before = gap_of(&self.src, entry, None, GapSlot::Before).ok()?;
        let after = gap_of(&self.src, entry, None, GapSlot::After).ok()?;
        if before.same_line || after.same_line || before.end > after.start {
            return None;
        }
        let texts = |g: &crate::ast::Gap| -> Vec<String> {
            g.lines.iter().map(|l| l.text.clone()).collect()
        };
        let (b_lines, a_lines) = (texts(&before), texts(&after));
        let attached = attached_run_len(&b_lines);
        let (at_start, at_end) = (index == 0, index + 1 == self.len());
        let out = tidy_after_removal(&b_lines, attached, &a_lines, at_start, at_end, opts);

        let kept_before = b_lines.len()
            - if opts.comment {
                attached.min(b_lines.len())
            } else {
                0
            };
        let b_run = b_lines[..kept_before]
            .iter()
            .rev()
            .take_while(|l| is_blank(l))
            .count();
        let a_run = a_lines.iter().take_while(|l| is_blank(l)).count();
        let head = kept_before - b_run;
        let tail = a_lines.len() - a_run;
        let keep_b = if opts.blank_before == BlankPolicy::Keep {
            b_run
        } else {
            0
        };
        let keep_a = if opts.blank_after == BlankPolicy::Keep {
            a_run
        } else {
            0
        };
        let mut governed = out.len().checked_sub(head + keep_b + keep_a + tail)?;

        let mut deleted: Vec<Range<usize>> = Vec::new();

        if opts.comment {
            for l in &before.lines[kept_before..] {
                deleted.push(l.range.clone());
            }
        }
        let mut run = |lines: &[crate::ast::GapLine], policy: BlankPolicy| {
            if policy == BlankPolicy::Keep {
                return;
            }
            for l in lines {
                if policy == BlankPolicy::Collapse && governed > 0 {
                    governed -= 1;
                } else {
                    deleted.push(l.range.clone());
                }
            }
        };
        run(&before.lines[head..kept_before], opts.blank_before);
        run(&after.lines[..a_run], opts.blank_after);
        deleted.push(before.end..after.start);

        deleted.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in deleted {
            match merged.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => merged.push(r),
            }
        }

        if let Some(last) = merged.last_mut()
            && last.end == self.src.len()
            && !ends_with_break(&self.src)
            && last.start > 0
            && eof_break_start(&self.node, last.start).is_some()
        {
            let head = &self.src[..last.start];
            let back = if head.ends_with("\r\n") {
                2
            } else if head.ends_with(['\n', '\r']) {
                1
            } else {
                0
            };
            last.start -= back;
        }
        Some(
            merged
                .into_iter()
                .map(|r| Patch::replace_range(r, ""))
                .collect(),
        )
    }

    fn block_collapse(&self) -> Result<Vec<Patch>, EditError> {
        let line = self.line_of(0)?;
        let entry = &self.entries[0];
        let first = first_content(entry).ok_or_else(|| self.layout("an entry has no content"))?;

        let last = self.last_line_of(0)?;
        let end = last.end;

        let empty = if self.mapping { "{}" } else { "[]" };
        let tail = if last.next == Some(end) { self.nl } else { "" };

        if !line.compact()
            && let Some(prev) = introducer(&first, usize::MAX)
        {
            let start = usize::from(prev.text_range().end());
            return Ok(vec![Patch::replace_range(
                start..end,
                format!(" {empty}{tail}"),
            )]);
        }
        Ok(vec![Patch::replace_range(
            line.content..end,
            format!("{empty}{tail}"),
        )])
    }

    fn line_of(&self, index: usize) -> Result<EntryLine<'_>, EditError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| self.layout("the collection has no entries"))?;
        let first = first_content(entry).ok_or_else(|| self.layout("an entry has no content"))?;
        let content = usize::from(first.text_range().start());
        let start = line_start(&self.src, content);
        Ok(EntryLine {
            start,
            content,
            prefix: &self.src[start..content],
        })
    }

    fn end_of(&self, index: usize) -> Result<Option<usize>, EditError> {
        self.last_line_of(index).map(|line| line.next)
    }

    fn last_line_of(&self, index: usize) -> Result<LastLine, EditError> {
        let last = last_content(&self.entries[index])
            .ok_or_else(|| self.layout("an entry has no content"))?;
        let end = usize::from(last.text_range().end());

        if ends_with_break(&self.src[..end]) {
            return Ok(LastLine {
                end,
                next: Some(end),
            });
        }
        let rest = &self.src[end..];
        let line = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
        let tail = line.trim_start_matches([' ', '\t']);
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(self.layout("an entry shares its last line with other content"));
        }
        let end = end + line.len();
        Ok(LastLine {
            end,
            next: break_len(&self.src[end..]).map(|len| end + len),
        })
    }

    fn layout(&self, what: &str) -> EditError {
        EditError::layout(self.operation, what)
    }
}

struct LastLine {
    end: usize,

    next: Option<usize>,
}

struct EntryLine<'a> {
    start: usize,

    content: usize,

    prefix: &'a str,
}

impl EntryLine<'_> {
    fn compact(&self) -> bool {
        !self.prefix.bytes().all(|b| b == b' ')
    }

    fn col(&self) -> usize {
        self.prefix.chars().count()
    }
}

pub(crate) fn range_of(node: &SyntaxNode) -> Range<usize> {
    let range = node.text_range();
    usize::from(range.start())..usize::from(range.end())
}

pub(crate) fn ends_with_break(text: &str) -> bool {
    text.ends_with(['\n', '\r'])
}

#[cfg(test)]
mod tests {
    use crate::edit::EditError;
    use crate::edit::node::{insert_element, insert_member, remove_element, remove_member};
    use crate::syntax::SyntaxKind::*;
    use crate::{LayoutOptions, SyntaxNode, SyntaxTree, Value};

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

    fn edit(op: &str, which: usize, index: usize, source: &str) -> Result<String, EditError> {
        let mut tree = crate::parse(source).expect("source parses");
        let node = nth(&tree, op.ends_with("map"), which);
        let live = match op {
            "insert_map" => insert_member(
                &mut tree,
                &node,
                index,
                "new",
                &Value::Integer(7),
                &LayoutOptions::default(),
            ),
            "insert_seq" => insert_element(
                &mut tree,
                &node,
                index,
                &Value::Integer(7),
                &LayoutOptions::default(),
            ),
            "remove_map" => remove_member(&mut tree, &node, index),
            "remove_seq" => remove_element(&mut tree, &node, index),
            other => panic!("unknown op {other}"),
        };
        match live {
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

    #[track_caller]
    fn check(op: &str, which: usize, index: usize, source: &str, expected: &str) {
        assert_eq!(
            edit(op, which, index, source).as_deref(),
            Ok(expected),
            "{op}[{index}] on {source:?}"
        );
    }

    #[test]
    fn insert_into_a_compact_collection() {
        check(
            "insert_map",
            0,
            0,
            "- a: 1\n  b: 2\n",
            "- new: 7\n  a: 1\n  b: 2\n",
        );
        check("insert_map", 0, 0, "- a: 1 # c\n", "- new: 7\n  a: 1 # c\n");
        check(
            "insert_map",
            0,
            1,
            "- a: 1\n  b: 2\n",
            "- a: 1\n  new: 7\n  b: 2\n",
        );
        check(
            "insert_map",
            0,
            2,
            "- a: 1\n  b: 2\n- x\n",
            "- a: 1\n  b: 2\n  new: 7\n- x\n",
        );
        check("insert_map", 0, 1, "- a: 1", "- a: 1\n  new: 7");
        check(
            "insert_seq",
            1,
            0,
            "- - a\n  - b\n",
            "- - 7\n  - a\n  - b\n",
        );
        check(
            "insert_map",
            0,
            0,
            "- - a: 1\n    b: 2\n",
            "- - new: 7\n    a: 1\n    b: 2\n",
        );
    }

    #[test]
    fn insert_keeps_the_collection_column() {
        check(
            "insert_map",
            0,
            0,
            "  a: 1\n  b: 2\n",
            "  new: 7\n  a: 1\n  b: 2\n",
        );
        check(
            "insert_map",
            1,
            1,
            "k:\n    a: 1\n",
            "k:\n    a: 1\n    new: 7\n",
        );
        check(
            "insert_seq",
            0,
            2,
            "a:\n- x\n- y\nb: 1\n",
            "a:\n- x\n- y\n- 7\nb: 1\n",
        );

        check(
            "insert_map",
            0,
            1,
            "- aaa: |\n    xxx\n  bbb: |\n    xxx\n",
            "- aaa: |\n    xxx\n  new: 7\n  bbb: |\n    xxx\n",
        );

        check(
            "insert_map",
            1,
            0,
            "key: &anchor\n !!map\n  a: b\n",
            "key: &anchor\n !!map\n  new: 7\n  a: b\n",
        );
    }

    #[test]
    fn append_ends_where_the_last_entry_ends() {
        check(
            "insert_map",
            0,
            1,
            "a: 1\n---\nb: 2\n",
            "a: 1\nnew: 7\n---\nb: 2\n",
        );
        check("insert_map", 0, 1, "a: 1\n...\n", "a: 1\nnew: 7\n...\n");

        check(
            "insert_map",
            0,
            1,
            "a: |\n  text\n",
            "a: |\n  text\nnew: 7\n",
        );
        check(
            "insert_map",
            0,
            1,
            "a: |+\n  text\n\n",
            "a: |+\n  text\n\nnew: 7\n",
        );

        check("insert_map", 0, 1, "a: 1", "a: 1\nnew: 7");
        check("insert_map", 0, 1, "a: 1 # c", "a: 1 # c\nnew: 7");

        check(
            "insert_map",
            0,
            1,
            "a: 1\n# tail\n",
            "a: 1\nnew: 7\n# tail\n",
        );
        check(
            "insert_map",
            1,
            1,
            "k:\n  a: 1\n  # tail\nz: 1\n",
            "k:\n  a: 1\n  new: 7\n  # tail\nz: 1\n",
        );
    }

    #[test]
    fn insert_uses_the_document_line_ending() {
        check(
            "insert_map",
            0,
            1,
            "a: 1\r\nb: 2\r\n",
            "a: 1\r\nnew: 7\r\nb: 2\r\n",
        );
        check("insert_map", 0, 1, "a: 1\r", "a: 1\rnew: 7\r");
        check(
            "insert_seq",
            0,
            1,
            "[\r\n  a,\r\n]\r\n",
            "[\r\n  a,\r\n  7,\r\n]\r\n",
        );
        let mut tree = crate::parse("k:\r\n  a: 1\r\n").unwrap();
        let map = nth(&tree, true, 1);
        let value = Value::Object(vec![
            ("x".into(), Value::Integer(1)),
            ("z".into(), Value::Integer(2)),
        ]);
        insert_member(&mut tree, &map, 0, "new", &value, &LayoutOptions::default()).unwrap();
        assert_eq!(
            tree.emit(),
            "k:\r\n  new:\r\n    x: 1\r\n    z: 2\r\n  a: 1\r\n"
        );
    }

    #[test]
    fn remove_takes_the_entry_lines() {
        check("remove_map", 0, 1, "a: 1\nb: 2 # c\nc: 3\n", "a: 1\nc: 3\n");
        check("remove_map", 0, 0, "a:\n  - x\n  - y\nb: 2\n", "b: 2\n");
        check("remove_seq", 0, 0, "- |\n  text\n- b\n", "- b\n");
        check("remove_map", 0, 0, "a: 1\r\nb: 2\r\n", "b: 2\r\n");

        check("remove_map", 0, 0, "? a\n: 1\n? b\n: 2\n", "? b\n: 2\n");
        check(
            "remove_map",
            0,
            1,
            "---\na: 1\n? b\n&anchor c: 3\n",
            "---\na: 1\n&anchor c: 3\n",
        );

        check("remove_map", 0, 1, "a: 1\n# about b\nb: 2\n", "a: 1\n");
        check(
            "remove_map",
            0,
            1,
            "a: 1\n# detached\n\n# about b\nb: 2\nc: 3\n",
            "a: 1\n# detached\n\nc: 3\n",
        );

        check("remove_map", 0, 1, "a: 1\nb: 2", "a: 1");
        check("remove_map", 0, 1, "a: |\n  x\nb: 2", "a: |\n  x\n");
    }

    #[test]
    fn remove_the_first_entry_of_a_compact_collection() {
        check(
            "remove_map",
            0,
            0,
            "- a: 1\n  b: 2\n  c: 3\n",
            "- b: 2\n  c: 3\n",
        );
        check("remove_seq", 1, 0, "- - a\n  - b\n", "- - b\n");
        check("remove_map", 0, 0, "- a: 1\n\n  b: 2\n", "- b: 2\n");
        check(
            "remove_map",
            0,
            0,
            "- a: 1\n  # about b\n  b: 2\n",
            "- # about b\n  b: 2\n",
        );
        check(
            "remove_map",
            0,
            1,
            "- a: 1\n  b: 2\n  c: 3\n",
            "- a: 1\n  c: 3\n",
        );
    }

    #[test]
    fn remove_the_only_entry_leaves_the_empty_flow_form() {
        check("remove_map", 0, 0, "- a: 1\n- c: 3\n", "- {}\n- c: 3\n");
        check("remove_map", 0, 0, "---\na: 1\n", "--- {}\n");
        check(
            "remove_map",
            0,
            0,
            "%YAML 1.2\n---\nkey: value\n",
            "%YAML 1.2\n--- {}\n",
        );
        check("remove_seq", 1, 0, "- - a\n", "- []\n");

        check("remove_map", 1, 0, "k:\n  a: 1\nz: 1\n", "k: {}\nz: 1\n");
        check("remove_seq", 0, 0, "k:\n- a\nz: 1\n", "k: []\nz: 1\n");
        check("remove_map", 0, 0, "-\n  a: 1\n", "- {}\n");
        check("remove_map", 1, 0, "k: &x\n  a: 1\n", "k: &x {}\n");
        check(
            "remove_map",
            1,
            0,
            "k: !!map\n  a: |\n    text\nz: 1\n",
            "k: !!map {}\nz: 1\n",
        );

        check(
            "remove_map",
            1,
            0,
            "k: # c\n  a: 1\nz: 1\n",
            "k: # c\n  {}\nz: 1\n",
        );
        check("remove_map", 0, 0, "---\n# c\na: 1\n", "---\n# c\n{}\n");

        check("remove_map", 0, 0, "a: 1\n", "{}\n");
        check("remove_map", 0, 0, "...\na: 1\n", "...\n{}\n");

        check(
            "remove_map",
            1,
            0,
            "k:\n  a: 1 # c\nz: 1\n",
            "k: {}\nz: 1\n",
        );
    }

    #[test]
    fn flow_pair_without_braces_gains_them() {
        check(
            "insert_map",
            0,
            0,
            "[\nfoo: bar\n]\n",
            "[\n{new: 7, foo: bar}\n]\n",
        );
        check("insert_map", 0, 1, "[a: 1, b]\n", "[{a: 1, new: 7}, b]\n");
        check("remove_map", 0, 0, "[a: 1, b]\n", "[{}, b]\n");
    }

    #[test]
    fn flow_mapping_follows_its_layout() {
        check(
            "insert_map",
            0,
            2,
            "{\n  a: 1,\n  b: 2\n}\n",
            "{\n  a: 1,\n  b: 2,\n  new: 7\n}\n",
        );
        check(
            "insert_map",
            0,
            2,
            "{\n  a: 1,\n  b: 2,\n}\n",
            "{\n  a: 1,\n  b: 2,\n  new: 7,\n}\n",
        );
        check(
            "remove_map",
            0,
            0,
            "{\n  a: 1,\n  b: 2,\n}\n",
            "{\n  b: 2,\n}\n",
        );
        check(
            "remove_map",
            0,
            1,
            "{\n  a: 1,\n  b: 2\n}\n",
            "{\n  a: 1\n}\n",
        );

        check(
            "remove_map",
            0,
            0,
            "{ a: 1\n, b: 2\n, c: 3 }\n",
            "{ b: 2\n, c: 3 }\n",
        );
        check(
            "remove_map",
            0,
            2,
            "{ a: 1\n, b: 2\n, c: 3 }\n",
            "{ a: 1\n, b: 2\n}\n",
        );
    }

    #[test]
    fn flow_remove_keeps_a_comment_between_entry_and_comma() {
        check(
            "remove_seq",
            0,
            1,
            "[ a\n# c\n, b, d]\n",
            "[ a\n# c\n, d]\n",
        );
        check(
            "remove_seq",
            0,
            1,
            "[\n  a, # one\n  b, # two\n  c\n]\n",
            "[\n  a, # one\n  # two\n  c\n]\n",
        );
    }

    #[test]
    fn documents_with_aliases_can_be_edited() {
        check(
            "insert_map",
            0,
            1,
            "a: &x 1\nb: *x\n",
            "a: &x 1\nnew: 7\nb: *x\n",
        );
        check(
            "remove_map",
            0,
            1,
            "a: &x 1\nb: *x\nc: 3\n",
            "a: &x 1\nc: 3\n",
        );
    }

    #[test]
    fn references_are_not_checked() {
        check(
            "remove_map",
            0,
            0,
            "base: &b\n  x: 1\nuse: *b\n",
            "use: *b\n",
        );
        check("remove_seq", 0, 0, "- &i one\n- *i\n", "- *i\n");
        check("remove_seq", 0, 0, "[&i one, *i]\n", "[*i]\n");

        check("insert_map", 0, 1, "a: *nope\n", "a: *nope\nnew: 7\n");
        check("insert_seq", 0, 0, "&x [*x]\n", "&x [7, *x]\n");
        check(
            "remove_map",
            0,
            1,
            "a: *x\nb: 1\nc: &x 2\n",
            "a: *x\nc: &x 2\n",
        );
        check(
            "insert_map",
            0,
            2,
            "a: &x 1\nb: &x 2\nc: *x\n",
            "a: &x 1\nb: &x 2\nnew: 7\nc: *x\n",
        );

        let anchored = |name: &str, value: Value| Value::Anchored(name.into(), Box::new(value));
        let alias = |name: &str| Value::Alias(name.into());
        let mut tree = crate::parse("a: &x 1\n").unwrap();
        let map = nth(&tree, true, 0);

        let map = insert_member(
            &mut tree,
            &map,
            1,
            "b",
            &alias("nope"),
            &LayoutOptions::default(),
        )
        .unwrap();
        let map = insert_member(
            &mut tree,
            &map,
            2,
            "c",
            &anchored("x", Value::Integer(2)),
            &LayoutOptions::default(),
        )
        .unwrap();
        let recursive = anchored("r", Value::Array(vec![alias("r")]));
        let map = insert_member(
            &mut tree,
            &map,
            3,
            "d",
            &recursive,
            &LayoutOptions::default(),
        )
        .unwrap();
        insert_member(
            &mut tree,
            &map,
            0,
            alias("later"),
            &Value::Null,
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(
            tree.emit(),
            "? *later\n: null\na: &x 1\nb: *nope\nc: &x 2\nd: &r\n  - *r\n"
        );
        let mut tree = crate::parse("[a]\n").unwrap();
        let seq = nth(&tree, false, 0);
        let seq = insert_element(
            &mut tree,
            &seq,
            0,
            &alias("nope"),
            &LayoutOptions::default(),
        )
        .unwrap();
        insert_element(
            &mut tree,
            &seq,
            2,
            &anchored("r", Value::Array(vec![alias("r")])),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "[*nope, a, &r [*r]]\n");

        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = nth(&tree, true, 0);
        let err = insert_member(
            &mut tree,
            &map,
            0,
            "b",
            &alias("no good"),
            &LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
        let twice = anchored("a", anchored("b", Value::Integer(1)));
        let err =
            insert_member(&mut tree, &map, 0, "b", &twice, &LayoutOptions::default()).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
        assert_eq!(tree.emit(), "a: 1\n");
    }

    #[test]
    fn a_dangling_alias_is_reported_by_the_decoder_not_the_edit() {
        let mut tree = crate::parse("base: &b\n  x: 1\nuse: *b\n").unwrap();
        assert!(Value::from_tree(&tree).is_ok());
        let map = nth(&tree, true, 0);
        remove_member(&mut tree, &map, 0).expect("the edit goes through");
        let text = tree.emit();
        assert_eq!(text, "use: *b\n");

        assert_eq!(
            crate::value::document_shapes(&tree).unwrap(),
            vec![Value::Object(vec![(
                "use".into(),
                Value::Alias("b".into())
            )])]
        );
        let reparsed = crate::parse(&text).expect("the text is YAML");
        for tree in [&tree, &reparsed] {
            let err = Value::from_tree(tree).unwrap_err();
            assert_eq!(
                err.to_string(),
                "alias *b has no anchor &b before it in its document at byte 5"
            );
        }

        let mut tree = crate::parse("a: &x\n  k: 1\n").unwrap();
        let inner = nth(&tree, true, 1);
        insert_member(
            &mut tree,
            &inner,
            1,
            "self",
            &Value::Alias("x".into()),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: &x\n  k: 1\n  self: *x\n");
        let err = Value::from_tree(&tree).unwrap_err();
        assert!(err.to_string().contains("recursive alias"), "{err}");
    }

    #[test]
    fn nan_reads_back_as_itself() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let map = nth(&tree, true, 0);
        insert_member(
            &mut tree,
            &map,
            1,
            "nan",
            &Value::Float(f64::NAN),
            &LayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(tree.emit(), "a: 1\nnan: .nan\n");
    }

    #[test]
    fn unsupported_layout_is_refused() {
        assert!(crate::parse("--- &anchor a: b\n").is_err());
    }
}
