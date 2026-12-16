use super::Value;

impl serde::Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};
        match self {
            Value::Null => ser.serialize_unit(),
            Value::Bool(b) => ser.serialize_bool(*b),
            Value::Integer(n) => ser.serialize_i64(*n),
            Value::Float(f) => ser.serialize_f64(*f),
            Value::String(s) => ser.serialize_str(s),
            Value::Array(items) => {
                let mut seq = ser.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Value::Object(pairs) => {
                let mut seen = std::collections::HashSet::with_capacity(pairs.len());
                let mut map = ser.serialize_map(Some(pairs.len()))?;
                for (k, v) in pairs {
                    let Value::String(key) = k else {
                        return Err(serde::ser::Error::custom(format!(
                            "mapping key {} is not a string (Value::to_plain converts keys)",
                            crate::value::key::describe(k)
                        )));
                    };
                    if !seen.insert(key.as_str()) {
                        return Err(serde::ser::Error::custom(format!(
                            "mapping key {key:?} occurs twice (Value::to_plain picks one)"
                        )));
                    }
                    map.serialize_entry(key, v)?;
                }
                map.end()
            }
            Value::Tagged(tag, _) => Err(serde::ser::Error::custom(format!(
                "tag {tag} cannot be serialized (Value::to_plain strips tags)"
            ))),
            Value::Anchored(name, _) => Err(serde::ser::Error::custom(format!(
                "anchor &{name} cannot be serialized (Value::to_plain strips anchors)"
            ))),
            Value::Alias(name) => Err(serde::ser::Error::custom(format!(
                "alias *{name} cannot be serialized (decode with expand_aliases to get its value)"
            ))),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Value {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(YamlVisitor)
    }
}

struct YamlVisitor;

impl<'de> serde::de::Visitor<'de> for YamlVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any YAML value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Integer(v))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Value, E> {
        i64::try_from(v)
            .map(Value::Integer)
            .map_err(|_| E::custom("integer out of range for i64"))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Float(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: serde::Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        de.deserialize_any(YamlVisitor)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut pairs = Vec::new();
        while let Some((k, v)) = map.next_entry::<String, Value>()? {
            pairs.push((Value::String(k), v));
        }
        Ok(Value::Object(pairs))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeError {
    pub message: String,

    pub path: Vec<crate::SegBuf>,
}

impl std::fmt::Display for DeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{} at {}", self.message, crate::describe_buf(&self.path))
        }
    }
}

impl std::error::Error for DeError {}

impl serde::de::Error for DeError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        DeError {
            message: msg.to_string(),
            path: Vec::new(),
        }
    }
}

impl DeError {
    fn at(mut self, seg: crate::SegBuf) -> Self {
        self.path.insert(0, seg);
        self
    }
}

pub fn from_value<'de, T: serde::Deserialize<'de>>(value: &'de Value) -> Result<T, DeError> {
    T::deserialize(ValueDeserializer(value))
}

#[derive(Debug, Clone, Copy)]
pub struct ValueDeserializer<'de>(pub &'de Value);

impl<'de> serde::de::IntoDeserializer<'de, DeError> for &'de Value {
    type Deserializer = ValueDeserializer<'de>;
    fn into_deserializer(self) -> Self::Deserializer {
        ValueDeserializer(self)
    }
}

fn unsupported(value: &Value) -> Option<DeError> {
    use serde::de::Error;
    match value {
        Value::Tagged(tag, _) => Some(DeError::custom(format!(
            "tag {tag} has no typed form (Value::to_plain strips tags)"
        ))),
        Value::Anchored(name, _) => Some(DeError::custom(format!(
            "anchor &{name} has no typed form (Value::to_plain strips anchors)"
        ))),
        Value::Alias(name) => Some(DeError::custom(format!(
            "alias *{name} was not expanded (decode with expand_aliases for its value)"
        ))),
        _ => None,
    }
}

impl<'de> serde::Deserializer<'de> for ValueDeserializer<'de> {
    type Error = DeError;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        if let Some(e) = unsupported(self.0) {
            return Err(e);
        }
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(b) => visitor.visit_bool(*b),
            Value::Integer(n) => visitor.visit_i64(*n),
            Value::Float(f) => visitor.visit_f64(*f),
            Value::String(s) => visitor.visit_borrowed_str(s),
            Value::Array(items) => visitor.visit_seq(Seq { items, at: 0 }),
            Value::Object(pairs) => visitor.visit_map(Map::new(pairs)?),
            Value::Tagged(..) | Value::Anchored(..) | Value::Alias(_) => unreachable!(),
        }
    }

    fn deserialize_option<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        use serde::de::Error;
        match self.0 {
            Value::String(s) => visitor.visit_enum(Enum {
                variant: s,
                content: None,
            }),
            Value::Tagged(tag, inner) => match tag.strip_prefix('!') {
                Some(name) if !name.is_empty() && !name.contains('!') => visitor.visit_enum(Enum {
                    variant: name,
                    content: Some(inner),
                }),
                _ => Err(DeError::custom(format!(
                    "tag {tag} names no enum variant (a local tag `!Variant` does)"
                ))),
            },
            Value::Object(pairs) => match pairs.as_slice() {
                [(Value::String(k), v)] => visitor.visit_enum(Enum {
                    variant: k,
                    content: Some(v),
                }),
                _ => Err(DeError::custom(
                    "an enum is a string, a mapping with one string key, or a value with a \
                     local tag `!Variant`",
                )),
            },
            other => match unsupported(other) {
                Some(e) => Err(e),
                None => Err(DeError::custom(format!(
                    "{} is not an enum (a string, a mapping with one string key, or a value \
                     with a local tag `!Variant`)",
                    crate::value::key::describe(other)
                ))),
            },
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

struct Seq<'de> {
    items: &'de [Value],
    at: usize,
}

