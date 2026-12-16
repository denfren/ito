use crate::ast::{Expr, ExprTree, Item, Part, Template};
use crate::{
    DecodeOptions, Document, DuplicateKeys, ParseOptions, SyntaxKind, Value, ValueErrorKind, parse,
};
use pretty_assertions::assert_eq;

fn expr(src: &str) -> Expr {
    ExprTree::parse(src)
        .expr()
        .unwrap_or_else(|| panic!("{src:?} has no expression"))
}

#[test]
fn attribute_and_block_views_name_and_locate_what_is_written() {
    let src = "a = 1\nblk \"x\" \"y\" {\n  b = 2\n}\n";
    let doc = Document::parse_recover(src);
    let items: Vec<Item> = doc.body().items().collect();
    assert_eq!(items.len(), 2);

    let Item::Attribute(a) = &items[0] else {
        panic!("an attribute")
    };
    assert_eq!(a.name(), "a");
    assert_eq!(a.name_token().text(), "a");
    assert_eq!(a.name_token().kind(), SyntaxKind::IDENT);
    assert_eq!(a.value().unwrap().text(), "1");
    assert_eq!(&src[a.range()], "a = 1");
    assert_eq!(usize::from(a.text_range().start()), 0);
    assert_eq!(usize::from(a.text_range().end()), 5);

    let Item::Block(b) = &items[1] else {
        panic!("a block")
    };
    assert_eq!(b.ident(), "blk");
    assert_eq!(b.ident_token().text(), "blk");
    assert_eq!(b.labels().count(), 2);
    assert_eq!(b.range().start, 6);
    assert_eq!(usize::from(b.text_range().start()), 6);
    let inner = b.body().unwrap();
    assert_eq!(inner.attributes_named("b").count(), 1);
    assert_eq!(inner.attributes_named("zz").count(), 0);
}

#[test]
fn text_range_agrees_with_range_on_every_view_of_a_nested_value() {
    let src = "pad = 0\nobj = { k = [1, 2] }\n";
    let doc = Document::parse_recover(src);
    let raw = doc
        .body()
        .attributes_named("obj")
        .next()
        .unwrap()
        .value()
        .unwrap();
    assert_eq!(&src[raw.range()], "{ k = [1, 2] }");
    assert_eq!(usize::from(raw.text_range().start()), raw.range().start);
    let tree = raw.parse();
    let Expr::Object(o) = tree.expr().unwrap() else {
        panic!("an object")
    };
    let item = o.items().next().unwrap();
    assert_eq!(&src[item.range()], "k = [1, 2]");
    assert_eq!(usize::from(item.text_range().end()), item.range().end);
    let Expr::Tuple(t) = item.value().unwrap() else {
        panic!("a tuple")
    };
    assert_eq!(&src[t.range()], "[1, 2]");
    assert_eq!(usize::from(t.text_range().start()), t.range().start);
}

#[test]
fn every_view_with_a_range_has_the_same_text_range() {
    let src = "blk \"lbl\" {\n  a = \"x ${y} z\"\n}\n";
    let doc = Document::parse_recover(src);
    let same = |r: std::ops::Range<usize>, t: crate::TextRange| {
        assert_eq!(
            (usize::from(t.start()), usize::from(t.end())),
            (r.start, r.end)
        );
    };
    let item = doc.body().items().next().unwrap();
    same(item.range(), item.text_range());
    let Item::Block(b) = item else {
        panic!("a block")
    };
    let label = b.labels().next().unwrap();
    same(label.range(), label.text_range());
    assert_eq!(label.text(), "\"lbl\"");
    assert_eq!(&src[label.range()], label.text());
    let attr = b.body().unwrap().attributes_named("a").next().unwrap();
    let raw = attr.value().unwrap();
    same(raw.range(), raw.text_range());
    let Some(Expr::String(s)) = raw.parse().expr() else {
        panic!("a string")
    };
    let Some(Part::Interpolation(seq)) = s.template().parts().nth(1) else {
        panic!("an interpolation")
    };
    same(seq.range(), seq.text_range());
    let node = doc
        .get(&[
            crate::Seg::key("blk"),
            crate::Seg::key("lbl"),
            crate::Seg::key("a"),
        ])
        .unwrap()
        .unwrap();
    same(node.range(), node.text_range());
}

