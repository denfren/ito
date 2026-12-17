use std::fmt;

use crate::dialect::Dialect;
use crate::error::*;
use crate::parse::{parse_lines, parse_lines_recover};
use crate::resolve::{Env, EnvOnly, Resolved, expand_template};
use crate::template::Template;
use crate::write::{NewValue, Quote, render_new};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,

    None,
}

impl Eol {
    fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::CrLf => "\r\n",
            Eol::None => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteStyle {
    Unquoted,
    Single,
    Double,
    Backtick,
}

#[derive(Clone, Debug)]
pub(crate) enum BindingData {
    Bare,
    Assigned {
        template: Template,
        style: QuoteStyle,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct EntryData {
    pub indent: String,
    pub export: String,
    pub key: String,
    pub eq: String,
    pub binding: BindingData,
    pub value_raw: String,
    pub tail: String,
}

impl EntryData {
    fn text(&self) -> String {
        format!(
            "{}{}{}{}{}{}",
            self.indent, self.export, self.key, self.eq, self.value_raw, self.tail
        )
    }

    fn line_count(&self) -> usize {
        1 + self.value_raw.matches('\n').count()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Blank(String),

    Comment(String),
    Entry(EntryData),
    Invalid(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub id: u64,
    pub kind: Kind,
    pub eol: Eol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntryId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding<'a> {
    Bare,
    Assigned(&'a Template),
}

#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) dialect: Dialect,
    bom: bool,
    eol: Eol,
    pub(crate) lines: Vec<Line>,

    line_numbers: Vec<usize>,
    next_id: u64,
}

pub fn parse(src: &str, dialect: &Dialect) -> Result<Document, ParseError> {
    let parsed = parse_lines(src, dialect)?;
    Ok(build_document(dialect, parsed.bom, parsed.lines))
}

/// Parse without stopping at the first error. Failed lines are kept verbatim,
/// so `document.to_string()` always equals `src`; entries from valid lines are
/// still available. The first error is the one `parse` returns.
pub fn parse_recover(src: &str, dialect: &Dialect) -> (Document, Vec<ParseError>) {
    let parsed = parse_lines_recover(src, dialect);
    (
        build_document(dialect, parsed.bom, parsed.lines),
        parsed.errors,
    )
}

fn build_document(dialect: &Dialect, bom: bool, parsed_lines: Vec<(Kind, Eol)>) -> Document {
    let mut doc = Document {
        dialect: dialect.clone(),
        bom,
        eol: parsed_lines
            .iter()
            .map(|(_, e)| *e)
            .find(|e| *e != Eol::None)
            .unwrap_or(Eol::Lf),
        lines: Vec::new(),
        line_numbers: Vec::new(),
        next_id: 0,
    };
    for (kind, eol) in parsed_lines {
        let id = doc.fresh_id();
        doc.lines.push(Line { id, kind, eol });
    }
    doc.reindex();
    doc
}

impl fmt::Display for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.bom {
            f.write_str("\u{feff}")?;
        }
        for l in &self.lines {
            match &l.kind {
                Kind::Blank(t) | Kind::Comment(t) | Kind::Invalid(t) => f.write_str(t)?,
                Kind::Entry(e) => f.write_str(&e.text())?,
            }
            f.write_str(l.eol.as_str())?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Entry<'a> {
    doc: &'a Document,
    idx: usize,
}

impl fmt::Debug for Entry<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("key", &self.key())
            .field("binding", &self.binding())
            .finish()
    }
}

impl Document {
    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn dialect(&self) -> &Dialect {
        &self.dialect
    }

    pub(crate) fn data(&self, idx: usize) -> &EntryData {
        match &self.lines[idx].kind {
            Kind::Entry(e) => e,
            _ => unreachable!("entry index points at an entry"),
        }
    }

    fn entry_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, l)| matches!(l.kind, Kind::Entry(_)))
            .map(|(i, _)| i)
    }

    pub(crate) fn line_number(&self, idx: usize) -> usize {
        self.line_numbers[idx]
    }

    fn reindex(&mut self) {
        let mut next = 1;
        self.line_numbers = self
            .lines
            .iter()
            .map(|l| {
                let at = next;
                next += match &l.kind {
                    Kind::Entry(e) => e.line_count(),
                    _ => 1,
                };
                at
            })
            .collect();
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.entry_indices().map(|idx| Entry { doc: self, idx })
    }

