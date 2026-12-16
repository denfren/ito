use crate::SyntaxTree;
use crate::ast::comment::{self as comment_impl, CommentError};
use crate::ast::scalar::{Scalar, preceding_properties};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

pub trait AstNode: Sized {
    fn cast(node: SyntaxNode) -> Option<Self>;

    fn syntax(&self) -> &SyntaxNode;

    fn text_range(&self) -> rowan::TextRange {
        self.syntax().text_range()
    }
}

macro_rules! ast_node {
    ($name:ident, $kind:ident) => {
#[rustfmt::skip]
        #[doc = concat!(
            "Typed view of a `", stringify!($kind), "` syntax node. ",
            "[`AstNode::cast`] makes one from a node of that kind and ",
            "returns `None` for any other."
        )]
        #[repr(transparent)]
        #[derive(Debug, Clone)]
        pub struct $name(pub(crate) SyntaxNode);

        impl AstNode for $name {
            fn cast(n: SyntaxNode) -> Option<Self> {
                (n.kind() == SyntaxKind::$kind).then_some(Self(n))
            }
            fn syntax(&self) -> &SyntaxNode {
                &self.0
            }
        }
    };
}

ast_node!(Stream, STREAM);
ast_node!(Document, DOCUMENT);
ast_node!(Directives, DIRECTIVES);
ast_node!(BlockMapping, BLOCK_MAPPING);
ast_node!(BlockMappingEntry, BLOCK_MAPPING_ENTRY);
ast_node!(BlockSequence, BLOCK_SEQUENCE);
ast_node!(BlockSequenceEntry, BLOCK_SEQUENCE_ENTRY);
ast_node!(FlowMapping, FLOW_MAPPING);
ast_node!(FlowMappingEntry, FLOW_MAPPING_ENTRY);
ast_node!(FlowSequence, FLOW_SEQUENCE);
ast_node!(FlowSequenceEntry, FLOW_SEQUENCE_ENTRY);
ast_node!(AliasNode, ALIAS_NODE);
ast_node!(NodeProperties, NODE_PROPERTIES);

#[derive(Debug, Clone)]
pub enum Node {
    BlockMapping(BlockMapping),

    BlockSequence(BlockSequence),

    FlowMapping(FlowMapping),

    FlowSequence(FlowSequence),

    Scalar(Scalar),

    Alias(AliasNode),
}

impl Node {
    pub fn cast(n: SyntaxNode) -> Option<Self> {
        match n.kind() {
            SyntaxKind::BLOCK_MAPPING => BlockMapping::cast(n).map(Node::BlockMapping),
            SyntaxKind::BLOCK_SEQUENCE => BlockSequence::cast(n).map(Node::BlockSequence),
            SyntaxKind::FLOW_MAPPING => FlowMapping::cast(n).map(Node::FlowMapping),
            SyntaxKind::FLOW_SEQUENCE => FlowSequence::cast(n).map(Node::FlowSequence),
            SyntaxKind::SCALAR | SyntaxKind::NULL_SCALAR => Scalar::cast(n).map(Node::Scalar),
            SyntaxKind::ALIAS_NODE => AliasNode::cast(n).map(Node::Alias),
            _ => None,
        }
    }

    pub fn syntax(&self) -> &SyntaxNode {
        match self {
            Node::BlockMapping(x) => x.syntax(),
            Node::BlockSequence(x) => x.syntax(),
            Node::FlowMapping(x) => x.syntax(),
            Node::FlowSequence(x) => x.syntax(),
            Node::Scalar(x) => x.syntax(),
            Node::Alias(x) => x.syntax(),
        }
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        match self {
            Node::BlockMapping(x) => x.properties(),
            Node::BlockSequence(x) => x.properties(),
            Node::FlowMapping(x) => x.properties(),
            Node::FlowSequence(x) => x.properties(),
            Node::Scalar(x) => x.properties(),
            Node::Alias(_) => None,
        }
    }

