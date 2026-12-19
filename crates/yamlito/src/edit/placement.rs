use crate::SyntaxTree;
use crate::ast::Node;
use crate::edit::EditError;
use crate::edit::collection::first_content;
use crate::edit::handle::{live, node_path, relocate};
use crate::edit::reparse::{Patch, line_ending, replace_text, same_tokens, text_of};
use crate::layout::{LayoutOptions, Widths};
use crate::shared::{column, end_of, start_of};
use crate::style::Style;
use crate::syntax::tree_utils::next_token;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValuePlacement {
    SameLine,

    NextLine,
}

const OPERATION: &str = "set_value_placement";

pub fn value_placement(entry: &SyntaxNode) -> Option<ValuePlacement> {
    let parts = Parts::of(entry).ok()?;
    Some(parts.placement())
}

pub fn set_value_placement(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    placement: ValuePlacement,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    place(tree, entry, placement, layout.checked()?)
}

fn place(
    tree: &mut SyntaxTree,
    entry: &SyntaxNode,
    placement: ValuePlacement,
    layout: Widths,
) -> Result<SyntaxNode, EditError> {
    if !matches!(
        entry.kind(),
        SyntaxKind::BLOCK_MAPPING_ENTRY
            | SyntaxKind::FLOW_MAPPING_ENTRY
            | SyntaxKind::BLOCK_SEQUENCE_ENTRY
            | SyntaxKind::FLOW_SEQUENCE_ENTRY
            | SyntaxKind::DOCUMENT
    ) {
        return Err(EditError::wrong_kind(
            entry,
            &[itocore::NodeKind::Entry, itocore::NodeKind::Document],
        ));
    }
    let node = live(tree, entry)?;
    let parts =
        Parts::of(&node).map_err(|why| EditError::unrepresentable(OPERATION, why.reason()))?;
    if parts.placement() == placement {
        return Ok(node);
    }
    let src = text_of(tree);

    let style = Style::for_edit(&src, &node, layout);
    let patches = match placement {
        ValuePlacement::NextLine => parts.to_next_line(&src, &style)?,
        ValuePlacement::SameLine => parts.to_same_line(&src)?,
    };
    let path = node_path(&node, false);
    let old_value = shape_of(&parts.value);
    replace_text(tree, patches, |old, new| {
        same_tokens(old, new)
            .map_err(|e| format!("moving the value would change the document's content ({e})"))?;
        let live = relocate(new, &path, false, |n| n.kind() == node.kind(), "the entry")?;
        let moved = Parts::of(&live).map_err(|_| "the entry would lose its value")?;
        if moved.placement() != placement {
            return Err("the value would not be where it was asked to be".to_string());
        }

        if let Some(before) = &old_value
            && shape_of(&moved.value).as_ref() != Some(before)
        {
            return Err("the value would decode to something else".to_string());
        }
        Ok(live)
    })
}

fn shape_of(value: &SyntaxNode) -> Option<crate::Value> {
    crate::value::decode::shape_of_node(&Node::cast(value.clone())?).ok()
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Inline,

    BlockScalar,

    BlockCollection,
}

enum Nothing {
    NoIndicator,

    NoColon,

    NoMarker,

    NoValue,

    NotAnEntry,
}

impl Nothing {
    fn reason(&self) -> &'static str {
        match self {
            Nothing::NoIndicator => {
                "a flow sequence item has no `key:` or `- ` for its value to be on the line of; \
                 where an item stands is the layout of its collection"
            }
            Nothing::NoColon => "the entry is a key without a `:`: there is no value after it",
            Nothing::NoMarker => "the document has no `---` line for its value to be on or below",
            Nothing::NoValue => "the entry has no value to move",
            Nothing::NotAnEntry => "the node is not an entry",
        }
    }
}

struct Parts {
    entry: SyntaxNode,

    indicator: SyntaxToken,

    start: SyntaxToken,

    value: SyntaxNode,

    first: SyntaxToken,
    shape: Shape,
}

