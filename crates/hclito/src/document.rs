use itocore::{Fragment, RemoveOptions};

use crate::ParseOptions;
use crate::ast::{self, Body, Node, Root};
use crate::diag;
use crate::edit::{self, EditError, Origin, SortOrder, TextEdit, plan};
use crate::error::{KeyError, ParseError, ValueError};
use crate::layout::LayoutOptions;
use crate::path::Seg;
use crate::syntax::SyntaxTree;
use crate::value::{DecodeOptions, Value};

#[derive(Debug, Clone)]
pub struct Document {
    text: String,
    tree: SyntaxTree,
}

macro_rules! methods {
    ($($(#[$m:meta])* fn $name:ident $(<$lt:lifetime>)? ($($arg:ident: $ty:ty),*) => ($($call:expr),*);)*) => {$(
        #[doc = concat!("[`crate::edit::", stringify!($name), "`].")]
        pub fn $name $(<$lt>)? (&mut self, $($arg: $ty),*) -> Result<(), EditError> {
            self.run(|t, tr| plan::$name(t, tr, $($call),*))
        }
    )*};
}

impl Document {
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        Self::parse_with(text, &ParseOptions::default())
    }

    pub fn parse_with(text: &str, o: &ParseOptions) -> Result<Self, ParseError> {
        let d = Self::parse_recover_with(text, o);
        match d.diagnostics().into_iter().next() {
            Some(e) => Err(e),
            None => Ok(d),
        }
    }

    pub fn parse_recover(text: &str) -> Self {
        Self::parse_recover_with(text, &ParseOptions::default())
    }

    pub fn parse_recover_with(text: &str, o: &ParseOptions) -> Self {
        let (tree, _) = crate::parse_recover_with(text, o);
        Self {
            text: text.to_string(),
            tree,
        }
    }

    pub fn from_tree(tree: SyntaxTree) -> Self {
        Self {
            text: tree.emit(),
            tree,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn tree(&self) -> &SyntaxTree {
        &self.tree
    }

    pub fn options(&self) -> &ParseOptions {
        self.tree.parse_options()
    }

    pub fn root(&self) -> Root {
        Root::new(&self.tree)
    }

    pub fn body(&self) -> Body {
        self.root().body()
    }

    pub fn structure_errors(&self) -> &[ParseError] {
        self.tree.structure_errors()
    }

    pub fn diagnostics(&self) -> Vec<ParseError> {
        diag::diagnostics(&self.tree)
    }

    pub fn value(&self) -> Result<Value, ValueError> {
        self.value_with(&DecodeOptions::default())
    }

    pub fn value_with(&self, o: &DecodeOptions) -> Result<Value, ValueError> {
        Value::from_tree_with(&self.tree, o)
    }

    pub fn get(&self, path: &[Seg<'_>]) -> Result<Option<Node>, KeyError> {
        ast::get(&self.tree, path)
    }

    pub fn apply(&mut self, edits: Vec<TextEdit>) -> Result<(), EditError> {
        self.install(edits, Origin::Caller)
    }

    fn install(&mut self, edits: Vec<TextEdit>, origin: Origin) -> Result<(), EditError> {
        let next = edit::apply_checked(&self.text, &self.tree, edits, origin)?;
        self.text = next.emit();
        self.tree = next;
        Ok(())
    }

    fn run(&mut self, f: impl FnOnce(&str, &SyntaxTree) -> plan::Plan) -> Result<(), EditError> {
        let edits = f(&self.text, &self.tree)?;
        self.install(edits, Origin::Planned)
    }

    edit::edit_ops!(methods);

    pub fn trivia_before(&self, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
        ast::trivia_before(&self.tree, path)
    }

    pub fn trivia_after(&self, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
        ast::trivia_after(&self.tree, path)
    }

    pub fn trivia_inside(&self, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
        ast::trivia_inside(&self.tree, path)
    }

    fn set_trivia(
        &mut self,
        f: impl FnOnce(&mut SyntaxTree) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        f(&mut self.tree)?;
        self.text = self.tree.emit();
        Ok(())
    }

    pub fn set_trivia_before(
        &mut self,
        path: &[Seg<'_>],
        lines: &[String],
    ) -> Result<(), EditError> {
        self.set_trivia(|t| edit::set_trivia_before(t, path, lines))
    }

    pub fn set_trivia_after(
        &mut self,
        path: &[Seg<'_>],
        lines: &[String],
    ) -> Result<(), EditError> {
        self.set_trivia(|t| edit::set_trivia_after(t, path, lines))
    }

    pub fn set_trivia_inside(
        &mut self,
        path: &[Seg<'_>],
        lines: &[String],
    ) -> Result<(), EditError> {
        self.set_trivia(|t| edit::set_trivia_inside(t, path, lines))
    }
}