    pub fn as_mapping(&self) -> Option<&dyn crate::ast::collections::Mapping> {
        match self {
            Node::BlockMapping(x) => Some(x),
            Node::FlowMapping(x) => Some(x),
            _ => None,
        }
    }

    pub fn as_sequence(&self) -> Option<&dyn crate::ast::collections::Sequence> {
        match self {
            Node::BlockSequence(x) => Some(x),
            Node::FlowSequence(x) => Some(x),
            _ => None,
        }
    }
}

fn first_child_token(n: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    n.children_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| t.kind() == kind)
}

pub(crate) fn entry_pair(entry: &SyntaxNode) -> (Option<Node>, Option<Node>) {
    let (mut key, mut value, mut colon) = (None, None, false);
    for el in entry.children_with_tokens() {
        match el {
            rowan::NodeOrToken::Token(t) => colon |= t.kind() == SyntaxKind::COLON,
            rowan::NodeOrToken::Node(n) => {
                let slot = if colon { &mut value } else { &mut key };
                if slot.is_none() {
                    *slot = Node::cast(n);
                }
            }
        }
    }
    (key, value)
}

fn first_node_child(n: &SyntaxNode) -> Option<Node> {
    n.children().find_map(Node::cast)
}

pub fn documents(tree: &crate::SyntaxTree) -> impl Iterator<Item = Document> + use<> {
    Stream::cast(tree.root().clone())
        .into_iter()
        .flat_map(|stream| stream.documents())
}

pub fn root(tree: &crate::SyntaxTree) -> Stream {
    Stream(tree.root().clone())
}

pub fn stream(tree: &crate::SyntaxTree) -> Stream {
    root(tree)
}

impl Stream {
    pub fn documents(&self) -> impl Iterator<Item = Document> + use<> {
        self.0.children().filter_map(Document::cast)
    }

    pub fn len(&self) -> usize {
        self.documents().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn leading_comment(&self) -> Option<String> {
        let first_doc = self.documents().next()?;
        first_doc.directives_end_token()?;
        comment_impl::read_leading(first_doc.syntax())
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        let Some(first_doc) = self.documents().next() else {
            return Err(comment_impl::no_stream_position("stream has no documents"));
        };
        if first_doc.directives_end_token().is_none() {
            return Err(comment_impl::no_stream_position(
                "stream has no explicit `---` marker; the top-of-file comment belongs to \
                 the first document (set the leading comment of that document instead)",
            ));
        }
        comment_impl::write_leading(tree, first_doc.syntax(), text)
    }
}

impl Document {
    pub fn directives(&self) -> Option<Directives> {
        self.0.children().find_map(Directives::cast)
    }

    pub fn directives_end_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::DIRECTIVES_END)
    }

    pub fn document_end_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::DOCUMENT_END)
    }

    pub fn root_node(&self) -> Option<Node> {
        first_node_child(&self.0)
    }

    pub fn leading_comment(&self) -> Option<String> {
        if let Some(inner) = self.leading_comment_inner_anchor() {
            comment_impl::read_leading(&inner)
        } else {
            comment_impl::read_leading(&self.0)
        }
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        if let Some(inner) = self.leading_comment_inner_anchor() {
            comment_impl::write_leading(tree, &inner, text)
        } else {
            comment_impl::write_leading(tree, &self.0, text)
        }
    }

    pub(crate) fn shares_leading_block_with_first_entry(&self) -> bool {
        let anchor = if self.directives_end_token().is_some() {
            self.leading_comment_inner_anchor()
        } else {
            self.root_node().map(|n| n.syntax().clone())
        };
        anchor.is_some_and(|a| {
            matches!(
                a.kind(),
                SyntaxKind::BLOCK_MAPPING | SyntaxKind::BLOCK_SEQUENCE
            )
        })
    }

    fn leading_comment_inner_anchor(&self) -> Option<SyntaxNode> {
        self.directives_end_token()?;
        self.0.children().find(|c| {
            matches!(
                c.kind(),
                SyntaxKind::NODE_PROPERTIES
                    | SyntaxKind::BLOCK_MAPPING
                    | SyntaxKind::BLOCK_SEQUENCE
                    | SyntaxKind::FLOW_MAPPING
                    | SyntaxKind::FLOW_SEQUENCE
                    | SyntaxKind::SCALAR
                    | SyntaxKind::NULL_SCALAR
                    | SyntaxKind::ALIAS_NODE
            )
        })
    }
}

