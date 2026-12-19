use rowan::{GreenNode, GreenToken, Language, NodeOrToken, TextSize};

use itocore::text_size;

use crate::error::{ParseError, ParseErrorKind};
use crate::lexer::{LexError, lex};
use crate::syntax::{JsonLang, SyntaxKind, SyntaxNode, SyntaxTree};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseOptions {
    pub max_depth: usize,

    pub multiple_documents: bool,

    pub allow_trailing_commas: bool,
}

impl ParseOptions {
    pub const DEFAULT_MAX_DEPTH: usize = itocore::DEFAULT_MAX_DEPTH;

    pub const MAX_ERRORS: usize = itocore::MAX_ERRORS;

    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    pub fn with_multiple_documents(mut self, multiple_documents: bool) -> Self {
        self.multiple_documents = multiple_documents;
        self
    }

    pub fn with_allow_trailing_commas(mut self, allow_trailing_commas: bool) -> Self {
        self.allow_trailing_commas = allow_trailing_commas;
        self
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
            multiple_documents: false,
            allow_trailing_commas: false,
        }
    }
}

pub fn parse(source: &str) -> Result<SyntaxTree, ParseError> {
    parse_with(source, &ParseOptions::default())
}

pub fn parse_with(source: &str, options: &ParseOptions) -> Result<SyntaxTree, ParseError> {
    let mut p = Parser::new(source, options, false);
    match p.stream() {
        Ok(()) => Ok(p.finish(Vec::new())),
        Err(Halt::Error(e)) => Err(e),
        Err(Halt::Stop) => unreachable!("a strict parse reports its first error"),
    }
}

pub fn parse_recover(source: &str) -> (SyntaxTree, Vec<ParseError>) {
    parse_recover_with(source, &ParseOptions::default())
}

pub fn parse_recover_with(source: &str, options: &ParseOptions) -> (SyntaxTree, Vec<ParseError>) {
    let (tree, errors, capped) = recover(source, options, ParseOptions::MAX_ERRORS);
    if !capped {
        return (tree, errors);
    }

    let (_, all, _) = recover(source, options, usize::MAX);
    let tree = SyntaxTree::new(tree.root().clone(), options.clone(), all);
    (tree, errors)
}

pub(crate) fn reparse(source: &str, options: &ParseOptions) -> SyntaxTree {
    let (tree, errors, _) = recover(source, options, usize::MAX);
    if errors.len() <= ParseOptions::MAX_ERRORS {
        return tree;
    }
    let (capped, _, _) = recover(source, options, ParseOptions::MAX_ERRORS);
    SyntaxTree::new(capped.root().clone(), options.clone(), errors)
}

fn recover(
    source: &str,
    options: &ParseOptions,
    max_errors: usize,
) -> (SyntaxTree, Vec<ParseError>, bool) {
    if let Some(e) = input_error(source) {
        let mut p = Parser::new("", options, true);
        let _ = p.stream();
        let errors = vec![e];
        return (p.finish(errors.clone()), errors, false);
    }
    let mut p = Parser::new(source, options, true);
    p.max_errors = max_errors;
    let stopped = match p.stream() {
        Ok(()) => false,
        Err(Halt::Stop) => {
            p.unwind();
            true
        }
        Err(Halt::Error(_)) => unreachable!("a recovering parse never aborts on one error"),
    };
    let errors = std::mem::take(&mut p.errors);
    let tree = p.finish(errors.clone());
    debug_assert_eq!(tree.emit(), source, "round-trip invariant");
    (tree, errors, stopped)
}

pub(crate) fn documents_in(root: &SyntaxNode) -> usize {
    root.children()
        .filter(|n| n.kind() == SyntaxKind::DOCUMENT)
        .count()
}

fn input_error(source: &str) -> Option<ParseError> {
    u32::try_from(source.len()).is_err().then(|| {
        ParseError::of(
            ParseErrorKind::Syntax,
            TextSize::from(0),
            "source larger than 4 GiB",
        )
    })
}

