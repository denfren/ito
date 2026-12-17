use std::ops::Range;

use rowan::NodeOrToken;

use crate::SyntaxTree;
use crate::ast::{AstNode, Document, Stream, leading_span};
use crate::edit::EditError;
use crate::edit::collection::{ends_with_break, first_content, last_content, line_start};
use crate::edit::reparse::{Compare, Patch, line_ending, replace_text, text_of};
use crate::edit::replace::replace_value_laid_out;
use crate::edit::written::{Written, indent_rest};
use crate::layout::{LayoutOptions, Widths};
use crate::shared::{break_len, excerpt};
use crate::style::Style;
use crate::syntax::{SyntaxKind, SyntaxNode};
use crate::value::Value;

pub fn insert_document<'v>(
    tree: &mut SyntaxTree,
    index: usize,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(tree, Some(index), value.into(), layout, "insert_document")
}

fn insert_fragment(
    tree: &mut SyntaxTree,
    index: Option<usize>,
    value: crate::Fragment<'_, Value>,
    layout: &LayoutOptions,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let widths = layout.checked()?;
    match value {
        crate::Fragment::Value(v) => insert(tree, index, v, widths, operation),
        crate::Fragment::Text(text) => {
            let mut work = tree.clone();
            let at = index.unwrap_or_else(|| crate::ast::documents(&work).count());
            insert(&mut work, Some(at), &Value::Null, widths, operation)?;
            crate::edit::set(&mut work, &[crate::Seg::Document(at)], text, layout)?;
            *tree = work;
            crate::ast::documents(tree)
                .nth(at)
                .map(|d| d.syntax().clone())
                .ok_or_else(|| EditError::internal(format!("{operation}: the document is gone")))
        }
    }
}

pub fn push_document<'v>(
    tree: &mut SyntaxTree,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    insert_fragment(tree, None, value.into(), layout, "push_document")
}

pub fn remove_document(tree: &mut SyntaxTree, index: usize) -> Result<(), EditError> {
    const OPERATION: &str = "remove_document";
    let stream = StreamText::read(tree, OPERATION)?;
    let Some(doc) = stream.docs.get(index) else {
        return Err(stream.out_of_range(index));
    };
    let before = index.checked_sub(1).map(|i| &stream.docs[i]);
    let after = stream.docs.get(index + 1);

    let mut start = doc.lead.start;
    let end = doc.next.unwrap_or(doc.end);

    let bom = itocore::text::bom_len(itocore::text::BOM);
    if start > bom && stream.src[..start].ends_with(itocore::text::BOM) {
        start -= bom;
    }
    if doc.next.is_none() && before.is_some() {
        let above = start.checked_sub(1).and_then(|at| {
            let at = rowan::TextSize::try_from(at).ok()?;
            tree.root().token_at_offset(at).right_biased()
        });
        if let Some(newline) = above.filter(|t| t.kind() == SyntaxKind::NEWLINE) {
            start = usize::from(newline.text_range().start());
        }
    }
    let mut patches = vec![Patch::replace_range(start..end, "")];
    let nl = stream.nl;
    if let Some(after) = after {
        let open_end = before.is_some_and(|b| !b.explicit_end);

        let stream_comment = index == 0 && doc.explicit_start && doc.stream_comment;
        if after.directives && open_end {
            let at = before.and_then(|b| b.next).unwrap_or(doc.lead.start);
            patches.push(Patch::insert(at, format!("...{nl}")));
        } else if !after.explicit_start && (open_end || stream_comment) {
            patches.push(Patch::insert(after.lead.start, format!("---{nl}")));
        }
    }
    let dropped = start..end;
    let kept: Vec<usize> = (0..stream.docs.len()).filter(|&i| i != index).collect();
    replace_text(tree, patches, |old, new| {
        let new_docs = documents(new);
        if new_docs.len() != kept.len() {
            return Err(format!(
                "the stream would have {} documents where {} were intended",
                new_docs.len(),
                kept.len()
            ));
        }
        for (&i, new_doc) in kept.iter().zip(&new_docs) {
            same_document(&stream.docs[i].node, new_doc)?;
        }
        same_comments(old, new, Some(&dropped))
    })
    .map_err(|e| in_operation(OPERATION, e))
}

pub fn set_document_root<'v>(
    tree: &mut SyntaxTree,
    index: usize,
    value: impl Into<crate::Fragment<'v, Value>>,
    layout: &LayoutOptions,
) -> Result<SyntaxNode, EditError> {
    let widths = layout.checked()?;
    match value.into() {
        crate::Fragment::Value(v) => set_root(tree, index, v.clone(), widths),
        crate::Fragment::Text(text) => {
            crate::edit::set(tree, &[crate::Seg::Document(index)], text, layout)?;
            crate::ast::documents(tree)
                .nth(index)
                .map(|d| d.syntax().clone())
                .ok_or_else(|| EditError::internal("set_document_root: the document is gone"))
        }
    }
}