impl Parts {
    fn of(entry: &SyntaxNode) -> Result<Parts, Nothing> {
        let (kind, missing) = match entry.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY => {
                (SyntaxKind::COLON, Nothing::NoColon)
            }
            SyntaxKind::BLOCK_SEQUENCE_ENTRY => (SyntaxKind::DASH, Nothing::NoValue),
            SyntaxKind::DOCUMENT => (SyntaxKind::DIRECTIVES_END, Nothing::NoMarker),
            SyntaxKind::FLOW_SEQUENCE_ENTRY => return Err(Nothing::NoIndicator),
            _ => return Err(Nothing::NotAnEntry),
        };
        let indicator = entry
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == kind)
            .ok_or(missing)?;
        let after = indicator.text_range().end();
        let value = entry
            .children()
            .find(|c| c.kind() != SyntaxKind::NODE_PROPERTIES && c.text_range().start() >= after)
            .ok_or(Nothing::NoValue)?;
        let first = first_content(&value).ok_or(Nothing::NoValue)?;
        let shape = match value.kind() {
            SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE => Shape::BlockCollection,
            SyntaxKind::SCALAR if first.kind().is_block_scalar() => Shape::BlockScalar,
            _ => Shape::Inline,
        };
        let mut start = next_token(&indicator).ok_or(Nothing::NoValue)?;
        while start.kind().is_trivia() {
            start = next_token(&start).ok_or(Nothing::NoValue)?;
        }
        Ok(Parts {
            entry: entry.clone(),
            indicator,
            start,
            value,
            first,
            shape,
        })
    }

    fn between(&self) -> impl Iterator<Item = SyntaxToken> {
        let first = self.first.clone();
        std::iter::successors(next_token(&self.indicator), next_token)
            .take_while(move |t| *t != first)
    }

    fn placement(&self) -> ValuePlacement {
        if self.between().any(|t| has_break(t.text())) {
            ValuePlacement::NextLine
        } else {
            ValuePlacement::SameLine
        }
    }

    fn indicator_name(&self) -> &'static str {
        match self.indicator.kind() {
            SyntaxKind::DASH => "`- `",
            SyntaxKind::DIRECTIVES_END => "`---`",
            _ => "`key:`",
        }
    }

    fn to_next_line(&self, src: &str, style: &Style) -> Result<Vec<Patch>, EditError> {
        if inside_implicit_key(&self.entry) {
            return Err(EditError::unrepresentable(
                OPERATION,
                "the entry is inside an implicit key (`[a: 1]: v`), which is one line",
            ));
        }
        let column = match self.shape {
            Shape::BlockScalar => {
                return Err(EditError::unrepresentable(
                    OPERATION,
                    format!(
                        "the value is a block scalar, whose header (`|`, `>`) stays on the line of \
                     its {}: its content is on the lines below already, and a comment for \
                     that line follows the header",
                        self.indicator_name()
                    ),
                ));
            }

            Shape::BlockCollection => column(src, start_of(&self.start)),
            Shape::Inline => {
                let entry_column =
                    first_content(&self.entry).map_or(0, |t| column(src, start_of(&t)));
                entry_column
                    + match self.entry.kind() {
                        SyntaxKind::DOCUMENT => 0,

                        SyntaxKind::BLOCK_SEQUENCE_ENTRY => 2,
                        _ => style.indent,
                    }
            }
        };
        let gap = end_of(&self.indicator)..start_of(&self.start);
        Ok(vec![Patch::replace_range(
            gap,
            format!(
                "{}{}",
                style.newline.unwrap_or_else(|| line_ending(src)),
                " ".repeat(column)
            ),
        )])
    }

    fn to_same_line(&self, src: &str) -> Result<Vec<Patch>, EditError> {
        let name = self.indicator_name();

        let mut on_indicator_line = true;
        for token in self.between() {
            if token.kind() == SyntaxKind::COMMENT {
                return Err(EditError::unrepresentable(
                    OPERATION,
                    if on_indicator_line {
                        format!(
                            "a comment ends the line of the {name} (`{}`), the line the value \
                         would move to: the entry's key comment. Clear it first \
                         (`remove_key_comment`), after setting its text as the trailing or \
                         leading comment if it is to be kept",
                            token.text()
                        )
                    } else {
                        format!(
                            "a comment line (`{}`) stands between the {name} and its value; \
                         remove it first",
                            token.text()
                        )
                    },
                ));
            }
            on_indicator_line &= !has_break(token.text());
        }
        let properties = self
            .entry
            .children()
            .filter(|c| {
                c.kind() == SyntaxKind::NODE_PROPERTIES
                    && c.text_range().start() >= self.indicator.text_range().end()
            })
            .count();
        if properties > 1 {
            return Err(EditError::unrepresentable(
                OPERATION,
                "the value's anchor and tag are on two lines; on one line they would be read \
                 differently",
            ));
        }
        let mut pad = 1;
        if self.shape == Shape::BlockCollection {
            let explicit = self
                .entry
                .children_with_tokens()
                .any(|el| el.kind() == SyntaxKind::QUESTION);
            match self.entry.kind() {
                SyntaxKind::BLOCK_SEQUENCE_ENTRY => {}
                SyntaxKind::BLOCK_MAPPING_ENTRY if explicit => {}
                SyntaxKind::DOCUMENT => {
                    return Err(EditError::unrepresentable(
                        OPERATION,
                        "the value is a block mapping or sequence, which does not start on the \
                         `---` line",
                    ));
                }
                _ => {
                    return Err(EditError::unrepresentable(
                        OPERATION,
                        "the value is a block mapping or sequence below a key, which cannot \
                         start on the key's line (`k: a: 1` is not YAML); only below a `- ` or \
                         an explicit `? key⏎:` can it",
                    ));
                }
            }
            if properties > 0 {
                return Err(EditError::unrepresentable(
                    OPERATION,
                    format!(
                        "the value is a block mapping or sequence with an anchor or tag; on the \
                     line of the {name} those would be read as its first key's"
                    ),
                ));
            }

            let at = column(src, start_of(&self.first));
            let after = column(src, end_of(&self.indicator));
            if at <= after {
                return Err(EditError::unrepresentable(
                    OPERATION,
                    format!(
                        "the collection is at column {at}, which leaves no room for a space after \
                     the {name} on its line"
                    ),
                ));
            }
            pad = at - after;
        }
        let mut patches = Vec::new();
        let mut run: Option<(usize, usize, bool)> = None;
        for token in self.between().chain(std::iter::once(self.first.clone())) {
            if token.kind().is_trivia() {
                let (start, _, broken) = run.unwrap_or((start_of(&token), 0, false));
                run = Some((start, end_of(&token), broken || has_break(token.text())));
            } else if let Some((start, end, broken)) = run.take()
                && broken
            {
                patches.push(Patch::replace_range(start..end, " ".repeat(pad)));
            }
        }
        Ok(patches)
    }
}