#[derive(Default)]
struct TreeBuilder {
    parents: Vec<(SyntaxKind, usize)>,

    children: Vec<NodeOrToken<GreenNode, GreenToken>>,
}

impl TreeBuilder {
    fn token(&mut self, kind: SyntaxKind, text: &str) {
        let token = GreenToken::new(JsonLang::kind_to_raw(kind), text);
        self.children.push(token.into());
    }

    fn start_node(&mut self, kind: SyntaxKind) {
        self.parents.push((kind, self.children.len()));
    }

    fn finish_node(&mut self) {
        let (kind, first) = self.parents.pop().expect("a node is open");
        let node = GreenNode::new(JsonLang::kind_to_raw(kind), self.children.drain(first..));
        self.children.push(node.into());
    }

    fn finish(mut self) -> GreenNode {
        assert!(self.parents.is_empty(), "unfinished nodes");
        match self.children.pop() {
            Some(NodeOrToken::Node(root)) if self.children.is_empty() => root,
            _ => unreachable!("a tree has exactly one root node"),
        }
    }
}

enum Halt {
    Error(ParseError),

    Stop,
}

type R<T = ()> = Result<T, Halt>;

enum Tok {
    Eof,
    Ok(SyntaxKind, usize),
    Bad(LexError),
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    builder: TreeBuilder,
    opts: &'a ParseOptions,
    recover: bool,
    errors: Vec<ParseError>,

    max_errors: usize,

    open: usize,

    refused: Option<ParseError>,
}

fn is_closer(k: SyntaxKind) -> bool {
    matches!(
        k,
        SyntaxKind::COMMA | SyntaxKind::R_BRACE | SyntaxKind::R_BRACKET
    )
}

