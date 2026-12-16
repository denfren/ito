use std::ops::Range;

use crate::syntax::SyntaxKind::*;
use crate::syntax::{SyntaxElement, SyntaxNode, SyntaxToken};

fn erng(e: &SyntaxElement) -> Range<usize> {
    let r = e.text_range();
    usize::from(r.start())..usize::from(r.end())
}

pub(crate) struct Lead {
    pub comments: Vec<SyntaxToken>,

    pub range: Range<usize>,

    pub indent: String,

    pub at_line_start: bool,
}

pub(crate) fn lead(node: &SyntaxNode) -> Lead {
    if node.kind() == TABLE {
        return lead_of_table(node);
    }
    let node_start = usize::from(node.text_range().start());
    let mut line_start = node_start;
    let mut indent = String::new();
    let mut t = node.prev_sibling_or_token();
    if let Some(e) = &t
        && e.kind() == WHITESPACE
    {
        line_start = erng(e).start;
        indent = e
            .as_token()
            .map(|t| t.text().to_string())
            .unwrap_or_default();
        t = e.prev_sibling_or_token();
    }

    let at_line_start = match &t {
        None => true,
        Some(e) => matches!(e.kind(), NEWLINE | BOM),
    };
    let mut comments = Vec::new();
    let mut start = line_start;
    if at_line_start {
        while let Some(nl) = &t {
            let Some(c) = nl.prev_sibling_or_token() else {
                break;
            };
            if c.kind() != COMMENT {
                break;
            }
            let mut cstart = erng(&c).start;
            let mut u = c.prev_sibling_or_token();
            if let Some(w) = &u
                && w.kind() == WHITESPACE
            {
                cstart = erng(w).start;
                u = w.prev_sibling_or_token();
            }
            let own_line = match &u {
                None => true,
                Some(e) => matches!(e.kind(), NEWLINE | BOM),
            };
            if !own_line {
                break;
            }
            comments.push(c.into_token().expect("a COMMENT is a token"));
            start = cstart;
            t = u;
        }
    }
    comments.reverse();
    Lead {
        comments,
        range: start..line_start,
        indent,
        at_line_start,
    }
}

fn lead_of_table(table: &SyntaxNode) -> Lead {
    let mut comments = Vec::new();
    let mut first_comment_line: Option<usize> = None;

    let mut line_start = usize::from(table.text_range().start());
    let mut indent = String::new();
    for e in table.children_with_tokens() {
        let kind = e.kind();
        match kind {
            COMMENT => {
                first_comment_line.get_or_insert(line_start);
                comments.extend(e.into_token());
            }
            NEWLINE => {
                line_start = erng(&e).end;
                indent.clear();
            }
            WHITESPACE => {
                indent = e
                    .as_token()
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
            }
            HEADER => break,
            _ => {}
        }
        if kind == COMMENT {
            indent.clear();
        }
    }

    Lead {
        range: first_comment_line.unwrap_or(line_start)..line_start,
        comments,
        indent,
        at_line_start: true,
    }
}

pub(crate) struct Trail {
    pub comment: Option<SyntaxToken>,

    pub insert: Option<Range<usize>>,

    pub gap: Option<Range<usize>>,
}

pub(crate) fn trail(node: &SyntaxNode) -> Trail {
    fn skip_ws(mut cur: Option<SyntaxElement>, mut pos: usize) -> (Option<SyntaxElement>, usize) {
        while let Some(e) = cur.clone()
            && e.kind() == WHITESPACE
        {
            pos = erng(&e).end;
            cur = e.next_sibling_or_token();
        }
        (cur, pos)
    }
    let node_end = usize::from(node.text_range().end());
    let in_list = node
        .parent()
        .is_some_and(|p| matches!(p.kind(), ARRAY | INLINE_TABLE));

    let (after, cur) = {
        let (c, _) = skip_ws(node.next_sibling_or_token(), node_end);
        match c {
            Some(e) if in_list && e.kind() == COMMA => (erng(&e).end, e.next_sibling_or_token()),
            _ => (node_end, node.next_sibling_or_token()),
        }
    };
    let (cur, ws_end) = skip_ws(cur, after);
    match &cur {
        Some(e) if e.kind() == COMMENT => Trail {
            comment: e.as_token().cloned(),
            insert: None,
            gap: (after < erng(e).start).then(|| after..erng(e).start),
        },
        Some(e) if e.kind() == NEWLINE => Trail {
            comment: None,
            insert: Some(after..ws_end),
            gap: None,
        },
        None => Trail {
            comment: None,
            insert: Some(after..ws_end),
            gap: None,
        },
        _ => Trail {
            comment: None,
            insert: None,
            gap: None,
        },
    }
}

pub(crate) fn text_of(token: &SyntaxToken) -> String {
    itocore::comment::payload(token.text()).to_string()
}

pub(crate) fn read_leading(node: &SyntaxNode) -> Option<String> {
    let comments = lead(node).comments;
    if comments.is_empty() {
        return None;
    }
    Some(comments.iter().map(text_of).collect::<Vec<_>>().join("\n"))
}

pub(crate) fn trail_anchor(node: &SyntaxNode) -> Option<SyntaxNode> {
    if node.kind() == TABLE {
        node.children().find(|n| n.kind() == HEADER)
    } else {
        Some(node.clone())
    }
}

pub(crate) fn read_trailing(node: &SyntaxNode) -> Option<String> {
    trail(&trail_anchor(node)?).comment.map(|t| text_of(&t))
}