fn inside_implicit_key(node: &SyntaxNode) -> bool {
    let mut inner = node.clone();
    while let Some(outer) = inner.parent() {
        if outer.kind().is_mapping_entry() {
            let mut tokens = outer
                .children_with_tokens()
                .filter_map(|el| el.into_token());
            let explicit = tokens.clone().any(|t| t.kind() == SyntaxKind::QUESTION);
            let colon = tokens.find(|t| t.kind() == SyntaxKind::COLON);
            if !explicit
                && colon.is_some_and(|c| inner.text_range().end() <= c.text_range().start())
            {
                return true;
            }
        }
        inner = outer;
    }
    false
}

fn has_break(text: &str) -> bool {
    text.contains(['\n', '\r'])
}
#[cfg(test)]
mod tests {
    use super::ValuePlacement::{NextLine, SameLine};
    use super::*;
    #[allow(unused_imports)]
    use crate::LayoutOptions;
    use crate::ast::{AstNode, BlockMappingEntry, BlockSequenceEntry};
    use crate::value::document_shapes;

    fn entries(tree: &SyntaxTree) -> Vec<SyntaxNode> {
        tree.root()
            .descendants()
            .filter(|n| n.kind().is_entry())
            .collect()
    }

    fn document(tree: &SyntaxTree) -> SyntaxNode {
        tree.root()
            .children()
            .find(|n| n.kind() == SyntaxKind::DOCUMENT)
            .unwrap()
    }

    fn place_node(
        src: &str,
        pick: impl Fn(&SyntaxTree) -> SyntaxNode,
        placement: ValuePlacement,
    ) -> Result<String, String> {
        let mut tree = crate::parse(src).unwrap();
        let shapes = document_shapes(&tree);
        let node = pick(&tree);
        match set_value_placement(&mut tree, &node, placement, &LayoutOptions::default()) {
            Ok(live) => {
                let out = tree.emit();
                assert!(
                    live.ancestors().any(|n| &n == tree.root()),
                    "{src:?}: live node"
                );
                assert_eq!(
                    value_placement(&live),
                    Some(placement),
                    "{src:?} -> {out:?}"
                );
                let reparsed = crate::parse(&out).unwrap();
                assert_eq!(
                    crate::debug::cst_string(&tree),
                    crate::debug::cst_string(&reparsed),
                    "{src:?}: the edited tree is not a reparse of {out:?}"
                );
                assert_eq!(
                    document_shapes(&reparsed).ok(),
                    shapes.ok(),
                    "{src:?} -> {out:?}"
                );
                Ok(out)
            }
            Err(e) => {
                assert_eq!(tree.emit(), src, "a refused edit changed the tree");
                Err(e.to_string())
            }
        }
    }

    fn place(src: &str, index: usize, placement: ValuePlacement) -> Result<String, String> {
        place_node(src, |tree| entries(tree)[index].clone(), placement)
    }

    #[track_caller]
    fn moves(src: &str, index: usize, placement: ValuePlacement, expected: &str) {
        assert_eq!(
            place(src, index, placement).as_deref(),
            Ok(expected),
            "{src:?}"
        );
    }

