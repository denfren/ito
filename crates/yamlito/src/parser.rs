use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use rowan::{GreenNode, GreenToken, Language, NodeOrToken};

use crate::error::{ParseError, ParseErrorKind};
use crate::lexer::{LexError, LexHint, Lexer, PlainStop};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxTree, YamlLang};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseOptions {
    pub max_depth: usize,
}

impl ParseOptions {
    pub const DEFAULT_MAX_DEPTH: usize = itocore::DEFAULT_MAX_DEPTH;

    pub const MAX_ERRORS: usize = itocore::MAX_ERRORS;

    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
        }
    }
}

pub fn parse(source: &str) -> Result<SyntaxTree, ParseError> {
    parse_with(source, &ParseOptions::default())
}

pub fn parse_with(source: &str, options: &ParseOptions) -> Result<SyntaxTree, ParseError> {
    let mut p = Parser::new(source, options, None);
    p.parse_stream()?;
    Ok(p.into_tree())
}

pub fn parse_recover(source: &str) -> (SyntaxTree, Vec<ParseError>) {
    parse_recover_with(source, &ParseOptions::default())
}

pub fn parse_recover_with(source: &str, options: &ParseOptions) -> (SyntaxTree, Vec<ParseError>) {
    let mut p = Parser::new(source, options, Some(Vec::new()));
    let stopped = p.parse_stream().err();
    let mut errors = p.recovered.take().unwrap_or_default();
    if let Some(e) = stopped {
        let rest_at = p.committed;
        let rest = &source[rest_at..];
        if !rest.is_empty() {
            p.token(SyntaxKind::ERROR, rest);
        }
        while p.builder.has_open_node() {
            p.finish();
        }
        debug_assert!(errors.len() >= ParseOptions::MAX_ERRORS);

        let at = errors
            .last()
            .map_or(e.offset, |last| last.offset.max(e.offset));
        errors.push(ParseError::of(
            ParseErrorKind::TooManyErrors,
            at.max((rest_at as u32).into()),
            format!(
                "too many errors ({}); the rest of the input was not parsed",
                ParseOptions::MAX_ERRORS
            ),
        ));
    }

    errors.sort_by_key(|e| e.offset);

    (p.into_tree(), errors)
}

#[derive(Debug, Clone, Copy)]
struct Checkpoint(usize);

struct TreeBuilder<'a> {
    parents: Vec<(SyntaxKind, usize)>,

    children: Vec<NodeOrToken<GreenNode, GreenToken>>,

    /// Maximum collection nesting inside each entry of `children`; 0 for tokens.
    depths: Vec<usize>,

    tokens: HashMap<(SyntaxKind, &'a str), GreenToken, BuildHasherDefault<TokenHasher>>,
}

#[derive(Default)]
struct TokenHasher(u64);

impl TokenHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for TokenHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
    }

    fn write_u16(&mut self, n: u16) {
        self.add(n.into());
    }

    fn write_u8(&mut self, n: u8) {
        self.add(n.into());
    }

    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
}

impl<'a> TreeBuilder<'a> {
    const INTERN_MAX_LEN: usize = 32;

    fn new() -> Self {
        Self {
            parents: Vec::new(),
            children: Vec::new(),
            depths: Vec::new(),
            tokens: HashMap::default(),
        }
    }

    fn token(&mut self, kind: SyntaxKind, text: &'a str) {
        let new = || GreenToken::new(YamlLang::kind_to_raw(kind), text);
        let token = if text.len() <= Self::INTERN_MAX_LEN {
            self.tokens.entry((kind, text)).or_insert_with(new).clone()
        } else {
            new()
        };
        self.children.push(token.into());
        self.depths.push(0);
    }

    fn start_node(&mut self, kind: SyntaxKind) {
        self.parents.push((kind, self.children.len()));
    }

    fn checkpoint(&self) -> Checkpoint {
        Checkpoint(self.children.len())
    }

    fn start_node_at(&mut self, Checkpoint(first): Checkpoint, kind: SyntaxKind) {
        debug_assert!(first <= self.children.len(), "checkpoint past the end");
        debug_assert!(
            self.parents.last().is_none_or(|&(_, open)| open <= first),
            "checkpoint outside the innermost open node"
        );
        self.parents.push((kind, first));
    }

    fn subtree_collection_depth(&self, Checkpoint(first): Checkpoint) -> usize {
        self.depths[first..].iter().copied().max().unwrap_or(0)
    }

    fn finish_node(&mut self) -> SyntaxKind {
        let (kind, first) = self
            .parents
            .pop()
            .expect("finish_node without an open node");
        let child_depth = self.depths.drain(first..).max().unwrap_or(0);
        let node = GreenNode::new(YamlLang::kind_to_raw(kind), self.children.drain(first..));
        self.children.push(node.into());
        let depth = if kind.is_collection() {
            child_depth + 1
        } else {
            child_depth
        };
        self.depths.push(depth);
        kind
    }

    fn has_open_node(&self) -> bool {
        !self.parents.is_empty()
    }

    fn finish(mut self) -> GreenNode {
        debug_assert!(self.parents.is_empty(), "finish with open nodes");
        debug_assert_eq!(self.children.len(), 1, "exactly one root");
        match self.children.pop() {
            Some(NodeOrToken::Node(root)) => root,
            _ => unreachable!("the root is the STREAM node"),
        }
    }
}

fn resume_point(source: &str, from: usize, indent: usize) -> usize {
    let bytes = source.as_bytes();

    let next_line = |mut i: usize| {
        while let Some(&b) = bytes.get(i) {
            i += 1;
            match b {
                b'\n' => break,
                b'\r' => {
                    if bytes.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                    break;
                }
                _ => {}
            }
        }
        i
    };
    let mut line = next_line(from);

    let mut trivia = None;
    while line < bytes.len() {
        let mut i = line;
        if bytes[i..].starts_with(b"\xEF\xBB\xBF") {
            i += 3;
        }
        let content = i;
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        match bytes.get(i) {
            None | Some(b'\n' | b'\r' | b'#') => {
                trivia.get_or_insert(line);
            }
            Some(_) if i - content <= indent => return trivia.unwrap_or(line),
            Some(_) => trivia = None,
        }
        line = next_line(i);
    }
    trivia.unwrap_or(bytes.len())
}

pub(crate) const MAX_IMPLICIT_KEY_CHARS: usize = 1024;

struct Parser<'a> {
    lex: Lexer<'a>,
    builder: TreeBuilder<'a>,

    committed: usize,

    depth: usize,
    max_depth: usize,

    tab_scan: Cell<(usize, usize, Option<usize>)>,

    recovered: Option<Vec<ParseError>>,

    explicit_key_at: Option<usize>,

    resumed_at: Option<usize>,

    marker_line: Option<usize>,

    block_indents: Vec<usize>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Props {
    anchor: Option<usize>,
    tag: Option<usize>,
}