fn set_root(
    tree: &mut SyntaxTree,
    index: usize,
    value: Value,
    layout: Widths,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "set_document_root";
    let mut stream = StreamText::read(tree, OPERATION)?;
    stream.nl = layout.nl(stream.nl);
    let Some(doc) = stream.docs.get(index) else {
        return Err(stream.out_of_range(index));
    };
    let live = |tree: &SyntaxTree| documents(tree.root()).into_iter().nth(index);
    if let Some(root) = Document::cast(doc.node.clone()).and_then(|d| d.root_node()) {
        replace_value_laid_out(tree, root.syntax(), value, layout)?;
        return live(tree).ok_or(EditError::StaleTarget);
    }
    let fragment = Fragment::new(&value, &stream.style(tree, layout), stream.nl)?;
    let nl = stream.nl;
    let src = &stream.src;
    let marker = Document::cast(doc.node.clone()).and_then(|d| d.directives_end_token());
    let patch = match marker {
        Some(marker) => {
            let from = usize::from(marker.text_range().end());
            let line = &src[from..];
            let line_end = from + line.find(['\n', '\r']).unwrap_or(line.len());
            match break_len(&src[line_end..]) {
                Some(len) => Patch::insert(line_end + len, format!("{}{nl}", fragment.body)),
                None => Patch::insert(line_end, format!("{nl}{}", fragment.body)),
            }
        }

        None => Patch::insert(doc.line, format!("{}{nl}", fragment.body)),
    };
    let count = stream.docs.len();
    replace_text(tree, vec![patch], |old, new| {
        let new_docs = documents(new);
        if new_docs.len() != count {
            return Err(format!(
                "the stream would have {} documents where {count} were intended",
                new_docs.len()
            ));
        }
        for (i, (old_doc, new_doc)) in stream.docs.iter().zip(&new_docs).enumerate() {
            if i == index {
                fragment.written_as(new_doc, Some(&old_doc.node))?;
            } else {
                same_document(&old_doc.node, new_doc)?;
            }
        }
        same_comments(old, new, None)?;
        Ok(new_docs[index].clone())
    })
    .map_err(|e| in_operation(OPERATION, e))
}

pub fn move_document(
    tree: &mut SyntaxTree,
    from: usize,
    to: usize,
) -> Result<SyntaxNode, EditError> {
    const OPERATION: &str = "move_document";
    let stream = StreamText::read(tree, OPERATION)?;
    let len = stream.docs.len();
    for index in [from, to] {
        if index >= len {
            return Err(stream.out_of_range(index));
        }
    }
    let mut order: Vec<usize> = (0..len).filter(|&i| i != from).collect();
    order.insert(to, from);
    stream.reorder(tree, &order)?;
    documents(tree.root())
        .into_iter()
        .nth(to)
        .ok_or(EditError::StaleTarget)
}

pub fn reorder_documents(tree: &mut SyntaxTree, order: &[usize]) -> Result<(), EditError> {
    const OPERATION: &str = "reorder_documents";
    let stream = StreamText::read(tree, OPERATION)?;
    let len = stream.docs.len();
    let mut seen = vec![false; len];
    let valid = order.len() == len
        && order
            .iter()
            .all(|&i| i < len && !std::mem::replace(&mut seen[i], true));
    if !valid {
        return Err(EditError::InvalidInput(itocore::InvalidInput::new(
            itocore::InputKind::Options,
            format!("the order must name each of the {len} documents once"),
        )));
    }
    stream.reorder(tree, order)
}

fn insert(
    tree: &mut SyntaxTree,
    index: Option<usize>,
    value: &Value,
    layout: Widths,
    operation: &'static str,
) -> Result<SyntaxNode, EditError> {
    let mut stream = StreamText::read(tree, operation)?;
    stream.nl = layout.nl(stream.nl);
    let count = stream.docs.len();
    let index = match index {
        None => count,
        Some(index) if index <= count => index,
        Some(index) => return Err(stream.out_of_range(index)),
    };
    let fragment = Fragment::new(value, &stream.style(tree, layout), stream.nl)?;
    let (src, nl) = (&stream.src, stream.nl);

    let mut text = String::new();
    if count > 0 {
        text.push_str("---");
        text.push_str(nl);
    }
    text.push_str(&fragment.body);
    let patch = match stream.docs.get(index) {
        Some(after) => {
            text.push_str(nl);
            if after.directives {
                text.push_str("...");
                text.push_str(nl);
            } else if !after.explicit_start {
                text.push_str("---");
                text.push_str(nl);
            }
            Patch::insert(after.lead.start, text)
        }
        None => {
            let mut before = String::new();
            if !src.is_empty() && !ends_with_break(src) {
                before.push_str(nl);
            }
            if stream.ends_in_comment_line {
                before.push_str(nl);
            }

            if src.is_empty() || ends_with_break(src) || fragment.owns_break {
                text.push_str(nl);
            }
            Patch::insert(src.len(), format!("{before}{text}"))
        }
    };
    replace_text(tree, vec![patch], |old, new| {
        let new_docs = documents(new);
        if new_docs.len() != count + 1 {
            return Err(format!(
                "the stream would have {} documents where {} were intended",
                new_docs.len(),
                count + 1
            ));
        }
        for (i, new_doc) in new_docs.iter().enumerate() {
            match i.cmp(&index) {
                std::cmp::Ordering::Less => same_document(&stream.docs[i].node, new_doc)?,
                std::cmp::Ordering::Equal => fragment.written_as(new_doc, None)?,
                std::cmp::Ordering::Greater => same_document(&stream.docs[i - 1].node, new_doc)?,
            }
        }
        same_comments(old, new, None)?;
        Ok(new_docs[index].clone())
    })
    .map_err(|e| in_operation(operation, e))
}

fn in_operation(operation: &str, error: EditError) -> EditError {
    match error {
        EditError::Internal(e) => EditError::internal(format!("{operation}: {}", e.message)),
        other => other,
    }
}

fn documents(root: &SyntaxNode) -> Vec<SyntaxNode> {
    root.children()
        .filter(|c| c.kind() == SyntaxKind::DOCUMENT)
        .collect()
}