    #[track_caller]
    fn refuses(src: &str, index: usize, placement: ValuePlacement, phrase: &str) {
        let refusal = place(src, index, placement).expect_err(src);
        assert!(refusal.contains(phrase), "{src:?}: {refusal}");
    }

    #[track_caller]
    fn both_ways(same: &str, next: &str, index: usize) {
        moves(same, index, NextLine, next);
        moves(next, index, SameLine, same);
    }

    fn read(src: &str, index: usize) -> Option<ValuePlacement> {
        value_placement(&entries(&crate::parse(src).unwrap())[index])
    }

    #[test]
    fn reads_where_the_content_starts() {
        for src in [
            "k: v\n",
            "- v\n",
            "k: [a,\n  b]\n",
            "- a: 1\n",
            "k: |\n  text\n",
            "k: &a v\n",
            "? k\n: v\n",
            "{a: 1}\n",
        ] {
            assert_eq!(read(src, 0), Some(SameLine), "{src:?}");
        }
        for src in [
            "k:\n  v\n",
            "k: &a\n  v\n",
            "k: # c\n  v\n",
            "-\n  a: 1\n",
            "k:\n  a: 1\n",
            "k:\n  |\n  text\n",
            "? k\n:\n  v\n",
            "{a:\n  1}\n",
            "k:\r\n  v\r\n",
            "k:\r  v\r",
        ] {
            assert_eq!(read(src, 0), Some(NextLine), "{src:?}");
        }
        for src in [
            "k:\n",
            "-\n",
            "k: !!null\n",
            "? k\n",
            "{a}\n",
            "[a]\n",
            "k: &a\n",
        ] {
            assert_eq!(read(src, 0), None, "{src:?}");
        }
        let tree = crate::parse("--- v\n").unwrap();
        assert_eq!(value_placement(&document(&tree)), Some(SameLine));
        let tree = crate::parse("---\nv\n").unwrap();
        assert_eq!(value_placement(&document(&tree)), Some(NextLine));
        for src in ["v\n", "---\n", ""] {
            let tree = crate::parse(src).unwrap();
            let doc = tree
                .root()
                .children()
                .find(|n| n.kind() == SyntaxKind::DOCUMENT);
            assert_eq!(doc.and_then(|d| value_placement(&d)), None, "{src:?}");
        }

        let tree = crate::parse("k: v\n").unwrap();
        assert_eq!(value_placement(tree.root()), None);
    }

    #[test]
    fn scalars_aliases_and_flow_collections_move_both_ways() {
        both_ways("k: v\n", "k:\n  v\n", 0);
        both_ways("k: 'v'\n", "k:\n  'v'\n", 0);
        both_ways("k: \"v\"\n", "k:\n  \"v\"\n", 0);
        both_ways("k: *a\n", "k:\n  *a\n", 0);
        both_ways("k: [a, b]\n", "k:\n  [a, b]\n", 0);
        both_ways("k: {a: 1}\n", "k:\n  {a: 1}\n", 0);
        both_ways("- v\n", "-\n  v\n", 0);
        both_ways("- *a\n", "-\n  *a\n", 0);
        both_ways("- [a, b]\n", "-\n  [a, b]\n", 0);
        both_ways("? k\n: v\n", "? k\n:\n  v\n", 0);

        both_ways("a: 1\nb: 2\nc: 3\n", "a: 1\nb:\n  2\nc: 3\n", 1);
        both_ways("- a\n- b\n- c\n", "- a\n-\n  b\n- c\n", 1);
    }

    #[test]
    fn a_trailing_comment_travels_with_the_value() {
        both_ways("k: v # c\n", "k:\n  v # c\n", 0);
        both_ways("- v # c\n", "-\n  v # c\n", 0);
        both_ways("k: [a, b]   # c\nl: 1\n", "k:\n  [a, b]   # c\nl: 1\n", 0);
        let mut tree = crate::parse("k: v # c\n").unwrap();
        let entry = entries(&tree)[0].clone();
        let live =
            set_value_placement(&mut tree, &entry, NextLine, &LayoutOptions::default()).unwrap();
        let entry = BlockMappingEntry::cast(live).unwrap();
        assert_eq!(entry.trailing_comment().as_deref(), Some("c"));
        assert_eq!(entry.key_comment(), None);

        entry.set_key_comment(&mut tree, "why").unwrap();
        assert_eq!(tree.emit(), "k: # why\n  v # c\n");
    }

