pub const MAX_DEPTH: usize = 128;

pub const EXACT_INT: f64 = 9007199254740992.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Value>),

    Object(Vec<(String, Value)>),

    BigInt {
        spelling: String,
        value: Option<i64>,
    },

    BigFloat(String),

    Typed(Typed),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Typed {
    Toml(tomlito::Datetime),

    Yaml(Yaml),

    Hcl(crate::scripting::hcl::HclExpr),

    Json(Json),

    TomlLayout(Layout, Box<Value>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layout {
    Inline,

    Header,

    Multiline,

    Basic,

    Literal,

    MultilineLiteral,
    Hex,
    Octal,
    Binary,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Layout::Inline => "inline",
            Layout::Header => "header",
            Layout::Multiline | Layout::MultilineLiteral => "multiline",
            Layout::Basic => "basic",
            Layout::Literal => "literal",
            Layout::Hex => "hex",
            Layout::Octal => "octal",
            Layout::Binary => "binary",
        }
    }

    pub fn then(self, new: Layout) -> Layout {
        use Layout::*;
        match (self, new) {
            (Literal, Multiline)
            | (Multiline, Literal)
            | (MultilineLiteral, Multiline | Literal) => MultilineLiteral,
            (Multiline | MultilineLiteral, Basic) => Multiline,
            (_, new) => new,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    Plain,
    Single,
    Double,
    Literal,
    Folded,
    Block,
    Flow,
}

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Plain => "plain",
            Style::Single => "single",
            Style::Double => "double",
            Style::Literal => "literal",
            Style::Folded => "folded",
            Style::Block => "block",
            Style::Flow => "flow",
        }
    }

    pub fn is_collection(self) -> bool {
        matches!(self, Style::Block | Style::Flow)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Yaml {
    Tagged { tag: String, value: Box<Value> },

    Binary(Vec<u8>),

    Map(Vec<(Value, Value)>),

    Hinted(Style, Box<Value>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Spelled(String, Box<Value>),
}

pub const BINARY_TAG: &str = "tag:yaml.org,2002:binary";

impl Typed {
    pub fn plain(&self) -> String {
        match self {
            Typed::Toml(d) => d.to_string(),
            Typed::Yaml(Yaml::Binary(b)) => {
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b)
            }
            Typed::Yaml(_) => String::new(),

            Typed::Hcl(h) => h.with(|e| e.spec()).unwrap_or_default(),
            Typed::Json(Json::Spelled(text, _)) => text.clone(),
            Typed::TomlLayout(..) => String::new(),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Typed::Toml(d) => crate::scripting::toml::typed::type_name(d),
            Typed::Yaml(Yaml::Tagged { .. }) => "yaml.tagged",
            Typed::Yaml(Yaml::Binary(_)) => "yaml.binary",
            Typed::Yaml(Yaml::Map(_)) => "yaml.map",
            Typed::Yaml(Yaml::Hinted(..)) => "yaml.value",
            Typed::Hcl(h) => h.with(|e| e.type_name()),
            Typed::Json(Json::Spelled(..)) => "json.number",
            Typed::TomlLayout(..) => "toml.value",
        }
    }

    pub fn format(&self) -> &'static str {
        match self {
            Typed::Toml(_) => "toml",
            Typed::Yaml(_) => "yaml",
            Typed::Hcl(_) => "hcl",
            Typed::Json(_) => "json",
            Typed::TomlLayout(..) => "toml",
        }
    }

    pub fn refuse(&self, what: &str, path: &str, to: &str) -> String {
        let at = if path.is_empty() {
            String::new()
        } else {
            format!(" at `{path}`")
        };
        format!("{what}{at}: {}", self.refusal(to))
    }

    pub fn refusal(&self, to: &str) -> String {
        let name = match self {
            Typed::Yaml(Yaml::Map(_)) => "yaml.map with keys that are not strings".to_string(),
            other => other.type_name().to_string(),
        };
        format!("a {name} cannot be written to {to}")
    }
}

