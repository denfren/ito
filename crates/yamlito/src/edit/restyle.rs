use crate::SyntaxTree;
use crate::ast::{AstNode, Scalar, ScalarStyle};
use crate::edit::EditError;
use crate::edit::handle::{node_path, relocate};
use crate::edit::reparse::{Compare, Patch, replace_text};
use crate::quoting::ScalarText;
use crate::quoting::{as_double_quoted, as_plain_scalar, as_single_quoted};
use crate::syntax::{SyntaxKind, SyntaxNode};

pub fn set_scalar_style(
    tree: &mut SyntaxTree,
    node: &SyntaxNode,
    style: ScalarStyle,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "set_scalar_style";
    if node.kind() != SyntaxKind::SCALAR {
        return Err(EditError::wrong_kind(node, &[itocore::NodeKind::Scalar]));
    }
    let node = live(tree, node)?;
    let scalar = Scalar::cast(node.clone()).ok_or(EditError::StaleTarget)?;
    let token = scalar
        .token()
        .ok_or_else(|| EditError::unrepresentable(OPERATION, "the scalar has no text"))?;
    if matches!(
        scalar.style(),
        Some(ScalarStyle::Literal | ScalarStyle::Folded)
    ) {
        return Err(EditError::unrepresentable(
            OPERATION,
            "a block scalar has no other style to be written in",
        ));
    }
    let decoded = scalar.decoded_text().map_err(|e| {
        EditError::unrepresentable(OPERATION, format!("the scalar does not decode ({e})"))
    })?;
    let text = match style {
        ScalarStyle::Plain => as_plain_scalar(&decoded).map(str::to_string),
        ScalarStyle::SingleQuoted => as_single_quoted(&decoded),
        ScalarStyle::DoubleQuoted => Some(as_double_quoted(&decoded)),
        ScalarStyle::Literal | ScalarStyle::Folded => {
            return Err(EditError::InvalidInput(itocore::InvalidInput::new(
                itocore::InputKind::Options,
                "a scalar is restyled to plain, single-quoted or double-quoted",
            )));
        }
    }
    .ok_or_else(|| {
        EditError::unrepresentable(
            OPERATION,
            format!(
                "the string {decoded:?} cannot be written {}",
                match style {
                    ScalarStyle::Plain => "plain",
                    _ => "in single quotes",
                }
            ),
        )
    })?;
    if token.text() == text {
        return Ok(node);
    }
    let range = token.text_range();
    let path = node_path(&node, false);
    replace_text(
        tree,
        vec![Patch::replace_range(
            usize::from(range.start())..usize::from(range.end()),
            text,
        )],
        |old, new| {
            Compare::same(old, new)?;
            relocate(
                new,
                &path,
                false,
                |n| n.kind() == SyntaxKind::SCALAR,
                "the scalar",
            )
        },
    )
}

pub(super) use crate::edit::handle::live;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    fn scalar_at(tree: &SyntaxTree, text: &str) -> SyntaxNode {
        tree.root()
            .descendants()
            .filter_map(Scalar::cast)
            .find(|s| s.token().is_some_and(|t| t.text() == text))
            .map(|s| s.syntax().clone())
            .unwrap_or_else(|| panic!("no scalar {text:?}"))
    }

    fn restyle(src: &str, at: &str, style: ScalarStyle) -> Result<String, EditError> {
        let mut tree = crate::parse(src).unwrap();
        let node = scalar_at(&tree, at);
        set_scalar_style(&mut tree, &node, style).map(|live| {
            assert_eq!(live.kind(), SyntaxKind::SCALAR);
            tree.emit()
        })
    }

    #[test]
    fn every_pair_of_styles() {
        use ScalarStyle::*;
        assert_eq!(
            restyle("k: 'it''s' # c\n", "'it''s'", DoubleQuoted).unwrap(),
            "k: \"it's\" # c\n"
        );
        assert_eq!(
            restyle("k: \"it's\"\n", "\"it's\"", SingleQuoted).unwrap(),
            "k: 'it''s'\n"
        );
        assert_eq!(restyle("k: 'a b'\n", "'a b'", Plain).unwrap(), "k: a b\n");
        assert_eq!(
            restyle("k: a b\n", "a b", SingleQuoted).unwrap(),
            "k: 'a b'\n"
        );
        assert_eq!(restyle("k: a\n", "a", DoubleQuoted).unwrap(), "k: \"a\"\n");
    }

    #[test]
    fn properties_and_trivia_stay() {
        let out = restyle(
            "k: &x !t 'v'   # c\nr: *x\n",
            "'v'",
            ScalarStyle::DoubleQuoted,
        );
        assert_eq!(out.unwrap(), "k: &x !t \"v\"   # c\nr: *x\n");
    }

    #[test]
    fn already_in_the_style_is_no_change() {
        assert_eq!(
            restyle("k: 'a'\n", "'a'", ScalarStyle::SingleQuoted).unwrap(),
            "k: 'a'\n"
        );
    }

    #[test]
    fn a_style_that_cannot_hold_the_string_is_refused() {
        for (src, at, style) in [
            ("k: '42'\n", "'42'", ScalarStyle::Plain),
            ("k: 'true'\n", "'true'", ScalarStyle::Plain),
            ("k: \"a\\tb\"\n", "\"a\\tb\"", ScalarStyle::SingleQuoted),
            ("k: ' a'\n", "' a'", ScalarStyle::Plain),
        ] {
            let err = restyle(src, at, style).unwrap_err();
            assert!(
                matches!(err, EditError::Unrepresentable(_)),
                "{src:?}: {err}"
            );
        }
    }

    #[test]
    fn block_scalars_and_block_styles_are_refused() {
        let err = restyle("k: |\n  a\n", "|\n  a\n", ScalarStyle::DoubleQuoted).unwrap_err();
        assert!(matches!(err, EditError::Unrepresentable(_)), "{err}");
        let err = restyle("k: a\n", "a", ScalarStyle::Literal).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
    }

    #[test]
    fn wrong_kind_and_stale_target() {
        let mut tree = crate::parse("k:\n").unwrap();
        let null = tree
            .root()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::NULL_SCALAR)
            .unwrap();
        let err = set_scalar_style(&mut tree, &null, ScalarStyle::DoubleQuoted).unwrap_err();
        assert!(
            matches!(err, EditError::WrongKind(itocore::WrongKind { .. })),
            "{err}"
        );

        let other = crate::parse("[a, b, c, d]\n").unwrap();
        let foreign = scalar_at(&other, "d");
        let err = set_scalar_style(&mut tree, &foreign, ScalarStyle::DoubleQuoted).unwrap_err();
        assert_eq!(err, EditError::StaleTarget);
    }

    #[test]
    fn the_value_is_the_same_afterwards() {
        let mut tree = crate::parse("a: ['x', \"y\", z]\n").unwrap();
        let before = Value::from_tree(&tree).unwrap();
        for text in ["'x'", "\"y\"", "z"] {
            let node = scalar_at(&tree, text);
            set_scalar_style(&mut tree, &node, ScalarStyle::DoubleQuoted).unwrap();
        }
        assert_eq!(tree.emit(), "a: [\"x\", \"y\", \"z\"]\n");
        assert_eq!(Value::from_tree(&tree).unwrap(), before);
    }
}