    #[test]
    fn values_that_span_lines_keep_their_other_lines() {
        both_ways("k: foo\n  bar\n", "k:\n  foo\n  bar\n", 0);
        both_ways("k: \"foo\n  bar\"\n", "k:\n  \"foo\n  bar\"\n", 0);
        both_ways("k: 'foo\n\n  bar' # c\n", "k:\n  'foo\n\n  bar' # c\n", 0);
        both_ways("k: [\n  a,\n  b\n  ]\n", "k:\n  [\n  a,\n  b\n  ]\n", 0);
        both_ways("k: {a: 1,\n    b: 2}\n", "k:\n  {a: 1,\n    b: 2}\n", 0);
        both_ways("- foo\n  bar\n- x\n", "-\n  foo\n  bar\n- x\n", 0);

        moves("k: foo\n bar\n", 0, NextLine, "k:\n  foo\n bar\n");
    }

    #[test]
    fn the_indent_is_sampled_relative_to_the_entry() {
        both_ways(
            "a:\n    b: 1\n    c: v\n",
            "a:\n    b: 1\n    c:\n        v\n",
            2,
        );

        both_ways(
            "a:\n    b: 1\nl:\n    - v\n",
            "a:\n    b: 1\nl:\n    -\n      v\n",
            3,
        );

        both_ways("a:\n  b:\n    c: v\n", "a:\n  b:\n    c:\n      v\n", 2);

        both_ways("- k: v\n  l: w\n", "- k:\n    v\n  l: w\n", 1);
        both_ways("- k: v\n  l: w\n", "- k: v\n  l:\n    w\n", 2);
        both_ways("- - a\n  - b\n", "- -\n    a\n  - b\n", 1);

        moves("k:\n      v\n", 0, SameLine, "k: v\n");
        moves("k:   v\n", 0, NextLine, "k:\n  v\n");
        moves("k:\tv\n", 0, NextLine, "k:\n  v\n");
    }

    #[test]
    fn properties_move_with_the_value() {
        both_ways("k: &a v\n", "k:\n  &a v\n", 0);
        both_ways("k: !t &a [x]\n", "k:\n  !t &a [x]\n", 0);
        both_ways("- &a v # c\n", "-\n  &a v # c\n", 0);

        moves("k: &a\n  v\n", 0, SameLine, "k: &a v\n");
        moves("k: &a !t\n  v\n", 0, SameLine, "k: &a !t v\n");
        assert_eq!(
            place("k: &a\n  v\n", 0, NextLine).as_deref(),
            Ok("k: &a\n  v\n")
        );

        moves("k:\n  &a\n  v\n", 0, SameLine, "k: &a v\n");

        refuses(
            "k: &a\n  !t\n  v\n",
            0,
            SameLine,
            "anchor and tag are on two lines",
        );
        refuses(
            "k:\n  &a\n  !t\n  v\n",
            0,
            SameLine,
            "anchor and tag are on two lines",
        );
    }

    #[test]
    fn a_compact_collection_moves_below_its_indicator_and_back() {
        both_ways("- a: 1\n  b: 2\n", "-\n  a: 1\n  b: 2\n", 0);
        both_ways("- - x\n  - y\n- z\n", "-\n  - x\n  - y\n- z\n", 0);
        both_ways("? k\n: - x\n  - y\n", "? k\n:\n  - x\n  - y\n", 0);
        both_ways("? k\n: a: 1\n  b: 2\n", "? k\n:\n  a: 1\n  b: 2\n", 0);
        both_ways(
            "l:\n  - a: 1\n    b: 2\n  - c\n",
            "l:\n  -\n    a: 1\n    b: 2\n  - c\n",
            1,
        );

        both_ways("- a: 1 # c\n  b: 2\n", "-\n  a: 1 # c\n  b: 2\n", 0);

        both_ways("-   a: 1\n    b: 2\n", "-\n    a: 1\n    b: 2\n", 0);
        both_ways(
            "? k\n:     - x\n      - y\n",
            "? k\n:\n      - x\n      - y\n",
            0,
        );

        both_ways(
            "- a: |\n    text\n  b: 2\n",
            "-\n  a: |\n    text\n  b: 2\n",
            0,
        );
    }

    #[test]
    fn a_block_collection_does_not_move_up_below_an_implicit_key() {
        refuses("k:\n  a: 1\n", 0, SameLine, "`k: a: 1` is not YAML");
        refuses("k:\n  - a\n", 0, SameLine, "cannot start on the key's line");
        refuses("k:\n- a\n", 0, SameLine, "cannot start on the key's line");
        refuses(
            "- k:\n    a: 1\n",
            1,
            SameLine,
            "cannot start on the key's line",
        );
    }