    pub fn entry(&self, id: EntryId) -> Option<Entry<'_>> {
        self.index_of(id).ok().map(|idx| Entry { doc: self, idx })
    }

    pub fn get(&self, key: &str) -> Result<Option<Entry<'_>>, DuplicateKey> {
        let all = self.get_all(key);
        match all.len() {
            0 => Ok(None),
            1 => Ok(Some(all[0])),
            _ => Err(DuplicateKey {
                key: key.to_string(),
                lines: all.iter().map(|e| e.line()).collect(),
            }),
        }
    }

    pub fn get_first(&self, key: &str) -> Option<Entry<'_>> {
        self.entries().find(|e| e.key() == key)
    }

    pub fn get_last(&self, key: &str) -> Option<Entry<'_>> {
        self.entries().filter(|e| e.key() == key).last()
    }

    pub fn get_all(&self, key: &str) -> Vec<Entry<'_>> {
        self.entries().filter(|e| e.key() == key).collect()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get_first(key).is_some()
    }

    pub fn set(&mut self, key: &str, value: NewValue<'_>) -> Result<EntryId, EditError> {
        self.set_styled(key, value, Quote::Auto)
    }

    pub fn set_styled(
        &mut self,
        key: &str,
        value: NewValue<'_>,
        quote: Quote,
    ) -> Result<EntryId, EditError> {
        match self.get(key).map(|e| e.map(|e| e.idx)) {
            Err(d) => Err(EditError::DuplicateKey(d)),
            Ok(Some(idx)) => self.replace_value(idx, value, quote),
            Ok(None) => self.append(key, value, quote),
        }
    }

    pub fn set_at(
        &mut self,
        id: EntryId,
        value: NewValue<'_>,
        quote: Quote,
    ) -> Result<EntryId, EditError> {
        let idx = self.index_of(id)?;
        self.replace_value(idx, value, quote)
    }

    pub fn remove(&mut self, key: &str) -> Result<(), EditError> {
        match self.get(key) {
            Err(d) => Err(EditError::DuplicateKey(d)),
            Ok(None) => Err(EditError::NotFound {
                key: key.to_string(),
            }),
            Ok(Some(e)) => {
                let idx = e.idx;
                self.remove_idx(idx);
                Ok(())
            }
        }
    }

    pub fn remove_at(&mut self, id: EntryId) -> Result<(), EditError> {
        let idx = self.index_of(id)?;
        self.remove_idx(idx);
        Ok(())
    }

    fn index_of(&self, id: EntryId) -> Result<usize, EditError> {
        self.lines
            .iter()
            .position(|l| l.id == id.0 && matches!(l.kind, Kind::Entry(_)))
            .ok_or(EditError::UnknownEntry)
    }

    fn remove_idx(&mut self, idx: usize) {
        let removed = self.lines.remove(idx);

        if removed.eol == Eol::None && idx > 0 {
            self.lines[idx - 1].eol = Eol::None;
        }
        self.reindex();
    }

    fn render(
        &self,
        value: &NewValue<'_>,
        quote: Quote,
    ) -> Result<(String, Option<Template>), EditError> {
        match value {
            NewValue::Bare => {
                if self.dialect.bare_keys == crate::BareKeys::Reject {
                    return Err(EditError::Unrepresentable(
                        Unrepresentable::BareKeysNotAllowed,
                    ));
                }
                Ok((String::new(), None))
            }
            other => render_new(other, &self.dialect, quote).map_err(EditError::Unrepresentable),
        }
    }

    fn replace_value(
        &mut self,
        idx: usize,
        value: NewValue<'_>,
        quote: Quote,
    ) -> Result<EntryId, EditError> {
        let old = self.data(idx).clone();
        let (text, expect) = self.render(&value, quote)?;
        let eq = match value {
            NewValue::Bare => "",
            _ if old.eq.is_empty() => "=",
            _ => &old.eq,
        };
        let line = format!(
            "{}{}{}{}{}{}",
            old.indent, old.export, old.key, eq, text, old.tail
        );
        let new = self.parse_entry(&line, &old.key, &value, expect.as_ref(), &old.tail)?;
        let id = self.lines[idx].id;
        self.lines[idx].kind = Kind::Entry(new);
        self.reindex();
        Ok(EntryId(id))
    }

    fn append(
        &mut self,
        key: &str,
        value: NewValue<'_>,
        quote: Quote,
    ) -> Result<EntryId, EditError> {
        if !valid_key(key, &self.dialect) {
            return Err(EditError::InvalidKey {
                key: key.to_string(),
            });
        }
        let (text, expect) = self.render(&value, quote)?;
        let line = match value {
            NewValue::Bare => key.to_string(),
            _ => format!("{key}={text}"),
        };
        let new = self.parse_entry(&line, key, &value, expect.as_ref(), "")?;
        let eol = match self.lines.last_mut() {
            Some(last) if last.eol == Eol::None => {
                last.eol = self.eol;
                Eol::None
            }
            _ => self.eol,
        };
        let id = self.fresh_id();
        self.lines.push(Line {
            id,
            kind: Kind::Entry(new),
            eol,
        });
        self.reindex();
        Ok(EntryId(id))
    }

    fn parse_entry(
        &self,
        line: &str,
        key: &str,
        value: &NewValue<'_>,
        expect: Option<&Template>,
        tail: &str,
    ) -> Result<EntryData, EditError> {
        let raw = matches!(value, NewValue::Raw(_));
        let fail = |reason: String| {
            if raw {
                EditError::InvalidRaw {
                    reason,
                    cause: None,
                }
            } else {
                EditError::Internal { reason }
            }
        };
        let parsed = parse_lines(line, &self.dialect).map_err(|e| match fail(e.to_string()) {
            EditError::InvalidRaw { reason, .. } => EditError::InvalidRaw {
                reason,
                cause: Some(e.kind),
            },
            other => other,
        })?;
        let mut it = parsed.lines.into_iter();
        let (Some((Kind::Entry(e), _)), None) = (it.next(), it.next()) else {
            return Err(fail("does not read back as exactly one entry".to_string()));
        };
        if e.key != key || e.tail != tail {
            return Err(fail(
                "does not read back as the key and value written".to_string(),
            ));
        }
        match (&e.binding, expect) {
            (BindingData::Bare, None) => {}
            (BindingData::Assigned { template, .. }, Some(t)) if template == t => {}
            (BindingData::Assigned { .. }, None) if raw => {}
            _ => return Err(fail("does not read back as the value written".to_string())),
        }
        Ok(e)
    }
}