impl Directives {
    pub fn directives(&self) -> impl Iterator<Item = SyntaxToken> + use<> {
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::DIRECTIVE)
    }
}

impl BlockMapping {
    pub fn entries(&self) -> impl Iterator<Item = BlockMappingEntry> + use<> {
        self.0.children().filter_map(BlockMappingEntry::cast)
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }
}

impl BlockMappingEntry {
    pub fn question_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::QUESTION)
    }

    pub fn key(&self) -> Option<Node> {
        entry_pair(&self.0).0
    }

    pub fn colon_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::COLON)
    }

    pub fn value(&self) -> Option<Node> {
        entry_pair(&self.0).1
    }

    pub fn leading_comment(&self) -> Option<String> {
        comment_impl::read_leading(&self.0)
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        comment_impl::write_leading(tree, &self.0, text)
    }

    pub fn key_comment(&self) -> Option<String> {
        comment_impl::read_key(&self.0)
    }

    pub fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError> {
        comment_impl::write_key(tree, &self.0, text)
    }

    pub fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_key(tree, &self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment_impl::read_trailing(&self.0)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment_impl::write_trailing(tree, &self.0, text)
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_trailing(tree, &self.0)
    }
}

impl BlockSequence {
    pub fn entries(&self) -> impl Iterator<Item = BlockSequenceEntry> + use<> {
        self.0.children().filter_map(BlockSequenceEntry::cast)
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }
}

impl BlockSequenceEntry {
    pub fn dash_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::DASH)
    }

    pub fn value(&self) -> Option<Node> {
        first_node_child(&self.0)
    }

    pub fn leading_comment(&self) -> Option<String> {
        comment_impl::read_leading(&self.0)
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        comment_impl::write_leading(tree, &self.0, text)
    }

    pub fn key_comment(&self) -> Option<String> {
        comment_impl::read_key(&self.0)
    }

    pub fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError> {
        comment_impl::write_key(tree, &self.0, text)
    }

    pub fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_key(tree, &self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment_impl::read_trailing(&self.0)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment_impl::write_trailing(tree, &self.0, text)
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_trailing(tree, &self.0)
    }
}

impl FlowMapping {
    pub fn l_brace(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::L_BRACE)
    }

    pub fn r_brace(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::R_BRACE)
    }

    pub fn entries(&self) -> impl Iterator<Item = FlowMappingEntry> + use<> {
        self.0.children().filter_map(FlowMappingEntry::cast)
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }
}

impl FlowMappingEntry {
    pub fn question_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::QUESTION)
    }

    pub fn key(&self) -> Option<Node> {
        entry_pair(&self.0).0
    }

    pub fn colon_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::COLON)
    }

    pub fn value(&self) -> Option<Node> {
        entry_pair(&self.0).1
    }

    pub fn leading_comment(&self) -> Option<String> {
        comment_impl::read_leading(&self.0)
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        comment_impl::write_leading(tree, &self.0, text)
    }

    pub fn key_comment(&self) -> Option<String> {
        comment_impl::read_key(&self.0)
    }

    pub fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError> {
        comment_impl::write_key(tree, &self.0, text)
    }

    pub fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_key(tree, &self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment_impl::read_trailing(&self.0)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment_impl::write_trailing(tree, &self.0, text)
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_trailing(tree, &self.0)
    }
}

impl FlowSequence {
    pub fn l_bracket(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::L_BRACKET)
    }

    pub fn r_bracket(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::R_BRACKET)
    }

    pub fn entries(&self) -> impl Iterator<Item = FlowSequenceEntry> + use<> {
        self.0.children().filter_map(FlowSequenceEntry::cast)
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }
}