    #[test]
    fn a_block_collection_that_cannot_be_compact_is_refused() {
        refuses("- !!map\n  a: 1\n", 0, SameLine, "with an anchor or tag");
        refuses("-\n  &x\n  a: 1\n", 0, SameLine, "with an anchor or tag");
        refuses("-\n a: 1\n", 0, SameLine, "leaves no room for a space");
        refuses("? k\n:\n- x\n", 0, SameLine, "leaves no room for a space");
    }

    #[test]
    fn a_block_scalar_moves_up_and_not_down() {
        refuses("k: |\n  text\n", 0, NextLine, "block scalar, whose header");
        refuses("- >-\n  text\n", 0, NextLine, "block scalar, whose header");
        refuses(
            "k: | # c\n  text\n",
            0,
            NextLine,
            "stays on the line of its `key:`",
        );
        moves("k:\n  |\n  text\n", 0, SameLine, "k: |\n  text\n");
        moves(
            "k:\n    >-\n    a\n    b\nl: 1\n",
            0,
            SameLine,
            "k: >-\n    a\n    b\nl: 1\n",
        );
        moves("-\n  |\n  text\n", 0, SameLine, "- |\n  text\n");

        moves("k:\n  |2\n    text\n", 0, SameLine, "k: |2\n    text\n");
        moves("k:\n      |1\n  text\n", 0, SameLine, "k: |1\n  text\n");
        moves(
            "k:\n  &a |+\n  text\n\n",
            0,
            SameLine,
            "k: &a |+\n  text\n\n",
        );

        moves("k:\n  | # c\n  text\n", 0, SameLine, "k: | # c\n  text\n");
        let mut tree = crate::parse("k:\n  | # c\n  text\n").unwrap();
        let entry = entries(&tree)[0].clone();
        assert_eq!(
            BlockMappingEntry::cast(entry.clone())
                .unwrap()
                .key_comment(),
            None
        );
        let live =
            set_value_placement(&mut tree, &entry, SameLine, &LayoutOptions::default()).unwrap();
        assert_eq!(
            BlockMappingEntry::cast(live)
                .unwrap()
                .key_comment()
                .as_deref(),
            Some("c")
        );
    }

    #[test]
    fn a_comment_in_the_way_is_not_moved() {
        refuses("k: # c\n  v\n", 0, SameLine, "the entry's key comment");
        refuses("k: # c\n  v\n", 0, SameLine, "`# c`");
        refuses("- # c\n  a: 1\n", 0, SameLine, "the entry's key comment");
        refuses("k: &a # c\n  v\n", 0, SameLine, "the entry's key comment");
        refuses(
            "k: # c\n  |\n  text\n",
            0,
            SameLine,
            "the entry's key comment",
        );
        refuses("? k\n: # c\n  v\n", 0, SameLine, "the entry's key comment");
        refuses("k:\n  # c\n  v\n", 0, SameLine, "a comment line");
        refuses("-\n  # c\n  a: 1\n", 0, SameLine, "a comment line");

        let mut tree = crate::parse("k: # c\n  v\n").unwrap();
        let entry = BlockMappingEntry::cast(entries(&tree)[0].clone()).unwrap();
        entry.remove_key_comment(&mut tree).unwrap();
        let entry = entries(&tree)[0].clone();
        set_value_placement(&mut tree, &entry, SameLine, &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "k: v\n");
    }

    #[test]
    fn an_entry_without_a_value_is_refused() {
        for placement in [NextLine, SameLine] {
            refuses("k:\n", 0, placement, "no value to move");
            refuses("-\n", 0, placement, "no value to move");
            refuses("k: !!null\n", 0, placement, "no value to move");
            refuses("- &a\n", 0, placement, "no value to move");
            refuses("k: # c\n", 0, placement, "no value to move");
            refuses("? k\n", 0, placement, "a key without a `:`");
            refuses("{a}\n", 0, placement, "a key without a `:`");
            refuses("[a, b]\n", 0, placement, "a flow sequence item has no");
        }
    }

    #[test]
    fn a_value_in_place_is_left_alone() {
        for (src, placement) in [
            ("k:   v  # c\n", SameLine),
            ("k:\n      v\n", NextLine),
            ("k: # c\n  v\n", NextLine),
            ("k:\n\n  v\n", NextLine),
            ("- a: 1\n", SameLine),
            ("k: |\n  text\n", SameLine),
            ("k:\n  a: 1\n", NextLine),
        ] {
            let mut tree = crate::parse(src).unwrap();
            let before = tree.root().clone();
            let entry = entries(&tree)[0].clone();
            let live = set_value_placement(&mut tree, &entry, placement, &LayoutOptions::default())
                .unwrap();
            assert_eq!(live, entry, "{src:?}");

            assert_eq!(tree.root(), &before, "{src:?}");
        }
    }