impl Value {
    pub fn unhinted(&self) -> &Value {
        let mut v = self;
        while let Value::Typed(
            Typed::Yaml(Yaml::Hinted(_, inner))
            | Typed::Json(Json::Spelled(_, inner))
            | Typed::TomlLayout(_, inner),
        ) = v
        {
            v = inner;
        }
        v
    }

    pub fn mapping(pairs: Vec<(Value, Value)>) -> Value {
        if pairs.iter().all(|(k, _)| matches!(k, Value::Str(_))) {
            Value::Object(
                pairs
                    .into_iter()
                    .map(|(k, v)| match k {
                        Value::Str(k) => (k, v),
                        _ => unreachable!("checked"),
                    })
                    .collect(),
            )
        } else {
            Value::Typed(Typed::Yaml(Yaml::Map(pairs)))
        }
    }

    pub fn plain_text(&self) -> Option<String> {
        match self {
            Value::Typed(t) => Some(t.plain()),
            _ => None,
        }
    }

    pub fn is_int(&self) -> bool {
        matches!(self, Value::Int(_))
    }
    pub fn is_float(&self) -> bool {
        matches!(self, Value::Float(_))
    }
    pub fn is_array(&self) -> bool {
        matches!(self, Value::Array(_))
    }
    pub fn is_object(&self) -> bool {
        matches!(self, Value::Object(_))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn get_index(&self, index: usize) -> Option<&Value> {
        self.as_array()?.get(index)
    }

    pub fn iter(&self) -> Box<dyn Iterator<Item = (Option<&str>, &Value)> + '_> {
        match self {
            Value::Array(a) => Box::new(a.iter().map(|v| (None, v))),
            Value::Object(o) => Box::new(o.iter().map(|(k, v)| (Some(k.as_str()), v))),
            _ => Box::new(std::iter::empty()),
        }
    }

    pub fn to_serde_json(&self) -> Result<serde_json::Value, String> {
        use serde_json::Value as J;
        Ok(match self {
            Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f).map_or(J::Null, J::Number),
            Value::Str(s) => J::String(s.clone()),
            Value::BigInt { value: Some(i), .. } => J::from(*i),
            Value::BigInt { spelling, .. } | Value::BigFloat(spelling) => {
                return Err(format!("the number {spelling} has no serde_json form"));
            }
            Value::Typed(t) => {
                return Err(format!("a {} has no serde_json form", t.type_name()));
            }
            Value::Array(a) => J::Array(
                a.iter()
                    .map(Value::to_serde_json)
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(o) => J::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), v.to_serde_json()?)))
                    .collect::<Result<_, String>>()?,
            ),
        })
    }

    pub fn from_serde_json(j: &serde_json::Value) -> Value {
        use serde_json::Value as J;
        match j {
            J::Null => Value::Null,
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            J::String(s) => Value::Str(s.clone()),
            J::Array(a) => Value::Array(a.iter().map(Value::from_serde_json).collect()),
            J::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), Value::from_serde_json(v)))
                    .collect(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_json_form_is_fallible_for_what_json_cannot_hold() {
        let ok = Value::Array(vec![Value::Int(1), Value::Null, Value::Float(f64::NAN)]);
        assert_eq!(ok.to_serde_json().unwrap().to_string(), "[1,null,null]");
        let typed = Value::Object(vec![(
            "d".into(),
            Value::Typed(Typed::Toml("2024-01-02".parse().unwrap())),
        )]);
        assert_eq!(
            typed.to_serde_json().unwrap_err(),
            "a toml.date has no serde_json form"
        );
        let big = Value::BigInt {
            spelling: "1".repeat(30),
            value: None,
        };
        assert!(big.to_serde_json().is_err());
        let fits = Value::BigInt {
            spelling: "9007199254740993".into(),
            value: Some(9007199254740993),
        };
        assert_eq!(
            fits.to_serde_json().unwrap().to_string(),
            "9007199254740993"
        );
    }

    #[test]
    fn a_typed_value_has_a_plain_text_and_a_name() {
        let t = Typed::Toml("1979-05-27 07:32:00Z".parse().unwrap());
        assert_eq!(t.plain(), "1979-05-27T07:32:00Z");
        assert_eq!(t.type_name(), "toml.datetime");
        assert_eq!(t.format(), "toml");
    }
}