#[test]
fn expression_views() {
    let Expr::Call(c) = expr("f(1, [2, 3], { a = 1 }, -x, (y))") else {
        panic!("a call")
    };
    assert_eq!(c.name(), "f");
    let args = c.args().collect::<Vec<_>>();
    assert_eq!(args.len(), 5);
    assert!(matches!(args[0], Expr::Literal(_)));
    assert!(matches!(args[1], Expr::Tuple(_)));
    assert!(matches!(args[2], Expr::Object(_)));
    assert!(matches!(args[3], Expr::Unary(_)));
    assert!(matches!(args[4], Expr::Paren(_)));

    let Expr::Literal(l) = &args[0] else {
        unreachable!()
    };
    assert_eq!(
        (l.text().as_str(), l.token().kind()),
        ("1", SyntaxKind::NUMBER)
    );

    let Expr::Tuple(t) = &args[1] else {
        unreachable!()
    };
    assert_eq!(t.elements().count(), 2);
    assert!(!t.is_multi_line());

    let Expr::Object(o) = &args[2] else {
        unreachable!()
    };
    assert!(!o.is_multi_line());
    let item = &o.items().next().unwrap();
    assert_eq!(item.key_string().as_deref(), Some("a"));
    assert!(item.key().is_some() && item.value().is_some());

    let Expr::Unary(u) = &args[3] else {
        unreachable!()
    };
    assert_eq!(u.op().kind(), SyntaxKind::MINUS);
    let Some(Expr::Variable(v)) = u.operand() else {
        panic!("a variable operand")
    };
    assert_eq!(v.name(), "x");

    let Expr::Paren(p) = &args[4] else {
        unreachable!()
    };
    assert!(matches!(p.inner(), Some(Expr::Variable(_))));
}

#[test]
fn multi_line_tuples_and_objects_say_so() {
    let Expr::Tuple(t) = expr("[\n  1,\n  2,\n]") else {
        panic!("a tuple")
    };
    assert!(t.is_multi_line());
    let Expr::Object(o) = expr("{\n  a = 1\n}") else {
        panic!("an object")
    };
    assert!(o.is_multi_line());
}

#[test]
fn expr_tree_entry_points() {
    let t = ExprTree::parse("1 + 2");
    assert!(t.errors().is_empty());
    assert_eq!(t.tree().emit(), "1 + 2");
    assert_eq!(t.base(), 0);
    assert!(matches!(t.expr(), Some(Expr::Binary(_))));

    let deep = "((((1))))";
    assert!(ExprTree::parse(deep).errors().is_empty());
    let shallow = ParseOptions::default().with_max_depth(2);
    let t = ExprTree::parse_with(deep, &shallow);
    assert!(!t.errors().is_empty());
    assert_eq!(t.tree().emit(), deep);

    let t = ExprTree::parse_in_template("a +\n b");
    assert!(t.errors().is_empty(), "{:?}", t.errors());
    assert!(matches!(t.expr(), Some(Expr::Binary(_))));
    assert!(!ExprTree::parse("a +\n b").errors().is_empty());
}