fn same_document(old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
    let (old_nodes, new_nodes): (Vec<_>, Vec<_>) =
        (old.children().collect(), new.children().collect());
    if old_nodes.len() != new_nodes.len() {
        return Err(format!(
            "the document {:?} would change to {:?}",
            excerpt(old),
            excerpt(new)
        ));
    }
    for (a, b) in old_nodes.iter().zip(&new_nodes) {
        Compare::default().nodes(a, b)?;
    }
    let comment = |doc: &SyntaxNode| Document::cast(doc.clone()).map(|d| d.leading_comment());
    if comment(old) != comment(new) {
        return Err(format!(
            "the leading comment of the document {:?} would change",
            excerpt(old)
        ));
    }
    Ok(())
}

fn same_comments(
    old: &SyntaxNode,
    new: &SyntaxNode,
    dropped: Option<&Range<usize>>,
) -> Result<(), String> {
    let comments = |root: &SyntaxNode, dropped: Option<&Range<usize>>| -> Vec<String> {
        root.descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .filter(|t| t.kind() == SyntaxKind::COMMENT)
            .filter(|t| {
                let (start, end) = (
                    usize::from(t.text_range().start()),
                    usize::from(t.text_range().end()),
                );
                !dropped.is_some_and(|d| d.start <= start && end <= d.end)
            })
            .map(|t| t.text().to_string())
            .collect()
    };
    if comments(old, dropped) == comments(new, None) {
        Ok(())
    } else {
        Err("the edit would lose or move a comment".to_string())
    }
}

struct Fragment {
    body: String,

    owns_break: bool,

    document: SyntaxNode,
}

impl Fragment {
    fn new(value: &Value, style: &Style, nl: &str) -> Result<Self, EditError> {
        let written = Written::new(value, style)?;
        let unfaithful = || EditError::internal("the value cannot be written faithfully");
        let document = documents(written.tree.root())
            .into_iter()
            .next()
            .ok_or_else(unfaithful)?;
        let owns_break = last_content(&document).is_some_and(|t| {
            matches!(
                t.kind(),
                SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR
            )
        });
        let body = indent_rest(written.lines(), "", nl);
        Ok(Self {
            body,
            owns_break,
            document,
        })
    }

    fn written_as(&self, written: &SyntaxNode, old: Option<&SyntaxNode>) -> Result<(), String> {
        let content = |doc: &SyntaxNode| -> Vec<SyntaxNode> {
            doc.children()
                .filter(|c| c.kind() != SyntaxKind::DIRECTIVES)
                .collect()
        };
        let directives = |doc: &SyntaxNode| -> Vec<SyntaxNode> {
            doc.children()
                .filter(|c| c.kind() == SyntaxKind::DIRECTIVES)
                .collect()
        };
        let (expected, found) = (content(&self.document), content(written));
        let mismatch = || "the new document does not read back as written".to_string();
        if expected.len() != found.len() {
            return Err(mismatch());
        }
        for (a, b) in expected.iter().zip(&found) {
            Compare::default()
                .nodes(a, b)
                .map_err(|e| format!("{}: {e}", mismatch()))?;
        }
        let (expected, found) = (old.map(directives).unwrap_or_default(), directives(written));
        if expected.len() != found.len() {
            return Err("the directives of the document would change".to_string());
        }
        for (a, b) in expected.iter().zip(&found) {
            Compare::default().nodes(a, b)?;
        }
        Ok(())
    }
}

struct DocumentText {
    node: SyntaxNode,

    lead: Range<usize>,

    line: usize,

    end: usize,

    next: Option<usize>,

    directives: bool,

    explicit_start: bool,

    explicit_end: bool,

    stream_comment: bool,
}

struct StreamText {
    operation: &'static str,
    src: String,

    nl: &'static str,
    docs: Vec<DocumentText>,

    ends_in_comment_line: bool,
}

impl StreamText {
    fn read(tree: &SyntaxTree, operation: &'static str) -> Result<Self, EditError> {
        let src = text_of(tree);
        let nl = line_ending(&src);
        let layout = |what: &str| EditError::layout(operation, what);
        if Stream::cast(tree.root().clone()).is_none() {
            return Err(EditError::internal(format!(
                "{operation}: the root of the tree is not a stream"
            )));
        }
        let mut docs = Vec::new();
        for (index, node) in documents(tree.root()).into_iter().enumerate() {
            let first = first_content(&node).ok_or_else(|| layout("a document has no content"))?;
            let last = last_content(&node).ok_or_else(|| layout("a document has no content"))?;
            let content = usize::from(first.text_range().start());
            let line = line_start(&src, content);
            let (block, start) = leading_span(&node)
                .filter(|(_, start)| *start == line)
                .ok_or_else(|| layout("a document does not start its line"))?;
            let document = Document::cast(node.clone());
            let directives = document.as_ref().is_some_and(|d| d.directives().is_some());
            let explicit_start = directives
                || document
                    .as_ref()
                    .is_some_and(|d| d.directives_end_token().is_some());
            let explicit_end = document
                .as_ref()
                .is_some_and(|d| d.document_end_token().is_some());

            let lead = match index == 0 && explicit_start {
                true => start..start,
                false => block..start,
            };
            let end = usize::from(last.text_range().end());
            let (end, next) = if ends_with_break(&src[..end]) {
                (end, Some(end))
            } else {
                let rest = &src[end..];
                let tail = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
                let after = tail.trim_start_matches([' ', '\t']);
                if !after.is_empty() && !after.starts_with('#') {
                    return Err(layout("a document shares its last line with other content"));
                }
                let end = end + tail.len();
                (end, break_len(&src[end..]).map(|len| end + len))
            };
            docs.push(DocumentText {
                node,
                lead,
                line,
                end,
                next,
                directives,
                explicit_start,
                explicit_end,
                stream_comment: block < start,
            });
        }

        let ends_in_comment_line = {
            use crate::syntax::tree_utils::{last_token, prev_token};
            let mut last = last_token(tree.root());
            if last
                .as_ref()
                .is_some_and(|t| t.kind() == SyntaxKind::NEWLINE)
            {
                last = last.as_ref().and_then(prev_token);
            }
            last.filter(|t| t.kind() == SyntaxKind::COMMENT)
                .is_some_and(|comment| {
                    let start = usize::from(comment.text_range().start());
                    src[line_start(&src, start)..start]
                        .bytes()
                        .all(|b| b == b' ' || b == b'\t')
                })
        };
        Ok(Self {
            operation,
            src,
            nl,
            docs,
            ends_in_comment_line,
        })
    }

