use std::ops::Range;

use rowan::{GreenNodeData, GreenTokenData, NodeOrToken};

use crate::SyntaxTree;
use crate::ast::{AstNode, Node, Scalar};
use crate::edit::EditError;
use crate::shared::excerpt;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use crate::value::decode::untagged_scalar;

#[derive(Debug, Clone)]
pub(crate) struct Patch {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
}

impl Patch {
    pub(crate) fn insert(at: usize, text: impl Into<String>) -> Self {
        Self {
            range: at..at,
            text: text.into(),
        }
    }

    pub(crate) fn replace(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }
}

pub(crate) fn patched(src: &str, patches: Vec<Patch>) -> Option<String> {
    let edits = patches.iter().map(|p| (p.range.clone(), p.text.as_str()));
    itocore::commit::apply_splices(src, edits)
        .ok()
        .map(|(text, _)| text)
}

pub(crate) fn line_ending(src: &str) -> &'static str {
    match src.find(['\n', '\r']) {
        Some(i) if src[i..].starts_with("\r\n") => "\r\n",
        Some(i) if src[i..].starts_with('\r') => "\r",
        _ => "\n",
    }
}

pub(crate) fn text_of(tree: &SyntaxTree) -> String {
    tree.root().green().to_string()
}

pub(crate) fn parse_edited(old: &str, new: &str) -> Result<SyntaxTree, EditError> {
    use itocore::commit::{ErrorKey, Splice, SpliceMap, check};
    let first = match crate::parse(new) {
        Ok(tree) => return Ok(tree),
        Err(e) => e,
    };
    let (tree, after) = crate::parse_recover(new);
    let before = if old.is_empty() {
        Vec::new()
    } else {
        crate::parse_recover(old).1
    };

    let prefix = common_prefix(old, new);
    let suffix = common_suffix(&old[prefix..], &new[prefix..]);
    let map = SpliceMap::new([Splice::replace(
        prefix..old.len() - suffix,
        &new[prefix..new.len() - suffix],
    )])
    .map_err(|e| EditError::internal(e.to_string()))?;
    let keys = |errors: &[crate::ParseError]| -> Vec<ErrorKey<crate::ParseErrorKind>> {
        errors
            .iter()
            .map(|e| ErrorKey::new(e.kind, e.offset))
            .collect()
    };
    let result = check(&keys(&before), &keys(&after), &map);

    let changed_new = prefix..new.len() - suffix;
    let mut moved: Vec<&crate::ParseError> = result
        .resolved
        .iter()
        .map(|&i| &before[i])
        .filter(|e| map.map_offset(e.offset).is_none())
        .collect();
    let culprit = result.new.iter().map(|&j| &after[j]).find(|e| {
        let inside = changed_new.contains(&usize::from(e.offset));
        match moved
            .iter()
            .position(|m| inside && m.kind == e.kind && m.message == e.message)
        {
            Some(k) => {
                moved.swap_remove(k);
                false
            }
            None => true,
        }
    });
    match culprit {
        None => Ok(tree),
        Some(culprit) => {
            if let crate::ParseErrorKind::DepthLimit { max_depth } = culprit.kind {
                return Err(EditError::InvalidInput(itocore::InvalidInput::value(
                    format!(
                        "where it goes, the value would nest the document deeper than {max_depth} \
                     levels, the parser's limit"
                    ),
                )));
            }
            Err(EditError::internal(format!(
                "the edited text does not parse ({first}); the edit introduced the error \
                 {culprit}"
            )))
        }
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    let mut n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(n) || !b.is_char_boundary(n) {
        n -= 1;
    }
    n
}

fn common_suffix(a: &str, b: &str) -> usize {
    let mut n = a
        .bytes()
        .rev()
        .zip(b.bytes().rev())
        .take_while(|(x, y)| x == y)
        .count();
    while !a.is_char_boundary(a.len() - n) || !b.is_char_boundary(b.len() - n) {
        n -= 1;
    }
    n
}

pub(crate) fn ensure_readable(node: &SyntaxNode) -> Result<(), EditError> {
    if node
        .descendants_with_tokens()
        .any(|el| el.kind() == SyntaxKind::ERROR)
    {
        Err(EditError::unrepresentable(
            "edit",
            "the value has a parse error; edit around it or fix the text",
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn replace_text<T>(
    tree: &mut SyntaxTree,
    patches: Vec<Patch>,
    check: impl FnOnce(&SyntaxNode, &SyntaxNode) -> Result<T, String>,
) -> Result<T, EditError> {
    let src = text_of(tree);
    let text = patched(&src, patches)
        .ok_or_else(|| EditError::internal("the edit produced overlapping text changes"))?;
    let new = parse_edited(&src, &text)?;
    let out = check(tree.root(), new.root()).map_err(EditError::internal)?;
    tree.set_root(new.root().clone());
    Ok(out)
}

pub(crate) fn same_tokens(old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
    if same_green_tokens(old.green(), new.green()) {
        return Ok(());
    }

    Err(first_token_difference(old, new))
}

fn green_kind(raw: rowan::SyntaxKind) -> SyntaxKind {
    <crate::YamlLang as rowan::Language>::kind_from_raw(raw)
}

fn block_scalar_parts(node: &GreenNodeData) -> Option<(SyntaxKind, &str, &str)> {
    let mut tokens = node.children().filter_map(|el| match el {
        NodeOrToken::Token(t) if !green_kind(t.kind()).is_trivia() => Some(Some(t)),
        NodeOrToken::Token(_) => None,

        NodeOrToken::Node(_) => Some(None),
    });
    let first = tokens.next()??;
    let kind = green_kind(first.kind());
    if !kind.is_block_scalar() {
        return None;
    }
    let text = first.text();
    let indicators_end = crate::lexer::block_scalar_indicators_len(text);
    let (indicators, after) = text.split_at(indicators_end);
    let rest = after.trim_start_matches([' ', '\t']);
    let parts = match tokens.next() {
        None if rest.is_empty() || rest.starts_with(['\n', '\r']) => (kind, indicators, rest),

        Some(Some(content))
            if after.is_empty()
                && green_kind(content.kind()) == kind
                && content.text().starts_with(['\n', '\r']) =>
        {
            (kind, indicators, content.text())
        }
        _ => return None,
    };
    tokens.next().is_none().then_some(parts)
}

fn same_green_tokens(old: &GreenNodeData, new: &GreenNodeData) -> bool {
    if old.kind() != new.kind() {
        return false;
    }
    if green_kind(old.kind()) == SyntaxKind::SCALAR
        && let (Some(a), Some(b)) = (block_scalar_parts(old), block_scalar_parts(new))
    {
        return a == b;
    }
    let significant = |el: &NodeOrToken<&GreenNodeData, &GreenTokenData>| match el {
        NodeOrToken::Node(_) => true,
        NodeOrToken::Token(t) => !green_kind(t.kind()).is_trivia(),
    };
    let mut old_children = old.children().filter(significant);
    let mut new_children = new.children().filter(significant);
    loop {
        match (old_children.next(), new_children.next()) {
            (None, None) => return true,
            (Some(NodeOrToken::Node(a)), Some(NodeOrToken::Node(b))) => {
                if !same_green_tokens(a, b) {
                    return false;
                }
            }
            (Some(NodeOrToken::Token(a)), Some(NodeOrToken::Token(b)))
                if a.kind() == b.kind() && a.text() == b.text() => {}
            _ => return false,
        }
    }
}

fn first_token_difference(old: &SyntaxNode, new: &SyntaxNode) -> String {
    let changed = || {
        format!(
            "{:?} {:?} would change to {:?} {:?}",
            old.kind(),
            excerpt(old),
            new.kind(),
            excerpt(new)
        )
    };
    if old.kind() != new.kind() {
        return changed();
    }
    let significant = |el: &crate::SyntaxElement| match el {
        NodeOrToken::Node(_) => true,
        NodeOrToken::Token(t) => !t.kind().is_trivia(),
    };
    let mut old_children = old.children_with_tokens().filter(significant);
    let mut new_children = new.children_with_tokens().filter(significant);
    loop {
        match (old_children.next(), new_children.next()) {
            (None, None) => return changed(),
            (Some(NodeOrToken::Node(a)), Some(NodeOrToken::Node(b))) => {
                if !same_green_tokens(a.green(), b.green()) {
                    return first_token_difference(&a, &b);
                }
            }
            (Some(NodeOrToken::Token(a)), Some(NodeOrToken::Token(b)))
                if a.kind() == b.kind() && a.text() == b.text() => {}
            _ => return changed(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Insert(usize),

    Remove(usize),

    Reorder,
}

pub(crate) struct Edited {
    pub(crate) live: SyntaxNode,

    pub(crate) inserted: Option<SyntaxNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Key,

    Value,
}

pub(crate) struct Replaced {
    pub(crate) holder: SyntaxNode,

    pub(crate) node: SyntaxNode,

    pub(crate) props: Vec<SyntaxNode>,
}

pub(crate) fn slot_of(holder: &SyntaxNode, slot: Slot) -> Option<(Vec<SyntaxNode>, SyntaxNode)> {
    let keyed = holder.kind().is_mapping_entry();
    if slot == Slot::Key && !keyed {
        return None;
    }
    let mut colon = false;
    let mut props = Vec::new();
    for el in holder.children_with_tokens() {
        match el {
            NodeOrToken::Token(t) => {
                if keyed && t.kind() == SyntaxKind::COLON {
                    if slot == Slot::Key {
                        return None;
                    }
                    colon = true;
                    props.clear();
                }
            }
            NodeOrToken::Node(n) if n.kind() == SyntaxKind::NODE_PROPERTIES => props.push(n),
            NodeOrToken::Node(n) => {
                if Node::cast(n.clone()).is_some() {
                    let wanted = match slot {
                        Slot::Key => true,
                        Slot::Value => !keyed || colon,
                    };
                    if wanted {
                        return Some((props, n));
                    }
                }
                props.clear();
            }
        }
    }
    None
}

#[derive(Default)]
pub(crate) struct Compare {
    target: Option<(SyntaxNode, Change)>,
    edited: Option<Edited>,
    slot: Option<(SyntaxNode, Slot)>,
    replaced: Option<Replaced>,
    old_comments: Vec<SyntaxToken>,
    new_comments: Vec<SyntaxToken>,

    order: Vec<usize>,

    second: Option<(SyntaxNode, Change)>,
    second_edited: Option<Edited>,
}

impl Compare {
    fn comments_as_multiset(&self) -> Result<(), String> {
        let texts = |comments: &[SyntaxToken]| {
            let mut texts: Vec<String> = comments.iter().map(|c| c.text().to_string()).collect();
            texts.sort();
            texts
        };
        if texts(&self.old_comments) != texts(&self.new_comments) {
            return Err("the edit would lose or change a comment".to_string());
        }
        Ok(())
    }

    pub(crate) fn reorder(
        old_root: &SyntaxNode,
        new_root: &SyntaxNode,
        target: &SyntaxNode,
        order: &[usize],
    ) -> Result<Edited, String> {
        let mut cmp = Compare {
            target: Some((target.clone(), Change::Reorder)),
            order: order.to_vec(),
            ..Compare::default()
        };
        cmp.nodes(old_root, new_root)?;
        let edited = cmp
            .edited
            .take()
            .ok_or("the edited collection is not part of the tree")?;
        cmp.comments_as_multiset()?;
        Ok(edited)
    }

    pub(crate) fn transfer(
        old_root: &SyntaxNode,
        new_root: &SyntaxNode,
        source: &SyntaxNode,
        from: usize,
        target: &SyntaxNode,
        to: usize,
    ) -> Result<(Edited, Edited), String> {
        let mut cmp = Compare {
            target: Some((source.clone(), Change::Remove(from))),
            second: Some((target.clone(), Change::Insert(to))),
            ..Compare::default()
        };
        cmp.nodes(old_root, new_root)?;
        let source = cmp
            .edited
            .take()
            .ok_or("the source collection is not part of the tree")?;
        let target = cmp
            .second_edited
            .take()
            .ok_or("the target collection is not part of the tree")?;
        cmp.comments_as_multiset()?;
        Ok((source, target))
    }

    pub(crate) fn edit(
        old_root: &SyntaxNode,
        new_root: &SyntaxNode,
        target: &SyntaxNode,
        change: Change,
        dropped: &[Range<usize>],
    ) -> Result<Edited, String> {
        let mut cmp = Compare {
            target: Some((target.clone(), change)),
            ..Compare::default()
        };
        cmp.nodes(old_root, new_root)?;
        let edited = cmp
            .edited
            .take()
            .ok_or("the edited collection is not part of the tree")?;

        cmp.comments_kept(dropped)?;
        Ok(edited)
    }

    pub(crate) fn replace(
        old_root: &SyntaxNode,
        new_root: &SyntaxNode,
        holder: &SyntaxNode,
        slot: Slot,
        dropped: &[Range<usize>],
    ) -> Result<Replaced, String> {
        let mut cmp = Compare {
            slot: Some((holder.clone(), slot)),
            ..Compare::default()
        };
        cmp.nodes(old_root, new_root)?;
        let replaced = cmp
            .replaced
            .take()
            .ok_or("the edited entry is not part of the tree")?;
        cmp.comments_kept(dropped)?;
        Ok(replaced)
    }

    pub(crate) fn same(old_root: &SyntaxNode, new_root: &SyntaxNode) -> Result<(), String> {
        let mut cmp = Compare::default();
        cmp.nodes(old_root, new_root)?;
        cmp.comments_kept(&[])
    }

    fn comments_kept(&mut self, dropped: &[Range<usize>]) -> Result<(), String> {
        self.old_comments.sort_by_key(|c| c.text_range().start());
        self.new_comments.sort_by_key(|c| c.text_range().start());
        let kept = self.old_comments.iter().filter(|c| {
            let range = c.text_range();
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            !dropped.iter().any(|d| d.start <= start && end <= d.end)
        });
        if !kept
            .map(|c| c.text())
            .eq(self.new_comments.iter().map(|c| c.text()))
        {
            return Err("the edit would lose or move a comment".to_string());
        }
        Ok(())
    }

    pub(crate) fn nodes(&mut self, old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
        if let Some((target, change)) = &self.target
            && target == old
        {
            let change = *change;
            let edited = self.target(old, new, change)?;
            self.edited = Some(edited);
            return Ok(());
        }
        if let Some((target, change)) = &self.second
            && target == old
        {
            let change = *change;
            let edited = self.target(old, new, change)?;
            self.second_edited = Some(edited);
            return Ok(());
        }
        if let Some((holder, slot)) = &self.slot
            && holder == old
        {
            let slot = *slot;
            return self.holder(old, new, slot);
        }

        if !self.holds_target(old) && old.green() == new.green() {
            return Ok(());
        }
        let (old_kind, new_kind) = (old.kind(), new.kind());
        if is_scalar(old_kind) && is_scalar(new_kind) {
            let header = |node: &SyntaxNode| {
                node.children_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .filter(|t| t.kind() == SyntaxKind::COMMENT)
                    .collect::<Vec<_>>()
            };
            self.old_comments.extend(header(old));
            self.new_comments.extend(header(new));
            return same_scalar(old, new);
        }
        if class(old_kind) != class(new_kind) {
            return Err(format!(
                "{old_kind:?} {:?} became {new_kind:?} {:?}",
                excerpt(old),
                excerpt(new)
            ));
        }
        self.children(old, new)
    }

    fn holds_target(&self, node: &SyntaxNode) -> bool {
        let holds = |target: &SyntaxNode| node.text_range().contains_range(target.text_range());
        self.target
            .as_ref()
            .is_some_and(|(target, _)| holds(target))
            || self
                .second
                .as_ref()
                .is_some_and(|(target, _)| holds(target))
            || self.slot.as_ref().is_some_and(|(holder, _)| holds(holder))
    }

    fn holder(&mut self, old: &SyntaxNode, new: &SyntaxNode, slot: Slot) -> Result<(), String> {
        if class(old.kind()) != class(new.kind()) {
            return Err(format!(
                "the edited {:?} became {:?} {:?}",
                old.kind(),
                new.kind(),
                excerpt(new)
            ));
        }
        let what = match slot {
            Slot::Key => "key",
            Slot::Value => "value",
        };
        let (old_props, old_node) =
            slot_of(old, slot).ok_or_else(|| format!("the edited entry has no {what}"))?;
        let (new_props, new_node) = slot_of(new, slot)
            .ok_or_else(|| format!("the edited entry would have no {what} ({:?})", excerpt(new)))?;
        let old_rest = around_slot(old, &old_props, &old_node, &mut self.old_comments);
        let new_rest = around_slot(new, &new_props, &new_node, &mut self.new_comments);
        let changed = || {
            format!(
                "the content of {:?} {:?} would change to {:?}",
                old.kind(),
                excerpt(old),
                excerpt(new)
            )
        };
        if old_rest.len() != new_rest.len() {
            return Err(changed());
        }
        for pair in old_rest.into_iter().zip(new_rest) {
            match pair {
                (NodeOrToken::Node(a), NodeOrToken::Node(b)) => self.nodes(&a, &b)?,
                (NodeOrToken::Token(a), NodeOrToken::Token(b))
                    if a.kind() == b.kind() && a.text() == b.text() => {}
                _ => return Err(changed()),
            }
        }
        self.replaced = Some(Replaced {
            holder: new.clone(),
            node: new_node,
            props: new_props,
        });
        Ok(())
    }

    fn children(&mut self, old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
        let mut old_children = old.children_with_tokens();
        let mut new_children = new.children_with_tokens();
        let is_props = |el: &Option<crate::SyntaxElement>| {
            el.as_ref()
                .is_some_and(|el| el.kind() == SyntaxKind::NODE_PROPERTIES)
        };
        let mut a = next_significant(&mut old_children, &mut self.old_comments);
        let mut b = next_significant(&mut new_children, &mut self.new_comments);
        loop {
            if is_props(&a) || is_props(&b) {
                let run = |first: &mut Option<crate::SyntaxElement>,
                           rest: &mut rowan::SyntaxElementChildren<crate::YamlLang>,
                           comments: &mut Vec<SyntaxToken>| {
                    let mut tokens = Vec::new();
                    while let Some(NodeOrToken::Node(props)) = first
                        .as_ref()
                        .filter(|el| el.kind() == SyntaxKind::NODE_PROPERTIES)
                    {
                        for token in props
                            .children_with_tokens()
                            .filter_map(NodeOrToken::into_token)
                        {
                            match token.kind() {
                                SyntaxKind::COMMENT => comments.push(token),
                                kind if is_layout(kind) => {}
                                kind => tokens.push((kind, token.text().to_string())),
                            }
                        }
                        *first = next_significant(rest, comments);
                    }
                    tokens
                };
                let old_props = run(&mut a, &mut old_children, &mut self.old_comments);
                let new_props = run(&mut b, &mut new_children, &mut self.new_comments);
                if old_props != new_props {
                    return Err(format!(
                        "the anchor or tag in {:?} {:?} would change to {:?}",
                        old.kind(),
                        excerpt(old),
                        excerpt(new)
                    ));
                }
                continue;
            }
            let pair = (a, b);
            a = next_significant(&mut old_children, &mut self.old_comments);
            b = next_significant(&mut new_children, &mut self.new_comments);
            match pair {
                (None, None) => return Ok(()),
                (Some(NodeOrToken::Node(a)), Some(NodeOrToken::Node(b))) => self.nodes(&a, &b)?,
                (Some(NodeOrToken::Token(a)), Some(NodeOrToken::Token(b)))
                    if a.kind() == b.kind() && a.text() == b.text() => {}
                _ => {
                    return Err(format!(
                        "the content of {:?} {:?} would change to {:?}",
                        old.kind(),
                        excerpt(old),
                        excerpt(new)
                    ));
                }
            }
        }
    }

    fn target(
        &mut self,
        old: &SyntaxNode,
        new: &SyntaxNode,
        change: Change,
    ) -> Result<Edited, String> {
        if class(old.kind()) != class(new.kind()) {
            return Err(format!(
                "the edited {:?} became {:?} {:?}",
                old.kind(),
                new.kind(),
                excerpt(new)
            ));
        }
        let old_entries = entries(old, &mut self.old_comments);
        let mut new_entries = entries(new, &mut self.new_comments);
        let (index, expected) = match change {
            Change::Insert(index) => (index, old_entries.len() + 1),
            Change::Remove(index) => (index, old_entries.len().saturating_sub(1)),
            Change::Reorder => (0, old_entries.len()),
        };
        if new_entries.len() != expected || index > old_entries.len() {
            return Err(format!(
                "the edited collection has {} entries where {expected} were intended",
                new_entries.len()
            ));
        }
        let inserted = match change {
            Change::Insert(index) => {
                let entry = new_entries.remove(index);
                self.new_comments.extend(comments_under(&entry));
                Some(entry)
            }
            Change::Remove(index) => {
                self.old_comments
                    .extend(comments_under(&old_entries[index]));
                None
            }
            Change::Reorder => {
                if self.order.len() != old_entries.len()
                    || self.order.iter().any(|&i| i >= old_entries.len())
                {
                    return Err("the new order does not name every entry".to_string());
                }
                let order = std::mem::take(&mut self.order);
                for (&from, b) in order.iter().zip(&new_entries) {
                    self.nodes(&old_entries[from], b)?;
                }
                return Ok(Edited {
                    live: new.clone(),
                    inserted: None,
                });
            }
        };
        let kept = old_entries
            .iter()
            .enumerate()
            .filter(|(i, _)| !(change == Change::Remove(*i)))
            .map(|(_, e)| e);
        for (a, b) in kept.zip(&new_entries) {
            self.nodes(a, b)?;
        }
        Ok(Edited {
            live: new.clone(),
            inserted,
        })
    }
}

fn around_slot(
    holder: &SyntaxNode,
    props: &[SyntaxNode],
    node: &SyntaxNode,
    comments: &mut Vec<SyntaxToken>,
) -> Vec<crate::SyntaxElement> {
    let mut out = Vec::new();
    for el in holder.children_with_tokens() {
        match &el {
            NodeOrToken::Node(n) if n == node || props.contains(n) => {
                comments.extend(comments_under(n));
            }
            NodeOrToken::Node(_) => out.push(el),
            NodeOrToken::Token(t) if t.kind() == SyntaxKind::COMMENT => comments.push(t.clone()),
            NodeOrToken::Token(t) if is_layout(t.kind()) => {}
            NodeOrToken::Token(_) => out.push(el),
        }
    }
    out
}

fn comments_under(node: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind() == SyntaxKind::COMMENT)
}

fn is_layout(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::WHITESPACE
            | SyntaxKind::NEWLINE
            | SyntaxKind::COLON
            | SyntaxKind::DASH
            | SyntaxKind::QUESTION
            | SyntaxKind::COMMA
            | SyntaxKind::L_BRACKET
            | SyntaxKind::R_BRACKET
            | SyntaxKind::L_BRACE
            | SyntaxKind::R_BRACE
    )
}

fn entries(collection: &SyntaxNode, comments: &mut Vec<SyntaxToken>) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    for el in collection.children_with_tokens() {
        match el {
            NodeOrToken::Node(n) => out.push(n),
            NodeOrToken::Token(t) if t.kind() == SyntaxKind::COMMENT => comments.push(t),
            NodeOrToken::Token(_) => {}
        }
    }
    out
}

fn next_significant(
    children: &mut rowan::SyntaxElementChildren<crate::YamlLang>,
    comments: &mut Vec<SyntaxToken>,
) -> Option<crate::SyntaxElement> {
    for el in children {
        match &el {
            NodeOrToken::Node(_) => return Some(el),
            NodeOrToken::Token(t) => match t.kind() {
                SyntaxKind::COMMENT => comments.push(t.clone()),
                kind if is_layout(kind) => {}
                _ => return Some(el),
            },
        }
    }
    None
}

fn is_scalar(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::SCALAR | SyntaxKind::NULL_SCALAR)
}

fn class(kind: SyntaxKind) -> SyntaxKind {
    match kind {
        SyntaxKind::FLOW_MAPPING => SyntaxKind::BLOCK_MAPPING,
        SyntaxKind::FLOW_MAPPING_ENTRY => SyntaxKind::BLOCK_MAPPING_ENTRY,
        SyntaxKind::FLOW_SEQUENCE => SyntaxKind::BLOCK_SEQUENCE,
        SyntaxKind::FLOW_SEQUENCE_ENTRY => SyntaxKind::BLOCK_SEQUENCE_ENTRY,
        other => other,
    }
}

fn same_scalar(old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
    let (Some(a), Some(b)) = (Scalar::cast(old.clone()), Scalar::cast(new.clone())) else {
        return Err("not a scalar".to_string());
    };
    let (token_a, token_b) = (a.token(), b.token());

    let same_token = match (&token_a, &token_b) {
        (Some(x), Some(y)) => x.kind() == y.kind() && x.text() == y.text(),
        (None, None) => true,
        _ => false,
    };
    if same_token
        && !token_a
            .as_ref()
            .is_some_and(|t| t.text().contains(['\n', '\r']))
    {
        return Ok(());
    }
    let same = match (untagged_scalar(&a), untagged_scalar(&b)) {
        (Ok(x), Ok(y)) => crate::value::same_shape(&x, &y),

        (Err(_), Err(_)) => same_token,
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(format!(
            "the scalar {:?} would change to {:?}",
            excerpt(old),
            excerpt(new)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(src: &str) -> SyntaxNode {
        crate::parse(src).expect("parse").root().clone()
    }

    #[test]
    fn patched_applies_in_offset_order() {
        let out = patched(
            "abcdef",
            vec![Patch::replace(4..6, "X"), Patch::insert(1, "-")],
        );
        assert_eq!(out.as_deref(), Some("a-bcdX"));
    }

    #[test]
    fn patched_refuses_overlap() {
        assert_eq!(
            patched(
                "abcdef",
                vec![Patch::replace(0..3, ""), Patch::replace(2..4, "")]
            ),
            None
        );
    }

    #[test]
    fn line_ending_is_sampled() {
        assert_eq!(line_ending("a: 1\r\nb: 2\r\n"), "\r\n");
        assert_eq!(line_ending("a: 1\rb: 2\r"), "\r");
        assert_eq!(line_ending("a: 1\nb: 2\r\n"), "\n");
        assert_eq!(line_ending("a: 1"), "\n");
    }

    fn same_values(old: &SyntaxNode, new: &SyntaxNode) -> Result<(), String> {
        Compare::default().nodes(old, new)
    }

    #[test]
    fn compare_ignores_layout_and_style() {
        same_values(&root("a:\n  - 1\n  - x y\n"), &root("a: [1, 'x y']  # c\n")).unwrap();
        same_values(&root("a: |\n  t\n"), &root("a: \"t\\n\"\n")).unwrap();
    }

    #[test]
    fn compare_sees_a_changed_value() {
        assert!(same_values(&root("a: 1\n"), &root("a: '1'\n")).is_err());
        assert!(same_values(&root("a: 1\nb: 2\n"), &root("a: 1\n")).is_err());
        assert!(same_values(&root("a: |+\n  t\n\n"), &root("a: |+\n  t\n\n\n")).is_err());
        assert!(same_values(&root("a: &x 1\n"), &root("a: &y 1\n")).is_err());
    }

    #[test]
    fn same_tokens_ignores_trivia_only() {
        same_tokens(
            &root("a: 1\nb:\n  - x\n"),
            &root("# top\na:   1 # one\n\nb:\n  # x\n  - x\n"),
        )
        .unwrap();

        for (old, new) in [
            ("a: x\n", "a: 'x'\n"),
            ("a: [1]\n", "a:\n  - 1\n"),
            ("a: 1\n", "a: 1\nb: 2\n"),
            ("a: 1\n", "a: 2\n"),
            ("a: 1 # c\n", "a: 1#c\n"),
            ("{a: 1, b: 2}\n", "{a: 1, b: 2,}\n"),
        ] {
            let err = same_tokens(&root(old), &root(new));
            assert!(err.is_err(), "{old:?} -> {new:?}");
        }
    }

    #[test]
    fn same_tokens_ignores_a_block_scalar_header_comment() {
        for (old, new) in [
            ("a: |\n  t\n", "a: | # c\n  t\n"),
            ("a: |  \n  t\n", "a: |\t#c\n  t\n"),
            ("a: | # c\n  t\n", "a: |   # other  \n  t\n"),
            ("a: >2-\n   t\nb: 1\n", "a: >2- # c\n   t\nb: 1\n"),
            ("a: |+\n  t\n\n", "a: |+ # c\n  t\n\n"),
            ("- |\r\n  t\r\n", "- | # c\r\n  t\r\n"),
            ("a: |", "a: | # c"),
            ("a: |\n", "a: |  # c\n"),
            ("a: |  ", "a: |"),
            ("a: |\n  # t\n", "a: | # c\n  # t\n"),
        ] {
            same_tokens(&root(old), &root(new)).unwrap_or_else(|e| panic!("{old:?} {new:?}: {e}"));
            same_tokens(&root(new), &root(old)).unwrap_or_else(|e| panic!("{new:?} {old:?}: {e}"));
        }
    }

    #[test]
    fn same_tokens_sees_a_changed_block_scalar() {
        for (old, new) in [
            ("a: |\n  t\n", "a: >\n  t\n"),
            ("a: |\n  t\n", "a: > # c\n  t\n"),
            ("a: | # c\n  t\n", "a: > # c\n  t\n"),
            ("a: |\n  t\n", "a: |-\n  t\n"),
            ("a: |\n  t\n", "a: |- # c\n  t\n"),
            ("a: |- # c\n  t\n", "a: |+ # c\n  t\n"),
            ("a: |2\n   t\n", "a: |1 # c\n   t\n"),
            ("a: |2-\n   t\n", "a: |-2 # c\n   t\n"),
            ("a: |2-\n   t\n", "a: |-2\n   t\n"),
            ("a: |\n  t\n", "a: |\n  u\n"),
            ("a: |\n  t\n", "a: | # c\n  u\n"),
            ("a: | # c\n  t\n", "a: | # c\n  u\n"),
            ("a: |\n  t\n", "a: | # c\n   t\n"),
            ("a: |\n  t\n", "a: | # c\n  t \n"),
            ("a: |\n  t\n", "a: | # c\n  t\n  u\n"),
            ("a: |\n  t\n", "a: | # c\n"),
            ("a: | # c\n  t\n", "a: |\n"),
            ("a: | # c\n  t\n", "a: |\n  # c\n  t\n"),
            ("a: |\n  # c\n  t\n", "a: | # c\n  t\n"),
            ("a: |\n  t\n", "a: | # c\n\n  t\n"),
            ("a: |+\n  t\n", "a: |+ # c\n  t\n\n"),
            ("a: |+ # c\n  t\n\n", "a: |+ # c\n  t\n"),
            ("a: |\n  t\n", "a: | # c\r\n  t\n"),
            ("a: |\n  t\n", "a: |\r\n  t\n"),
            ("a: | # c\n  t\n", "a: | # c\n  t\r\n"),
            ("a: | # c\n  t\n", "a: | # c\n  t"),
            ("a: |\n  t\n", "a: | # c\n  t"),
            ("a: |\n  t\n", "a: \"t\\n\"\n"),
            ("a: | # c\n", "a: '' # c\n"),
        ] {
            assert!(
                same_tokens(&root(old), &root(new)).is_err(),
                "{old:?} -> {new:?}"
            );
            assert!(
                same_tokens(&root(new), &root(old)).is_err(),
                "{new:?} -> {old:?}"
            );
        }
    }

    #[test]
    fn same_tokens_names_the_difference() {
        let err = same_tokens(&root("a: 1\nb: 2\n"), &root("a: 1\nb: 3\n")).unwrap_err();
        assert!(err.contains("\"2\"") && err.contains("\"3\""), "{err}");
    }

    #[test]
    fn replace_text_leaves_the_tree_alone_on_failure() {
        let mut tree = crate::parse("a: 1\n").unwrap();
        let err = replace_text(&mut tree, vec![Patch::insert(0, "[")], same_tokens).unwrap_err();
        assert!(matches!(err, EditError::Internal(_)), "{err}");
        let err =
            replace_text(&mut tree, vec![Patch::replace(3..4, "2")], same_tokens).unwrap_err();
        assert!(matches!(err, EditError::Internal(_)), "{err}");
        assert_eq!(tree.emit(), "a: 1\n");

        replace_text(&mut tree, vec![Patch::insert(4, "  # one")], same_tokens).unwrap();
        assert_eq!(tree.emit(), "a: 1  # one\n");
    }
}
