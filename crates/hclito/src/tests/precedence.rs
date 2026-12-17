use crate::ast::{Expr, ExprTree};

fn shape(e: &Expr) -> String {
    match e {
        Expr::Literal(l) => l.text(),
        Expr::Variable(v) => v.name(),
        Expr::Binary(b) => {
            let lhs = b.lhs().expect("binary lhs");
            let rhs = b.rhs().expect("binary rhs");
            let op = b.op().expect("binary operator");
            format!("({} {} {})", shape(&lhs), op.text(), shape(&rhs))
        }
        Expr::Unary(u) => {
            let operand = u.operand().expect("unary operand");
            format!("({}{})", u.op().text(), shape(&operand))
        }
        Expr::Conditional(c) => {
            let cond = c.condition().expect("conditional condition");
            let if_true = c.if_true().expect("conditional true branch");
            let if_false = c.if_false().expect("conditional false branch");
            format!(
                "({} ? {} : {})",
                shape(&cond),
                shape(&if_true),
                shape(&if_false)
            )
        }
        Expr::Attr(a) => {
            let object = a.object().expect("attribute object");
            format!("({}.{})", shape(&object), a.name().expect("attribute name"))
        }
        Expr::Paren(p) => {
            let inner = p.inner().expect("parenthesized expression");
            format!("(paren {})", shape(&inner))
        }
        other => panic!("unhandled expression shape: {other:?}"),
    }
}

fn parse_shape(src: &str) -> String {
    let tree = ExprTree::parse(src);
    assert!(tree.errors().is_empty(), "{src}: {:?}", tree.errors());
    shape(
        &tree
            .expr()
            .unwrap_or_else(|| panic!("{src}: no expression")),
    )
}

#[test]
fn one_expression_per_adjacent_precedence_pair() {
    for (src, want) in [
        ("a || b && c", "(a || (b && c))"),
        ("a && b == c", "(a && (b == c))"),
        ("a == b < c", "(a == (b < c))"),
        ("a < b + c", "(a < (b + c))"),
        ("a + b * c", "(a + (b * c))"),
    ] {
        assert_eq!(parse_shape(src), want, "{src}");
    }
}

#[test]
fn binary_operators_are_left_associative() {
    for (src, want) in [
        ("a - b - c", "((a - b) - c)"),
        ("a / b * c", "((a / b) * c)"),
        ("a || b || c", "((a || b) || c)"),
        ("a == b != c", "((a == b) != c)"),
    ] {
        assert_eq!(parse_shape(src), want, "{src}");
    }
}

#[test]
fn unary_binds_tighter_than_binary_but_looser_than_postfix() {
    for (src, want) in [
        ("-a.b", "(-(a.b))"),
        ("!a == b", "((!a) == b)"),
        ("-a * b", "((-a) * b)"),
        ("!a && b", "((!a) && b)"),
        ("- -a", "(-(-a))"),
        ("-(a + b)", "(-(paren (a + b)))"),
    ] {
        assert_eq!(parse_shape(src), want, "{src}");
    }
}

#[test]
fn conditional_is_right_associative_and_looser_than_binary() {
    for (src, want) in [
        ("a ? b : c ? d : e", "(a ? b : (c ? d : e))"),
        ("a ? b ? c : d : e", "(a ? (b ? c : d) : e)"),
        ("a || b ? c : d && e", "((a || b) ? c : (d && e))"),
    ] {
        assert_eq!(parse_shape(src), want, "{src}");
    }
}
