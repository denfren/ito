use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use crate::document::{BindingData, Document, EntryId};
use crate::error::*;
use crate::template::*;

pub trait Env {
    fn get(&self, name: &str) -> Option<Cow<'_, str>>;
}

impl Env for HashMap<String, String> {
    fn get(&self, name: &str) -> Option<Cow<'_, str>> {
        HashMap::get(self, name).map(|v| Cow::Borrowed(v.as_str()))
    }
}

impl Env for BTreeMap<String, String> {
    fn get(&self, name: &str) -> Option<Cow<'_, str>> {
        BTreeMap::get(self, name).map(|v| Cow::Borrowed(v.as_str()))
    }
}

pub struct FnEnv<F>(pub F);

impl<F: Fn(&str) -> Option<String>> Env for FnEnv<F> {
    fn get(&self, name: &str) -> Option<Cow<'_, str>> {
        (self.0)(name).map(Cow::Owned)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Unset,

    Set(String),
}

impl Resolved {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Resolved::Unset => None,
            Resolved::Set(s) => Some(s),
        }
    }

    pub(crate) fn from_env(v: Option<Cow<'_, str>>) -> Resolved {
        match v {
            Some(v) => Resolved::Set(v.into_owned()),
            None => Resolved::Unset,
        }
    }

    pub fn is_unset(&self) -> bool {
        matches!(self, Resolved::Unset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Earlier,

    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duplicates {
    Error,
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precedence {
    File,

    Env,
}

#[derive(Clone, Copy)]
pub struct Resolver<'e> {
    scope: Scope,
    duplicates: Duplicates,
    env: Option<(&'e dyn Env, Precedence)>,
}

const MAX_DEPTH: usize = 512;

impl<'e> Resolver<'e> {
    pub fn new(scope: Scope) -> Self {
        Resolver {
            scope,
            duplicates: Duplicates::Error,
            env: None,
        }
    }

    pub fn duplicates(mut self, d: Duplicates) -> Self {
        self.duplicates = d;
        self
    }

    pub fn with_env(mut self, env: &'e dyn Env, precedence: Precedence) -> Self {
        self.env = Some((env, precedence));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    items: Vec<(String, Resolved)>,
}

impl Resolution {
    pub fn get(&self, key: &str) -> Option<&Resolved> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Resolved)> {
        self.items.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn into_map(self) -> BTreeMap<String, String> {
        self.items
            .into_iter()
            .filter_map(|(k, v)| match v {
                Resolved::Set(s) => Some((k, s)),
                Resolved::Unset => None,
            })
            .collect()
    }
}

pub(crate) trait Lookup {
    fn lookup(&mut self, name: &str, at: Location) -> Result<Resolved, ExpandError>;
}

pub(crate) struct EnvOnly<'a>(pub &'a dyn Env);

impl Lookup for EnvOnly<'_> {
    fn lookup(&mut self, name: &str, _at: Location) -> Result<Resolved, ExpandError> {
        Ok(Resolved::from_env(self.0.get(name)))
    }
}

pub(crate) fn expand_template(
    t: &Template,
    base_line: usize,
    lk: &mut dyn Lookup,
) -> Result<String, ExpandError> {
    let mut out = String::new();
    for p in t.parts() {
        match p {
            Part::Lit(s) => out.push_str(s),
            Part::Var(v) => {
                let at = Location {
                    line: base_line + v.at.line,
                    column: v.at.column,
                };
                let val = lk.lookup(&v.name, at)?;
                match &v.op {
                    None => match val {
                        Resolved::Set(s) => out.push_str(&s),
                        Resolved::Unset => {
                            return Err(ExpandError::Unset {
                                name: v.name.clone(),
                                at,
                            });
                        }
                    },
                    Some(op) => {
                        let present = match (&val, op.if_empty) {
                            (Resolved::Set(s), true) => !s.is_empty(),
                            (Resolved::Set(_), false) => true,
                            (Resolved::Unset, _) => false,
                        };
                        match (op.kind, present) {
                            (OpKind::Default, true) | (OpKind::Required, true) => {
                                out.push_str(val.as_str().unwrap_or_default());
                            }
                            (OpKind::Default, false) | (OpKind::Alternate, true) => {
                                out.push_str(&expand_template(&op.word, base_line, lk)?);
                            }
                            (OpKind::Required, false) => {
                                let message = expand_template(&op.word, base_line, lk)?;
                                return Err(ExpandError::Required {
                                    name: v.name.clone(),
                                    message,
                                    at,
                                });
                            }
                            (OpKind::Alternate, false) => {}
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[derive(Clone)]
enum Memo {
    Todo,
    Active,
    Done(Resolved),
}

struct Engine<'a, 'e> {
    doc: &'a Document,
    r: &'a Resolver<'e>,

    idxs: Vec<usize>,
    line_nos: Vec<usize>,
    by_name: HashMap<&'a str, Vec<usize>>,
    memo: Vec<Memo>,
    stack: Vec<usize>,

    limit: usize,
}

impl<'a> Engine<'a, '_> {
    fn dup_error(&self, name: &str) -> ExpandError {
        let lines = self.by_name[name]
            .iter()
            .map(|&e| self.line_nos[e])
            .collect();
        ExpandError::DuplicateKey(DuplicateKey {
            key: name.to_string(),
            lines,
        })
    }

    fn pick(&self, name: &str) -> Result<usize, ExpandError> {
        let all = &self.by_name[name];
        match (all.len(), self.r.duplicates) {
            (1, _) | (_, Duplicates::First) => Ok(all[0]),
            (_, Duplicates::Last) => Ok(*all.last().expect("non-empty")),
            (_, Duplicates::Error) => Err(self.dup_error(name)),
        }
    }

    fn env_get(&self, name: &str) -> Option<Resolved> {
        self.r
            .env
            .and_then(|(e, _)| e.get(name))
            .map(|v| Resolved::Set(v.into_owned()))
    }

    fn eval(&mut self, e: usize, at: Location) -> Result<Resolved, ExpandError> {
        match &self.memo[e] {
            Memo::Done(v) => return Ok(v.clone()),
            Memo::Active => {
                let start = self.stack.iter().position(|&s| s == e).unwrap_or(0);
                let mut path: Vec<String> = self.stack[start..]
                    .iter()
                    .map(|&s| self.doc.data(self.idxs[s]).key.clone())
                    .collect();
                path.push(self.doc.data(self.idxs[e]).key.clone());
                return Err(ExpandError::Cycle { path, at });
            }
            Memo::Todo => {}
        }
        if self.stack.len() >= MAX_DEPTH {
            return Err(ExpandError::TooDeep { at });
        }
        self.memo[e] = Memo::Active;
        self.stack.push(e);
        let data = self.doc.data(self.idxs[e]);
        let result = match &data.binding {
            BindingData::Bare => Ok(self.env_get(&data.key).unwrap_or(Resolved::Unset)),
            BindingData::Assigned { template, .. } => {
                let saved = self.limit;
                self.limit = e;
                let base = self.line_nos[e];
                let r = expand_template(template, base, self).map(Resolved::Set);
                self.limit = saved;
                r
            }
        };
        self.stack.pop();
        let v = result?;
        self.memo[e] = Memo::Done(v.clone());
        Ok(v)
    }
}

impl Lookup for Engine<'_, '_> {
    fn lookup(&mut self, name: &str, at: Location) -> Result<Resolved, ExpandError> {
        let env_first = matches!(self.r.env, Some((_, Precedence::Env)));
        if env_first && let Some(v) = self.env_get(name) {
            return Ok(v);
        }
        if self.by_name.contains_key(name) {
            let cand = match self.r.scope {
                Scope::Earlier => self.by_name[name]
                    .iter()
                    .rev()
                    .find(|&&j| j < self.limit)
                    .copied(),
                Scope::Any => Some(self.pick(name)?),
            };
            if let Some(j) = cand
                && let Resolved::Set(v) = self.eval(j, at)?
            {
                return Ok(Resolved::Set(v));
            }
        }
        if !env_first && let Some(v) = self.env_get(name) {
            return Ok(v);
        }
        Ok(Resolved::Unset)
    }
}

impl Document {
    fn engine<'a, 'e>(&'a self, r: &'a Resolver<'e>) -> (Engine<'a, 'e>, Vec<&'a str>) {
        let idxs: Vec<usize> = self.entries().map(|e| e.index()).collect();
        let line_nos: Vec<usize> = idxs.iter().map(|&i| self.line_number(i)).collect();
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut order: Vec<&str> = Vec::new();
        for (e, &i) in idxs.iter().enumerate() {
            let key = self.data(i).key.as_str();
            let slot = by_name.entry(key).or_default();
            if slot.is_empty() {
                order.push(key);
            }
            slot.push(e);
        }
        let n = idxs.len();
        let eng = Engine {
            doc: self,
            r,
            idxs,
            line_nos,
            by_name,
            memo: vec![Memo::Todo; n],
            stack: Vec::new(),
            limit: n,
        };
        (eng, order)
    }

    pub fn resolve(&self, r: &Resolver<'_>) -> Result<Resolution, ExpandError> {
        let (mut eng, order) = self.engine(r);
        let mut chosen: Vec<usize> = Vec::with_capacity(order.len());
        for key in &order {
            chosen.push(eng.pick(key)?);
        }
        chosen.sort_unstable();

        let origin = Location { line: 1, column: 1 };
        for &e in &chosen {
            eng.eval(e, origin)?;
        }
        let items = chosen
            .into_iter()
            .map(|e| {
                let Memo::Done(v) = &eng.memo[e] else {
                    unreachable!("every chosen entry was evaluated")
                };
                (self.data(eng.idxs[e]).key.clone(), v.clone())
            })
            .collect();
        Ok(Resolution { items })
    }

    pub fn resolve_entry(&self, id: EntryId, r: &Resolver<'_>) -> Result<Resolved, ExpandError> {
        let Some(e) = self.entries().position(|e| e.id() == id) else {
            return Ok(Resolved::Unset);
        };
        let (mut eng, _) = self.engine(r);
        eng.eval(e, Location { line: 1, column: 1 })
    }
}
