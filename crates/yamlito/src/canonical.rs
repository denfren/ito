use crate::ast::{
    self, AstNode, BlockMappingEntry, BlockSequenceEntry, Document, FlowMappingEntry,
    FlowSequenceEntry, Mapping, Node, Sequence, Stream,
};
use crate::edit;
use crate::error::Error;
use crate::fixers;
use crate::layout::{LayoutOptions, Newline};
use crate::path::{Seg, SegBuf};
use crate::syntax::SyntaxKind;
use crate::value::document_shapes;
use crate::{SyntaxTree, Value, parse};

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentPolicy {
    #[default]
    Preserve,

    Drop,
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CanonicalizeOptions {
    pub comments: CommentPolicy,
}

impl CanonicalizeOptions {
    pub fn with_comments(mut self, comments: CommentPolicy) -> Self {
        self.comments = comments;
        self
    }
}

pub fn canonicalize(source: &str) -> Result<String, Error> {
    canonicalize_with(source, &CanonicalizeOptions::default())
}

pub fn canonicalize_with(source: &str, options: &CanonicalizeOptions) -> Result<String, Error> {
    let original = parse(source)?;
    let Ok(shapes) = document_shapes(&original) else {
        return Ok(layout_fallback(&original));
    };
    let layout = LayoutOptions::default()
        .with_indent(2)
        .with_seq_indent(2)
        .with_newline(Newline::Lf);
    let Ok(text) = Value::to_multi_string_with(&shapes, &layout) else {
        return Ok(layout_fallback(&original));
    };
    let Ok(mut canonical) = parse(&text) else {
        return Ok(layout_fallback(&original));
    };
    if options.comments == CommentPolicy::Preserve {
        restore_comments(&original, &mut canonical);
    }
    Ok(canonical.emit())
}

fn layout_fallback(tree: &SyntaxTree) -> String {
    let mut tree = tree.clone();
    fixers::trim_trailing_whitespace(&mut tree);
    let layout = LayoutOptions::default()
        .with_indent(2)
        .with_seq_indent(2)
        .with_newline(Newline::Lf);
    let _ = fixers::reindent_with(&mut tree, &layout);
    fixers::trim_trailing_whitespace(&mut tree);
    let mut text = tree.emit();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

struct StoredComment {
    canonical: Vec<SegBuf>,
    leading: Option<String>,
    key: Option<String>,
    trailing: Option<String>,
}

fn restore_comments(original: &SyntaxTree, canonical: &mut SyntaxTree) {
    let mut stored = Vec::new();
    let Some(orig_stream) = Stream::cast(original.root().clone()) else {
        return;
    };
    let Some(canon_stream) = Stream::cast(canonical.root().clone()) else {
        return;
    };
    let canon_docs: Vec<Document> = canon_stream.documents().collect();
    let mut next_canon = 0usize;

    for (doc_index, doc) in orig_stream.documents().enumerate() {
        if is_empty_marker_document(&doc) {
            continue;
        }
        if canon_docs.get(next_canon).is_none() {
            break;
        }
        let orig_prefix = vec![SegBuf::Document(doc_index)];
        let canon_prefix = vec![SegBuf::Document(next_canon)];
        next_canon += 1;

        if let Some(leading) = ast::leading_comment(original, &segs(&orig_prefix))
            .ok()
            .flatten()
        {
            stored.push(StoredComment {
                canonical: canon_prefix.clone(),
                leading: Some(clean_comment(&leading)),
                key: None,
                trailing: None,
            });
        }
        if let Some(node) = doc.root_node() {
            collect_node_comments(&node, &orig_prefix, &canon_prefix, &mut stored);
        }
    }

    if let Some(leading) = orig_stream.leading_comment() {
        let first_entry = canon_docs
            .first()
            .and_then(|doc| doc.root_node())
            .and_then(|node| match &node {
                Node::BlockMapping(m) if !m.is_empty() => {
                    Some(vec![SegBuf::Document(0), SegBuf::Index(0)])
                }
                Node::BlockSequence(s) if !s.is_empty() => {
                    Some(vec![SegBuf::Document(0), SegBuf::Index(0)])
                }
                Node::FlowMapping(m) if !m.is_empty() => {
                    Some(vec![SegBuf::Document(0), SegBuf::Index(0)])
                }
                Node::FlowSequence(s) if !s.is_empty() => {
                    Some(vec![SegBuf::Document(0), SegBuf::Index(0)])
                }
                _ => None,
            });
        let target = first_entry.or_else(|| canon_docs.first().map(|_| vec![SegBuf::Document(0)]));
        if let Some(target) = target {
            stored.push(StoredComment {
                canonical: target,
                leading: Some(clean_comment(&leading)),
                key: None,
                trailing: None,
            });
        }
    }

    for comment in stored {
        let path = segs(&comment.canonical);
        if let Some(text) = comment.leading.as_deref() {
            let _ = edit::set_leading_comment(canonical, &path, text);
        }
        if let Some(text) = comment.key.as_deref() {
            let _ = edit::set_key_comment(canonical, &path, text)
                .or_else(|_| edit::set_trailing_comment(canonical, &path, text));
        }
        if let Some(text) = comment.trailing.as_deref() {
            let _ = edit::set_trailing_comment(canonical, &path, text)
                .or_else(|_| edit::set_key_comment(canonical, &path, text));
        }
    }
}

fn collect_node_comments(
    node: &Node,
    orig_prefix: &[SegBuf],
    canon_prefix: &[SegBuf],
    out: &mut Vec<StoredComment>,
) {
    if matches!(node, Node::Scalar(_) | Node::Alias(_)) {
        return;
    }
    let entries: Vec<_> = node
        .syntax()
        .children()
        .filter(|n| n.kind().is_entry())
        .collect();
    for (index, entry) in entries.into_iter().enumerate() {
        let (leading, key, trailing, child) = match entry.kind() {
            SyntaxKind::BLOCK_MAPPING_ENTRY => {
                let e = BlockMappingEntry::cast(entry.clone()).expect("block mapping entry");
                (
                    e.leading_comment(),
                    e.key_comment(),
                    e.trailing_comment(),
                    e.value(),
                )
            }
            SyntaxKind::BLOCK_SEQUENCE_ENTRY => {
                let e = BlockSequenceEntry::cast(entry.clone()).expect("block sequence entry");
                (
                    e.leading_comment(),
                    e.key_comment(),
                    e.trailing_comment(),
                    e.value(),
                )
            }
            SyntaxKind::FLOW_MAPPING_ENTRY => {
                let e = FlowMappingEntry::cast(entry.clone()).expect("flow mapping entry");
                (
                    e.leading_comment(),
                    e.key_comment(),
                    e.trailing_comment(),
                    e.value(),
                )
            }
            SyntaxKind::FLOW_SEQUENCE_ENTRY => {
                let e = FlowSequenceEntry::cast(entry.clone()).expect("flow sequence entry");
                (
                    e.leading_comment(),
                    e.key_comment(),
                    e.trailing_comment(),
                    e.value(),
                )
            }
            _ => continue,
        };
        if leading.is_none() && key.is_none() && trailing.is_none() {
            if let Some(child) = child {
                let mut original_path = orig_prefix.to_vec();
                original_path.push(SegBuf::Index(index));
                let mut canonical_path = canon_prefix.to_vec();
                canonical_path.push(SegBuf::Index(index));
                collect_node_comments(&child, &original_path, &canonical_path, out);
            }
            continue;
        }
        let mut original_path = orig_prefix.to_vec();
        original_path.push(SegBuf::Index(index));
        let mut canonical_path = canon_prefix.to_vec();
        canonical_path.push(SegBuf::Index(index));
        out.push(StoredComment {
            canonical: canonical_path.clone(),
            leading: leading.as_deref().map(clean_comment),
            key: key.as_deref().map(clean_comment),
            trailing: trailing.as_deref().map(clean_comment),
        });
        if let Some(child) = child {
            collect_node_comments(&child, &original_path, &canonical_path, out);
        }
    }
}

fn clean_comment(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_empty_marker_document(doc: &Document) -> bool {
    let has_properties = doc
        .syntax()
        .children()
        .any(|c| c.kind() == SyntaxKind::NODE_PROPERTIES);
    doc.root_node().is_none()
        && !has_properties
        && doc.directives().is_none()
        && doc.directives_end_token().is_none()
}

fn segs(path: &[SegBuf]) -> Vec<Seg<'_>> {
    path.iter().map(SegBuf::as_seg).collect()
}