fn starts_value(k: SyntaxKind) -> bool {
    use SyntaxKind::*;
    matches!(
        k,
        L_BRACE | L_BRACKET | STRING | NUMBER | TRUE_KW | FALSE_KW | NULL_KW
    )
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, opts: &'a ParseOptions, recover: bool) -> Self {
        Parser {
            src,
            pos: 0,
            builder: TreeBuilder::default(),
            opts,
            recover,
            errors: Vec::new(),
            max_errors: ParseOptions::MAX_ERRORS,
            open: 0,
            refused: input_error(src),
        }
    }

    fn finish(self, errors: Vec<ParseError>) -> SyntaxTree {
        SyntaxTree::new(
            SyntaxNode::new_root(self.builder.finish()),
            self.opts.clone(),
            errors,
        )
    }

    fn peek(&self) -> Tok {
        match lex(self.src, self.pos) {
            Ok(None) => Tok::Eof,
            Ok(Some((k, end))) => Tok::Ok(k, end),
            Err(e) => Tok::Bad(e),
        }
    }

    fn bump(&mut self, kind: SyntaxKind, end: usize) {
        self.builder.token(kind, &self.src[self.pos..end]);
        self.pos = end;
    }

    fn start(&mut self, kind: SyntaxKind) {
        self.builder.start_node(kind);
        self.open += 1;
    }

    fn finish_node(&mut self) {
        self.builder.finish_node();
        self.open -= 1;
    }

    fn error_token(&mut self, from: usize, to: usize) {
        if to > from {
            self.builder.token(SyntaxKind::ERROR, &self.src[from..to]);
        }
        self.pos = to;
    }

    fn report(&mut self, error: ParseError) -> R {
        if !self.recover {
            return Err(Halt::Error(error));
        }
        if self.errors.len() >= self.max_errors {
            self.errors.push(ParseError::of(
                ParseErrorKind::TooManyErrors,
                text_size(self.pos),
                format!("too many errors (more than {})", self.max_errors),
            ));
            return Err(Halt::Stop);
        }
        self.errors.push(error);
        Ok(())
    }

    fn syntax(&mut self, pos: usize, message: impl Into<String>) -> R {
        self.report(ParseError::at(pos, message))
    }

    fn unwind(&mut self) {
        self.error_token(self.pos, self.src.len());
        while self.open > 0 {
            self.finish_node();
        }
    }

    fn trivia(&mut self) {
        while let Tok::Ok(kind, end) = self.peek() {
            if !kind.is_trivia() {
                break;
            }
            self.bump(kind, end);
        }
    }

    fn expected_item(&mut self, object: bool, due: bool) -> R {
        let what = match (object, due) {
            (true, true) => "expected a string key",
            (true, false) => "expected ',' or '}'",
            (false, true) => "expected a value",
            (false, false) => "expected ',' or ']'",
        };
        let found = self.found();
        self.syntax(self.pos, format!("{what}, found {found}"))
    }

    fn found(&self) -> String {
        match self.src[self.pos..].chars().next() {
            None => "end of input".to_string(),
            Some(c) => format!("{c:?}"),
        }
    }

    fn skip_until(&mut self, stop: fn(SyntaxKind) -> bool) {
        let start = self.pos;
        let mut content_end = start;
        loop {
            match self.peek() {
                Tok::Eof => break,
                Tok::Ok(k, _) if stop(k) => break,
                Tok::Ok(k, end) => {
                    self.pos = end;
                    if !k.is_trivia() {
                        content_end = end;
                    }
                }
                Tok::Bad(e) => {
                    self.pos = e.resume;
                    content_end = e.resume;
                }
            }
        }
        self.error_token(start, content_end);
    }

    fn skip_balanced(&mut self) {
        let start = self.pos;
        let mut depth = 0usize;
        loop {
            match self.peek() {
                Tok::Eof => break,
                Tok::Ok(k, end) => {
                    self.pos = end;
                    match k {
                        SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET => depth += 1,
                        SyntaxKind::R_BRACE | SyntaxKind::R_BRACKET => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                Tok::Bad(e) => self.pos = e.resume,
            }
        }
        self.error_token(start, self.pos);
    }

    fn stream(&mut self) -> R {
        if let Some(e) = self.refused.take() {
            return Err(Halt::Error(e));
        }
        self.start(SyntaxKind::STREAM);
        loop {
            self.document()?;
            if self.pos >= self.src.len() {
                break;
            }
            if !self.opts.multiple_documents {
                self.after_single_document()?;
                break;
            }
        }
        self.finish_node();
        Ok(())
    }

    fn after_single_document(&mut self) -> R {
        let end = self.pos;
        let mut probe = Parser::new(self.src, self.opts, false);
        probe.pos = end;
        let error = match probe.document() {
            Err(Halt::Error(e)) => e,
            _ => ParseError::at(
                end,
                "unexpected trailing content: the source holds more than one document",
            ),
        };
        self.report(error)?;
        self.error_token(end, self.src.len());
        Ok(())
    }

    fn document(&mut self) -> R {
        self.start(SyntaxKind::DOCUMENT);
        let bom = itocore::text::bom_len(self.src);
        if self.pos == 0 && bom > 0 {
            self.bump(SyntaxKind::BOM, bom);
        }
        self.trivia();
        match self.peek() {
            Tok::Ok(k, _) if starts_value(k) => self.value(0)?,
            Tok::Eof => self.syntax(self.pos, "expected a value, found end of input")?,
            Tok::Bad(e) => {
                self.report(e.error.clone())?;
                self.skip_until(starts_value);
                self.document_value_after_garbage()?;
            }
            Tok::Ok(..) => {
                let found = self.found();
                self.syntax(self.pos, format!("expected a value, found {found}"))?;
                self.skip_until(starts_value);
                self.document_value_after_garbage()?;
            }
        }
        self.trailing();
        if self.only_trivia_left() {
            self.trivia();
        }
        self.finish_node();
        Ok(())
    }

    fn document_value_after_garbage(&mut self) -> R {
        self.trivia();
        if let Tok::Ok(k, _) = self.peek()
            && starts_value(k)
        {
            self.value(0)?;
        }
        Ok(())
    }

    fn trailing(&mut self) {
        while let Tok::Ok(kind, end) = self.peek() {
            match kind {
                SyntaxKind::WHITESPACE | SyntaxKind::LINE_COMMENT | SyntaxKind::BLOCK_COMMENT => {
                    self.bump(kind, end)
                }
                SyntaxKind::NEWLINE => {
                    self.bump(kind, end);
                    break;
                }
                _ => break,
            }
        }
    }

    fn only_trivia_left(&self) -> bool {
        let mut pos = self.pos;
        loop {
            match lex(self.src, pos) {
                Ok(None) => return true,
                Ok(Some((k, end))) if k.is_trivia() => pos = end,
                _ => return false,
            }
        }
    }

    fn value(&mut self, depth: usize) -> R {
        self.value_opt(depth).map(|_| ())
    }

    fn value_opt(&mut self, depth: usize) -> R<bool> {
        match self.peek() {
            Tok::Eof => {
                self.syntax(self.pos, "expected a value, found end of input")?;
                Ok(false)
            }
            Tok::Bad(e) => {
                self.report(e.error)?;
                self.skip_until(is_closer);
                Ok(false)
            }
            Tok::Ok(SyntaxKind::L_BRACE, _) => self.container(depth, true),
            Tok::Ok(SyntaxKind::L_BRACKET, _) => self.container(depth, false),
            Tok::Ok(kind, end) if starts_value(kind) => {
                self.start(SyntaxKind::SCALAR);
                self.bump(kind, end);
                self.finish_node();
                Ok(true)
            }
            Tok::Ok(..) => {
                let found = self.found();
                self.syntax(self.pos, format!("expected a value, found {found}"))?;
                self.skip_until(is_closer);
                Ok(false)
            }
        }
    }

    fn container(&mut self, depth: usize, object: bool) -> R<bool> {
        if depth >= self.opts.max_depth {
            let max_depth = self.opts.max_depth;
            self.report(ParseError::of(
                ParseErrorKind::DepthLimit { max_depth },
                text_size(self.pos),
                format!("nesting deeper than {max_depth} levels"),
            ))?;
            self.skip_balanced();
            return Ok(false);
        }
        self.items(depth, object)?;
        Ok(true)
    }

    fn items(&mut self, depth: usize, object: bool) -> R {
        use SyntaxKind::*;
        let (node, open, close, outer) = if object {
            (OBJECT, L_BRACE, R_BRACE, R_BRACKET)
        } else {
            (ARRAY, L_BRACKET, R_BRACKET, R_BRACE)
        };
        self.start(node);
        self.bump(open, self.pos + 1);
        let mut first = true;

        let mut after_comma = false;
        loop {
            self.trivia();
            match self.peek() {
                Tok::Ok(k, end) if k == close => {
                    if after_comma && !self.opts.allow_trailing_commas {
                        self.syntax(self.pos, "trailing comma is not allowed")?;
                    }
                    self.bump(close, end);
                    break;
                }
                Tok::Ok(k, _) if k == outer => {
                    self.expected_item(object, first || after_comma)?;
                    break;
                }
                Tok::Ok(COMMA, end) if !first && !after_comma => {
                    self.bump(COMMA, end);
                    after_comma = true;
                }
                Tok::Eof => {
                    self.expected_item(object, first || after_comma)?;
                    break;
                }
                Tok::Ok(k, _) if if object { k == STRING } else { starts_value(k) } => {
                    if !(first || after_comma) {
                        self.expected_item(object, false)?;
                    }
                    if object {
                        self.member(depth)?;
                    } else {
                        self.value(depth + 1)?;
                    }
                    first = false;
                    after_comma = false;
                }
                Tok::Bad(e) => {
                    self.report(e.error)?;
                    after_comma = self.skip_junk();
                    first = false;
                }
                Tok::Ok(..) => {
                    self.expected_item(object, first || after_comma)?;
                    after_comma = self.skip_junk();
                    first = false;
                }
            }
        }
        self.finish_node();
        Ok(())
    }

    fn skip_junk(&mut self) -> bool {
        let before = self.pos;
        self.skip_until(is_closer);
        if self.pos == before
            && let Tok::Ok(SyntaxKind::COMMA, end) = self.peek()
        {
            self.error_token(self.pos, end);
            return true;
        }
        false
    }

    fn member(&mut self, depth: usize) -> R {
        use SyntaxKind::*;
        self.start(MEMBER);
        if let Tok::Ok(STRING, end) = self.peek() {
            self.bump(STRING, end);
        }
        self.trivia();
        match self.peek() {
            Tok::Ok(COLON, end) => self.bump(COLON, end),

            Tok::Bad(_) => {}
            _ => {
                let found = self.found();
                self.syntax(self.pos, format!("expected ':', found {found}"))?;
            }
        }
        self.trivia();
        self.value_opt(depth + 1)?;
        self.finish_node();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) {
        let t = parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"));
        assert_eq!(t.emit(), s);
    }

    fn err(s: &str) -> ParseError {
        parse(s).expect_err(s)
    }

    fn multi() -> ParseOptions {
        ParseOptions::default().with_multiple_documents(true)
    }

    fn docs(src: &str) -> Vec<String> {
        let t = parse_with(src, &multi()).unwrap();
        t.root()
            .children()
            .filter(|n| n.kind() == SyntaxKind::DOCUMENT)
            .map(|n| n.text().to_string())
            .collect()
    }

    #[test]
    fn accepts_valid_json() {
        for s in [
            "null",
            "true",
            "false",
            "0",
            "-1.5e10",
            r#""x""#,
            "[]",
            "{}",
            "[1, 2, 3]",
            r#"{"a": {"b": [true, null, "c"]}}"#,
            "  \n[1]\n\n",
            "\u{feff}{}",
            "[ ]",
            "{ }",
            "[\r\n1,\r\n2\r\n]",
            r#"{"":""}"#,
            r#"{"a":1,"a":2}"#,
            r#""\ud800""#,
        ] {
            ok(s);
        }
    }

    #[test]
    fn accepts_comments_anywhere() {
        ok(
            "// head\n{ /* a */ \"a\" /* b */ : /* c */ 1 /* d */ , // e\n \"b\": [ /* f */ ] /* g */ } // tail\n",
        );
        ok("/* only before */ 1");
        ok("1 // after");
        ok("[1, // one\n 2 /* two */]");
    }

    #[test]
    fn rejects_invalid_json() {
        for s in [
            "",
            "   ",
            "// just a comment",
            "[1,]",
            "{\"a\":1,}",
            "[,1]",
            "{,}",
            "{\"a\"}",
            "{\"a\":}",
            "{a:1}",
            "{'a':1}",
            "[1 2]",
            "{\"a\":1 \"b\":2}",
            "[",
            "{",
            "[1",
            "\"abc",
            "tru",
            "01",
            "1.",
            "NaN",
            "Infinity",
            "+1",
            ".5",
            "[1]]",
            "{}x",
            "1 2",
            "@",
            "/* x",
            "[1,,2]",
            "{\"a\" 1}",
            "\u{a0}1",
        ] {
            assert!(parse(s).is_err(), "should reject {s:?}");
        }
    }

    #[test]
    fn error_offsets_point_at_the_problem() {
        assert_eq!(u32::from(err("[1,]").offset), 3);
        assert_eq!(u32::from(err("[1 2]").offset), 3);
        assert_eq!(u32::from(err("{\"a\":1} x").offset), 8);
        assert_eq!(u32::from(err("  ").offset), 2);
        assert_eq!(err("[\n  1,\n  @\n]").line_col("[\n  1,\n  @\n]"), (3, 2));
    }

    #[test]
    fn depth_limit_is_an_error_not_a_crash() {
        let max = ParseOptions::DEFAULT_MAX_DEPTH;
        let deep = "[".repeat(max + 1) + &"]".repeat(max + 1);
        let e = parse(&deep).unwrap_err();
        assert!(e.message.contains("nesting"));
        assert_eq!(e.kind, ParseErrorKind::DepthLimit { max_depth: max });
        ok(&("[".repeat(max) + &"]".repeat(max)));
        assert!(parse(&"[".repeat(1_000_000)).is_err());
        let (tree, errors) = parse_recover(&"[".repeat(1_000_000));
        assert_eq!(tree.emit().len(), 1_000_000);
        assert!(!errors.is_empty());
    }

    #[test]
    fn options_set_the_limit() {
        let o = ParseOptions::default().with_max_depth(1);
        assert!(parse_with("[1]", &o).is_ok());
        assert!(parse_with("[[1]]", &o).is_err());
        assert!(parse_with("{\"a\": {}}", &o).is_err());
        assert!(parse_with("1", &ParseOptions::default().with_max_depth(0)).is_ok());
        assert!(parse_with("[]", &ParseOptions::default().with_max_depth(0)).is_err());
    }

    #[test]
    fn scalars_split_unambiguously() {
        assert_eq!(
            docs("1 2\ntrue\"x\"null"),
            ["1 ", "2\n", "true", "\"x\"", "null"]
        );
    }

    #[test]
    fn documents_tile_the_source() {
        for src in [
            "{}\n{}\n",
            "{}{}",
            "[1]\n\n// between\n\n[2]\n// end\n",
            "1\n2\n3",
            "\u{feff}{}\n{}",
            "{} /* x */ {}",
            "{}\r\n{}\r\n",
        ] {
            assert_eq!(docs(src).concat(), src, "{src:?}");
        }
    }

    #[test]
    fn trailing_comments_stay_with_their_document() {
        assert_eq!(
            docs("{}\n// end\n"),
            ["{}\n// end\n"],
            "absorbed by the last"
        );
        assert_eq!(docs("{} // same line\n{}"), ["{} // same line\n", "{}"]);
    }

    #[test]
    fn multiple_documents_stop_at_the_first_error() {
        assert!(parse_with("{} {} @ {}", &multi()).is_err());
        let e = parse_with("{} {} @ {}", &multi()).unwrap_err();
        assert_eq!(u32::from(e.offset), 6);
    }

    #[test]
    fn empty_source_is_an_error() {
        assert!(parse("").is_err());
        assert!(parse("// c\n").is_err());
        assert!(parse_with("", &multi()).is_err());
        assert!(parse_with("// c\n", &multi()).is_err());
    }

    #[test]
    fn bom_only_at_start() {
        assert!(parse("\u{feff}1").is_ok());
        assert!(parse("1\n\u{feff}1").is_err());
        assert!(parse_with("1\n\u{feff}2", &multi()).is_err());
    }

    #[test]
    fn multibyte_is_preserved() {
        ok("{\"ключ\": \"значение 🎉\", /* 注释 */ \"k\": \"é\"}");
    }

    #[test]
    fn single_document_reports_the_tail() {
        let e = err("[1] 2");
        assert_eq!(u32::from(e.offset), 4);
        assert!(e.message.contains("more than one document"));

        let e = err("[1] @");
        assert_eq!(u32::from(e.offset), 4);
        assert!(e.message.contains("unexpected character"));
    }

    fn recover(src: &str) -> (String, Vec<ParseError>) {
        let (t, e) = parse_recover(src);
        assert_eq!(t.emit(), src, "recovered tree must emit the source");
        (t.root().to_string(), e)
    }

    #[test]
    fn recover_of_valid_input_equals_parse() {
        for src in [
            "{\"a\": [1, {\"b\": null}]} // c\n",
            "1",
            "[ ]",
            "\u{feff}[]",
        ] {
            let (t, e) = parse_recover(src);
            assert!(e.is_empty(), "{src:?}: {e:?}");
            assert_eq!(
                format!("{:#?}", t.root()),
                format!("{:#?}", parse(src).unwrap().root())
            );
        }
    }

    #[test]
    fn recover_reports_every_problem_and_keeps_every_byte() {
        for (src, count) in [
            ("", 1),
            ("@", 1),
            ("[1,", 1),
            ("{\"a\": 1, \"b\": @, \"c\": [1 2]}", 2),
            ("{\"a\" 1}", 1),
            ("{\"a\":}", 1),
            ("{1: 2, \"b\": 3}", 1),
            ("[1,,2]", 1),
            ("{,}", 2),
            ("[1] 2", 1),
            ("[1}", 2),
            ("{\"a\": [1}", 1),
            ("[1, \"abc\n, 2]", 1),
            ("[1, \"a\\x\", 2]", 1),
            ("[01, 2]", 1),
            ("/* open", 1),
        ] {
            let (_, e) = recover(src);
            assert_eq!(e.len(), count, "{src:?}: {e:?}");
        }
    }

    #[test]
    fn recover_skips_to_the_next_item() {
        let (_, e) = recover("[1, @@, 3]");
        assert_eq!(e.len(), 1);
        let t = parse_recover("[1, @@, 3]").0;
        let kinds: Vec<_> = t
            .root()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::SCALAR)
            .map(|n| n.text().to_string())
            .collect();
        assert_eq!(kinds, ["1", "3"]);
    }

    #[test]
    fn recover_depth_limit_skips_the_deep_part() {
        let o = ParseOptions::default().with_max_depth(2);
        let src = "[[[1, 2]], 3]";
        let (t, e) = parse_recover_with(src, &o);
        assert_eq!(t.emit(), src);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, ParseErrorKind::DepthLimit { max_depth: 2 });
        assert_eq!(u32::from(e[0].offset), 2);
    }

    #[test]
    fn recover_stops_after_max_errors() {
        let src = "@ ".repeat(500) + "\n[1";
        let src = src.replace("@ ", "[@,");
        let (t, e) = parse_recover(&src);
        assert_eq!(t.emit(), src);
        assert!(e.len() <= ParseOptions::MAX_ERRORS + 1);
        if e.len() == ParseOptions::MAX_ERRORS + 1 {
            assert_eq!(e.last().unwrap().kind, ParseErrorKind::TooManyErrors);
        }

        let junk = "@\n".repeat(1000);
        let (t, e) = parse_recover_with(
            &junk,
            &ParseOptions::default().with_multiple_documents(true),
        );
        assert_eq!(t.emit(), junk);
        assert!(e.len() <= ParseOptions::MAX_ERRORS + 1);
    }

    #[test]
    fn recover_multiple_documents() {
        let o = multi();
        let src = "{\"a\": 1}\n@\n{\"a\": 2}\n";
        let (t, e) = parse_recover_with(src, &o);
        assert_eq!(t.emit(), src);
        assert_eq!(e.len(), 1);
        let n = t
            .root()
            .children()
            .filter(|n| n.kind() == SyntaxKind::DOCUMENT)
            .count();
        assert_eq!(n, 2);
    }

    #[test]
    fn recover_unterminated_containers_end_at_the_input() {
        let (_, e) = recover("{\"a\": [1, 2");
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn depth_of_tokens_is_in_the_message() {
        let o = ParseOptions::default().with_max_depth(0);
        let e = parse_with("[]", &o).unwrap_err();
        assert_eq!(e.to_string(), "nesting deeper than 0 levels at byte 0");
    }
}