pub(crate) fn valid_key(key: &str, d: &Dialect) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| {
        c.is_ascii_alphanumeric()
            || c == '_'
            || (d.key_chars == crate::KeyChars::Loose && matches!(c, '.' | '-'))
    })
}

impl<'a> Entry<'a> {
    fn data(&self) -> &'a EntryData {
        self.doc.data(self.idx)
    }

    pub fn id(&self) -> EntryId {
        EntryId(self.doc.lines[self.idx].id)
    }

    pub fn key(&self) -> &'a str {
        &self.data().key
    }

    pub fn line(&self) -> usize {
        self.doc.line_number(self.idx)
    }

    pub fn end_line(&self) -> usize {
        self.line() + self.data().line_count() - 1
    }

    pub fn is_exported(&self) -> bool {
        !self.data().export.is_empty()
    }

    pub fn binding(&self) -> Binding<'a> {
        match &self.data().binding {
            BindingData::Bare => Binding::Bare,
            BindingData::Assigned { template, .. } => Binding::Assigned(template),
        }
    }

    pub fn quote_style(&self) -> Option<QuoteStyle> {
        match &self.data().binding {
            BindingData::Bare => None,
            BindingData::Assigned { style, .. } => Some(*style),
        }
    }

    pub fn comment(&self) -> Option<&'a str> {
        self.data()
            .tail
            .trim_start()
            .strip_prefix('#')
            .map(str::trim_start)
    }

    pub fn literal(&self) -> Result<Option<&'a str>, HasExpansion> {
        match &self.data().binding {
            BindingData::Bare => Ok(None),
            BindingData::Assigned { template, .. } => match template.as_literal() {
                Some(s) => Ok(Some(s)),
                None => Err(HasExpansion {
                    key: self.key().to_string(),
                    line: self.line(),
                }),
            },
        }
    }

    pub fn expand(&self, env: &dyn Env) -> Result<Resolved, ExpandError> {
        match &self.data().binding {
            BindingData::Bare => Ok(Resolved::from_env(env.get(self.key()))),
            BindingData::Assigned { template, .. } => {
                let mut lookup = EnvOnly(env);
                expand_template(template, self.line(), &mut lookup).map(Resolved::Set)
            }
        }
    }

    pub(crate) fn index(&self) -> usize {
        self.idx
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HasExpansion {
    pub key: String,
    pub line: usize,
}

impl fmt::Display for HasExpansion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the value of `{}` (line {}) contains variable references; use `expand` or `Document::resolve`, or parse with `Expansion::Off` if `$` is data",
            self.key, self.line
        )
    }
}

impl std::error::Error for HasExpansion {}