#[derive(Default)]
struct Directives<'a> {
    yaml: bool,
    tag_handles: Vec<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeqFloor {
    At,

    Above,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarTokenKind {
    Plain,
    SingleQuoted,
    DoubleQuoted,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, options: &ParseOptions, recovered: Option<Vec<ParseError>>) -> Self {
        Self {
            recovered,
            explicit_key_at: None,
            resumed_at: None,
            marker_line: None,
            block_indents: Vec::new(),
            lex: Lexer::new(source),
            builder: TreeBuilder::new(),
            committed: 0,
            depth: 0,
            max_depth: options.max_depth,
            tab_scan: Cell::new((0, 0, None)),
        }
    }

    fn into_tree(self) -> SyntaxTree {
        SyntaxTree::new(SyntaxNode::new_root(self.builder.finish()))
    }

    fn open_nodes(&self) -> usize {
        self.builder.parents.len()
    }

    fn recover(
        &mut self,
        result: Result<(), ParseError>,
        open: usize,
        indent: usize,
    ) -> Result<(), ParseError> {
        let Err(e) = result else {
            return Ok(());
        };
        match &mut self.recovered {
            Some(errors) if errors.len() < ParseOptions::MAX_ERRORS => {
                let from = self.committed.max(usize::from(e.offset));
                errors.push(e);
                let source = self.lex.source();
                let resume = resume_point(source, from, indent);
                debug_assert!(resume > self.committed || resume == source.len());
                if resume > self.committed {
                    self.token(SyntaxKind::ERROR, &source[self.committed..resume]);
                }
                while self.open_nodes() > open {
                    self.finish();
                }

                self.lex.reset_flow();
                self.lex.set_pos(resume);
                self.resumed_at = Some(resume);
                Ok(())
            }
            _ => Err(e),
        }
    }

    fn start(&mut self, k: SyntaxKind) {
        debug_assert!(
            !k.is_collection(),
            "collections go through start_collection"
        );
        self.builder.start_node(k);
    }

    fn start_at(&mut self, cp: Checkpoint, k: SyntaxKind) {
        debug_assert!(
            !k.is_collection(),
            "collections go through start_collection_at"
        );
        self.builder.start_node_at(cp, k);
    }

    fn enter_collection(&mut self, at: usize) -> Result<(), ParseError> {
        self.enter_collection_with_wrapped(at, 0)
    }

    fn enter_collection_with_wrapped(
        &mut self,
        at: usize,
        wrapped_depth: usize,
    ) -> Result<(), ParseError> {
        let needed = self.depth.saturating_add(1).saturating_add(wrapped_depth);
        if needed > self.max_depth {
            return Err(ParseError::of(
                ParseErrorKind::DepthLimit {
                    max_depth: self.max_depth,
                },
                (at as u32).into(),
                format!(
                    "nesting deeper than {} levels (ParseOptions::max_depth)",
                    self.max_depth
                ),
            ));
        }
        self.depth += 1;
        Ok(())
    }

    fn start_collection(&mut self, k: SyntaxKind, at: usize) -> Result<(), ParseError> {
        debug_assert!(k.is_collection());
        self.check_block_collection_off_marker_line(k, at)?;
        self.enter_collection(at)?;
        self.builder.start_node(k);
        Ok(())
    }

    fn start_collection_at(
        &mut self,
        cp: Checkpoint,
        k: SyntaxKind,
        at: usize,
    ) -> Result<(), ParseError> {
        debug_assert!(k.is_collection());
        self.check_block_collection_off_marker_line(k, at)?;
        let wrapped_depth = self.builder.subtree_collection_depth(cp);
        self.enter_collection_with_wrapped(at, wrapped_depth)?;
        self.builder.start_node_at(cp, k);
        Ok(())
    }

    fn check_block_collection_off_marker_line(
        &self,
        k: SyntaxKind,
        at: usize,
    ) -> Result<(), ParseError> {
        if k.is_block_collection()
            && self
                .marker_line
                .is_some_and(|line| line == self.lex.line_start())
        {
            let what = if k == SyntaxKind::BLOCK_MAPPING {
                "mapping"
            } else {
                "sequence"
            };
            return Err(self.err_at(
                at,
                format!(
                    "a block {what} cannot start on the line of the '---' marker; \
                     start it on the next line"
                ),
            ));
        }
        Ok(())
    }

    fn start_block_collection(
        &mut self,
        k: SyntaxKind,
        at: usize,
        indent: usize,
    ) -> Result<(), ParseError> {
        self.start_collection(k, at)?;
        self.block_indents.push(indent);
        Ok(())
    }

    fn start_block_collection_at(
        &mut self,
        cp: Checkpoint,
        k: SyntaxKind,
        at: usize,
        indent: usize,
    ) -> Result<(), ParseError> {
        self.start_collection_at(cp, k, at)?;
        self.block_indents.push(indent);
        Ok(())
    }

    fn finish(&mut self) {
        let kind = self.builder.finish_node();
        if kind.is_collection() {
            self.depth -= 1;
        }
        if kind.is_block_collection() {
            let popped = self.block_indents.pop();
            debug_assert!(popped.is_some(), "block collection without an indent");
        }
    }

    fn check_continuation_lines(
        &self,
        start: usize,
        end: usize,
        in_flow: bool,
    ) -> Result<(), ParseError> {
        let Some(&floor) = self.block_indents.last() else {
            return Ok(());
        };
        let need = floor + 1;
        let bytes = self.lex.source().as_bytes();
        let mut i = start;
        while i < end {
            match bytes[i] {
                b'\n' => i += 1,
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    i += 1;
                    continue;
                }
                b'\r' => i += 1,
                _ => {
                    i += 1;
                    continue;
                }
            }
            if i >= end {
                break;
            }
            let line = i;
            let mut j = line;
            while j < line + need && bytes.get(j) == Some(&b' ') {
                j += 1;
            }
            if j == line + need {
                continue;
            }
            let mut content = j;
            while matches!(bytes.get(content), Some(b' ' | b'\t')) {
                content += 1;
            }
            match bytes.get(content) {
                None | Some(b'\n' | b'\r') => continue,
                Some(b'#') if in_flow => continue,

                Some(b']' | b'}') if in_flow && j == line + floor => continue,
                _ => {}
            }
            let what = if in_flow {
                "a line inside a flow collection"
            } else {
                "a continuation line of a quoted scalar"
            };
            return Err(if bytes.get(j) == Some(&b'\t') {
                self.err_kind_at(
                    crate::ParseErrorKind::TabIndent,
                    j,
                    format!("a tab cannot indent {what}; indent it with spaces"),
                )
            } else {
                self.err_at(
                    content,
                    format!(
                        "{what} must be indented past column {floor} of the block \
                         collection holding it, with at least {need} space(s)"
                    ),
                )
            });
        }
        Ok(())
    }

    fn token(&mut self, k: SyntaxKind, text: &'a str) {
        self.committed += text.len();
        self.builder.token(k, text);
    }

    fn emit_null(&mut self) {
        self.start(SyntaxKind::NULL_SCALAR);
        self.finish();
    }

    fn bump_simple(&mut self) {
        let (k, t) = self.lex.bump_simple();
        self.token(k, t);
    }

    fn bump_quoted(&mut self) -> Result<(), ParseError> {
        let start = self.lex.pos();
        let (k, t) = self
            .lex
            .bump_quoted()
            .map_err(|e| self.lex_err_to_parse(e))?;
        self.check_quoted_lines(start)?;
        self.token(k, t);
        Ok(())
    }

    fn check_quoted_lines(&self, start: usize) -> Result<(), ParseError> {
        if self.lex.in_flow() {
            return Ok(());
        }
        self.check_continuation_lines(start, self.lex.pos(), false)
    }

    fn eat_trivia(&mut self) {
        while let Some(LexHint::Token(k)) = self.lex.peek() {
            if matches!(
                k,
                SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::COMMENT
            ) {
                self.bump_simple();
            } else {
                break;
            }
        }
    }

    fn eat_trivia_except_entry_indent(&mut self) {
        loop {
            match self.lex.peek() {
                Some(LexHint::Token(SyntaxKind::NEWLINE | SyntaxKind::COMMENT)) => {
                    self.bump_simple();
                }
                Some(LexHint::Token(SyntaxKind::WHITESPACE)) => {
                    let after = self.peek_after_token();
                    match after {
                        Some(LexHint::Token(
                            SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::COMMENT,
                        ))
                        | None => {
                            self.bump_simple();
                        }

                        _ => break,
                    }
                }
                _ => break,
            }
        }
    }

    fn eat_leading_whitespace(&mut self) {
        if matches!(
            self.lex.peek(),
            Some(LexHint::Token(SyntaxKind::WHITESPACE))
        ) {
            self.bump_simple();
        }
    }

    fn pos_past_leading_whitespace(&self) -> usize {
        let bytes = self.lex.source().as_bytes();
        let mut i = self.lex.pos();
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        i
    }

    fn eat_inline_trivia(&mut self) {
        if self.resumed_at == Some(self.lex.pos()) {
            return;
        }
        while let Some(LexHint::Token(k)) = self.lex.peek() {
            if matches!(k, SyntaxKind::WHITESPACE | SyntaxKind::COMMENT) {
                self.bump_simple();
            } else {
                break;
            }
        }
    }

    fn err_here(&self, msg: impl Into<String>) -> ParseError {
        ParseError::new((self.lex.pos() as u32).into(), msg)
    }

    fn err_at(&self, offset: usize, msg: impl Into<String>) -> ParseError {
        ParseError::new((offset as u32).into(), msg)
    }

    fn err_kind_at(
        &self,
        kind: crate::ParseErrorKind,
        offset: usize,
        msg: impl Into<String>,
    ) -> ParseError {
        ParseError::of(kind, (offset as u32).into(), msg)
    }

    fn parse_stream(&mut self) -> Result<(), ParseError> {
        self.start(SyntaxKind::STREAM);

        self.eat_document_prefix();

        let mut first = true;

        let mut prev_ended_with_doc_end = false;
        while !self.lex.at_eof() {
            let open = self.open_nodes();
            match self.parse_document(first, prev_ended_with_doc_end) {
                Ok(ends_with_doc_end) => prev_ended_with_doc_end = ends_with_doc_end,
                Err(e) => {
                    self.recover(Err(e), open, 0)?;
                    prev_ended_with_doc_end = true;
                }
            }
            self.eat_document_prefix();
            first = false;
        }

        self.finish();
        Ok(())
    }

    fn parse_document(
        &mut self,
        first: bool,
        prev_ended_with_doc_end: bool,
    ) -> Result<bool, ParseError> {
        let has_directives = matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::DIRECTIVE)));

        if !has_directives && !self.at_document_start_marker() && !first && !prev_ended_with_doc_end
        {
            return Err(self.err_here("unexpected content after document; expected '---' or '...'"));
        }
        if has_directives && !first && !prev_ended_with_doc_end {
            return Err(self.err_here(
                "a directive must follow a '...' document end marker; \
                 the previous document has none",
            ));
        }

        self.start(SyntaxKind::DOCUMENT);

        if has_directives {
            self.parse_directives()?;

            if !self.at_document_start_marker() {
                return Err(self.err_here("expected '---' after directives"));
            }
        }

        let had_marker = self.at_document_start_marker();
        let marker_line = self.lex.line_start();
        if had_marker {
            self.bump_directives_end();
            self.eat_trivia();
        }
        let on_marker_line = had_marker && self.lex.line_start() == marker_line;
        self.parse_document_body_if_any(on_marker_line)?;

        let ends_with_doc_end = self.document_end_marker_follows_trivia();
        if ends_with_doc_end {
            self.eat_trivia();
            self.bump_document_end();
            self.check_nothing_after_document_end()?;
        }

        self.finish();
        Ok(ends_with_doc_end)
    }

    fn eat_document_prefix(&mut self) {
        self.eat_trivia();
        while self.lex.peek() == Some(LexHint::Token(SyntaxKind::BOM)) && self.lex.at_line_start() {
            self.bump_simple();
            self.eat_trivia();
        }
    }

    fn parse_directives(&mut self) -> Result<(), ParseError> {
        self.start(SyntaxKind::DIRECTIVES);
        let mut seen = Directives::default();
        while matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::DIRECTIVE))) {
            self.check_directive(&mut seen)?;
            self.bump_simple();
            self.eat_trivia();
        }
        self.finish();
        Ok(())
    }

    fn check_directive(&self, seen: &mut Directives<'a>) -> Result<(), ParseError> {
        let source = self.lex.source();
        let start = self.lex.pos();
        let line = &source[start..crate::shared::line_end(source, start)];

        let mut words = Vec::new();
        let mut at = 1;
        for word in line[1..].split([' ', '\t']) {
            if word.starts_with('#') {
                break;
            }
            if !word.is_empty() {
                words.push((start + at, word));
            }
            at += word.len() + 1;
        }
        let Some((&(_, name), params)) = words.split_first() else {
            return Err(self.err_at(start, "directive without a name after '%'"));
        };

        let end = words.last().map_or(start, |&(at, word)| at + word.len());
        match name {
            "YAML" => {
                let Some(&(version_at, version)) = params.first() else {
                    return Err(self.err_at(
                        end,
                        "%YAML directive without a version; expected e.g. '%YAML 1.2'",
                    ));
                };
                let major = version.split_once('.').and_then(|(major, minor)| {
                    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                    (digits(major) && digits(minor)).then_some(major)
                });
                let Some(major) = major else {
                    return Err(self.err_at(
                        version_at,
                        format!(
                            "malformed %YAML version '{version}'; expected <major>.<minor>, \
                             e.g. '%YAML 1.2'"
                        ),
                    ));
                };
                if major.trim_start_matches('0') != "1" {
                    return Err(self.err_kind_at(
                        crate::ParseErrorKind::UnsupportedVersion,
                        version_at,
                        format!("unsupported YAML version {version}; only YAML 1.x can be read"),
                    ));
                }
                if let Some(&(extra_at, extra)) = params.get(1) {
                    return Err(self.err_at(
                        extra_at,
                        format!("unexpected '{extra}' after the %YAML version"),
                    ));
                }
                if std::mem::replace(&mut seen.yaml, true) {
                    return Err(self.err_at(start, "second %YAML directive in one document"));
                }
            }
            "TAG" => {
                let [(handle_at, handle), (_, _prefix)] = *params else {
                    let at = params.get(2).map_or(end, |&(at, _)| at);
                    return Err(self.err_at(
                        at,
                        "%TAG directive takes a handle and a prefix, \
                         e.g. '%TAG !e! tag:example.com,2000:'",
                    ));
                };
                let named = handle.len() > 2
                    && handle.starts_with('!')
                    && handle.ends_with('!')
                    && handle[1..handle.len() - 1]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-');
                if !(matches!(handle, "!" | "!!") || named) {
                    return Err(self.err_at(
                        handle_at,
                        format!("malformed %TAG handle '{handle}'; expected '!', '!!' or '!name!'"),
                    ));
                }
                if seen.tag_handles.contains(&handle) {
                    return Err(self.err_at(
                        start,
                        format!("second %TAG directive for the handle '{handle}' in one document"),
                    ));
                }
                seen.tag_handles.push(handle);
            }
            _ => {}
        }
        Ok(())
    }

    fn parse_document_body_if_any(&mut self, on_marker_line: bool) -> Result<(), ParseError> {
        if self.lex.at_eof() {
            return Ok(());
        }

        if self.at_document_start_marker() || self.at_document_end_marker() {
            return Ok(());
        }

        let indent = if on_marker_line { 0 } else { self.lex.column() };
        if on_marker_line {
            self.marker_line = Some(self.lex.line_start());
        }

        let root = self.parse_block_node(indent, -1, SeqFloor::Above, Props::default());
        self.marker_line = None;
        root
    }

    fn at_document_start_marker(&self) -> bool {
        self.at_line_start_marker(b"---")
    }

    fn at_document_end_marker(&self) -> bool {
        self.at_line_start_marker(b"...")
    }

    fn document_end_marker_follows_trivia(&self) -> bool {
        let bytes = self.lex.source().as_bytes();
        let mut i = self.lex.pos();
        let mut col = self.lex.column();
        loop {
            match bytes.get(i) {
                Some(b' ' | b'\t') => {
                    i += 1;
                    col += 1;
                }
                Some(b'\n') => {
                    i += 1;
                    col = 0;
                }
                Some(b'\r') => {
                    i += 1;
                    if bytes.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                    col = 0;
                }
                Some(b'#') => {
                    while let Some(&c) = bytes.get(i) {
                        if c == b'\n' || c == b'\r' {
                            break;
                        }
                        i += 1;
                    }
                }
                _ => break,
            }
        }
        col == 0
            && bytes.get(i..i + 3) == Some(b"...")
            && matches!(bytes.get(i + 3), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
    }

    fn document_marker_follows_trivia(&self) -> bool {
        let bytes = self.lex.source().as_bytes();
        matches!(
            Self::skip_trivia_bytes(bytes, self.lex.pos(), self.lex.column()),
            Some((i, 0))
                if matches!(bytes.get(i..i + 3), Some(b"---" | b"..."))
                    && matches!(bytes.get(i + 3), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
        )
    }

    fn at_line_start_marker(&self, needle: &[u8]) -> bool {
        if self.lex.column() != 0 {
            return false;
        }
        let pos = self.lex.pos();
        let bytes = self.lex.source().as_bytes();
        if bytes.get(pos..pos + 3) != Some(needle) {
            return false;
        }
        matches!(
            bytes.get(pos + 3),
            None | Some(b' ' | b'\t' | b'\n' | b'\r')
        )
    }

    fn bump_directives_end(&mut self) {
        let start = self.lex.pos();
        self.lex.set_pos(start + 3);
        let text = &self.lex.source()[start..start + 3];
        self.token(SyntaxKind::DIRECTIVES_END, text);
    }

    fn check_nothing_after_document_end(&self) -> Result<(), ParseError> {
        let bytes = self.lex.source().as_bytes();
        let mut i = self.lex.pos();
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        match bytes.get(i) {
            None | Some(b'\n' | b'\r') => Ok(()),

            Some(b'#') => Ok(()),
            Some(_) => Err(self.err_at(
                i,
                "content after the '...' document end marker on its line; \
                 only a comment may follow it there",
            )),
        }
    }

    fn bump_document_end(&mut self) {
        let start = self.lex.pos();
        self.lex.set_pos(start + 3);
        let text = &self.lex.source()[start..start + 3];
        self.token(SyntaxKind::DOCUMENT_END, text);
    }

    fn parse_block_node(
        &mut self,
        mut indent: usize,
        scalar_min_indent: isize,
        seq_floor: SeqFloor,
        outer: Props,
    ) -> Result<(), ParseError> {
        let mut seen = outer;
        let (had_props, props_cp, props_clash) = loop {
            let props_cp = self.builder.checkpoint();

            if !(self.at_node_property_start() || self.property_follows_leading_whitespace()) {
                break (false, props_cp, None);
            }

            let indent_tab_err = self.reject_tab_indent_at_line_start().err();
            self.eat_leading_whitespace();
            let alias_col = self.lex.column();
            let alias_at = self.lex.pos();
            let Some(group) = self.parse_node_properties()? else {
                self.alias_key_mapping(props_cp, alias_at, alias_col, indent_tab_err)?;
                return Ok(());
            };
            self.eat_inline_trivia();
            if !self.at_line_end_or_eof() {
                break (true, props_cp, self.merge_props(seen, group).err());
            }
            seen = self.merge_props(seen, group)?;

            let Some(col) = self.column_past_trivia() else {
                self.emit_null();
                return Ok(());
            };
            let below_props = if self.peek_past_trivia_is_dash() {
                match seq_floor {
                    SeqFloor::At => col as isize >= scalar_min_indent,
                    SeqFloor::Above => col as isize > scalar_min_indent,
                }
            } else {
                self.peek_past_trivia_is_block_scalar() && col as isize > scalar_min_indent
            };
            if !(col >= indent || below_props) || self.document_marker_follows_trivia() {
                self.emit_null();
                return Ok(());
            }
            self.eat_trivia();

            indent = col;
        };

        let entry_cp = if had_props { Some(props_cp) } else { None };

        let hint = self.peek_past_leading_whitespace();

        let is_key_candidate = matches!(
            hint,
            Some(
                LexHint::PlainStart
                    | LexHint::Token(
                        SyntaxKind::SINGLE_QUOTED_SCALAR
                            | SyntaxKind::DOUBLE_QUOTED_SCALAR
                            | SyntaxKind::COLON
                            | SyntaxKind::L_BRACE
                            | SyntaxKind::L_BRACKET
                    )
            )
        );
        if !is_key_candidate && let Some(clash) = props_clash.clone() {
            return Err(clash);
        }
        match hint {
            None => Ok(()),

            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                self.parse_flow_node_or_block_mapping(indent, entry_cp, props_clash)
            }
            Some(LexHint::Token(SyntaxKind::DASH)) => {
                if had_props {
                    return Err(self.err_properties_before_dash());
                }
                self.parse_block_sequence(indent)
            }
            Some(LexHint::Token(SyntaxKind::QUESTION)) => {
                self.parse_block_mapping_or_scalar_ext(indent, scalar_min_indent, entry_cp, None)
            }
            Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR)) => {
                self.eat_leading_whitespace();

                self.parse_block_scalar(scalar_min_indent)
            }
            Some(LexHint::Token(SyntaxKind::SINGLE_QUOTED_SCALAR))
            | Some(LexHint::Token(SyntaxKind::DOUBLE_QUOTED_SCALAR))
            | Some(LexHint::PlainStart) => self.parse_block_mapping_or_scalar_ext(
                indent,
                scalar_min_indent,
                entry_cp,
                props_clash,
            ),

            Some(LexHint::Token(SyntaxKind::COLON)) => {
                self.parse_block_mapping_empty_first_key(indent, entry_cp)
            }

            Some(LexHint::Token(SyntaxKind::DIRECTIVE)) => {
                let at = self.lex.pos();
                let line = self.lex.source()[at..].lines().next().unwrap_or_default();

                let text = line.find(" #").map_or(line, |end| &line[..end]);
                Err(self.err_reserved_plain(at, text, false))
            }
            Some(LexHint::Token(k)) => {
                Err(self.err_here(format!("unexpected {}", crate::shared::token_words(k))))
            }
        }
    }

    fn err_reserved_key(&mut self, at: usize, stop: PlainStop) -> ParseError {
        self.lex.set_pos(at);
        let text = self.lex.read_plain_with(stop, None);
        self.err_reserved_plain(at, text, true)
    }

    fn err_reserved_scalar(
        &mut self,
        at: usize,
        stop: PlainStop,
        min_indent: Option<isize>,
    ) -> ParseError {
        self.lex.set_pos(at);
        let text = self.lex.read_plain_with(stop, min_indent);
        let key = self.explicit_key_at == Some(self.open_nodes());
        self.err_reserved_plain(at, text, key)
    }

    fn err_reserved_plain(&self, at: usize, text: &str, key: bool) -> ParseError {
        let text = text.trim_end();
        let first = text.chars().next().unwrap_or('%');
        let quoted = if text.contains(['\n', '\r']) || text.len() > 60 {
            format!("'{first}...'")
        } else {
            format!("'{}'", text.replace('\'', "''"))
        };
        let message = match (first, key) {
            ('#', _) => format!(
                "a comment needs white space before its '#'; \
                 add a space, or quote the scalar ({quoted})"
            ),
            (_, true) => {
                format!("a plain mapping key cannot start with '{first}'; quote the key ({quoted})")
            }
            (_, false) => {
                format!("a plain scalar cannot start with '{first}'; quote it ({quoted})")
            }
        };
        self.err_at(at, message)
    }

    fn reserved_plain_at(&self, at: usize) -> bool {
        matches!(
            self.lex.source().as_bytes().get(at),
            Some(b'%' | b'@' | b'`' | b'#')
        )
    }

    fn parse_flow_collection_node(&mut self) -> Result<(), ParseError> {
        match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::L_BRACE)) => self.parse_flow_mapping(),
            _ => self.parse_flow_sequence(),
        }
    }

    fn block_colon_follows_inline(&mut self) -> bool {
        let save = self.lex.pos();
        self.eat_inline_trivia_peek_only();
        let is_key = self.lex.is_block_colon_indicator();
        self.lex.set_pos(save);
        is_key
    }

    fn check_implicit_key(&self, start: usize, in_flow_seq: bool) -> Result<(), ParseError> {
        let key = self.lex.source()[start..self.lex.pos()].trim_end_matches([' ', '\t']);
        let instead = if in_flow_seq {
            "write it as an explicit key ('? ') or inside '{...}'"
        } else {
            "write it as an explicit key ('? ')"
        };
        if key.contains(['\n', '\r']) {
            let what = if in_flow_seq {
                "an implicit key in a flow sequence must be on one line with its ':'"
            } else {
                "an implicit mapping key must be on one line"
            };
            return Err(self.err_at(start, format!("{what}; {instead}")));
        }
        if key.chars().count() > MAX_IMPLICIT_KEY_CHARS {
            return Err(self.err_at(
                start,
                format!(
                    "an implicit mapping key is at most {MAX_IMPLICIT_KEY_CHARS} characters \
                     long; {instead}"
                ),
            ));
        }
        Ok(())
    }

    fn parse_flow_node_or_block_mapping(
        &mut self,
        indent: usize,
        props_cp: Option<Checkpoint>,
        props_clash: Option<ParseError>,
    ) -> Result<(), ParseError> {
        let cp = props_cp.unwrap_or_else(|| self.builder.checkpoint());

        let indent_tab_err = self.reject_tab_indent_at_line_start().err();
        self.eat_leading_whitespace();
        let start = self.lex.pos();
        self.parse_flow_collection_node()?;
        if !self.block_colon_follows_inline() {
            return match props_clash {
                Some(clash) => Err(clash),
                None => Ok(()),
            };
        }
        self.check_implicit_key(start, false)?;
        if let Some(e) = indent_tab_err {
            return Err(e);
        }
        self.start_block_collection_at(cp, SyntaxKind::BLOCK_MAPPING, start, indent)?;
        self.start_at(cp, SyntaxKind::BLOCK_MAPPING_ENTRY);
        self.finish_first_keyed_mapping_entry(indent)?;
        self.parse_block_mapping_tail(indent)?;
        self.finish();
        Ok(())
    }

    fn alias_key_mapping(
        &mut self,
        cp: Checkpoint,
        alias_at: usize,
        alias_col: usize,
        indent_tab_err: Option<ParseError>,
    ) -> Result<bool, ParseError> {
        let save = self.lex.pos();
        self.eat_inline_trivia_peek_only();
        let is_key = self.lex.is_block_colon_indicator();
        self.lex.set_pos(save);
        if !is_key {
            return Ok(false);
        }
        if let Some(e) = indent_tab_err {
            return Err(e);
        }
        self.start_block_collection_at(cp, SyntaxKind::BLOCK_MAPPING, alias_at, alias_col)?;
        self.start_at(cp, SyntaxKind::BLOCK_MAPPING_ENTRY);
        self.finish_first_keyed_mapping_entry(alias_col)?;
        self.parse_block_mapping_tail(alias_col)?;
        self.finish();
        Ok(true)
    }

    fn parse_block_mapping_empty_first_key(
        &mut self,
        indent: usize,
        props_cp: Option<Checkpoint>,
    ) -> Result<(), ParseError> {
        let cp = props_cp.unwrap_or_else(|| self.builder.checkpoint());

        self.eat_leading_whitespace();
        self.start_block_collection_at(cp, SyntaxKind::BLOCK_MAPPING, self.lex.pos(), indent)?;
        self.start_at(cp, SyntaxKind::BLOCK_MAPPING_ENTRY);
        self.emit_null();
        self.finish_first_keyed_mapping_entry(indent)?;
        self.parse_block_mapping_tail(indent)?;
        self.finish();
        Ok(())
    }

    fn at_node_property_start(&self) -> bool {
        matches!(
            self.lex.peek(),
            Some(LexHint::Token(
                SyntaxKind::ANCHOR | SyntaxKind::ALIAS | SyntaxKind::TAG
            ))
        )
    }

    fn property_follows_leading_whitespace(&mut self) -> bool {
        matches!(
            self.lex.peek(),
            Some(LexHint::Token(SyntaxKind::WHITESPACE))
        ) && matches!(
            self.peek_after_token(),
            Some(LexHint::Token(
                SyntaxKind::ANCHOR | SyntaxKind::ALIAS | SyntaxKind::TAG
            ))
        )
    }

    fn at_line_end_or_eof(&self) -> bool {
        matches!(
            self.lex.peek(),
            None | Some(LexHint::Token(SyntaxKind::NEWLINE | SyntaxKind::COMMENT))
        )
    }

    fn parse_node_properties_with_alias_check(&mut self) -> Result<bool, ParseError> {
        Ok(self.parse_node_properties()?.is_none())
    }

    fn parse_node_properties(&mut self) -> Result<Option<Props>, ParseError> {
        if matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::ALIAS))) {
            self.start(SyntaxKind::ALIAS_NODE);
            self.consume_alias()?;
            self.finish();
            return Ok(None);
        }
        let mut props = Props::default();
        self.start(SyntaxKind::NODE_PROPERTIES);
        loop {
            let at = self.lex.pos();
            let one = match self.lex.peek() {
                Some(LexHint::Token(SyntaxKind::ANCHOR)) => Props {
                    anchor: Some(at),
                    tag: None,
                },
                Some(LexHint::Token(SyntaxKind::TAG)) => Props {
                    anchor: None,
                    tag: Some(at),
                },
                _ => Props::default(),
            };
            props = self.merge_props(props, one)?;
            match self.lex.peek() {
                Some(LexHint::Token(SyntaxKind::ANCHOR)) => self.consume_anchor()?,
                Some(LexHint::Token(SyntaxKind::TAG)) => self.consume_tag()?,
                Some(LexHint::Token(SyntaxKind::ALIAS)) => {
                    return Err(self.err_here("alias cannot follow other node properties"));
                }
                _ => break,
            }

            if matches!(
                self.lex.peek(),
                Some(LexHint::Token(SyntaxKind::WHITESPACE))
            ) && self.next_non_ws_byte_is_property_sigil()
            {
                self.bump_simple();
            } else {
                break;
            }
        }
        self.finish();
        Ok(Some(props))
    }

    fn merge_props(&self, have: Props, more: Props) -> Result<Props, ParseError> {
        if let (Some(_), Some(at)) = (have.anchor, more.anchor) {
            return Err(self.err_at(at, "second anchor on one node; a node has at most one"));
        }
        if let (Some(_), Some(at)) = (have.tag, more.tag) {
            return Err(self.err_at(at, "second tag on one node; a node has at most one"));
        }
        Ok(Props {
            anchor: have.anchor.or(more.anchor),
            tag: have.tag.or(more.tag),
        })
    }

    fn err_properties_before_dash(&self) -> ParseError {
        self.err_at(
            self.pos_past_leading_whitespace(),
            "a block sequence cannot follow an anchor or tag on the same line; \
             start it on the next line",
        )
    }

    fn next_non_ws_byte_is_property_sigil(&self) -> bool {
        let bytes = self.lex.source().as_bytes();
        let mut i = self.lex.pos();
        while let Some(&b) = bytes.get(i) {
            if b == b' ' || b == b'\t' {
                i += 1;
            } else {
                return matches!(b, b'&' | b'*' | b'!');
            }
        }
        false
    }

    fn consume_anchor(&mut self) -> Result<(), ParseError> {
        match self.lex.bump_anchor() {
            Ok(t) => {
                self.token(SyntaxKind::ANCHOR, t);
                Ok(())
            }
            Err(LexError::EmptyAnchorName { start }) => {
                Err(self.err_at(start, "anchor name cannot be empty"))
            }
            Err(_) => unreachable!(),
        }
    }

    fn consume_alias(&mut self) -> Result<(), ParseError> {
        match self.lex.bump_alias() {
            Ok(t) => {
                self.token(SyntaxKind::ALIAS, t);
                Ok(())
            }
            Err(LexError::EmptyAliasName { start }) => {
                Err(self.err_at(start, "alias name cannot be empty"))
            }
            Err(_) => unreachable!(),
        }
    }

    fn consume_tag(&mut self) -> Result<(), ParseError> {
        match self.lex.bump_tag() {
            Ok(t) => {
                self.token(SyntaxKind::TAG, t);
                Ok(())
            }
            Err(LexError::UnterminatedVerbatimTag { start }) => Err(self.err_kind_at(
                crate::ParseErrorKind::Unterminated,
                start,
                "unterminated verbatim tag",
            )),
            Err(_) => unreachable!(),
        }
    }

    fn parse_block_mapping_or_scalar_ext(
        &mut self,
        indent: usize,
        scalar_min_indent: isize,
        props_cp: Option<Checkpoint>,
        props_clash: Option<ParseError>,
    ) -> Result<(), ParseError> {
        if matches!(
            self.peek_past_leading_whitespace(),
            Some(LexHint::Token(SyntaxKind::QUESTION))
        ) {
            if props_cp.is_some() {
                return Err(self.err_at(
                    self.pos_past_leading_whitespace(),
                    "a block mapping cannot start with '?' after an anchor or tag on the \
                     same line; start it on the next line",
                ));
            }
            if let Some(clash) = props_clash {
                return Err(clash);
            }

            self.reject_tab_indent_at_line_start()?;
            let at = self.pos_past_leading_whitespace();
            self.start_block_collection(SyntaxKind::BLOCK_MAPPING, at, indent)?;
            let open = self.open_nodes();
            let first = self.parse_explicit_block_mapping_entry(indent);
            self.recover(first, open, indent)?;
            self.parse_block_mapping_tail(indent)?;
            self.finish();
            return Ok(());
        }

        let cp = props_cp.unwrap_or_else(|| self.builder.checkpoint());

        let indent_tab_err = self.reject_tab_indent_at_line_start().err();

        self.eat_leading_whitespace();
        let scalar_start = self.lex.pos();
        let kind_and_span = self.scan_scalar_first_line(PlainStop::BlockKey)?;

        let save = self.lex.pos();
        self.eat_inline_trivia_peek_only();
        let is_mapping = self.lex.is_block_colon_indicator();
        self.lex.set_pos(save);

        if is_mapping {
            if let Some(e) = indent_tab_err {
                return Err(e);
            }
            if kind_and_span.0 == ScalarTokenKind::Plain && self.reserved_plain_at(scalar_start) {
                return Err(self.err_reserved_key(scalar_start, PlainStop::BlockKey));
            }
            self.check_implicit_key(scalar_start, false)?;

            self.commit_scalar(kind_and_span)?;
            self.start_block_collection_at(cp, SyntaxKind::BLOCK_MAPPING, scalar_start, indent)?;
            self.start_at(cp, SyntaxKind::BLOCK_MAPPING_ENTRY);
            self.finish_first_keyed_mapping_entry(indent)?;
            self.parse_block_mapping_tail(indent)?;
            self.finish();
            Ok(())
        } else {
            if let Some(clash) = props_clash {
                return Err(clash);
            }
            if kind_and_span.0 == ScalarTokenKind::Plain && self.reserved_plain_at(scalar_start) {
                return Err(self.err_reserved_scalar(
                    scalar_start,
                    PlainStop::BlockValue,
                    Some(scalar_min_indent),
                ));
            }

            let (scalar_kind, _first_line_end) = kind_and_span;
            match scalar_kind {
                ScalarTokenKind::Plain => {
                    self.lex.set_pos(scalar_start);
                    let text = self
                        .lex
                        .read_plain_with(PlainStop::BlockValue, Some(scalar_min_indent));
                    self.start(SyntaxKind::SCALAR);
                    self.token(SyntaxKind::PLAIN_SCALAR, text);
                    self.finish();
                }
                ScalarTokenKind::SingleQuoted | ScalarTokenKind::DoubleQuoted => {
                    self.commit_scalar(kind_and_span)?;
                }
            }
            Ok(())
        }
    }

    fn scan_scalar_first_line(
        &mut self,
        stop: PlainStop,
    ) -> Result<(ScalarTokenKind, usize), ParseError> {
        match self.lex.peek() {
            Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => {
                let start = self.lex.pos();
                let kind = match self.lex.peek() {
                    Some(LexHint::Token(SyntaxKind::SINGLE_QUOTED_SCALAR)) => {
                        ScalarTokenKind::SingleQuoted
                    }
                    _ => ScalarTokenKind::DoubleQuoted,
                };
                self.lex
                    .bump_quoted()
                    .map_err(|e| self.lex_err_to_parse(e))?;
                Ok((kind, start))
            }

            Some(LexHint::PlainStart) | Some(LexHint::Token(SyntaxKind::COLON))
                if !self.colon_is_indicator_for(stop) =>
            {
                let start = self.lex.pos();
                self.lex.read_plain_with(stop, None);
                if self.lex.pos() == start {
                    return Err(self.err_at(start, "expected scalar content"));
                }
                Ok((ScalarTokenKind::Plain, start))
            }
            _ => Err(self.err_here("expected scalar")),
        }
    }

    fn commit_scalar(&mut self, (kind, start): (ScalarTokenKind, usize)) -> Result<(), ParseError> {
        if kind != ScalarTokenKind::Plain {
            self.check_quoted_lines(start)?;
        }
        let end = self.lex.pos();
        let text = &self.lex.source()[start..end];
        let tok = match kind {
            ScalarTokenKind::Plain => SyntaxKind::PLAIN_SCALAR,
            ScalarTokenKind::SingleQuoted => SyntaxKind::SINGLE_QUOTED_SCALAR,
            ScalarTokenKind::DoubleQuoted => SyntaxKind::DOUBLE_QUOTED_SCALAR,
        };
        self.start(SyntaxKind::SCALAR);
        self.token(tok, text);
        self.finish();
        Ok(())
    }

    fn lex_err_to_parse(&self, e: LexError) -> ParseError {
        match e {
            LexError::UnterminatedSingleQuoted { start } => self.err_kind_at(
                crate::ParseErrorKind::Unterminated,
                start,
                "unterminated single-quoted scalar",
            ),
            LexError::UnterminatedDoubleQuoted { start } => self.err_kind_at(
                crate::ParseErrorKind::Unterminated,
                start,
                "unterminated double-quoted scalar",
            ),
            LexError::EmptyAnchorName { start } => {
                self.err_at(start, "anchor name cannot be empty")
            }
            LexError::EmptyAliasName { start } => self.err_at(start, "alias name cannot be empty"),
            LexError::UnterminatedVerbatimTag { start } => self.err_kind_at(
                crate::ParseErrorKind::Unterminated,
                start,
                "unterminated verbatim tag",
            ),
            LexError::MalformedBlockScalarHeader { start } => {
                self.err_at(start, "malformed block scalar header")
            }
            LexError::TabInBlockScalarIndent { at } => self.err_kind_at(
                crate::ParseErrorKind::TabIndent,
                at,
                "tab where the indentation of block scalar content is expected; \
                 indent the content with spaces",
            ),
            LexError::BlockScalarCommentWithoutSpace { at } => self.err_at(
                at,
                "a comment on a block scalar's header needs white space before its '#'",
            ),
            LexError::BlockScalarLeadingSpaces { at, indent } => self.err_at(
                at,
                format!(
                    "an empty line before the content of a block scalar has more spaces \
                     than its first content line ({indent}); remove them, or give the \
                     indentation with an indicator"
                ),
            ),
            LexError::DocumentMarkerInQuoted { at } => self.err_at(
                at,
                "a document marker ('---' or '...') cannot start a line of a quoted scalar; \
                 indent the line",
            ),
            LexError::InvalidEscape { at } => {
                let message = match crate::quoting::escape_len(self.lex.source(), at) {
                    Err(e) => e.to_string(),
                    Ok(_) => "invalid escape sequence in double-quoted scalar".to_string(),
                };
                self.err_kind_at(crate::ParseErrorKind::InvalidEscape, at, message)
            }
        }
    }

    fn peek_after_token(&mut self) -> Option<LexHint> {
        let save = self.lex.pos();
        self.lex.bump_simple();
        let h = self.lex.peek();
        self.lex.set_pos(save);
        h
    }

    fn peek_past_leading_whitespace(&mut self) -> Option<LexHint> {
        match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::WHITESPACE)) => self.peek_after_token(),
            other => other,
        }
    }

    fn eat_inline_trivia_peek_only(&mut self) {
        let bytes = self.lex.source().as_bytes();
        let mut i = self.lex.pos();
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        self.lex.set_pos(i);
    }

    fn finish_keyed_mapping_entry(&mut self, indent: usize) -> Result<(), ParseError> {
        self.eat_inline_trivia();
        if !self.lex.is_block_colon_indicator() {
            return Err(self.err_here("expected ':' after mapping key"));
        }
        self.finish_block_mapping_entry_body(indent, false)?;
        self.eat_inline_trivia();
        self.finish();
        Ok(())
    }

    fn finish_first_keyed_mapping_entry(&mut self, indent: usize) -> Result<(), ParseError> {
        let open = self.open_nodes() - 1;
        let entry = self.finish_keyed_mapping_entry(indent);
        self.recover(entry, open, indent)
    }

    fn finish_block_mapping_entry_body(
        &mut self,
        indent: usize,
        explicit: bool,
    ) -> Result<(), ParseError> {
        self.bump_simple();
        self.eat_inline_trivia();

        let props_cp = self.builder.checkpoint();
        let mut props = None;
        if self.at_node_property_start() {
            let (alias_at, alias_col) = (self.lex.pos(), self.lex.column());
            let indent_tab_err = self.reject_tab_indent_at_line_start().err();
            let Some(group) = self.parse_node_properties()? else {
                if explicit {
                    self.alias_key_mapping(props_cp, alias_at, alias_col, indent_tab_err)?;
                }
                return Ok(());
            };
            props = Some(group);
            self.eat_inline_trivia();
        }

        if explicit {
            let entry_cp = props.map(|_| props_cp);
            match self.lex.peek() {
                Some(LexHint::Token(SyntaxKind::DASH)) if props.is_some() => {
                    return Err(self.err_properties_before_dash());
                }
                Some(
                    LexHint::PlainStart
                    | LexHint::Token(
                        SyntaxKind::SINGLE_QUOTED_SCALAR
                        | SyntaxKind::DOUBLE_QUOTED_SCALAR
                        | SyntaxKind::QUESTION,
                    ),
                ) => {
                    let col = self.lex.column();
                    return self.parse_block_mapping_or_scalar_ext(
                        col,
                        indent as isize,
                        entry_cp,
                        None,
                    );
                }
                Some(LexHint::Token(SyntaxKind::COLON)) => {
                    let col = self.lex.column();
                    return self.parse_block_mapping_empty_first_key(col, entry_cp);
                }
                Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                    let col = self.lex.column();
                    return self.parse_flow_node_or_block_mapping(col, entry_cp, None);
                }
                _ => {}
            }
        }

        match self.lex.peek() {
            None => {
                self.emit_null();
                Ok(())
            }
            Some(LexHint::Token(SyntaxKind::NEWLINE)) => {
                let next_col = self.column_past_trivia();
                match next_col {
                    Some(col) if col > indent => {
                        self.eat_trivia_except_entry_indent();

                        self.parse_block_node(
                            col,
                            indent as isize,
                            SeqFloor::At,
                            props.unwrap_or_default(),
                        )?;
                        Ok(())
                    }
                    Some(col) if col == indent && self.peek_past_trivia_is_dash() => {
                        self.eat_trivia_except_entry_indent();
                        self.parse_block_sequence(col)?;
                        Ok(())
                    }
                    _ => {
                        self.emit_null();
                        Ok(())
                    }
                }
            }
            Some(LexHint::Token(SyntaxKind::L_BRACE)) => self.parse_flow_mapping(),
            Some(LexHint::Token(SyntaxKind::L_BRACKET)) => self.parse_flow_sequence(),
            Some(LexHint::Token(SyntaxKind::DASH)) if explicit => {
                let col = self.lex.column();
                self.parse_block_sequence(col)
            }
            Some(LexHint::Token(SyntaxKind::DASH)) => Err(self.err_here(
                "a block sequence cannot start on the line of its mapping key; \
                 start it on the next line, or write a flow sequence '[...]'",
            )),
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => self.parse_scalar_as_node(PlainStop::BlockValue, Some(indent as isize)),

            Some(LexHint::Token(SyntaxKind::COLON))
                if !self.colon_is_indicator_for(PlainStop::BlockValue) =>
            {
                self.parse_scalar_as_node(PlainStop::BlockValue, Some(indent as isize))
            }
            Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR)) => {
                self.parse_block_scalar(indent as isize)
            }
            Some(LexHint::Token(k)) => {
                Err(self.err_here(format!("unexpected {}", crate::shared::token_words(k))))
            }
        }
    }

    fn parse_explicit_block_mapping_entry(&mut self, indent: usize) -> Result<(), ParseError> {
        self.start(SyntaxKind::BLOCK_MAPPING_ENTRY);
        self.eat_leading_whitespace();
        self.bump_simple();
        self.eat_inline_trivia();
        let outer = self.explicit_key_at.replace(self.open_nodes());
        let key = self.parse_explicit_key(indent);
        self.explicit_key_at = outer;
        key?;

        self.eat_trivia();
        if !self.lex.at_eof() {
            let col = self.lex.column();
            if col == indent && matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::COLON))) {
                self.finish_block_mapping_entry_body(indent, true)?;
            }
        }
        self.eat_inline_trivia();
        self.finish();
        Ok(())
    }

    fn parse_explicit_key(&mut self, indent: usize) -> Result<(), ParseError> {
        match self.lex.peek() {
            None => self.emit_null(),
            Some(LexHint::Token(SyntaxKind::NEWLINE)) => match self.column_past_trivia() {
                Some(col) if col > indent => {
                    self.eat_trivia();

                    self.parse_block_node(col, indent as isize, SeqFloor::At, Props::default())?;
                }
                Some(col) if col == indent && self.peek_past_trivia_is_dash() => {
                    self.eat_trivia_except_entry_indent();
                    self.parse_block_sequence(col)?;
                }
                _ => self.emit_null(),
            },
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => {
                let col = self.lex.column();
                self.parse_block_mapping_or_scalar_ext(col, indent as isize, None, None)?;
            }
            Some(LexHint::Token(SyntaxKind::DASH)) => {
                let col = self.lex.column();
                self.parse_block_sequence(col)?;
            }
            Some(LexHint::Token(SyntaxKind::COLON)) => {
                let col = self.lex.column();
                self.parse_block_mapping_empty_first_key(col, None)?;
            }
            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                let col = self.lex.column();
                self.parse_flow_node_or_block_mapping(col, None, None)?;
            }
            Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR)) => {
                self.parse_block_scalar(indent as isize)?;
            }
            Some(LexHint::Token(SyntaxKind::QUESTION)) => {
                let col = self.lex.column();
                self.parse_block_node(col, col as isize, SeqFloor::At, Props::default())?;
            }
            Some(LexHint::Token(SyntaxKind::ANCHOR | SyntaxKind::ALIAS | SyntaxKind::TAG)) => {
                let col = self.lex.column();
                self.parse_block_node(col, indent as isize, SeqFloor::At, Props::default())?;
            }
            Some(LexHint::Token(k)) => {
                return Err(self.err_here(format!(
                    "unexpected {} after `?`",
                    crate::shared::token_words(k)
                )));
            }
        }
        Ok(())
    }

    fn parse_block_scalar(&mut self, parent_indent: isize) -> Result<(), ParseError> {
        let (kind, text) = self
            .lex
            .bump_block_scalar(parent_indent)
            .map_err(|e| self.lex_err_to_parse(e))?;
        self.start(SyntaxKind::SCALAR);
        match crate::lexer::block_scalar_header_comment(text) {
            Some((indicators_end, comment_start, comment_end)) => {
                self.token(kind, &text[..indicators_end]);
                if comment_start > indicators_end {
                    self.token(SyntaxKind::WHITESPACE, &text[indicators_end..comment_start]);
                }
                self.token(SyntaxKind::COMMENT, &text[comment_start..comment_end]);
                if comment_end < text.len() {
                    self.token(kind, &text[comment_end..]);
                }
            }
            None => self.token(kind, text),
        }
        self.finish();
        Ok(())
    }

    fn parse_block_mapping_tail(&mut self, indent: usize) -> Result<(), ParseError> {
        loop {
            let open = self.open_nodes();
            match self.parse_block_mapping_tail_entry(indent) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(e) => self.recover(Err(e), open, indent)?,
            }
        }
    }

    fn parse_block_mapping_tail_entry(&mut self, indent: usize) -> Result<bool, ParseError> {
        let Some(next_col) = self.column_past_trivia() else {
            return Ok(false);
        };
        if next_col < indent {
            return Ok(false);
        }

        if next_col > indent {
            return Err(self.err_here("unexpected indentation in block mapping"));
        }
        self.eat_trivia_except_entry_indent();

        if self.at_document_start_marker() || self.at_document_end_marker() {
            return Ok(false);
        }

        let key_hint = if matches!(
            self.lex.peek(),
            Some(LexHint::Token(SyntaxKind::WHITESPACE))
        ) {
            self.peek_after_token()
        } else {
            self.lex.peek()
        };
        let key_has_props = matches!(
            key_hint,
            Some(LexHint::Token(
                SyntaxKind::ANCHOR | SyntaxKind::TAG | SyntaxKind::ALIAS
            ))
        );
        match key_hint {
            Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            ))
            | Some(LexHint::PlainStart) => {}

            Some(LexHint::Token(SyntaxKind::COLON)) => {}

            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {}
            Some(LexHint::Token(SyntaxKind::QUESTION)) => {
                self.reject_tab_indent_at_line_start()?;
                self.parse_explicit_block_mapping_entry(indent)?;
                return Ok(true);
            }
            _ if key_has_props => {}
            _ => return Ok(false),
        }

        self.reject_tab_indent_at_line_start()?;

        self.start(SyntaxKind::BLOCK_MAPPING_ENTRY);

        self.eat_leading_whitespace();

        let mut is_alias = false;
        if key_has_props {
            is_alias = self.parse_node_properties_with_alias_check()?;
            self.eat_inline_trivia();
        }
        if is_alias {
        } else if self.lex.is_block_colon_indicator() {
            self.emit_null();
        } else if matches!(
            self.lex.peek(),
            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET))
        ) {
            let start = self.lex.pos();
            self.parse_flow_collection_node()?;
            if self.block_colon_follows_inline() {
                self.check_implicit_key(start, false)?;
            }
        } else {
            let at = self.lex.pos();
            if self.reserved_plain_at(at) {
                return Err(self.err_reserved_key(at, PlainStop::BlockKey));
            }
            self.parse_scalar_as_node(PlainStop::BlockKey, None)?;
            self.check_implicit_key(at, false)?;
        }
        self.finish_keyed_mapping_entry(indent)?;
        Ok(true)
    }

    fn skip_trivia_bytes(bytes: &[u8], mut i: usize, mut col: usize) -> Option<(usize, usize)> {
        while let Some(&b) = bytes.get(i) {
            match b {
                b' ' | b'\t' => {
                    i += 1;
                    col += 1;
                }
                b'\n' => {
                    i += 1;
                    col = 0;
                }
                b'\r' => {
                    i += 1;
                    if bytes.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                    col = 0;
                }
                b'#' => {
                    while let Some(&c) = bytes.get(i) {
                        if c == b'\n' || c == b'\r' {
                            break;
                        }
                        i += 1;
                    }
                }
                _ => return Some((i, col)),
            }
        }
        None
    }

    fn column_past_trivia(&self) -> Option<usize> {
        let bytes = self.lex.source().as_bytes();
        Self::skip_trivia_bytes(bytes, self.lex.pos(), self.lex.column()).map(|(_, col)| col)
    }

    fn peek_past_trivia_is_dash(&self) -> bool {
        let bytes = self.lex.source().as_bytes();
        match Self::skip_trivia_bytes(bytes, self.lex.pos(), 0) {
            Some((i, _)) if bytes.get(i) == Some(&b'-') => {
                matches!(bytes.get(i + 1), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
            }
            _ => false,
        }
    }

    fn peek_past_trivia_is_block_scalar(&self) -> bool {
        let bytes = self.lex.source().as_bytes();
        matches!(
            Self::skip_trivia_bytes(bytes, self.lex.pos(), 0),
            Some((i, _)) if matches!(bytes.get(i), Some(b'|' | b'>'))
        )
    }

    fn parse_block_sequence(&mut self, indent: usize) -> Result<(), ParseError> {
        self.reject_tab_indent_at_line_start()?;
        let at = self.pos_past_leading_whitespace();
        self.start_block_collection(SyntaxKind::BLOCK_SEQUENCE, at, indent)?;

        let mut first = true;
        loop {
            let open = self.open_nodes();
            match self.parse_block_sequence_step(indent, first) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => self.recover(Err(e), open, indent)?,
            }
            first = false;
        }

        self.finish();
        Ok(())
    }

    fn parse_block_sequence_step(
        &mut self,
        indent: usize,
        first: bool,
    ) -> Result<bool, ParseError> {
        if !first {
            let next_col = match self.column_past_trivia() {
                Some(col) => col,
                None => return Ok(false),
            };
            if next_col < indent {
                return Ok(false);
            }

            if !self.peek_past_trivia_is_dash() {
                return Ok(false);
            }
            if next_col > indent {
                return Err(self.err_here("unexpected indentation in block sequence"));
            }
            self.eat_trivia_except_entry_indent();
        }

        let at_dash = match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::DASH)) => true,
            Some(LexHint::Token(SyntaxKind::WHITESPACE)) => {
                matches!(
                    self.peek_after_token(),
                    Some(LexHint::Token(SyntaxKind::DASH))
                )
            }
            _ => false,
        };
        if !at_dash {
            return Ok(false);
        }

        self.reject_tab_indent_at_line_start()?;
        self.parse_block_sequence_entry(indent)?;
        Ok(true)
    }

    fn parse_block_sequence_entry(&mut self, indent: usize) -> Result<(), ParseError> {
        self.start(SyntaxKind::BLOCK_SEQUENCE_ENTRY);

        self.eat_leading_whitespace();

        self.bump_simple();
        self.eat_inline_trivia();

        let props_cp = self.builder.checkpoint();
        let node_col = self.lex.column();
        let node_at = self.lex.pos();
        let mut entry_cp = None;
        let mut props = Props::default();
        if self.at_node_property_start() {
            let indent_tab_err = self.reject_tab_indent_at_line_start().err();
            let Some(group) = self.parse_node_properties()? else {
                self.alias_key_mapping(props_cp, node_at, node_col, indent_tab_err)?;
                self.eat_inline_trivia();
                self.finish();
                return Ok(());
            };
            props = group;
            self.eat_inline_trivia();
            entry_cp = Some(props_cp);
        }

        match self.lex.peek() {
            None => {
                self.emit_null();
                self.finish();
                return Ok(());
            }
            Some(LexHint::Token(SyntaxKind::NEWLINE)) => {
                let next_col = self.column_past_trivia();
                match next_col {
                    Some(col) if col > indent => {
                        self.eat_trivia_except_entry_indent();

                        self.parse_block_node(col, indent as isize, SeqFloor::Above, props)?;
                    }
                    _ => self.emit_null(),
                }
            }
            Some(LexHint::Token(SyntaxKind::DASH)) => {
                if entry_cp.is_some() {
                    return Err(self.err_properties_before_dash());
                }

                let col = self.lex.column();
                self.parse_block_sequence(col)?;
            }
            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                self.parse_flow_node_or_block_mapping(node_col, entry_cp, None)?;
            }
            Some(LexHint::Token(SyntaxKind::LITERAL_SCALAR | SyntaxKind::FOLDED_SCALAR)) => {
                self.parse_block_scalar(indent as isize)?;
            }
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR
                | SyntaxKind::DOUBLE_QUOTED_SCALAR
                | SyntaxKind::QUESTION,
            )) => {
                self.parse_block_mapping_or_scalar_ext(node_col, indent as isize, entry_cp, None)?;
            }

            Some(LexHint::Token(SyntaxKind::COLON)) => {
                self.parse_block_mapping_empty_first_key(node_col, entry_cp)?;
            }
            Some(LexHint::Token(k)) => {
                return Err(self.err_here(format!(
                    "unexpected {} in a sequence entry",
                    crate::shared::token_words(k)
                )));
            }
        }

        self.eat_inline_trivia();
        self.finish();
        Ok(())
    }

    fn reject_tab_indent_at_line_start(&self) -> Result<(), ParseError> {
        let bytes = self.lex.source().as_bytes();
        let start = self.lex.line_start();

        let scan_end = self.pos_past_leading_whitespace();

        let (mut line, mut searched, mut first_tab) = self.tab_scan.get();
        if line != start {
            (line, searched, first_tab) = (start, start, None);
        }
        if first_tab.is_none() && scan_end > searched {
            first_tab = bytes[searched..scan_end]
                .iter()
                .position(|&b| b == b'\t')
                .map(|i| searched + i);
            searched = scan_end;
        }
        self.tab_scan.set((line, searched, first_tab));
        match first_tab {
            Some(tab) if tab < scan_end => Err(self.err_kind_at(
                crate::ParseErrorKind::TabIndent,
                tab,
                "tabs not allowed in indentation",
            )),
            _ => Ok(()),
        }
    }

    fn colon_is_indicator_for(&self, stop: PlainStop) -> bool {
        if self.lex.peek() != Some(LexHint::Token(SyntaxKind::COLON)) {
            return false;
        }
        match stop {
            PlainStop::FlowKey | PlainStop::FlowValue => self.lex.is_flow_colon_indicator(),
            PlainStop::BlockKey | PlainStop::BlockValue => self.lex.is_block_colon_indicator(),
        }
    }

    fn parse_scalar_as_node(
        &mut self,
        stop: PlainStop,
        min_indent: Option<isize>,
    ) -> Result<(), ParseError> {
        if matches!(stop, PlainStop::BlockValue | PlainStop::FlowValue)
            && self.reserved_plain_at(self.lex.pos())
        {
            return Err(self.err_reserved_scalar(self.lex.pos(), stop, min_indent));
        }
        self.start(SyntaxKind::SCALAR);
        match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::SINGLE_QUOTED_SCALAR))
            | Some(LexHint::Token(SyntaxKind::DOUBLE_QUOTED_SCALAR)) => {
                self.bump_quoted()?;
            }

            Some(LexHint::PlainStart) | Some(LexHint::Token(SyntaxKind::COLON))
                if !self.colon_is_indicator_for(stop) =>
            {
                let start = self.lex.pos();
                let text = self.lex.read_plain_with(stop, min_indent);
                if text.is_empty() {
                    return Err(self.err_at(start, "expected scalar content"));
                }
                self.token(SyntaxKind::PLAIN_SCALAR, text);
            }
            _ => return Err(self.err_here("expected scalar")),
        }
        self.finish();
        Ok(())
    }

    fn parse_flow_mapping(&mut self) -> Result<(), ParseError> {
        self.parse_flow_collection(
            SyntaxKind::FLOW_MAPPING,
            SyntaxKind::R_BRACE,
            "}",
            Self::parse_flow_mapping_entry,
        )
    }

    fn parse_flow_sequence(&mut self) -> Result<(), ParseError> {
        self.parse_flow_collection(
            SyntaxKind::FLOW_SEQUENCE,
            SyntaxKind::R_BRACKET,
            "]",
            Self::parse_flow_sequence_entry,
        )
    }

    fn parse_flow_collection(
        &mut self,
        container: SyntaxKind,
        close: SyntaxKind,
        close_ch: &str,
        parse_entry: fn(&mut Self) -> Result<(), ParseError>,
    ) -> Result<(), ParseError> {
        let start = self.lex.pos();
        self.start_collection(container, start)?;
        self.bump_simple();

        self.lex.enter_flow();
        self.eat_trivia();

        if matches!(self.lex.peek(), Some(LexHint::Token(k)) if k == close) {
            self.bump_simple();
            return self.close_flow_collection(start);
        }

        loop {
            self.reject_document_marker_in_flow()?;
            if matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::COMMA))) {
                return Err(self.err_here(format!(
                    "empty entry in a flow collection; remove the ',' \
                     (a single ',' before the closing '{close_ch}' is fine)"
                )));
            }
            parse_entry(self)?;
            self.eat_trivia();
            self.reject_document_marker_in_flow()?;
            match self.lex.peek() {
                Some(LexHint::Token(SyntaxKind::COMMA)) => {
                    self.bump_simple();
                    self.eat_trivia();
                    if matches!(self.lex.peek(), Some(LexHint::Token(k)) if k == close) {
                        break;
                    }
                }
                Some(LexHint::Token(k)) if k == close => break,
                None => {
                    return Err(self.err_here(format!("expected '{close_ch}' in flow collection")));
                }
                _ => {
                    return Err(
                        self.err_here(format!("expected ',' or '{close_ch}' in flow collection"))
                    );
                }
            }
        }

        self.eat_trivia();
        if !matches!(self.lex.peek(), Some(LexHint::Token(k)) if k == close) {
            return Err(self.err_here(format!("expected '{close_ch}' in flow collection")));
        }
        self.bump_simple();
        self.close_flow_collection(start)
    }

    fn close_flow_collection(&mut self, start: usize) -> Result<(), ParseError> {
        self.lex.leave_flow();
        self.finish();
        if !self.lex.in_flow() {
            self.check_continuation_lines(start, self.lex.pos(), true)?;
        }
        Ok(())
    }

    fn reject_document_marker_in_flow(&self) -> Result<(), ParseError> {
        match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::DIRECTIVES_END | SyntaxKind::DOCUMENT_END)) => {
                Err(self.err_here(
                    "a document marker ('---' or '...') cannot start a line inside a \
                     flow collection; indent the line, or close the collection first",
                ))
            }
            _ => Ok(()),
        }
    }

    fn parse_flow_mapping_entry(&mut self) -> Result<(), ParseError> {
        self.start(SyntaxKind::FLOW_MAPPING_ENTRY);
        self.parse_flow_entry_body()?;
        self.eat_inline_trivia();
        self.finish();
        Ok(())
    }

    fn parse_flow_sequence_entry(&mut self) -> Result<(), ParseError> {
        self.start(SyntaxKind::FLOW_SEQUENCE_ENTRY);

        let props_cp = self.builder.checkpoint();
        let props_at = self.lex.pos();
        if self.at_node_property_start() {
            let was_alias = self.parse_node_properties_with_alias_check()?;
            if was_alias {
                self.eat_inline_trivia();

                if self.lex.is_flow_colon_indicator() {
                    self.start_collection_at(props_cp, SyntaxKind::FLOW_MAPPING, props_at)?;
                    self.start_at(props_cp, SyntaxKind::FLOW_MAPPING_ENTRY);
                    self.finish_flow_entry_after_key()?;
                    self.eat_inline_trivia();
                    self.finish();
                    self.finish();
                    self.eat_inline_trivia();
                }
                self.finish();
                return Ok(());
            }

            let bytes = self.lex.source().as_bytes();
            if Self::skip_trivia_bytes(bytes, self.lex.pos(), 0)
                .is_none_or(|(i, _)| matches!(bytes[i], b',' | b']'))
            {
                self.emit_null();
            }
            self.eat_trivia();
        }

        if self.lex.is_flow_colon_indicator() {
            self.start_collection_at(props_cp, SyntaxKind::FLOW_MAPPING, props_at)?;
            self.start_at(props_cp, SyntaxKind::FLOW_MAPPING_ENTRY);
            self.emit_null();
            self.finish_flow_entry_after_key()?;
            self.eat_inline_trivia();
            self.finish();
            self.finish();
            self.eat_inline_trivia();
            self.finish();
            return Ok(());
        }

        match self.lex.peek() {
            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                let start = self.lex.pos();
                self.parse_flow_collection_node()?;
                self.eat_inline_trivia();
                if self.lex.is_flow_colon_indicator_after_quoted() {
                    self.check_implicit_key(start, true)?;
                    self.start_collection_at(props_cp, SyntaxKind::FLOW_MAPPING, props_at)?;
                    self.start_at(props_cp, SyntaxKind::FLOW_MAPPING_ENTRY);
                    self.finish_flow_entry_after_key()?;
                    self.eat_inline_trivia();
                    self.finish();
                    self.finish();
                }
            }

            Some(LexHint::Token(SyntaxKind::QUESTION)) => {
                self.start_collection(SyntaxKind::FLOW_MAPPING, self.lex.pos())?;
                self.start(SyntaxKind::FLOW_MAPPING_ENTRY);
                self.parse_flow_entry_body()?;
                self.eat_inline_trivia();
                self.finish();
                self.finish();
            }
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => {
                let at = self.lex.pos();
                let is_key = self.parse_flow_scalar_then_colon()?;
                if self.reserved_plain_at(at) {
                    return Err(if is_key {
                        self.err_reserved_key(at, PlainStop::FlowKey)
                    } else {
                        self.err_reserved_scalar(at, PlainStop::FlowValue, None)
                    });
                }
                if is_key {
                    self.check_implicit_key(at, true)?;
                    self.start_collection_at(props_cp, SyntaxKind::FLOW_MAPPING, props_at)?;
                    self.start_at(props_cp, SyntaxKind::FLOW_MAPPING_ENTRY);
                    self.finish_flow_entry_after_key()?;
                    self.eat_inline_trivia();
                    self.finish();
                    self.finish();
                }
            }

            Some(LexHint::Token(SyntaxKind::COLON))
                if !self.colon_is_indicator_for(PlainStop::FlowKey) =>
            {
                let at = self.lex.pos();
                if self.parse_flow_scalar_then_colon()? {
                    self.check_implicit_key(at, true)?;
                    self.start_collection_at(props_cp, SyntaxKind::FLOW_MAPPING, props_at)?;
                    self.start_at(props_cp, SyntaxKind::FLOW_MAPPING_ENTRY);
                    self.finish_flow_entry_after_key()?;
                    self.eat_inline_trivia();
                    self.finish();
                    self.finish();
                }
            }

            Some(LexHint::Token(SyntaxKind::COMMA | SyntaxKind::R_BRACKET)) | None => {}
            _ => return Err(self.err_here("expected flow sequence entry")),
        }

        self.eat_inline_trivia();
        self.finish();
        Ok(())
    }

    fn parse_flow_entry_body(&mut self) -> Result<(), ParseError> {
        if matches!(self.lex.peek(), Some(LexHint::Token(SyntaxKind::QUESTION))) {
            self.bump_simple();
            self.eat_trivia();
        }

        if self.at_node_property_start() {
            let was_alias = self.parse_node_properties_with_alias_check()?;
            if was_alias {
                self.eat_trivia();
                if self.lex.is_flow_colon_indicator() {
                    self.finish_flow_entry_after_key()?;
                }
                return Ok(());
            }
            self.eat_trivia();
        }
        match self.lex.peek() {
            Some(LexHint::PlainStart) if self.lex.is_flow_colon_indicator() => {
                self.emit_null();
                self.finish_flow_entry_after_key()?;
            }
            Some(LexHint::Token(SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET)) => {
                self.parse_flow_collection_node()?;
                self.eat_trivia();
                if self.lex.is_flow_colon_indicator_after_quoted() {
                    self.finish_flow_entry_after_key()?;
                }
            }
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => {
                let at = self.lex.pos();
                if self.reserved_plain_at(at) {
                    return Err(self.err_reserved_key(at, PlainStop::FlowKey));
                }
                if self.parse_flow_scalar_then_colon()? {
                    self.finish_flow_entry_after_key()?;
                }
            }

            Some(LexHint::Token(SyntaxKind::COLON | SyntaxKind::COMMA | SyntaxKind::R_BRACE))
            | None => {
                self.emit_null();
                self.eat_trivia();
                if self.lex.is_flow_colon_indicator() {
                    self.finish_flow_entry_after_key()?;
                }
            }
            _ => return Err(self.err_here("expected flow mapping key")),
        }
        Ok(())
    }

    fn parse_flow_scalar_then_colon(&mut self) -> Result<bool, ParseError> {
        let quoted = matches!(
            self.lex.peek(),
            Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR
            ))
        );
        self.parse_scalar_as_node(PlainStop::FlowKey, None)?;
        self.eat_trivia();
        Ok(if quoted {
            self.lex.is_flow_colon_indicator_after_quoted()
        } else {
            self.lex.is_flow_colon_indicator()
        })
    }

    fn finish_flow_entry_after_key(&mut self) -> Result<(), ParseError> {
        let (k, t) = self.lex.bump_colon();
        self.token(k, t);
        self.eat_trivia();
        self.reject_document_marker_in_flow()?;

        if self.at_node_property_start() {
            let was_alias = self.parse_node_properties_with_alias_check()?;
            if was_alias {
                return Ok(());
            }
            self.eat_trivia();
        }
        match self.lex.peek() {
            Some(LexHint::Token(
                SyntaxKind::COMMA | SyntaxKind::R_BRACE | SyntaxKind::R_BRACKET,
            ))
            | None => {
                self.emit_null();
                Ok(())
            }
            Some(LexHint::Token(SyntaxKind::L_BRACE)) => self.parse_flow_mapping(),
            Some(LexHint::Token(SyntaxKind::L_BRACKET)) => self.parse_flow_sequence(),
            Some(LexHint::PlainStart)
            | Some(LexHint::Token(
                SyntaxKind::SINGLE_QUOTED_SCALAR | SyntaxKind::DOUBLE_QUOTED_SCALAR,
            )) => self.parse_scalar_as_node(PlainStop::FlowValue, None),

            Some(LexHint::Token(SyntaxKind::COLON))
                if !self.colon_is_indicator_for(PlainStop::FlowValue) =>
            {
                self.parse_scalar_as_node(PlainStop::FlowValue, None)
            }
            Some(LexHint::Token(k)) => Err(self.err_here(format!(
                "unexpected {} in a flow entry value",
                crate::shared::token_words(k)
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::quoting::ScalarText;
    fn expect_err(src: &'static str, substring: &str) {
        let err = crate::parse(src).expect_err(&format!("expected error for {src:?}"));
        assert!(
            err.message.contains(substring),
            "for {src:?}: expected message to contain {substring:?}, got {:?}",
            err.message
        );
    }

    #[test]
    fn unterminated_single_quoted() {
        expect_err("x: 'oops\n", "unterminated single-quoted");
    }

    #[test]
    fn unterminated_double_quoted() {
        expect_err("x: \"oops\n", "unterminated double-quoted");
    }

    #[test]
    fn tabs_in_block_indent_rejected() {
        expect_err("outer:\n\tinner: x\n", "tabs not allowed");
    }

    #[test]
    fn tabs_in_block_sequence_indent_rejected() {
        expect_err("outer:\n\t- x\n", "tabs not allowed");
    }

    #[test]
    fn tab_before_a_later_block_construct_on_the_same_line() {
        let err = crate::parse("- -\t- x\n").unwrap_err();
        assert_eq!(usize::from(err.offset), 3);
        assert!(err.message.contains("tabs not allowed"), "{}", err.message);

        let err = crate::parse("- - a\n-\t- b\n").unwrap_err();
        assert_eq!(usize::from(err.offset), 7);
        assert!(crate::parse("- - a\n- - b\n").is_ok());
    }

    #[test]
    fn recover_always_returns_tree_and_round_trips() {
        let src = "a: 1\nb: 'oops\n";
        assert!(crate::parse(src).is_err());
        let (tree, errors) = crate::parse_recover(src);
        assert!(!errors.is_empty(), "expected at least one error");
        assert_eq!(tree.emit(), src, "recovered tree must round-trip");
    }

    #[test]
    fn recover_captures_remainder_as_error_token() {
        use crate::syntax::SyntaxKind;
        let src = "outer:\n\t- x\n";
        let (tree, errors) = crate::parse_recover(src);
        assert!(!errors.is_empty());
        assert_eq!(tree.emit(), src);
        let has_error = tree
            .root()
            .descendants_with_tokens()
            .any(|e| e.kind() == SyntaxKind::ERROR);
        assert!(has_error, "expected an ERROR token in the recovered tree");
    }

    #[test]
    fn recover_clean_input_has_no_errors() {
        let (tree, errors) = crate::parse_recover("a: 1\nb: 2\n");
        assert!(errors.is_empty());
        assert_eq!(tree.emit(), "a: 1\nb: 2\n");
    }

    #[test]
    fn b4_flow_plain_value_rejects_colon_space() {
        assert!(crate::parse("{k: v: w}\n").is_err());
    }

    #[test]
    fn b4_legal_flow_value_still_parses() {
        use crate::ast::{AstNode, Stream};
        let tree = crate::parse("{k: v}\n").expect("legal flow mapping");
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let mapping = root.as_mapping().unwrap();
        let (_k, v) = mapping.pairs().next().unwrap();
        let v = v.expect("value present");
        assert_eq!(v.syntax().text().to_string(), "v");
    }

    #[test]
    fn b4_flow_value_with_colon_no_space_ok() {
        let tree = crate::parse("{k: a:b}\n").expect("colon-without-space is content");
        assert_eq!(tree.emit(), "{k: a:b}\n");
    }

    fn scalar_decoded(n: &crate::ast::Node) -> String {
        match n {
            crate::ast::Node::Scalar(s) => s.decoded_text().unwrap(),
            other => panic!("expected scalar, got {:?}", other.syntax().kind()),
        }
    }

    #[test]
    fn d3_flow_sequence_multiline_plain_folds() {
        use crate::ast::{AstNode, Stream};
        let src = "[a\nb]\n";
        let tree = crate::parse(src).expect("multi-line plain in flow seq");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let seq = root.as_sequence().unwrap();
        let item = seq.iter().next().unwrap();
        assert_eq!(scalar_decoded(&item), "a b");
    }

    #[test]
    fn d3_flow_mapping_multiline_plain_value_folds() {
        use crate::ast::{AstNode, Stream};
        let src = "{k: a\nb}\n";
        let tree = crate::parse(src).expect("multi-line plain flow value");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let mapping = root.as_mapping().unwrap();
        let (_k, v) = mapping.pairs().next().unwrap();
        assert_eq!(scalar_decoded(&v.unwrap()), "a b");
    }

    #[test]
    fn d3_b4_still_enforced_after_multiline() {
        assert!(crate::parse("{k: v: w}\n").is_err());
    }

    #[test]
    fn d4_anchor_before_key_decorates_key_scalar() {
        use crate::ast::{AstNode, Stream};
        let src = "&a k: v\n";
        let tree = crate::parse(src).expect("anchor before key");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();

        assert!(
            root.properties().is_none(),
            "mapping must NOT carry the key's anchor"
        );
        let mapping = root.as_mapping().unwrap();
        let (k, v) = mapping.pairs().next().unwrap();
        let k = k.expect("key present");
        let props = k.properties().expect("key scalar carries properties");
        assert_eq!(props.anchor_name().as_deref(), Some("a"));
        assert_eq!(scalar_decoded(&k), "k");
        assert_eq!(scalar_decoded(&v.unwrap()), "v");
    }

    #[test]
    fn d4_value_anchor_still_decorates_value() {
        use crate::ast::{AstNode, Stream};
        let src = "base: &base\n  host: alpha\n";
        let tree = crate::parse(src).expect("value anchor");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let mapping = root.as_mapping().unwrap();
        let (k, v) = mapping.pairs().next().unwrap();
        let k = k.expect("key present");
        assert!(k.properties().is_none(), "key must not carry value anchor");
        let v = v.unwrap();
        let props = v.properties().expect("value carries anchor");
        assert_eq!(props.anchor_name().as_deref(), Some("base"));
    }

    fn decoded_root_scalar(src: &str) -> String {
        use crate::ast::{AstNode, Stream};
        let tree = crate::parse(src).unwrap_or_else(|e| panic!("parse {src:?}: {e:?}"));
        assert_eq!(tree.emit(), src, "round-trip for {src:?}");
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        scalar_decoded(&root)
    }

    #[test]
    fn d1_root_plain_continues_at_column_zero() {
        assert_eq!(decoded_root_scalar("a\nb\n"), "a b");
        assert_eq!(decoded_root_scalar("a\nb\nc\n"), "a b c");
    }

    #[test]
    fn d1_does_not_merge_separate_mapping_lines() {
        use crate::ast::{AstNode, Stream};
        let src = "a: 1\nb: 2\n";
        let tree = crate::parse(src).expect("two-entry mapping");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let mapping = root.as_mapping().unwrap();
        assert_eq!(mapping.pairs().count(), 2, "must stay a 2-entry mapping");
    }

    #[test]
    fn d1_root_continuation_stops_at_document_markers_and_eof() {
        use crate::ast::{AstNode, Stream};
        let src = "a\n...\n";
        let tree = crate::parse(src).expect("scalar then doc-end");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        assert_eq!(stream.documents().count(), 1);
    }

    #[test]
    fn d1_multi_doc_still_parses() {
        use crate::ast::{AstNode, Stream};
        let src = "a\nb\n---\nc\nd\n";
        let tree = crate::parse(src).expect("multi-doc with folded roots");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        assert_eq!(stream.documents().count(), 2);
    }

    #[test]
    fn d2_bare_document_after_doc_end() {
        use crate::ast::{AstNode, Stream};
        let src = "a\n...\nb\n";
        let tree = crate::parse(src).expect("bare doc after ...");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let docs: Vec<_> = stream.documents().collect();
        assert_eq!(docs.len(), 2, "expected two documents");
        assert_eq!(scalar_decoded(&docs[0].root_node().unwrap()), "a");
        assert_eq!(scalar_decoded(&docs[1].root_node().unwrap()), "b");
    }

    #[test]
    fn d2_still_rejects_bare_doc_without_marker() {
        assert!(crate::parse("a\nb: 2\n").is_err());
    }

    #[test]
    fn b6_flow_empty_key() {
        use crate::ast::{AstNode, Stream};
        let tree = crate::parse("{: v}\n").expect("empty flow key");
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let entry = root
            .syntax()
            .children()
            .find_map(crate::ast::FlowMappingEntry::cast)
            .expect("flow mapping entry");
        let key = entry.key().expect("key node present");

        assert_eq!(key.syntax().text().to_string(), "");
        let value = entry.value().expect("value node present");
        assert_eq!(value.syntax().text().to_string(), "v");
    }

    #[test]
    fn b6_block_scope_empty_key() {
        use crate::ast::{AstNode, Stream};
        let src = ": v\n";
        let tree = crate::parse(src).expect("block-scope empty key");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let entry = root
            .syntax()
            .children()
            .find_map(crate::ast::BlockMappingEntry::cast)
            .expect("block mapping entry");
        let key = entry.key().expect("key node present");
        assert_eq!(key.syntax().text().to_string(), "");
        let value = entry.value().expect("value node present");
        assert_eq!(value.syntax().text().to_string(), "v");
    }

    #[test]
    fn b6_block_empty_key_with_following_entry() {
        use crate::ast::{AstNode, Stream};
        let src = ": v\nk: w\n";
        let tree = crate::parse(src).expect("empty key then normal entry");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let mapping = root.as_mapping().unwrap();
        assert_eq!(mapping.pairs().count(), 2);
    }

    #[test]
    fn b6_explicit_block_empty_key() {
        use crate::ast::{AstNode, Stream};
        let tree = crate::parse("? \n: v\n").expect("explicit empty key");
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let root = doc.root_node().unwrap();
        let entry = root
            .syntax()
            .children()
            .find_map(crate::ast::BlockMappingEntry::cast)
            .expect("block mapping entry");
        let key = entry.key().expect("key node present");
        assert_eq!(key.syntax().text().to_string(), "");
        let value = entry.value().expect("value node present");
        assert_eq!(value.syntax().text().to_string(), "v");
    }

    #[test]
    fn a1_directives_and_document_end_inside_document() {
        use crate::ast::{AstNode, Stream};
        let src = "%YAML 1.2\n---\na: 1\n...\n";
        let tree = crate::parse(src).expect("directives + doc end");
        assert_eq!(tree.emit(), src);
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        assert!(doc.directives().is_some(), "directives() should be Some");
        assert!(
            doc.document_end_token().is_some(),
            "document_end_token() should be Some"
        );
        assert!(
            doc.directives_end_token().is_some(),
            "directives_end_token() should be Some"
        );
    }
}
