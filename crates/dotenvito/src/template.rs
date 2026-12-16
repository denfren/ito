#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offset {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Default,

    Required,

    Alternate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operator {
    pub kind: OpKind,

    pub if_empty: bool,

    pub word: Template,
}

#[derive(Clone, Debug)]
pub struct VarRef {
    pub name: String,
    pub op: Option<Operator>,

    pub at: Offset,
}

impl VarRef {
    pub fn new(name: impl Into<String>) -> Self {
        VarRef {
            name: name.into(),
            op: None,
            at: Offset::default(),
        }
    }

    pub fn with_op(mut self, op: Operator) -> Self {
        self.op = Some(op);
        self
    }
}

impl PartialEq for VarRef {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.op == other.op
    }
}
impl Eq for VarRef {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Lit(String),
    Var(VarRef),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

impl Template {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn literal(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.is_empty() {
            Self::new()
        } else {
            Template {
                parts: vec![Part::Lit(text)],
            }
        }
    }

    pub fn from_parts(parts: impl IntoIterator<Item = Part>) -> Self {
        let mut b = TemplateBuilder::new();
        for p in parts {
            match p {
                Part::Lit(s) => b.lit_str(&s),
                Part::Var(v) => b.var(v),
            }
        }
        b.finish()
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub fn as_literal(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [] => Some(""),
            [Part::Lit(s)] => Some(s),
            _ => None,
        }
    }

    pub fn has_references(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, Part::Var(_)))
    }
}

#[derive(Default)]
pub(crate) struct TemplateBuilder {
    parts: Vec<Part>,
}

impl TemplateBuilder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn lit(&mut self, c: char) {
        match self.parts.last_mut() {
            Some(Part::Lit(s)) => s.push(c),
            _ => self.parts.push(Part::Lit(c.to_string())),
        }
    }

    pub(crate) fn lit_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.parts.last_mut() {
            Some(Part::Lit(s)) => s.push_str(text),
            _ => self.parts.push(Part::Lit(text.to_string())),
        }
    }

    pub(crate) fn var(&mut self, v: VarRef) {
        self.parts.push(Part::Var(v));
    }

    pub(crate) fn finish(self) -> Template {
        Template { parts: self.parts }
    }
}