    #[test]
    fn flow_mapping_entries_work_like_block_entries() {
        both_ways("{a: 1, b: 2}\n", "{a:\n   1, b: 2}\n", 0);
        both_ways(
            "{\n  a: 1,\n  b: [x]\n}\n",
            "{\n  a: 1,\n  b:\n    [x]\n}\n",
            1,
        );
        moves("{\n a: # c\n  1\n}\n", 0, NextLine, "{\n a: # c\n  1\n}\n");
        refuses(
            "{\n a: # c\n  1\n}\n",
            0,
            SameLine,
            "the entry's key comment",
        );
        both_ways("k: {a: 1} # c\n", "k: {a:\n      1} # c\n", 1);

        both_ways("[a: 1, b]\n", "[a:\n   1, b]\n", 1);
        refuses("[a: 1, b]\n", 0, NextLine, "a flow sequence item has no");
    }

    #[test]
    fn an_entry_inside_an_implicit_key_does_not_move_down() {
        refuses("[a: 1]: v\n", 2, NextLine, "inside an implicit key");
        refuses("{a: {b: 1}}: v\n", 2, NextLine, "inside an implicit key");

        both_ways("[a: 1]: v\n", "[a: 1]:\n  v\n", 0);
        both_ways("? {a: 1}\n: v\n", "? {a:\n     1}\n: v\n", 1);
    }

    #[test]
    fn a_document_root_moves_below_its_marker_and_back() {
        let doc = |src: &str, placement| place_node(src, document, placement);
        assert_eq!(doc("--- v\n", NextLine).as_deref(), Ok("---\nv\n"));
        assert_eq!(doc("---\nv\n", SameLine).as_deref(), Ok("--- v\n"));
        assert_eq!(
            doc("--- &a [x] # c\n", NextLine).as_deref(),
            Ok("---\n&a [x] # c\n")
        );
        assert_eq!(
            doc("---\n!t\n\"x\"\n", SameLine).as_deref(),
            Ok("--- !t \"x\"\n")
        );
        assert_eq!(
            doc("---\n|\n text\n", SameLine).as_deref(),
            Ok("--- |\n text\n")
        );
        assert_eq!(
            doc("--- foo\nbar\n", NextLine).as_deref(),
            Ok("---\nfoo\nbar\n")
        );
        let refused = |src: &str, placement, phrase: &str| {
            let refusal = doc(src, placement).expect_err(src);
            assert!(refusal.contains(phrase), "{src:?}: {refusal}");
        };
        refused("--- |\n text\n", NextLine, "stays on the line of its `---`");
        refused("---\na: 1\n", SameLine, "does not start on the `---` line");
        refused("---\n- a\n", SameLine, "does not start on the `---` line");
        refused(
            "--- # c\nv\n",
            SameLine,
            "a comment ends the line of the `---`",
        );
        refused("---\n# c\nv\n", SameLine, "a comment line");
        refused("v\n", NextLine, "no `---` line");
        refused("---\n", SameLine, "no value to move");

        let second = |tree: &SyntaxTree| {
            tree.root()
                .children()
                .filter(|n| n.kind() == SyntaxKind::DOCUMENT)
                .nth(1)
                .unwrap()
        };
        assert_eq!(
            place_node("a\n--- b\n", second, NextLine).as_deref(),
            Ok("a\n---\nb\n")
        );
    }

    #[test]
    fn line_endings_and_a_missing_final_break_are_kept() {
        both_ways("k: v\r\nl: 1\r\n", "k:\r\n  v\r\nl: 1\r\n", 0);
        both_ways("- a: 1\r\n  b: 2\r\n", "-\r\n  a: 1\r\n  b: 2\r\n", 0);
        both_ways("k: v\rl: 1\r", "k:\r  v\rl: 1\r", 0);
        moves("k:\r\n  |\r\n  text\r\n", 0, SameLine, "k: |\r\n  text\r\n");
        both_ways("k: v", "k:\n  v", 0);
        both_ways("k: v # c", "k:\n  v # c", 0);
        both_ways("- a: 1", "-\n  a: 1", 0);
        both_ways("a: 1\r\nk: v", "a: 1\r\nk:\r\n  v", 1);
        both_ways("\u{FEFF}k: v\n", "\u{FEFF}k:\n  v\n", 0);
    }

    #[test]
    fn white_space_after_the_indicator_is_not_left_behind() {
        moves("k: \n  v\n", 0, SameLine, "k: v\n");
        moves("k:\n\n  v\n", 0, SameLine, "k: v\n");
        moves("k: &a  \n\n  v\n", 0, SameLine, "k: &a v\n");
    }