impl FlowSequenceEntry {
    pub fn value(&self) -> Option<Node> {
        first_node_child(&self.0)
    }

    pub fn leading_comment(&self) -> Option<String> {
        comment_impl::read_leading(&self.0)
    }

    fn write_leading_comment(
        &self,
        tree: &mut SyntaxTree,
        text: Option<&str>,
    ) -> Result<(), CommentError> {
        comment_impl::write_leading(tree, &self.0, text)
    }

    pub fn key_comment(&self) -> Option<String> {
        comment_impl::read_key(&self.0)
    }

    pub fn set_key_comment(&self, tree: &mut SyntaxTree, text: &str) -> Result<(), CommentError> {
        comment_impl::write_key(tree, &self.0, text)
    }

    pub fn remove_key_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_key(tree, &self.0)
    }

    pub fn trailing_comment(&self) -> Option<String> {
        comment_impl::read_trailing(&self.0)
    }

    pub fn set_trailing_comment(
        &self,
        tree: &mut SyntaxTree,
        text: &str,
    ) -> Result<(), CommentError> {
        comment_impl::write_trailing(tree, &self.0, text)
    }

    pub fn remove_trailing_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
        comment_impl::clear_trailing(tree, &self.0)
    }
}

impl AliasNode {
    pub fn alias_token(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::ALIAS)
    }

    pub fn properties(&self) -> Option<NodeProperties> {
        preceding_properties(&self.0)
    }

    pub fn name(&self) -> Option<String> {
        self.alias_token()
            .map(|t| t.text().trim_start_matches('*').to_string())
    }
}