impl<'de> serde::de::SeqAccess<'de> for Seq<'de> {
    type Error = DeError;
    fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DeError> {
        let Some(item) = self.items.get(self.at) else {
            return Ok(None);
        };
        let at = self.at;
        self.at += 1;
        seed.deserialize(ValueDeserializer(item))
            .map(Some)
            .map_err(|e| e.at(crate::SegBuf::Index(at)))
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len() - self.at)
    }
}

struct Map<'de> {
    pairs: &'de [(Value, Value)],
    at: usize,
}

impl<'de> Map<'de> {
    fn new(pairs: &'de [(Value, Value)]) -> Result<Self, DeError> {
        use serde::de::Error;
        let mut seen = std::collections::HashMap::with_capacity(pairs.len());
        for (i, (k, _)) in pairs.iter().enumerate() {
            let Value::String(key) = k else {
                return Err(DeError::custom(format!(
                    "mapping key {} (entry {i}) is not a string (Value::to_plain converts keys)",
                    crate::value::key::describe(k)
                )));
            };
            if let Some(first) = seen.insert(key.as_str(), i) {
                return Err(DeError::custom(format!(
                    "mapping key {key:?} occurs more than once (entries {first} and {i}; \
                     Value::to_plain picks one)"
                )));
            }
        }
        Ok(Map { pairs, at: 0 })
    }
}

impl<'de> serde::de::MapAccess<'de> for Map<'de> {
    type Error = DeError;
    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, DeError> {
        match self.pairs.get(self.at) {
            Some((k, _)) => seed.deserialize(ValueDeserializer(k)).map(Some),
            None => Ok(None),
        }
    }
    fn next_value_seed<V: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, DeError> {
        let (k, v) = &self.pairs[self.at];
        self.at += 1;
        let key = match k {
            Value::String(s) => crate::SegBuf::Key(crate::KeyBuf::String(s.clone())),
            _ => crate::SegBuf::Index(self.at - 1),
        };
        seed.deserialize(ValueDeserializer(v))
            .map_err(|e| e.at(key))
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.pairs.len() - self.at)
    }
}

struct Enum<'de> {
    variant: &'de str,
    content: Option<&'de Value>,
}

impl<'de> serde::de::EnumAccess<'de> for Enum<'de> {
    type Error = DeError;
    type Variant = Variant<'de>;
    fn variant_seed<T: serde::de::DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<(T::Value, Variant<'de>), DeError> {
        let name = serde::de::value::BorrowedStrDeserializer::<'de, DeError>::new(self.variant);
        let v = seed.deserialize(name)?;
        Ok((
            v,
            Variant {
                variant: self.variant,
                content: self.content,
            },
        ))
    }
}

struct Variant<'de> {
    variant: &'de str,
    content: Option<&'de Value>,
}

impl<'de> Variant<'de> {
    fn content(&self) -> Result<&'de Value, DeError> {
        use serde::de::Error;
        self.content
            .ok_or_else(|| DeError::custom(format!("variant {:?} needs a value", self.variant)))
    }
    fn seg(&self) -> crate::SegBuf {
        crate::SegBuf::Key(crate::KeyBuf::String(self.variant.to_string()))
    }
}

impl<'de> serde::de::VariantAccess<'de> for Variant<'de> {
    type Error = DeError;
    fn unit_variant(self) -> Result<(), DeError> {
        use serde::de::Error;
        match self.content {
            None | Some(Value::Null) => Ok(()),
            Some(_) => Err(DeError::custom(format!(
                "variant {:?} takes no value",
                self.variant
            ))),
        }
    }
    fn newtype_variant_seed<T: serde::de::DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, DeError> {
        let content = self.content()?;
        seed.deserialize(ValueDeserializer(content))
            .map_err(|e| e.at(self.seg()))
    }
    fn tuple_variant<V: serde::de::Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let content = self.content()?;
        serde::Deserializer::deserialize_seq(ValueDeserializer(content), visitor)
            .map_err(|e| e.at(self.seg()))
    }
    fn struct_variant<V: serde::de::Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let content = self.content()?;
        serde::Deserializer::deserialize_map(ValueDeserializer(content), visitor)
            .map_err(|e| e.at(self.seg()))
    }
}
