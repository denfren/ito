use rowan::NodeOrToken;

use crate::SyntaxTree;
use crate::ast::anchor_of;
use crate::edit::EditError;
use crate::edit::reparse::{Patch, line_ending, replace_text, text_of};
use crate::edit::restyle::live;
use crate::shared::start_of;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use itocore::NodeKind;

pub fn set_anchor(tree: &mut SyntaxTree, node: &SyntaxNode, name: &str) -> Result<(), EditError> {
    const OPERATION: &str = "set_anchor";
    check_name(name)?;
    let node = target(tree, node, OPERATION)?;
    let wanted = format!("&{name}");
    let existing = anchor_of(&node);
    let mut expected = Expected::Add(wanted.clone());
    let patch = match &existing {
        Some(anchor) => {
            if anchor.token().text() == wanted {
                return Ok(());
            }
            let range = anchor.text_range();
            expected = Expected::Replace(anchor.token().clone(), wanted.clone());
            Patch::replace_range(usize::from(range.start())..usize::from(range.end()), wanted)
        }
        None => insertion(tree, &node, &wanted)?,
    };
    apply(tree, &node, patch, expected, Some(name))
}

pub fn remove_anchor(tree: &mut SyntaxTree, node: &SyntaxNode) -> Result<(), EditError> {
    const OPERATION: &str = "remove_anchor";
    let node = target(tree, node, OPERATION)?;
    let Some(anchor) = anchor_of(&node) else {
        return Ok(());
    };
    let src = text_of(tree);
    let range = anchor.text_range();
    let (mut start, mut end) = (usize::from(range.start()), usize::from(range.end()));
    let blank = |c: char| c == ' ' || c == '\t';
    let line_start = src[..start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let before_blank = src[line_start..start].chars().all(blank);
    let after = &src[end..];
    let spaces = after.len() - after.trim_start_matches(blank).len();
    let rest = &after[spaces..];
    let at_line_end = rest.is_empty() || rest.starts_with(['\n', '\r']);
    if before_blank && at_line_end {
        start = line_start;
        end += spaces;
        let eol = &src[end..];
        end += if eol.starts_with("\r\n") {
            2
        } else if eol.starts_with(['\n', '\r']) {
            1
        } else {
            0
        };
    } else if at_line_end || rest.starts_with('#') {
        let back = src[..start].len() - src[..start].trim_end_matches(blank).len();
        if rest.starts_with('#') {
            end += spaces;
        } else {
            start -= back;
        }
    } else {
        end += spaces;
    }
    apply(
        tree,
        &node,
        Patch::replace_range(start..end, String::new()),
        Expected::Remove(anchor.token().clone()),
        None,
    )
}

fn check_name(name: &str) -> Result<(), EditError> {
    if name.is_empty() {
        return Err(EditError::InvalidInput(itocore::InvalidInput::name(
            name,
            "an anchor name must not be empty",
        )));
    }
    if let Some(c) = name
        .chars()
        .find(|c| c.is_whitespace() || c.is_control() || ",[]{}".contains(*c))
    {
        return Err(EditError::InvalidInput(itocore::InvalidInput::name(
            name,
            format!(
                "an anchor name must not contain {c:?} (white space, control characters and \
                 `,[]{{}}` are not allowed)"
            ),
        )));
    }
    Ok(())
}

fn target(
    tree: &SyntaxTree,
    node: &SyntaxNode,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    match node.kind() {
        SyntaxKind::SCALAR
        | SyntaxKind::BLOCK_MAPPING
        | SyntaxKind::BLOCK_SEQUENCE
        | SyntaxKind::FLOW_MAPPING
        | SyntaxKind::FLOW_SEQUENCE => live(tree, node),

        SyntaxKind::NULL_SCALAR if operation == "remove_anchor" => live(tree, node),
        SyntaxKind::NULL_SCALAR if anchor_of(node).is_some() => live(tree, node),
        _ => Err(EditError::wrong_kind(
            node,
            &[NodeKind::Scalar, NodeKind::Mapping, NodeKind::Sequence],
        )),
    }
}

fn insertion(tree: &SyntaxTree, node: &SyntaxNode, wanted: &str) -> Result<Patch, EditError> {
    let first = first_token(node).ok_or_else(|| {
        EditError::unrepresentable(
            "set_anchor",
            "an empty value has no text to put an anchor on",
        )
    })?;

    let front = properties_front(node).unwrap_or_else(|| first.clone());
    let at = start_of(&front);
    let block = node.kind().is_block_collection();
    if !block {
        return Ok(Patch::insert(at, format!("{wanted} ")));
    }
    let (prev, same_line) = previous_significant(&front);
    match prev {
        Some(p)
            if matches!(
                p.kind(),
                SyntaxKind::COLON
                    | SyntaxKind::DASH
                    | SyntaxKind::QUESTION
                    | SyntaxKind::DIRECTIVES_END
            ) =>
        {
            if same_line {
                return Err(EditError::unrepresentable(
                    "set_anchor",
                    "the collection starts on the line of its `- `, where an anchor would be its \
                     first key's; move the value to the next line first",
                ));
            }
            Ok(Patch::insert(
                usize::from(p.text_range().end()),
                format!(" {wanted}"),
            ))
        }
        Some(_) => Err(EditError::unrepresentable(
            "set_anchor",
            "no place for the anchor in front of this collection",
        )),
        None => {
            let src = text_of(tree);
            let line_start = src[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1);
            let indent = &src[line_start..at];
            Ok(Patch::insert(
                at,
                format!("{wanted}{}{indent}", line_ending(&src)),
            ))
        }
    }
}

fn first_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| !t.kind().is_trivia())
}