#[test]
fn template_sequences_expose_their_inside() {
    let text = "\"a ${x + 1} b %{ if y }c%{ endif } ${~ z ~}\"";
    let t = Template::parse(text, crate::ast::TemplateKind::Quoted);
    assert!(t.errors().is_empty(), "{:?}", t.errors());
    let seqs: Vec<_> = t
        .parts()
        .filter_map(|p| match p {
            Part::Interpolation(s) | Part::Directive(s) => Some(s),
            Part::Literal(_) => None,
        })
        .collect();
    assert_eq!(seqs.len(), 4);

    assert_eq!(seqs[0].raw().unwrap().text(), "x + 1");
    assert!(!seqs[0].strips());
    assert!(matches!(
        seqs[0].expr().unwrap().expr(),
        Some(Expr::Binary(_))
    ));
    assert!(seqs[0].expr_with(&ParseOptions::default()).is_some());

    let d = seqs[1].directive();
    assert_eq!(d.keyword, "if");
    assert!(d.errors.is_empty());
    assert!(matches!(
        seqs[1].directive_expr().unwrap().expr(),
        Some(Expr::Variable(_))
    ));
    assert!(
        seqs[1]
            .directive_expr_with(&ParseOptions::default())
            .is_some()
    );

    assert_eq!(seqs[2].directive().keyword, "endif");
    assert!(seqs[2].directive_expr().is_none());

    assert!(seqs[3].strips());
    assert_eq!(seqs[3].raw().unwrap().text().trim(), "z");

    let r = seqs[0].range();
    assert_eq!(&text[r.clone()], "${x + 1}");
    assert_eq!(usize::from(seqs[0].text_range().start()), r.start);
    assert_eq!(&text[seqs[3].range()], "${~ z ~}");
}

#[test]
fn an_empty_interpolation_has_no_expression() {
    let t = Template::parse("\"${}\"", crate::ast::TemplateKind::Quoted);
    let Some(Part::Interpolation(s)) = t.parts().next() else {
        panic!("an interpolation")
    };
    assert!(s.raw().is_none());
    assert!(s.expr().is_none());

    assert!(t.errors().is_empty());
    let d = Document::parse_recover("a = \"${}\"\n");
    assert!(
        d.diagnostics()
            .iter()
            .any(|e| e.message == "empty interpolation")
    );
}

fn body_node(tree: &crate::SyntaxTree) -> crate::ast::Node {
    crate::ast::Node::Body(crate::ast::root(tree).body())
}

#[test]
fn the_with_forms_carry_decode_options_through_each_entry_point() {
    let src = "a = 1\na = 2\n";
    let last = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    let want = Value::from_iter([("a", 2)]);

    let tree = parse(src).unwrap();
    assert!(Value::from_tree(&tree).is_err());
    assert_eq!(Value::from_tree_with(&tree, &last).unwrap(), want);
    assert_eq!(
        Value::from_node_with(&body_node(&tree), &last).unwrap(),
        want
    );
    assert_eq!(
        Value::from_node(&body_node(&tree)).unwrap_err().kind,
        ValueErrorKind::DuplicateKey
    );

    let doc = Document::parse_recover("a = [[[1]]]\n");
    let raw = doc
        .body()
        .attributes_named("a")
        .next()
        .unwrap()
        .value()
        .unwrap();
    assert!(Value::from_raw(&raw).is_ok());

    let shallow = crate::ParseOptions::default().with_max_depth(2);
    let doc = Document::parse_recover_with("a = [[[1]]]\n", &shallow);
    let raw = doc.body().attributes().next().unwrap().value().unwrap();
    assert_eq!(
        Value::from_raw_with(&raw, &DecodeOptions::default())
            .unwrap_err()
            .kind,
        ValueErrorKind::DepthLimit { max_depth: 2 }
    );
}

#[test]
fn syntax_kind_classes() {
    use SyntaxKind::*;
    for k in [WHITESPACE, NEWLINE, COMMENT] {
        assert!(k.is_trivia(), "{k:?}");
        assert!(k.is_token(), "{k:?}");
    }
    for k in [IDENT, NUMBER, L_BRACE, EQ, STRING, RAW, ERROR] {
        assert!(k.is_token() && !k.is_node() && !k.is_trivia(), "{k:?}");
    }
    for k in [
        ROOT,
        BODY,
        ATTRIBUTE,
        BLOCK,
        BINARY_EXPR,
        TUPLE_EXPR,
        INTERPOLATION,
    ] {
        assert!(k.is_node() && !k.is_token(), "{k:?}");
    }
    for k in [
        LITERAL_EXPR,
        VARIABLE_EXPR,
        STRING_EXPR,
        CALL_EXPR,
        BINARY_EXPR,
        FOR_EXPR,
    ] {
        assert!(k.is_expr(), "{k:?}");
    }
    for k in [BODY, ATTRIBUTE, BLOCK, IDENT, OBJECT_ITEM] {
        assert!(!k.is_expr(), "{k:?}");
    }
}