    fn out_of_range(&self, index: usize) -> EditError {
        EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
            Vec::new(),
            index,
            self.docs.len(),
        ))
    }

    fn style(&self, tree: &SyntaxTree, layout: Widths) -> Style {
        Style::for_edit(&self.src, tree.root(), layout)
    }

    fn reorder(&self, tree: &mut SyntaxTree, order: &[usize]) -> Result<(), EditError> {
        if order.iter().enumerate().all(|(j, &i)| i == j) {
            return Ok(());
        }

        let (patch, trimmed) = self.reorder_patch(order, true)?;
        match self.commit_reorder(tree, order, patch) {
            Err(EditError::Internal(_)) if trimmed => {
                let (patch, _) = self.reorder_patch(order, false)?;
                self.commit_reorder(tree, order, patch)
            }
            result => result,
        }
    }

    fn reorder_patch(&self, order: &[usize], trim: bool) -> Result<(Patch, bool), EditError> {
        let (src, nl, docs) = (&self.src, self.nl, &self.docs);
        let len = docs.len();

        let mut gaps: Vec<&str> = vec![""];
        for pair in docs.windows(2) {
            match pair[0].next {
                Some(next) if next <= pair[1].lead.start => {
                    gaps.push(&src[next..pair[1].lead.start])
                }
                _ => {
                    return Err(EditError::layout(
                        self.operation,
                        "two documents share a line",
                    ));
                }
            }
        }
        let (first, last) = (&docs[0], &docs[len - 1]);
        let ends_with_line_break = last.next.is_some();

        let stream_comment = first.explicit_start && first.stream_comment;

        let mut out = String::with_capacity(last.end - first.lead.start + 16);
        let mut trimmed = false;
        for (j, &from) in order.iter().enumerate() {
            let doc = &docs[from];
            let before = j.checked_sub(1).map(|p| &docs[order[p]]);
            let after = order.get(j + 1).map(|&n| &docs[n]);
            out.push_str(gaps[j]);
            let needs_start = !doc.explicit_start
                && match before {
                    Some(before) => !before.explicit_end,
                    None => stream_comment,
                };

            let needs_end = !doc.explicit_end && after.is_some_and(|after| after.directives);
            if needs_start {
                out.push_str("---");
                out.push_str(nl);
            }
            let mut body = &src[doc.lead.start..doc.end];

            let own_break = ends_with_break(body);
            let is_last = j + 1 == len;
            if needs_end {
                out.push_str(body);
                if !own_break {
                    out.push_str(nl);
                }
                out.push_str("...");
                out.push_str(nl);
                continue;
            }
            if trim && is_last && !ends_with_line_break && own_break {
                let without = body.strip_suffix('\n').unwrap_or(body);
                body = without.strip_suffix('\r').unwrap_or(without);
                trimmed = true;
                out.push_str(body);
                continue;
            }
            out.push_str(body);
            let own = doc.next.map_or("", |next| &src[doc.end..next]);
            if !own_break && (!is_last || ends_with_line_break) {
                out.push_str(if own.is_empty() { nl } else { own });
            }
        }
        let end = last.next.unwrap_or(last.end);
        Ok((Patch::replace_range(first.lead.start..end, out), trimmed))
    }

    fn commit_reorder(
        &self,
        tree: &mut SyntaxTree,
        order: &[usize],
        patch: Patch,
    ) -> Result<(), EditError> {
        let comments = |root: &SyntaxNode| -> Vec<String> {
            let mut comments: Vec<String> = root
                .descendants_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .filter(|t| t.kind() == SyntaxKind::COMMENT)
                .map(|t| t.text().to_string())
                .collect();
            comments.sort();
            comments
        };

        let commented = self.src.contains('#');
        replace_text(tree, vec![patch], |old, new| {
            let new_docs = documents(new);
            if new_docs.len() != order.len() {
                return Err(format!(
                    "the stream would have {} documents where {} were intended",
                    new_docs.len(),
                    order.len()
                ));
            }
            for (&from, new_doc) in order.iter().zip(&new_docs) {
                same_document(&self.docs[from].node, new_doc)?;
            }
            if commented && comments(old) != comments(new) {
                return Err("the edit would lose or change a comment".to_string());
            }
            Ok(())
        })
        .map_err(|e| in_operation(self.operation, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::document_shapes;

    fn map(pairs: &[(&str, i64)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (Value::from(*k), Value::Integer(*v)))
                .collect(),
        )
    }

    fn run(
        source: &str,
        op: impl FnOnce(&mut SyntaxTree) -> Result<(), EditError>,
    ) -> Result<String, EditError> {
        let mut tree = crate::parse(source).expect("source parses");
        match op(&mut tree) {
            Ok(()) => {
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

    fn insert_value(source: &str, index: Option<usize>, value: Value) -> Result<String, EditError> {
        run(source, |tree| {
            let node = match index {
                Some(index) => insert_document(tree, index, &value, &LayoutOptions::default())?,
                None => push_document(tree, &value, &LayoutOptions::default())?,
            };
            assert_eq!(node.kind(), SyntaxKind::DOCUMENT);
            assert!(node.ancestors().any(|n| &n == tree.root()), "node is live");
            let at = documents(tree.root())
                .iter()
                .position(|d| d == &node)
                .expect("a document of the stream");
            assert_eq!(at, index.unwrap_or(at));
            Ok(())
        })
    }

    #[track_caller]
    fn push(source: &str, expected: &str) {
        assert_eq!(
            insert_value(source, None, map(&[("b", 2)])).as_deref(),
            Ok(expected),
            "push on {source:?}"
        );
    }

    #[track_caller]
    fn insert_at(index: usize, source: &str, expected: &str) {
        assert_eq!(
            insert_value(source, Some(index), map(&[("k", 0)])).as_deref(),
            Ok(expected),
            "insert at {index} on {source:?}"
        );
    }

    #[track_caller]
    fn remove(index: usize, source: &str, expected: &str) {
        assert_eq!(
            run(source, |tree| remove_document(tree, index)).as_deref(),
            Ok(expected),
            "remove {index} on {source:?}"
        );
    }

    #[track_caller]
    fn set_root(index: usize, source: &str, expected: &str) {
        assert_eq!(
            run(source, |tree| set_document_root(
                tree,
                index,
                &map(&[("a", 1)]),
                &LayoutOptions::default(),
            )
            .map(|_| ()))
            .as_deref(),
            Ok(expected),
            "set root {index} on {source:?}"
        );
    }

    #[test]
    fn the_first_document_of_a_stream() {
        push("", "b: 2\n");
        push("\n\n", "\n\nb: 2\n");

        push("# only\n", "# only\n\nb: 2\n");
        push("# only", "# only\n\nb: 2");
        push("# only\n\n", "# only\n\nb: 2\n");
        insert_at(0, "", "k: 0\n");

        assert_eq!(
            insert_value("", None, "text".into()).as_deref(),
            Ok("text\n")
        );
        assert_eq!(
            insert_value("# c\n", None, Value::Array(vec![Value::Integer(1)])).as_deref(),
            Ok("# c\n\n- 1\n")
        );
    }

    #[test]
    fn push_starts_a_document_with_a_marker() {
        push("a: 1\n", "a: 1\n---\nb: 2\n");
        push("a: 1\n...\n", "a: 1\n...\n---\nb: 2\n");
        push("--- text\n", "--- text\n---\nb: 2\n");
        push(
            "--- text\n--- |\n  x\n",
            "--- text\n--- |\n  x\n---\nb: 2\n",
        );
        push(
            "%YAML 1.2\n---\na: 1\n",
            "%YAML 1.2\n---\na: 1\n---\nb: 2\n",
        );

        push("---\n", "---\n---\nb: 2\n");
        push("...\n", "...\n---\nb: 2\n");

        push("a: 1 # c\n", "a: 1 # c\n---\nb: 2\n");
        push("a: 1\n\n", "a: 1\n\n---\nb: 2\n");
        push("a: 1\n# tail\n", "a: 1\n# tail\n\n---\nb: 2\n");
        push("a: 1\n  # tail", "a: 1\n  # tail\n\n---\nb: 2");

        push("a: |\n  # x\n", "a: |\n  # x\n---\nb: 2\n");
    }

    #[test]
    fn push_keeps_the_end_of_the_stream() {
        push("a: 1", "a: 1\n---\nb: 2");
        push("a: |\n  x", "a: |\n  x\n---\nb: 2");

        assert_eq!(
            insert_value("a: 1", None, "two\nlines\n".into()).as_deref(),
            Ok("a: 1\n---\n|\n  two\n  lines\n")
        );

        push("a: |+\n  x\n\n", "a: |+\n  x\n\n---\nb: 2\n");
        let tree = crate::parse("a: |+\n  x\n\n---\nb: 2\n").unwrap();
        assert_eq!(
            document_shapes(&tree).unwrap()[0],
            Value::Object(vec![("a".into(), "x\n\n".into())])
        );

        assert_eq!(
            insert_value(
                "a: 1\r\n",
                None,
                Value::Object(vec![("b".into(), Value::Array(vec![Value::Integer(1)]))])
            )
            .as_deref(),
            Ok("a: 1\r\n---\r\nb:\r\n  - 1\r\n")
        );
    }

    #[test]
    fn a_new_document_takes_the_style_of_the_stream() {
        let nested = Value::Object(vec![(
            "x".into(),
            Value::Object(vec![(
                "k".into(),
                Value::Array(vec![Value::Integer(1), Value::Integer(2)]),
            )]),
        )]);
        assert_eq!(
            insert_value("a:\n    b: 1\n", None, nested.clone()).as_deref(),
            Ok("a:\n    b: 1\n---\nx:\n    k:\n        - 1\n        - 2\n")
        );
        assert_eq!(
            insert_value("a:\n- b\n", Some(0), nested.clone()).as_deref(),
            Ok("---\nx:\n  k:\n  - 1\n  - 2\n---\na:\n- b\n")
        );

        assert_eq!(
            insert_value("", None, nested).as_deref(),
            Ok("x:\n  k:\n    - 1\n    - 2\n")
        );
    }

    #[test]
    fn insert_before_a_document() {
        insert_at(1, "a: 1\n---\nb: 2\n", "a: 1\n---\nk: 0\n---\nb: 2\n");
        insert_at(0, "--- a\n--- b\n", "---\nk: 0\n--- a\n--- b\n");
        insert_at(2, "--- a\n--- b\n", "--- a\n--- b\n---\nk: 0\n");

        insert_at(0, "a: 1\n", "---\nk: 0\n---\na: 1\n");
        insert_at(0, "text", "---\nk: 0\n---\ntext");
        insert_at(1, "a: 1\n...\nb: 2\n", "a: 1\n...\n---\nk: 0\n---\nb: 2\n");

        insert_at(
            0,
            "%YAML 1.2\n---\nb: 2\n",
            "---\nk: 0\n...\n%YAML 1.2\n---\nb: 2\n",
        );
        insert_at(
            1,
            "a: 1\n...\n%TAG !e! tag:e.com,2000:\n--- !e!x\nb: 2\n",
            "a: 1\n...\n---\nk: 0\n...\n%TAG !e! tag:e.com,2000:\n--- !e!x\nb: 2\n",
        );
    }

    #[test]
    fn insert_and_the_comments_between_documents() {
        insert_at(
            1,
            "a: 1\n# detached\n\n# about b\n---\nb: 2\n",
            "a: 1\n# detached\n\n---\nk: 0\n# about b\n---\nb: 2\n",
        );

        insert_at(0, "# about a\na: 1\n", "---\nk: 0\n---\n# about a\na: 1\n");
        insert_at(
            0,
            "# header\n\n# about a\na: 1\n",
            "# header\n\n---\nk: 0\n---\n# about a\na: 1\n",
        );

        insert_at(
            0,
            "# stream\n---\na: 1\n",
            "# stream\n---\nk: 0\n---\na: 1\n",
        );

        let source = "a: 1\n...\n# about b\nb: 2\n";
        let mut tree = crate::parse(source).unwrap();
        insert_document(&mut tree, 1, &Value::from(7), &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "a: 1\n...\n---\n7\n---\n# about b\nb: 2\n");
        let stream = Stream::cast(tree.root().clone()).unwrap();
        assert_eq!(
            stream
                .documents()
                .nth(2)
                .unwrap()
                .leading_comment()
                .as_deref(),
            Some("about b")
        );
    }

    #[test]
    fn remove_takes_the_document_and_its_markers() {
        remove(0, "a: 1\n", "");
        remove(0, "--- text\n", "");
        remove(0, "---\n", "");
        remove(0, "%YAML 1.2\n---\na: 1\n...\n", "");
        remove(0, "a: 1\n---\nb: 2\n", "---\nb: 2\n");
        remove(1, "a: 1\n---\nb: 2\n", "a: 1\n");
        remove(1, "--- a\n--- b\n--- c\n", "--- a\n--- c\n");
        remove(1, "a: 1\n...\nb: 2\n...\nc: 3\n", "a: 1\n...\nc: 3\n");

        remove(1, "a: 1\n---\nb: 2", "a: 1");
        remove(1, "a: |\n  x\n---\nb: 2", "a: |\n  x\n");
        remove(0, "a: 1\n---\nb: 2", "---\nb: 2");

        remove(1, "a: |+\n  x\n\n---\nb: 2\n", "a: |+\n  x\n\n");
        remove(0, "a: |+\n  x\n\n---\nb: 2\n", "---\nb: 2\n");

        remove(1, "a: 1\r\n--- b\r\n...\r\nc\r\n", "a: 1\r\n---\r\nc\r\n");
    }

    #[test]
    fn remove_and_the_markers_of_the_neighbours() {
        remove(1, "--- a\n--- b\n...\nc\n", "--- a\n---\nc\n");
        remove(1, "a\n--- b\n...\n# about c\nc\n", "a\n---\n# about c\nc\n");

        remove(0, "a\n...\nb\n", "b\n");

        remove(
            1,
            "--- a\n--- b\n...\n%YAML 1.2\n---\nc\n",
            "--- a\n...\n%YAML 1.2\n---\nc\n",
        );
        remove(
            1,
            "a: |+\n  x\n\n--- b\n...\n%YAML 1.2\n---\nc\n",
            "a: |+\n  x\n\n...\n%YAML 1.2\n---\nc\n",
        );

        remove(0, "a\n...\n%YAML 1.2\n---\nc\n", "%YAML 1.2\n---\nc\n");
    }

    #[test]
    fn remove_and_comments() {
        remove(
            1,
            "a: 1\n# about b\n--- # x\nb: 2 # y\n... # end\n# tail\n",
            "a: 1\n# tail\n",
        );
        remove(
            1,
            "a: 1\n\n# detached\n\n# about b\n---\nb: 2\n\n# tail\n",
            "a: 1\n\n# detached\n\n\n# tail\n",
        );

        remove(0, "# header\n\n---\na: 1\n", "# header\n\n");
        remove(0, "# about a\na: 1\n# tail\n", "# tail\n");

        remove(0, "# stream\n---\na: 1\n", "# stream\n");
        remove(
            0,
            "# stream\n---\na: 1\n---\nb: 2\n",
            "# stream\n---\nb: 2\n",
        );
        remove(0, "# stream\n--- a\n...\nb\n", "# stream\n---\nb\n");

        remove(
            1,
            "a\n...\n\u{FEFF}b\n\u{FEFF}--- c\n",
            "a\n...\n\u{FEFF}--- c\n",
        );
        remove(0, "\u{FEFF}a\n--- b\n", "\u{FEFF}--- b\n");
    }

    #[test]
    fn a_tagged_root_keeps_its_leading_comment() {
        let source = "# about\n!t x\n";
        let mut tree = crate::parse(source).unwrap();
        let comment = |tree: &SyntaxTree| {
            let stream = Stream::cast(tree.root().clone()).unwrap();
            stream.documents().last().unwrap().leading_comment()
        };
        assert_eq!(comment(&tree).as_deref(), Some("about"));
        insert_document(&mut tree, 0, &Value::from(1), &LayoutOptions::default()).unwrap();
        assert_eq!(tree.emit(), "---\n1\n---\n# about\n!t x\n");
        assert_eq!(comment(&tree).as_deref(), Some("about"));
    }

    #[test]
    fn set_root_of_a_document_without_one() {
        set_root(0, "---\n", "---\na: 1\n");
        set_root(0, "---", "---\na: 1");
        set_root(0, "%YAML 1.2\n---\n", "%YAML 1.2\n---\na: 1\n");
        set_root(0, "--- # c\n...\n", "--- # c\na: 1\n...\n");
        set_root(0, "...\n", "a: 1\n...\n");
        set_root(1, "x\n---\n---\ny\n", "x\n---\na: 1\n---\ny\n");
        set_root(0, "---\r\n...\r\n", "---\r\na: 1\r\n...\r\n");

        set_root(0, "x: 0 # c\n", "a: 1\n");
        set_root(1, "x\n--- old\n", "x\n---\na: 1\n");
    }

    #[test]
    fn wrong_index() {
        let out_of_range = |_operation, index, len| {
            EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(vec![], index, len))
        };
        assert_eq!(
            insert_value("a: 1\n", Some(2), Value::Null),
            Err(out_of_range("insert_document", 2, 1))
        );
        assert_eq!(
            insert_value("# c\n", Some(1), Value::Null),
            Err(out_of_range("insert_document", 1, 0))
        );
        assert_eq!(
            run("a: 1\n", |tree| remove_document(tree, 1)),
            Err(out_of_range("remove_document", 1, 1))
        );
        assert_eq!(
            run("", |tree| remove_document(tree, 0)),
            Err(out_of_range("remove_document", 0, 0))
        );
        assert_eq!(
            run("", |tree| set_document_root(
                tree,
                0,
                &Value::from(1),
                &LayoutOptions::default()
            )
            .map(|_| ())),
            Err(out_of_range("set_document_root", 0, 0))
        );
    }

    #[test]
    fn values_and_references() {
        let source = "a: &x 1\n---\nb: *x\n--- *nope\n";
        let shapes = |text: &str| document_shapes(&crate::parse(text).unwrap()).unwrap();
        let before = shapes(source);

        for index in 0..3 {
            let out = run(source, |tree| remove_document(tree, index)).unwrap();
            let mut expected = before.clone();
            expected.remove(index);
            assert_eq!(shapes(&out), expected, "{out:?}");
        }

        for index in 0..=3 {
            let value = Value::Array(vec![Value::Alias("x".into())]);
            let out = insert_value(source, Some(index), value.clone()).unwrap();
            let mut expected = before.clone();
            expected.insert(index, value);
            assert_eq!(shapes(&out), expected, "{out:?}");
        }

        let err = insert_value(source, None, Value::Alias("no good".into())).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
    }

    fn mv(source: &str, from: usize, to: usize) -> Result<String, EditError> {
        run(source, |tree| {
            let node = move_document(tree, from, to)?;
            assert_eq!(node.kind(), SyntaxKind::DOCUMENT);
            assert_eq!(
                documents(tree.root()).get(to),
                Some(&node),
                "the moved document"
            );
            Ok(())
        })
    }

    #[track_caller]
    fn there_and_back(from: usize, to: usize, source: &str, expected: &str) {
        assert_eq!(
            mv(source, from, to).as_deref(),
            Ok(expected),
            "{from} -> {to} on {source:?}"
        );
        assert_eq!(
            mv(expected, to, from).as_deref(),
            Ok(source),
            "{to} -> {from} on {expected:?}"
        );
    }

    #[track_caller]
    fn one_way(from: usize, to: usize, source: &str, expected: &str, back: &str) {
        assert_eq!(
            mv(source, from, to).as_deref(),
            Ok(expected),
            "{from} -> {to} on {source:?}"
        );
        assert_ne!(back, source);
        assert_eq!(
            mv(expected, to, from).as_deref(),
            Ok(back),
            "{to} -> {from} on {expected:?}"
        );
    }

    #[test]
    fn a_document_moves_with_its_lines() {
        let three = "--- a\n--- b\n--- c\n";
        there_and_back(0, 2, three, "--- b\n--- c\n--- a\n");
        there_and_back(2, 0, three, "--- c\n--- a\n--- b\n");
        there_and_back(0, 1, three, "--- b\n--- a\n--- c\n");
        assert_eq!(mv(three, 1, 1).as_deref(), Ok(three));

        there_and_back(
            0,
            1,
            "%YAML 1.2\n---\na: 1 # one\n...\n---\nb:\n  - 2\n...\n",
            "---\nb:\n  - 2\n...\n%YAML 1.2\n---\na: 1 # one\n...\n",
        );
        there_and_back(
            1,
            0,
            "---\na: 1\n... # end\n%TAG !e! tag:e,2000:\n--- !e!x\nb: 2\n...\n",
            "%TAG !e! tag:e,2000:\n--- !e!x\nb: 2\n...\n---\na: 1\n... # end\n",
        );

        there_and_back(0, 1, "---\n--- b\n", "--- b\n---\n");

        there_and_back(0, 1, "--- a\n--- b", "--- b\n--- a");
        there_and_back(0, 1, "---\na: 1\n---\nb: 2", "---\nb: 2\n---\na: 1");

        there_and_back(0, 1, "--- a\r\n--- b\r\n", "--- b\r\n--- a\r\n");
    }

    #[test]
    fn comments_travel_and_what_is_between_documents_stays() {
        there_and_back(
            1,
            2,
            "--- a\n# about b\n--- b\n# about c\n--- c # c\n",
            "--- a\n# about c\n--- c # c\n# about b\n--- b\n",
        );

        there_and_back(
            0,
            2,
            "--- a\n\n# detached\n\n--- b\n\n--- c\n",
            "--- b\n\n# detached\n\n--- c\n\n--- a\n",
        );

        there_and_back(
            0,
            1,
            "---\n# about a\na: 1\n---\n# about b\nb: 2\n",
            "---\n# about b\nb: 2\n---\n# about a\na: 1\n",
        );

        there_and_back(
            0,
            1,
            "# stream\n---\na: 1\n---\nb: 2\n",
            "# stream\n---\nb: 2\n---\na: 1\n",
        );
        there_and_back(
            0,
            1,
            "# header\n\n# stream\n--- a\n--- b\n# end\n",
            "# header\n\n# stream\n--- b\n--- a\n# end\n",
        );
    }

    #[test]
    fn a_bare_document_gains_a_marker_behind_another() {
        one_way(
            0,
            1,
            "a: 1\n---\nb: 2\n",
            "---\nb: 2\n---\na: 1\n",
            "---\na: 1\n---\nb: 2\n",
        );

        one_way(
            0,
            1,
            "# about a\na: 1\n---\nb: 2\n",
            "---\nb: 2\n---\n# about a\na: 1\n",
            "---\n# about a\na: 1\n---\nb: 2\n",
        );

        there_and_back(0, 1, "a: 1\n...\nb: 2\n...\n", "b: 2\n...\na: 1\n...\n");
        one_way(
            1,
            0,
            "a: 1\n...\nb: 2\n",
            "b: 2\n---\na: 1\n...\n",
            "---\na: 1\n...\nb: 2\n",
        );

        there_and_back(1, 0, "--- a\n...\nb: 2\n", "b: 2\n--- a\n...\n");
        one_way(
            1,
            0,
            "# stream\n--- a\n...\nb: 2\n",
            "# stream\n---\nb: 2\n--- a\n...\n",
            "# stream\n--- a\n...\n---\nb: 2\n",
        );
    }

    #[test]
    fn a_document_gains_an_end_marker_in_front_of_directives() {
        one_way(
            1,
            0,
            "%YAML 1.2\n---\na: 1\n---\nb: 2\n",
            "---\nb: 2\n...\n%YAML 1.2\n---\na: 1\n",
            "%YAML 1.2\n---\na: 1\n---\nb: 2\n...\n",
        );

        one_way(
            1,
            0,
            "%YAML 1.2\n---\na: 1\n--- |+\n  t\n\n",
            "--- |+\n  t\n\n...\n%YAML 1.2\n---\na: 1\n",
            "%YAML 1.2\n---\na: 1\n--- |+\n  t\n\n...\n",
        );

        one_way(
            2,
            1,
            "--- a # a\n--- b\n...\n%YAML 1.2\n--- c\n",
            "--- a # a\n...\n%YAML 1.2\n--- c\n--- b\n...\n",
            "--- a # a\n...\n--- b\n...\n%YAML 1.2\n--- c\n",
        );
    }

    #[test]
    fn a_comment_above_a_marker_becomes_the_streams_at_the_top() {
        one_way(
            1,
            0,
            "--- a\n# about b\n--- b\n",
            "# about b\n--- b\n--- a\n",
            "# about b\n--- a\n--- b\n",
        );
        let tree = crate::parse("# about b\n--- b\n--- a\n").unwrap();
        let stream = Stream::cast(tree.root().clone()).unwrap();
        assert_eq!(stream.leading_comment().as_deref(), Some("about b"));
    }

    #[test]
    fn block_scalars_at_the_end_of_a_stream() {
        there_and_back(0, 1, "--- |\n  t\n--- b", "--- b\n--- |\n  t");

        one_way(
            0,
            1,
            "--- |+\n  t\n\n--- b",
            "--- b\n--- |+\n  t\n\n",
            "--- |+\n  t\n\n--- b\n",
        );
    }

    #[test]
    fn reorder_takes_a_permutation() {
        let reorder =
            |source: &str, order: &[usize]| run(source, |tree| reorder_documents(tree, order));
        let source = "a: 1\n---\nb: 2\n# about c\n--- c\n";
        assert_eq!(
            reorder(source, &[2, 0, 1]).as_deref(),
            Ok("# about c\n--- c\n---\na: 1\n---\nb: 2\n")
        );
        assert_eq!(reorder(source, &[0, 1, 2]).as_deref(), Ok(source));
        for order in [&[0, 1][..], &[0, 1, 1], &[0, 1, 3], &[0, 1, 2, 2]] {
            let err = reorder(source, order).unwrap_err();
            assert_eq!(
                err.to_string(),
                "invalid options: the order must name each of the 3 \
                 documents once"
            );
        }
        assert_eq!(reorder("", &[]).as_deref(), Ok(""));
        let out_of_range = |index, len| {
            Err(EditError::IndexOutOfRange(itocore::IndexOutOfRange::new(
                vec![],
                index,
                len,
            )))
        };
        assert_eq!(mv(source, 3, 0), out_of_range(3, 3));
        assert_eq!(mv(source, 0, 3), out_of_range(3, 3));
        assert_eq!(mv("# c\n", 0, 0), out_of_range(0, 0));
    }

    #[test]
    fn moved_values_and_references() {
        let source = "a: &x 1\nb: *x\n---\n- *x\n--- &x\nc: *x\n";
        let shapes = |text: &str| document_shapes(&crate::parse(text).unwrap()).unwrap();
        let before = shapes(source);
        for from in 0..3 {
            for to in 0..3 {
                let out = mv(source, from, to).unwrap();
                let mut expected = before.clone();
                let moved = expected.remove(from);
                expected.insert(to, moved);
                assert_eq!(shapes(&out), expected, "{from} -> {to}: {out:?}");
            }
        }
    }
}