fn properties_front(node: &SyntaxNode) -> Option<SyntaxToken> {
    let mut front = None;
    let mut prev = node.prev_sibling_or_token();
    while let Some(el) = prev {
        match el {
            NodeOrToken::Token(t) if t.kind().is_trivia() => prev = t.prev_sibling_or_token(),
            NodeOrToken::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => {
                front = n
                    .descendants_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .find(|t| !t.kind().is_trivia());
                prev = n.prev_sibling_or_token();
            }
            _ => break,
        }
    }
    front
}

fn previous_significant(token: &SyntaxToken) -> (Option<SyntaxToken>, bool) {
    let mut same_line = true;
    let mut cur = token.prev_token();
    while let Some(t) = cur {
        match t.kind() {
            SyntaxKind::NEWLINE => same_line = false,
            k if k.is_trivia() => {}

            _ => return (Some(t), same_line),
        }
        cur = t.prev_token();
    }
    (None, false)
}

enum Expected {
    Add(String),
    Replace(SyntaxToken, String),
    Remove(SyntaxToken),
}

fn significant(root: &SyntaxNode) -> Vec<(SyntaxKind, String)> {
    root.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

fn comments(root: &SyntaxNode) -> Vec<String> {
    root.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind() == SyntaxKind::COMMENT)
        .map(|t| t.text().to_string())
        .collect()
}

fn nth_node(root: &SyntaxNode, n: usize) -> Option<SyntaxNode> {
    root.descendants()
        .filter(|d| d.kind() != SyntaxKind::NODE_PROPERTIES)
        .nth(n)
}