#[test]
fn traversal_views_name_their_object_and_step() {
    let Expr::Attr(a) = expr("var.x") else {
        panic!()
    };
    assert_eq!(a.name().as_deref(), Some("x"));
    assert!(matches!(a.object(), Some(Expr::Variable(v)) if v.name() == "var"));

    let Expr::Index(i) = expr("m[\"k\"]") else {
        panic!()
    };
    assert!(matches!(i.object(), Some(Expr::Variable(_))));
    assert!(matches!(i.index(), Some(Expr::String(_))));

    let Expr::LegacyIndex(l) = expr("xs.0") else {
        panic!()
    };
    assert_eq!(l.index().as_deref(), Some("0"));
    assert!(l.object().is_some());

    let Expr::Splat(s) = expr("xs[*]") else {
        panic!()
    };
    assert!(s.is_full() && s.object().is_some());
    let Expr::Splat(s) = expr("xs.*") else {
        panic!()
    };
    assert!(!s.is_full());
}

#[test]
fn binary_and_conditional_views_name_their_parts() {
    let Expr::Binary(b) = expr("1 + x") else {
        panic!()
    };
    assert_eq!(b.op().unwrap().text(), "+");
    assert!(matches!(b.lhs(), Some(Expr::Literal(_))));
    assert!(matches!(b.rhs(), Some(Expr::Variable(_))));

    let Expr::Conditional(c) = expr("a ? \"y\" : null") else {
        panic!()
    };
    assert!(matches!(c.condition(), Some(Expr::Variable(_))));
    assert!(matches!(c.if_true(), Some(Expr::String(_))));
    assert!(matches!(c.if_false(), Some(Expr::Literal(_))));
}

#[test]
fn template_parts_decode_the_literal_runs() {
    use crate::value::{TemplatePiece, template_parts};
    let Expr::String(s) = expr(r#""a\n$${x}${y}%{ if z }b%{ endif }""#) else {
        panic!()
    };
    let parts = template_parts(&s.template()).unwrap();
    assert_eq!(parts[0], TemplatePiece::Text("a\n${x}".into()));
    assert!(matches!(parts[1], TemplatePiece::Interpolation(_)));
    assert!(matches!(parts[2], TemplatePiece::Directive(_)));
    assert_eq!(parts[3], TemplatePiece::Text("b".into()));
    assert!(matches!(parts[4], TemplatePiece::Directive(_)));
    assert_eq!(parts.len(), 5);
}

#[test]
fn for_expressions_name_their_parts() {
    let Expr::For(f) = expr("[for k, v in var.m : upper(v) if k != \"x\"]") else {
        panic!("a for expression")
    };
    assert!(!f.is_object());
    assert_eq!(f.vars(), (Some("k".into()), Some("v".into())));
    assert!(matches!(f.collection(), Some(Expr::Attr(_))));
    assert!(matches!(f.result_key(), Some(Expr::Call(_))));
    assert!(f.result_value().is_none());
    assert!(f.condition().is_some());
    assert!(!f.is_grouped());

    let Expr::For(f) = expr("{for v in l : v => v...}") else {
        panic!("a for expression")
    };
    assert!(f.is_object());
    assert_eq!(f.vars(), (None, Some("v".into())));
    assert!(f.result_key().is_some() && f.result_value().is_some());
    assert!(f.is_grouped());
    assert!(f.condition().is_none());
}

#[test]
fn a_call_knows_whether_it_expands() {
    let Expr::Call(c) = expr("f(a, b...)") else {
        panic!("a call")
    };
    assert!(c.is_expanded());
    let Expr::Call(c) = expr("f(a, b)") else {
        panic!("a call")
    };
    assert!(!c.is_expanded());
}
