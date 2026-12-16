use std::ops::Range;

use rowan::NodeOrToken;

use crate::ParseOptions;
use crate::error::ParseError;
use crate::syntax::{SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxToken, SyntaxTree, TextRange};

pub use crate::template::DirectiveInfo;

pub(crate) mod comment;
pub(crate) mod dup;
pub(crate) mod get;
pub(crate) mod trivia;

pub use crate::error::{CommentError, CommentErrorKind, CommentSlot, KeyError};
pub use comment::{key_comment, leading_comment, trailing_comment};
pub use dup::{Duplicate, duplicates};
pub use get::{Node, Pick, children, get, get_with};
pub use trivia::{trivia_after, trivia_before, trivia_inside};

pub fn root(tree: &SyntaxTree) -> Root {
    Root::new(tree)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ctx {
    pub(crate) base: usize,
    pub(crate) opts: ParseOptions,
}

impl Ctx {
    pub(crate) fn root(opts: ParseOptions) -> Ctx {
        Ctx { base: 0, opts }
    }
}

pub(crate) fn text_range_of(r: Range<usize>) -> TextRange {
    itocore::text_range(r)
}

fn abs(ctx: &Ctx, r: rowan::TextRange) -> Range<usize> {
    ctx.base + usize::from(r.start())..ctx.base + usize::from(r.end())
}

fn abs_text_range(ctx: &Ctx, r: rowan::TextRange) -> TextRange {
    r + itocore::text_size(ctx.base)
}

macro_rules! node {
    ($(#[$m:meta])* $name:ident, $kind:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            node: SyntaxNode,
            ctx: Ctx,
        }

        impl $name {
            #[allow(dead_code)]
            pub(crate) fn cast(node: SyntaxNode, ctx: &Ctx) -> Option<Self> {
                (node.kind() == $kind).then(|| Self { node, ctx: *ctx })
            }

            pub fn syntax(&self) -> &SyntaxNode {
                &self.node
            }

            #[allow(dead_code)]
            pub(crate) fn ctx(&self) -> &Ctx {
                &self.ctx
            }

            pub fn range(&self) -> Range<usize> {
                abs(&self.ctx, self.node.text_range())
            }

            pub fn text_range(&self) -> TextRange {
                abs_text_range(&self.ctx, self.node.text_range())
            }
        }
    };
}

fn first_token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == kind)
}

node!(Root, ROOT);
node!(Body, BODY);
node!(Attribute, ATTRIBUTE);
node!(Block, BLOCK);

impl Root {
    pub fn new(tree: &SyntaxTree) -> Root {
        Root {
            node: tree.root().clone(),
            ctx: Ctx::root(*tree.parse_options()),
        }
    }

    pub fn body(&self) -> Body {
        self.node
            .children()
            .find_map(|n| Body::cast(n, &self.ctx))
            .expect("a document has a body")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]

pub enum Item {
    Attribute(Attribute),

    Block(Block),
}

impl Item {
    pub(crate) fn cast(node: SyntaxNode, ctx: &Ctx) -> Option<Self> {
        match node.kind() {
            ATTRIBUTE => Some(Self::Attribute(Attribute { node, ctx: *ctx })),
            BLOCK => Some(Self::Block(Block { node, ctx: *ctx })),
            _ => None,
        }
    }

    pub fn syntax(&self) -> &SyntaxNode {
        match self {
            Self::Attribute(a) => &a.node,
            Self::Block(b) => &b.node,
        }
    }

    pub fn range(&self) -> Range<usize> {
        match self {
            Self::Attribute(a) => a.range(),
            Self::Block(b) => b.range(),
        }
    }

    pub fn text_range(&self) -> TextRange {
        text_range_of(self.range())
    }
}

impl Body {
    pub fn items(&self) -> impl Iterator<Item = Item> {
        let ctx = self.ctx;
        self.node
            .children()
            .filter_map(move |n| Item::cast(n, &ctx))
    }

    pub fn attributes(&self) -> impl Iterator<Item = Attribute> {
        let ctx = self.ctx;
        self.node
            .children()
            .filter_map(move |n| Attribute::cast(n, &ctx))
    }