fn apply(
    tree: &mut SyntaxTree,
    node: &SyntaxNode,
    patch: Patch,
    expected: Expected,
    name: Option<&str>,
) -> Result<(), EditError> {
    let ordinal = tree
        .root()
        .descendants()
        .filter(|d| d.kind() != SyntaxKind::NODE_PROPERTIES)
        .position(|d| &d == node)
        .ok_or(EditError::StaleTarget)?;
    let kind = node.kind();
    let name = name.map(str::to_string);
    replace_text(tree, vec![patch], move |old, new| {
        let mut want = significant(old);
        let at = |t: &SyntaxToken| {
            old.descendants_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .filter(|t| !t.kind().is_trivia())
                .position(|o| &o == t)
        };
        match &expected {
            Expected::Add(text) => {
                let new_tokens = significant(new);
                let pos = want
                    .iter()
                    .zip(&new_tokens)
                    .position(|(a, b)| a != b)
                    .unwrap_or(want.len());
                want.insert(pos, (SyntaxKind::ANCHOR, text.clone()));
            }
            Expected::Replace(token, text) => {
                let pos = at(token).ok_or("the anchor is not part of the tree")?;
                want[pos] = (SyntaxKind::ANCHOR, text.clone());
            }
            Expected::Remove(token) => {
                let pos = at(token).ok_or("the anchor is not part of the tree")?;
                want.remove(pos);
            }
        }
        if significant(new) != want {
            return Err("the edit would change more than the anchor".to_string());
        }
        if comments(old) != comments(new) {
            return Err("the edit would lose or move a comment".to_string());
        }
        let live = nth_node(new, ordinal).filter(|n| n.kind() == kind);
        let live = live.ok_or("the node is not where it was")?;
        let found = anchor_of(&live).map(|a| a.name().to_string());
        if found != name {
            return Err(format!(
                "the node would carry the anchor {found:?} instead of {name:?}"
            ));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    fn nth(tree: &SyntaxTree, kind: SyntaxKind, n: usize) -> SyntaxNode {
        tree.root()
            .descendants()
            .filter(|d| d.kind() == kind)
            .nth(n)
            .unwrap_or_else(|| panic!("no {kind:?} #{n}"))
    }

    fn set(src: &str, kind: SyntaxKind, n: usize, name: &str) -> Result<String, EditError> {
        let mut tree = crate::parse(src).unwrap();
        let node = nth(&tree, kind, n);
        set_anchor(&mut tree, &node, name).map(|()| tree.emit())
    }

    fn remove(src: &str, kind: SyntaxKind, n: usize) -> Result<String, EditError> {
        let mut tree = crate::parse(src).unwrap();
        let node = nth(&tree, kind, n);
        remove_anchor(&mut tree, &node).map(|()| tree.emit())
    }

    use SyntaxKind::{BLOCK_MAPPING, BLOCK_SEQUENCE, FLOW_SEQUENCE, SCALAR};

    #[test]
    fn a_scalar_gets_an_anchor_in_front_of_it() {
        assert_eq!(set("k: v # c\n", SCALAR, 1, "a").unwrap(), "k: &a v # c\n");
        assert_eq!(set("k: v\n", SCALAR, 1, "a").unwrap(), "k: &a v\n");
        assert_eq!(set("- 'x'\n", SCALAR, 0, "a").unwrap(), "- &a 'x'\n");
        assert_eq!(
            set("k: |\n  t\n", SCALAR, 1, "a").unwrap(),
            "k: &a |\n  t\n"
        );
    }

    #[test]
    fn a_tag_stays_next_to_its_value() {
        assert_eq!(set("k: !t v\n", SCALAR, 1, "a").unwrap(), "k: &a !t v\n");
    }

    #[test]
    fn a_flow_collection_gets_one() {
        assert_eq!(
            set("k: [1, 2]\n", FLOW_SEQUENCE, 0, "a").unwrap(),
            "k: &a [1, 2]\n"
        );
    }

    #[test]
    fn a_block_collection_gets_it_on_the_line_of_its_key_or_dash() {
        assert_eq!(
            set("k:\n  a: 1\n", BLOCK_MAPPING, 1, "a").unwrap(),
            "k: &a\n  a: 1\n"
        );
        assert_eq!(
            set("k: # c\n  - 1\n", BLOCK_SEQUENCE, 0, "a").unwrap(),
            "k: &a # c\n  - 1\n"
        );
        assert_eq!(
            set("-\n  a: 1\n", BLOCK_MAPPING, 0, "a").unwrap(),
            "- &a\n  a: 1\n"
        );
        assert_eq!(
            set("---\na: 1\n", BLOCK_MAPPING, 0, "a").unwrap(),
            "--- &a\na: 1\n"
        );
    }

    #[test]
    fn a_document_root_without_a_marker_gets_a_line_of_its_own() {
        assert_eq!(set("a: 1\n", BLOCK_MAPPING, 0, "r").unwrap(), "&r\na: 1\n");
        assert_eq!(
            set("a: 1\r\n", BLOCK_MAPPING, 0, "r").unwrap(),
            "&r\r\na: 1\r\n"
        );
    }

    #[test]
    fn a_compact_collection_is_refused() {
        let err = set("- a: 1\n", BLOCK_MAPPING, 0, "a").unwrap_err();
        assert!(matches!(err, EditError::Unrepresentable(_)), "{err}");
        assert!(err.to_string().contains("next line"), "{err}");
    }

    #[test]
    fn a_name_is_replaced() {
        assert_eq!(
            set("k: &a v\nr: *a\n", SCALAR, 1, "b").unwrap(),
            "k: &b v\nr: *a\n"
        );
        assert_eq!(set("k: &a v\n", SCALAR, 1, "a").unwrap(), "k: &a v\n");
    }

    #[test]
    fn bad_names_are_refused() {
        for name in ["", "a b", "a,b", "a]", "a\n"] {
            let err = set("k: v\n", SCALAR, 1, name).unwrap_err();
            assert!(matches!(err, EditError::InvalidInput(_)), "{name:?}: {err}");
        }
    }

    #[test]
    fn an_alias_and_an_empty_value_are_refused() {
        let err = set("a: &x 1\nb: *x\n", SyntaxKind::ALIAS_NODE, 0, "y").unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );
        let err = set("k:\n", SyntaxKind::NULL_SCALAR, 0, "y").unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );
    }

    #[test]
    fn removal_takes_the_white_space_that_set_it_apart() {
        assert_eq!(remove("k: &a v\n", SCALAR, 1).unwrap(), "k: v\n");
        assert_eq!(
            remove("k: &a # c\n  x: 1\n", BLOCK_MAPPING, 1).unwrap(),
            "k: # c\n  x: 1\n"
        );
        assert_eq!(
            remove("k: &a\n  x: 1\n", BLOCK_MAPPING, 1).unwrap(),
            "k:\n  x: 1\n"
        );
        assert_eq!(remove("&r\na: 1\n", BLOCK_MAPPING, 0).unwrap(), "a: 1\n");
        assert_eq!(
            remove("--- &r\na: 1\n", BLOCK_MAPPING, 0).unwrap(),
            "---\na: 1\n"
        );
        assert_eq!(remove("k: &a !t v\n", SCALAR, 1).unwrap(), "k: !t v\n");
    }

    #[test]
    fn removing_nothing_is_no_change() {
        assert_eq!(remove("k: v\n", SCALAR, 1).unwrap(), "k: v\n");
    }

    #[test]
    fn an_anchor_in_use_can_go_and_the_decoder_says_so() {
        let mut tree = crate::parse("a: &x 1\nb: *x\n").unwrap();
        let node = nth(&tree, SCALAR, 1);
        remove_anchor(&mut tree, &node).unwrap();
        assert_eq!(tree.emit(), "a: 1\nb: *x\n");
        assert!(Value::from_tree(&tree).is_err());
    }

    #[test]
    fn it_decodes_afterwards_and_removal_gives_the_value_back() {
        let mut tree = crate::parse("k: [1, 2]\nj: v\n").unwrap();
        let before = Value::from_tree(&tree).unwrap();
        let node = nth(&tree, FLOW_SEQUENCE, 0);
        set_anchor(&mut tree, &node, "s").unwrap();
        assert!(Value::from_tree(&tree).is_ok());
        let node = nth(&tree, FLOW_SEQUENCE, 0);
        remove_anchor(&mut tree, &node).unwrap();
        assert_eq!(Value::from_tree(&tree).unwrap(), before);
        assert_eq!(tree.emit(), "k: [1, 2]\nj: v\n");
    }

    #[test]
    fn a_stale_node_is_refused() {
        let mut tree = crate::parse("k: v\n").unwrap();
        let other = crate::parse("[a, b, c, d]\n").unwrap();
        let foreign = nth(&other, SCALAR, 3);
        assert_eq!(
            set_anchor(&mut tree, &foreign, "a"),
            Err(EditError::StaleTarget)
        );
    }
}