    #[test]
    fn documents_that_do_not_resolve_are_edited_like_any_other() {
        both_ways("a: *nope\nb: 1\n", "a:\n  *nope\nb: 1\n", 0);
        both_ways("a: &x\n  b: *x\n", "a: &x\n  b:\n    *x\n", 1);
        both_ways("- &x\n  - *x\n  - b\n", "- &x\n  -\n    *x\n  - b\n", 1);
        both_ways("a: &x 1\nb: &x 2\n", "a: &x 1\nb:\n  &x 2\n", 1);
        both_ways("*nope : 1\n", "*nope :\n  1\n", 0);
    }

    #[test]
    fn wrong_and_stale_nodes() {
        let mut tree = crate::parse("k: v\n").unwrap();
        let mapping = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::BLOCK_MAPPING);
        let err = set_value_placement(
            &mut tree,
            &mapping.unwrap(),
            NextLine,
            &LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            EditError::WrongKind(itocore::WrongKind { .. })
        ));

        let entry = entries(&tree)[0].clone();
        set_value_placement(&mut tree, &entry, NextLine, &LayoutOptions::default()).unwrap();
        set_value_placement(&mut tree, &entry, SameLine, &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "k: v\n");

        let mut other = crate::parse("- a\n").unwrap();
        let err = set_value_placement(&mut other, &entry, NextLine, &LayoutOptions::default())
            .unwrap_err();
        assert_eq!(err, EditError::StaleTarget);
    }

    #[test]
    fn a_recovered_tree_is_edited_away_from_its_errors() {
        let (mut tree, errors) = crate::parse_recover("k: v\n[\n");
        assert!(!errors.is_empty());
        let entry = entries(&tree)[0].clone();
        set_value_placement(&mut tree, &entry, NextLine, &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "k:\n  v\n[\n");
        assert_eq!(crate::parse_recover(&tree.emit()).1.len(), errors.len());
    }

    #[test]
    fn a_refused_key_comment_names_this_edit() {
        use crate::ast::{CommentErrorKind, CommentSlot};
        for (src, instead) in [("k: v\n", Some(CommentSlot::Trailing)), ("- a: 1\n", None)] {
            let mut tree = crate::parse(src).unwrap();
            let entry = entries(&tree)[0].clone();
            let refusal = match entry.kind() {
                SyntaxKind::BLOCK_MAPPING_ENTRY => BlockMappingEntry::cast(entry.clone())
                    .unwrap()
                    .set_key_comment(&mut tree, "c"),
                _ => BlockSequenceEntry::cast(entry.clone())
                    .unwrap()
                    .set_key_comment(&mut tree, "c"),
            }
            .unwrap_err();
            assert_eq!(
                refusal.kind,
                CommentErrorKind::NoSlot { instead },
                "{src:?}"
            );
            assert_eq!(
                refusal.hint,
                Some(itocore::CommentHint::ValueOnNextLine),
                "{refusal}"
            );

            let live = set_value_placement(&mut tree, &entry, NextLine, &LayoutOptions::default())
                .unwrap();
            match live.kind() {
                SyntaxKind::BLOCK_MAPPING_ENTRY => BlockMappingEntry::cast(live)
                    .unwrap()
                    .set_key_comment(&mut tree, "c"),
                _ => BlockSequenceEntry::cast(live)
                    .unwrap()
                    .set_key_comment(&mut tree, "c"),
            }
            .unwrap();
        }

        for src in ["k:\n", "k:\n  a: 1\n", "k: |\n  text\n"] {
            let mut tree = crate::parse(src).unwrap();
            let entry = BlockMappingEntry::cast(entries(&tree)[0].clone()).unwrap();
            for refusal in [
                entry.set_key_comment(&mut tree, "c").err(),
                entry.set_trailing_comment(&mut tree, "c").err(),
            ]
            .into_iter()
            .flatten()
            {
                assert!(
                    !refusal.message.contains("set_value_placement"),
                    "{src:?}: {refusal}"
                );
            }
        }
    }

    #[test]
    fn sequence_items_read_their_comments_after_the_move() {
        let mut tree = crate::parse("# lead\n- a: 1 # c\n  b: 2\n").unwrap();
        let entry = entries(&tree)[0].clone();
        let live =
            set_value_placement(&mut tree, &entry, NextLine, &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "# lead\n-\n  a: 1 # c\n  b: 2\n");
        let item = BlockSequenceEntry::cast(live).unwrap();
        assert_eq!(item.leading_comment().as_deref(), Some("lead"));
        item.set_key_comment(&mut tree, "k").unwrap();
        assert_eq!(tree.emit(), "# lead\n- # k\n  a: 1 # c\n  b: 2\n");
    }
}