impl NodeProperties {
    pub fn anchor(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::ANCHOR)
    }

    pub fn tag(&self) -> Option<SyntaxToken> {
        first_child_token(&self.0, SyntaxKind::TAG)
    }

    pub fn properties_in_order(&self) -> impl Iterator<Item = SyntaxToken> + use<> {
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::ANCHOR | SyntaxKind::TAG))
    }

    pub fn anchor_name(&self) -> Option<String> {
        self.anchor()
            .map(|t| t.text().trim_start_matches('&').to_string())
    }

    pub fn tag_value(&self) -> Option<Tag> {
        self.tag().map(|t| Tag::parse(t.text()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Tag {
    NonSpecific,

    Verbatim(String),

    Secondary(String),

    Handle { handle: String, suffix: String },

    Primary(String),

    Unknown(String),
}

impl Tag {
    pub(crate) fn parse(raw: &str) -> Self {
        if raw == "!" {
            return Tag::NonSpecific;
        }
        if let Some(rest) = raw.strip_prefix("!<") {
            if let Some(uri) = rest.strip_suffix('>') {
                return Tag::Verbatim(uri.to_string());
            }
            return Tag::Unknown(raw.to_string());
        }
        if let Some(rest) = raw.strip_prefix("!!") {
            return Tag::Secondary(rest.to_string());
        }
        if let Some(rest) = raw.strip_prefix('!') {
            if let Some(bang) = rest.find('!') {
                let (handle, suffix) = rest.split_at(bang);
                return Tag::Handle {
                    handle: handle.to_string(),
                    suffix: suffix[1..].to_string(),
                };
            }
            return Tag::Primary(rest.to_string());
        }
        Tag::Unknown(raw.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{AstNode, Node, Stream, Tag};

    fn node_text(src: &str, kind: crate::syntax::SyntaxKind) -> String {
        let tree = crate::parse(src).expect("parse");
        let node = tree.root().descendants().find(|n| n.kind() == kind);
        node.expect("node").text().to_string()
    }

    #[test]
    fn an_entry_without_a_value_keeps_its_trailing_comment() {
        use crate::syntax::SyntaxKind::*;
        assert_eq!(node_text("- # c\n- 1\n", BLOCK_SEQUENCE_ENTRY), "- # c");
        assert_eq!(node_text("a: # c\n", BLOCK_MAPPING_ENTRY), "a: # c");
        assert_eq!(
            node_text("a: 1 # c\nb: 2\n", BLOCK_MAPPING_ENTRY),
            "a: 1 # c"
        );
        assert_eq!(node_text("a:", BLOCK_MAPPING_ENTRY), "a:");
    }

    fn parse(src: &'static str) -> Stream {
        let tree = crate::parse(src).expect("parse");
        Stream::cast(tree.root().clone()).expect("stream")
    }

    fn first_doc_root(src: &'static str) -> Node {
        parse(src)
            .documents()
            .next()
            .expect("doc")
            .root_node()
            .expect("root")
    }

    #[test]
    fn anchor_name_on_scalar() {
        let node = first_doc_root("&abc hello\n");
        let props = node.properties().expect("props");
        assert_eq!(props.anchor_name().as_deref(), Some("abc"));
    }

    #[test]
    fn anchor_name_empty_when_absent() {
        let node = first_doc_root("hello\n");
        assert!(node.properties().is_none());
    }

    #[test]
    fn alias_name_on_scalar() {
        let node = first_doc_root("*abc\n");
        match node {
            Node::Alias(a) => assert_eq!(a.name().as_deref(), Some("abc")),
            _ => panic!("expected alias"),
        }
    }

    #[test]
    fn alias_in_mapping_value() {
        let stream = parse("key: *abc\n");
        let doc = stream.documents().next().unwrap();
        let map = match doc.root_node().unwrap() {
            Node::BlockMapping(m) => m,
            _ => panic!(),
        };
        let entry = map.entries().next().unwrap();
        match entry.value().unwrap() {
            Node::Alias(a) => assert_eq!(a.name().as_deref(), Some("abc")),
            _ => panic!(),
        }
    }

    #[test]
    fn tag_secondary_shorthand() {
        let node = first_doc_root("!!str 1\n");
        let props = node.properties().expect("props");
        assert_eq!(props.tag_value().unwrap(), Tag::Secondary("str".into()));
    }

    #[test]
    fn tag_primary_local() {
        let node = first_doc_root("!local 1\n");
        let props = node.properties().expect("props");
        assert_eq!(props.tag_value().unwrap(), Tag::Primary("local".into()));
    }

    #[test]
    fn tag_verbatim() {
        let node = first_doc_root("!<tag:example.com,2024:foo> 1\n");
        let props = node.properties().expect("props");
        assert_eq!(
            props.tag_value().unwrap(),
            Tag::Verbatim("tag:example.com,2024:foo".into())
        );
    }

    #[test]
    fn tag_named_handle() {
        let node = first_doc_root("!e!foo 1\n");
        let props = node.properties().expect("props");
        assert_eq!(
            props.tag_value().unwrap(),
            Tag::Handle {
                handle: "e".into(),
                suffix: "foo".into()
            }
        );
    }

    #[test]
    fn tag_non_specific() {
        let node = first_doc_root("! 1\n");
        let props = node.properties().expect("props");
        assert_eq!(props.tag_value().unwrap(), Tag::NonSpecific);
    }

    #[test]
    fn anchor_and_tag_together() {
        let node = first_doc_root("!!str &a hello\n");
        let props = node.properties().expect("props");
        assert_eq!(props.anchor_name().as_deref(), Some("a"));
        assert_eq!(props.tag_value().unwrap(), Tag::Secondary("str".into()));
    }
}

macro_rules! leading_comment_writers {
    ($($ty:ty),* $(,)?) => {$(
        impl $ty {

            pub fn set_leading_comment(
                &self,
                tree: &mut SyntaxTree,
                text: &str,
            ) -> Result<(), CommentError> {
                self.write_leading_comment(tree, Some(text))
            }

            pub fn remove_leading_comment(&self, tree: &mut SyntaxTree) -> Result<(), CommentError> {
                self.write_leading_comment(tree, None)
            }
        }
    )*};
}

leading_comment_writers!(
    Stream,
    Document,
    BlockMappingEntry,
    BlockSequenceEntry,
    FlowMappingEntry,
    FlowSequenceEntry,
);
