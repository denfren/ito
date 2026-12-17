use crate::path::to_bufs;
use crate::value::{DecodeOptions, PathError, Value};
use crate::{Error, ParseOptions, Seg, parse_with};

impl Value {
    pub fn parse(text: &str) -> Result<Value, Error> {
        Value::parse_with(text, &ParseOptions::default(), &DecodeOptions::default())
    }

    pub fn parse_with(
        text: &str,
        parse_options: &ParseOptions,
        decode_options: &DecodeOptions,
    ) -> Result<Value, Error> {
        let tree = parse_with(text, parse_options)?;
        Ok(Value::from_tree_with(&tree, decode_options)?)
    }

    pub fn is_null(&self) -> bool {
        matches!(self.without_anchor(), Value::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.without_anchor() {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self.without_anchor() {
            Value::Integer(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self.without_anchor() {
            Value::Integer(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self.without_anchor() {
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.without_anchor() {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self.without_anchor() {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(Value, Value)]> {
        match self.without_anchor() {
            Value::Object(pairs) => Some(pairs),
            _ => None,
        }
    }

    pub fn get_index(&self, index: usize) -> Option<&Value> {
        self.items().get(index)
    }

    pub fn get_path(&self, path: &[Seg<'_>]) -> Result<Option<&Value>, PathError> {
        let mut current = self;
        for (at, seg) in path.iter().enumerate() {
            let here = current.without_tag();
            let next = match seg {
                Seg::Key(key) => here.get(*key).map_err(|e| match e {
                    PathError::AmbiguousKey(mut e) => {
                        e.path = to_bufs(&path[..at]);
                        PathError::AmbiguousKey(e)
                    }
                    PathError::KeyTypeMismatch(mut e) => {
                        e.path = to_bufs(&path[..at]);
                        PathError::KeyTypeMismatch(e)
                    }
                    other => other,
                })?,
                Seg::Index(index) => match here {
                    Value::Object(_) => here.nth(*index).map(|(_, v)| v),
                    _ => here.get_index(*index),
                },
                Seg::Document(0) if at == 0 => Some(here),
                Seg::Document(i) => {
                    return Err(PathError::InvalidInput(
                        itocore::InvalidInput::path(if at == 0 {
                            format!("a value is one document, so document {i} names nothing")
                        } else {
                            format!(
                                "a document step is only valid as the first segment, not at \
                                 segment {at}"
                            )
                        })
                        .with_text(crate::path::describe(path)),
                    ));
                }
                _ => None,
            };
            match next {
                Some(value) => current = value,
                None => return Ok(None),
            }
        }
        Ok(Some(current))
    }
}