    pub fn blocks(&self) -> impl Iterator<Item = Block> {
        let ctx = self.ctx;
        self.node
            .children()
            .filter_map(move |n| Block::cast(n, &ctx))
    }

    pub fn attributes_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = Attribute> + 'a {
        self.attributes().filter(move |a| a.name() == name)
    }

    pub fn blocks_of_type<'a>(&'a self, ident: &'a str) -> impl Iterator<Item = Block> + 'a {
        self.blocks().filter(move |b| b.ident() == ident)
    }

    pub fn is_one_line(&self) -> bool {
        self.node.parent().is_some_and(|p| p.kind() == BLOCK)
            && !self
                .node
                .children_with_tokens()
                .any(|e| e.kind() == NEWLINE)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawExpr {
    token: SyntaxToken,
    ctx: Ctx,
}

impl RawExpr {
    pub fn token(&self) -> &SyntaxToken {
        &self.token
    }

    pub fn text(&self) -> &str {
        self.token.text()
    }

    pub fn range(&self) -> Range<usize> {
        abs(&self.ctx, self.token.text_range())
    }

    pub fn text_range(&self) -> TextRange {
        text_range_of(self.range())
    }

    pub fn parse(&self) -> ExprTree {
        self.parse_with(&self.ctx.opts)
    }

    pub fn parse_with(&self, o: &ParseOptions) -> ExprTree {
        ExprTree::parse_at(self.text(), self.range().start, false, o)
    }
}

impl Attribute {
    pub fn name_token(&self) -> SyntaxToken {
        first_token(&self.node, IDENT).expect("attribute has a name")
    }

    pub fn name(&self) -> String {
        self.name_token().text().to_string()
    }

    pub fn value(&self) -> Option<RawExpr> {
        first_token(&self.node, RAW).map(|token| RawExpr {
            token,
            ctx: self.ctx,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringLabel {
    token: SyntaxToken,
    ctx: Ctx,
}

impl StringLabel {
    pub fn text(&self) -> &str {
        self.token.text()
    }

    pub fn range(&self) -> Range<usize> {
        abs(&self.ctx, self.token.text_range())
    }

    pub fn text_range(&self) -> TextRange {
        text_range_of(self.range())
    }

    pub fn template(&self) -> Template {
        Template::parse_at(self.text(), false, self.range().start, &self.ctx.opts)
    }

    pub(crate) fn key_text(&self) -> Option<String> {
        self.template().key_text()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]

pub enum Label {
    Ident(SyntaxToken),

    String(StringLabel),
}

impl Label {
    pub fn text(&self) -> &str {
        match self {
            Self::Ident(t) => t.text(),
            Self::String(s) => s.text(),
        }
    }

    pub fn range(&self) -> Range<usize> {
        match self {
            Self::Ident(t) => {
                let r = t.text_range();
                usize::from(r.start())..usize::from(r.end())
            }
            Self::String(s) => s.range(),
        }
    }

    pub fn text_range(&self) -> TextRange {
        text_range_of(self.range())
    }

    pub(crate) fn key_text(&self) -> Option<String> {
        match self {
            Self::Ident(t) => Some(t.text().to_string()),
            Self::String(s) => s.key_text(),
        }
    }
}

impl Block {
    pub fn ident_token(&self) -> SyntaxToken {
        first_token(&self.node, IDENT).expect("block has a type")
    }

    pub fn ident(&self) -> String {
        self.ident_token().text().to_string()
    }

    pub fn labels(&self) -> impl Iterator<Item = Label> + use<> {
        let ctx = self.ctx;
        self.node
            .children_with_tokens()
            .take_while(|e| e.kind() != L_BRACE)
            .skip(1)
            .filter_map(move |e| match e {
                NodeOrToken::Token(t) if t.kind() == IDENT => Some(Label::Ident(t)),
                NodeOrToken::Token(t) if t.kind() == STRING => {
                    Some(Label::String(StringLabel { token: t, ctx }))
                }
                _ => None,
            })
    }

    pub fn body(&self) -> Option<Body> {
        self.node.children().find_map(|n| Body::cast(n, &self.ctx))
    }
}

#[derive(Debug, Clone)]
pub struct ExprTree {
    tree: SyntaxTree,
    ctx: Ctx,
    errors: Vec<ParseError>,
}

impl ExprTree {
    pub fn parse(text: &str) -> ExprTree {
        Self::parse_with(text, &ParseOptions::default())
    }

    pub fn parse_with(text: &str, o: &ParseOptions) -> ExprTree {
        Self::parse_at(text, 0, false, o)
    }

    pub fn parse_in_template(text: &str) -> ExprTree {
        Self::parse_in_template_with(text, &ParseOptions::default())
    }

    pub fn parse_in_template_with(text: &str, o: &ParseOptions) -> ExprTree {
        Self::parse_at(text, 0, true, o)
    }

    pub(crate) fn parse_at(text: &str, base: usize, nl_trivia: bool, o: &ParseOptions) -> ExprTree {
        let (tree, mut errors) = crate::expr::parse(text, nl_trivia, o);
        for e in &mut errors {
            e.offset += itocore::text_size(base);
        }
        ExprTree {
            tree,
            ctx: Ctx { base, opts: *o },
            errors,
        }
    }

    pub fn tree(&self) -> &SyntaxTree {
        &self.tree
    }

    pub fn base(&self) -> usize {
        self.ctx.base
    }

    pub(crate) fn ctx(&self) -> &Ctx {
        &self.ctx
    }

    pub fn errors(&self) -> &[ParseError] {
        &self.errors
    }

    pub fn expr(&self) -> Option<Expr> {
        self.tree
            .root()
            .children()
            .find_map(|n| Expr::cast(n, &self.ctx))
    }
}

node!(LiteralExpr, LITERAL_EXPR);
node!(VariableExpr, VARIABLE_EXPR);
node!(StringExpr, STRING_EXPR);
node!(HeredocExpr, HEREDOC_EXPR);
node!(TupleExpr, TUPLE_EXPR);
node!(ObjectExpr, OBJECT_EXPR);
node!(ObjectItem, OBJECT_ITEM);
node!(CallExpr, CALL_EXPR);
node!(IndexExpr, INDEX_EXPR);
node!(AttrExpr, ATTR_EXPR);
node!(LegacyIndexExpr, LEGACY_INDEX_EXPR);
node!(SplatExpr, SPLAT_EXPR);
node!(UnaryExpr, UNARY_EXPR);
node!(BinaryExpr, BINARY_EXPR);
node!(ConditionalExpr, CONDITIONAL_EXPR);
node!(ParenExpr, PAREN_EXPR);
node!(ForExpr, FOR_EXPR);

#[derive(Debug, Clone, PartialEq, Eq)]

pub enum Expr {
    Literal(LiteralExpr),

    Variable(VariableExpr),

    String(StringExpr),

    Heredoc(HeredocExpr),

    Tuple(TupleExpr),

    Object(ObjectExpr),

    Call(CallExpr),

    Index(IndexExpr),

    Attr(AttrExpr),

    LegacyIndex(LegacyIndexExpr),

    Splat(SplatExpr),

    Unary(UnaryExpr),

    Binary(BinaryExpr),

    Conditional(ConditionalExpr),

    Paren(ParenExpr),

    For(ForExpr),
}

macro_rules! expr_enum {
    ($($v:ident($t:ident) = $k:ident),* $(,)?) => {
        impl Expr {
            pub(crate) fn cast(node: SyntaxNode, ctx: &Ctx) -> Option<Self> {
                match node.kind() {
                    $($k => Some(Self::$v($t { node, ctx: *ctx })),)*
                    _ => None,
                }
            }

            pub fn syntax(&self) -> &SyntaxNode {
                match self { $(Self::$v(n) => &n.node,)* }
            }

            pub fn range(&self) -> Range<usize> {
                match self { $(Self::$v(n) => n.range(),)* }
            }

            pub fn text_range(&self) -> TextRange {
                match self { $(Self::$v(n) => n.text_range(),)* }
            }

            pub(crate) fn ctx(&self) -> &Ctx {
                match self { $(Self::$v(n) => &n.ctx,)* }
            }
        }
    };
}

expr_enum!(
    Literal(LiteralExpr) = LITERAL_EXPR,
    Variable(VariableExpr) = VARIABLE_EXPR,
    String(StringExpr) = STRING_EXPR,
    Heredoc(HeredocExpr) = HEREDOC_EXPR,
    Tuple(TupleExpr) = TUPLE_EXPR,
    Object(ObjectExpr) = OBJECT_EXPR,
    Call(CallExpr) = CALL_EXPR,
    Index(IndexExpr) = INDEX_EXPR,
    Attr(AttrExpr) = ATTR_EXPR,
    LegacyIndex(LegacyIndexExpr) = LEGACY_INDEX_EXPR,
    Splat(SplatExpr) = SPLAT_EXPR,
    Unary(UnaryExpr) = UNARY_EXPR,
    Binary(BinaryExpr) = BINARY_EXPR,
    Conditional(ConditionalExpr) = CONDITIONAL_EXPR,
    Paren(ParenExpr) = PAREN_EXPR,
    For(ForExpr) = FOR_EXPR,
);

fn expr_children(node: &SyntaxNode, ctx: &Ctx) -> impl Iterator<Item = Expr> + use<> {
    let ctx = *ctx;
    node.children().filter_map(move |n| Expr::cast(n, &ctx))
}

impl LiteralExpr {
    pub fn token(&self) -> SyntaxToken {
        self.node.first_token().expect("literal has a token")
    }

    pub fn text(&self) -> String {
        self.token().text().to_string()
    }
}

impl VariableExpr {
    pub fn name(&self) -> String {
        self.node
            .first_token()
            .map(|t| t.text().to_string())
            .unwrap_or_default()
    }
}

impl TupleExpr {
    pub fn elements(&self) -> impl Iterator<Item = Expr> + use<> {
        expr_children(&self.node, &self.ctx)
    }

    pub fn is_multi_line(&self) -> bool {
        self.node
            .children_with_tokens()
            .any(|e| e.kind() == NEWLINE)
    }
}

impl ObjectExpr {
    pub fn items(&self) -> impl Iterator<Item = ObjectItem> + use<> {
        let ctx = self.ctx;
        self.node
            .children()
            .filter_map(move |n| ObjectItem::cast(n, &ctx))
    }

    pub fn is_multi_line(&self) -> bool {
        self.node
            .children_with_tokens()
            .any(|e| e.kind() == NEWLINE)
    }
}

impl ObjectItem {
    pub fn key(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn value(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).nth(1)
    }

    pub fn key_string(&self) -> Option<String> {
        key_text(&self.key()?, false)
    }
}

fn key_text(e: &Expr, parenthesized: bool) -> Option<String> {
    match e {
        Expr::Variable(v) if !parenthesized => Some(v.name()),
        Expr::Literal(l) => Some(crate::scalar::literal_key(&l.text())),
        Expr::String(s) => s.template().key_text(),
        Expr::Paren(p) => key_text(&p.inner()?, true),
        _ => None,
    }
}

impl CallExpr {
    pub fn name(&self) -> String {
        self.node
            .children_with_tokens()
            .take_while(|e| e.kind() != L_PAREN)
            .filter_map(|e| e.into_token())
            .filter(|t| !t.kind().is_trivia())
            .map(|t| t.text().to_string())
            .collect()
    }

    pub fn args(&self) -> impl Iterator<Item = Expr> + use<> {
        expr_children(&self.node, &self.ctx)
    }
}

impl CallExpr {
    pub fn is_expanded(&self) -> bool {
        own_tokens(&self.node).any(|t| t.kind() == ELLIPSIS)
    }
}

impl ForExpr {
    fn intro(&self) -> Option<SyntaxNode> {
        self.node.children().find(|n| n.kind() == FOR_INTRO)
    }

    pub fn is_object(&self) -> bool {
        own_tokens(&self.node)
            .next()
            .is_some_and(|t| t.kind() == L_BRACE)
    }

    pub fn vars(&self) -> (Option<String>, Option<String>) {
        let Some(intro) = self.intro() else {
            return (None, None);
        };
        let toks: Vec<SyntaxToken> = own_tokens(&intro).collect();
        let name = |i: usize| {
            toks.get(i)
                .filter(|t| t.kind() == IDENT)
                .map(|t| t.text().to_string())
        };
        if toks.get(2).is_some_and(|t| t.kind() == COMMA) {
            (name(1), name(3))
        } else {
            (None, name(1))
        }
    }

    pub fn collection(&self) -> Option<Expr> {
        expr_children(&self.intro()?, &self.ctx).next()
    }

    pub fn result_key(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn result_value(&self) -> Option<Expr> {
        if !self.is_object() {
            return None;
        }
        expr_children(&self.node, &self.ctx).nth(1)
    }

    pub fn is_grouped(&self) -> bool {
        own_tokens(&self.node).any(|t| t.kind() == ELLIPSIS)
    }

    pub fn condition(&self) -> Option<Expr> {
        let cond = self.node.children().find(|n| n.kind() == FOR_COND)?;
        expr_children(&cond, &self.ctx).next()
    }
}

impl ParenExpr {
    pub fn inner(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }
}

impl UnaryExpr {
    pub fn op(&self) -> SyntaxToken {
        self.node.first_token().expect("unary has an operator")
    }

    pub fn operand(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }
}

fn own_tokens(node: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> + use<> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
}

impl AttrExpr {
    pub fn object(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn name(&self) -> Option<String> {
        own_tokens(&self.node)
            .find(|t| t.kind() == IDENT)
            .map(|t| t.text().to_string())
    }
}

impl IndexExpr {
    pub fn object(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn index(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).nth(1)
    }
}

impl LegacyIndexExpr {
    pub fn object(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn index(&self) -> Option<String> {
        own_tokens(&self.node)
            .find(|t| t.kind() == NUMBER)
            .map(|t| t.text().to_string())
    }
}

impl SplatExpr {
    pub fn object(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn is_full(&self) -> bool {
        own_tokens(&self.node).any(|t| t.kind() == L_BRACKET)
    }
}

impl BinaryExpr {
    pub fn lhs(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn op(&self) -> Option<SyntaxToken> {
        own_tokens(&self.node).next()
    }

    pub fn rhs(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).nth(1)
    }
}

impl ConditionalExpr {
    pub fn condition(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).next()
    }

    pub fn if_true(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).nth(1)
    }

    pub fn if_false(&self) -> Option<Expr> {
        expr_children(&self.node, &self.ctx).nth(2)
    }
}

impl StringExpr {
    fn leaf(&self) -> SyntaxToken {
        first_token(&self.node, STRING).expect("string expression has its leaf")
    }

    pub fn template(&self) -> Template {
        let leaf = self.leaf();
        let start = self.ctx.base + usize::from(leaf.text_range().start());
        Template::parse_at(leaf.text(), false, start, &self.ctx.opts)
    }
}

impl HeredocExpr {
    fn leaf(&self) -> SyntaxToken {
        first_token(&self.node, HEREDOC).expect("heredoc expression has its leaf")
    }

    pub fn template(&self) -> Template {
        let leaf = self.leaf();
        let start = self.ctx.base + usize::from(leaf.text_range().start());
        Template::parse_at(leaf.text(), true, start, &self.ctx.opts)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TemplateKind {
    Quoted,

    Heredoc,
}

#[derive(Debug, Clone)]
pub struct Template {
    tree: SyntaxTree,
    ctx: Ctx,
    heredoc: bool,
    errors: Vec<ParseError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]

pub enum Part {
    Literal(SyntaxToken),

    Interpolation(Sequence),

    Directive(Sequence),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    node: SyntaxNode,
    ctx: Ctx,
}

impl Template {
    pub fn parse(text: &str, kind: TemplateKind) -> Template {
        Self::parse_with(text, kind, &ParseOptions::default())
    }

    pub fn parse_with(text: &str, kind: TemplateKind, o: &ParseOptions) -> Template {
        Self::parse_at(text, kind == TemplateKind::Heredoc, 0, o)
    }

    pub(crate) fn parse_at(text: &str, heredoc: bool, base: usize, o: &ParseOptions) -> Template {
        let (tree, mut errors) = crate::template::parse(text, heredoc, o);
        for e in &mut errors {
            e.offset += itocore::text_size(base);
        }
        Template {
            tree,
            ctx: Ctx { base, opts: *o },
            heredoc,
            errors,
        }
    }

    pub fn tree(&self) -> &SyntaxTree {
        &self.tree
    }

    pub fn errors(&self) -> &[ParseError] {
        &self.errors
    }

    pub fn parts(&self) -> impl Iterator<Item = Part> + use<> {
        let ctx = self.ctx;
        self.tree
            .root()
            .children_with_tokens()
            .filter_map(move |e| match e {
                NodeOrToken::Token(t) if t.kind() == TEMPLATE_LITERAL => Some(Part::Literal(t)),
                NodeOrToken::Node(n) if n.kind() == INTERPOLATION => {
                    Some(Part::Interpolation(Sequence { node: n, ctx }))
                }
                NodeOrToken::Node(n) if n.kind() == DIRECTIVE => {
                    Some(Part::Directive(Sequence { node: n, ctx }))
                }
                _ => None,
            })
    }

    pub fn range(&self) -> Range<usize> {
        let r = self.tree.root().text_range();
        self.ctx.base + usize::from(r.start())..self.ctx.base + usize::from(r.end())
    }

    pub fn is_heredoc(&self) -> bool {
        self.heredoc
    }

    pub fn is_indented_heredoc(&self) -> bool {
        self.tree
            .root()
            .first_token()
            .is_some_and(|t| t.text().starts_with("<<-"))
    }

    pub fn literal(&self) -> Option<String> {
        let mut raw = String::new();
        for p in self.parts() {
            match p {
                Part::Literal(t) => raw.push_str(t.text()),
                _ => return None,
            }
        }
        Some(raw)
    }

    pub(crate) fn key_text(&self) -> Option<String> {
        if !self.errors.is_empty() {
            return None;
        }
        crate::scalar::literal_text(&self.literal()?, self.heredoc, self.is_indented_heredoc()).ok()
    }
}

impl Sequence {
    pub fn syntax(&self) -> &SyntaxNode {
        &self.node
    }

    pub fn range(&self) -> Range<usize> {
        abs(&self.ctx, self.node.text_range())
    }

    pub fn text_range(&self) -> TextRange {
        text_range_of(self.range())
    }

    pub fn raw(&self) -> Option<RawExpr> {
        first_token(&self.node, RAW).map(|token| RawExpr {
            token,
            ctx: self.ctx,
        })
    }

    pub fn strips(&self) -> bool {
        self.node.children_with_tokens().any(|e| e.kind() == TILDE)
    }

    pub fn expr(&self) -> Option<ExprTree> {
        self.expr_with(&self.ctx.opts)
    }

    pub fn expr_with(&self, o: &ParseOptions) -> Option<ExprTree> {
        let r = self.raw()?;
        Some(ExprTree::parse_at(r.text(), r.range().start, true, o))
    }

    pub fn directive(&self) -> crate::template::DirectiveInfo {
        match self.raw() {
            Some(r) => crate::template::directive_info(r.text(), r.range().start),
            None => crate::template::directive_info("", self.range().start + 2),
        }
    }

    pub fn directive_expr(&self) -> Option<ExprTree> {
        self.directive_expr_with(&self.ctx.opts)
    }

    pub fn directive_expr_with(&self, o: &ParseOptions) -> Option<ExprTree> {
        let raw = self.raw()?;
        let r = self.directive().expr?;
        let base = raw.range().start;
        Some(ExprTree::parse_at(
            &raw.text()[r.start - base..r.end - base],
            r.start,
            true,
            o,
        ))
    }
}
