use jsonito::Value as J;

use crate::scripting::bignum;
use crate::scripting::value::{Json, Typed, Value};

pub fn from_json(v: &J) -> Value {
    convert(v, false)
}

pub fn from_json_spelled(v: &J) -> Value {
    convert(v, true)
}

fn convert(v: &J, keep: bool) -> Value {
    match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) => number(n, keep),
        J::String(s) => Value::Str(s.clone()),
        J::Array(items) => Value::Array(items.iter().map(|v| convert(v, keep)).collect()),
        J::Object(members) => Value::Object(
            members
                .iter()
                .map(|(k, v)| (k.clone(), convert(v, keep)))
                .collect(),
        ),
    }
}

pub fn number(n: &jsonito::Number, keep: bool) -> Value {
    let plain = match n.as_i64() {
        Some(i) => bignum::integer(i, n.spelling()),
        None if is_integer_spelling(n.spelling()) => bignum::big_integer(n.spelling()),
        None => match n.as_f64() {
            Some(f) => Value::Float(f),
            None => Value::BigFloat(n.spelling().to_string()),
        },
    };
    let own = match &plain {
        Value::Int(i) => vec![i.to_string()],
        Value::Float(f) => jsonito::Number::from_f64(*f)
            .map(|n| n.spelling().to_string())
            .into_iter()
            .chain([f.to_string()])
            .collect(),

        _ => return plain,
    };
    if keep && own.iter().any(|s| s != n.spelling()) {
        Value::Typed(Typed::Json(Json::Spelled(
            n.spelling().to_string(),
            Box::new(plain),
        )))
    } else {
        plain
    }
}

fn is_integer_spelling(s: &str) -> bool {
    s.trim_start_matches('-')
        .bytes()
        .all(|b| b.is_ascii_digit())
}

pub fn to_json(v: &Value) -> Result<J, String> {
    walk_to(v, &mut String::new())
}

fn walk_to(v: &Value, path: &mut String) -> Result<J, String> {
    Ok(match v {
        Value::Typed(Typed::Json(Json::Spelled(text, inner))) => {
            match jsonito::Number::from_spelling(text) {
                Some(n) => J::Number(n),
                None => walk_to(inner, path)?,
            }
        }
        Value::Null => J::Null,
        Value::Bool(b) => J::Bool(*b),
        Value::Int(i) => J::from(*i),
        Value::Float(f) => J::from_f64(*f).ok_or_else(|| {
            let what = if f.is_nan() { "NaN" } else { "infinity" };
            format!("{what} has no JSON form{}", bignum::at(path))
        })?,
        Value::Str(s) => J::String(s.clone()),

        Value::BigInt { spelling, value } => match jsonito::Number::from_spelling(spelling) {
            Some(n) => J::Number(n),
            None => match value {
                Some(i) => J::from(*i),
                None => {
                    return Err(format!(
                        "integer {spelling} has no JSON form{}",
                        bignum::at(path)
                    ));
                }
            },
        },
        Value::BigFloat(spelling) => match jsonito::Number::from_spelling(spelling) {
            Some(n) => J::Number(n),
            None => {
                return Err(format!(
                    "number {spelling} has no JSON form{}",
                    bignum::at(path)
                ));
            }
        },

        Value::Typed(t) => {
            return Err(format!(
                "a {} cannot be written to json{}",
                t.type_name(),
                bignum::at(path)
            ));
        }
        Value::Array(items) => {
            let base = path.len();
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(walk_to(item, path)?);
                path.truncate(base);
            }
            J::Array(out)
        }
        Value::Object(entries) => {
            let base = path.len();
            let mut out = Vec::with_capacity(entries.len());
            for (k, item) in entries {
                if base > 0 {
                    path.push('.');
                }
                path.push_str(k);
                out.push((k.clone(), walk_to(item, path)?));
                path.truncate(base);
            }
            J::Object(out)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(v: &J) -> Result<Value, String> {
        Ok(from_json(v))
    }

    fn parse(s: &str) -> J {
        J::parse(s).unwrap()
    }

    #[test]
    fn plain_data_round_trips() {
        let v = plain(&parse(r#"{"a":[1,2.5,"x",true,null],"b":{}}"#)).unwrap();
        assert_eq!(
            v,
            Value::Object(vec![
                (
                    "a".into(),
                    Value::Array(vec![
                        Value::Int(1),
                        Value::Float(2.5),
                        Value::Str("x".into()),
                        Value::Bool(true),
                        Value::Null
                    ])
                ),
                ("b".into(), Value::Object(vec![])),
            ])
        );
        assert_eq!(
            to_json(&v).unwrap().to_compact(),
            r#"{"a":[1,2.5,"x",true,null],"b":{}}"#
        );
    }

    #[test]
    fn number_spellings_become_ints_or_floats() {
        assert_eq!(plain(&parse("1")).unwrap(), Value::Int(1));
        assert_eq!(plain(&parse("1.0")).unwrap(), Value::Float(1.0));
        assert_eq!(plain(&parse("1e2")).unwrap(), Value::Float(100.0));
        assert_eq!(plain(&parse("-0")).unwrap(), Value::Int(0));
    }

    #[test]
    fn big_numbers_keep_their_spelling() {
        for n in ["123456789012345678901234567890", "9007199254740993"] {
            match from_json(&parse(&format!("{{\"a\":[{n}]}}")))
                .get("a")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .clone()
            {
                Value::BigInt { spelling, .. } => assert_eq!(spelling, n),
                other => panic!("{other:?}"),
            }
        }

        assert_eq!(
            plain(&parse("9007199254740993.0")).unwrap(),
            Value::Float(9007199254740992.0)
        );
        assert_eq!(
            plain(&parse("9007199254740992")).unwrap(),
            Value::Int(9007199254740992)
        );
        assert_eq!(from_json(&parse("1e999")), Value::BigFloat("1e999".into()));
    }

    #[test]
    fn big_numbers_write_back_by_spelling() {
        for n in ["123456789012345678901234567890", "1e999"] {
            let v = from_json(&parse(n));
            assert_eq!(to_json(&v).unwrap().to_compact(), n);
        }
    }

    #[test]
    fn nan_and_inf_have_no_json_form() {
        let v = Value::Object(vec![(
            "a".into(),
            Value::Array(vec![Value::Float(f64::NAN)]),
        )]);
        assert_eq!(to_json(&v).unwrap_err(), "NaN has no JSON form at `a[1]`");
        assert_eq!(
            to_json(&Value::Float(f64::INFINITY)).unwrap_err(),
            "infinity has no JSON form"
        );
    }

    #[test]
    fn duplicate_keys_are_passed_on() {
        let v = plain(&parse(r#"{"a":1,"a":2}"#)).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 2);
    }

    #[test]
    fn floats_write_with_their_shortest_spelling() {
        assert_eq!(to_json(&Value::Float(0.1)).unwrap().to_compact(), "0.1");
        assert_eq!(to_json(&Value::Int(-7)).unwrap().to_compact(), "-7");
    }

    #[test]
    fn a_number_keeps_its_spelling_when_read_for_writing_back() {
        for text in ["1.0", "1.10", "1e2", "1E+2", "-0", "0.50"] {
            let v = from_json_spelled(&parse(text));
            assert!(matches!(&v, Value::Typed(Typed::Json(Json::Spelled(s, _))) if s == text));
            assert_eq!(to_json(&v).unwrap().to_compact(), text);

            assert!(!matches!(from_json(&parse(text)), Value::Typed(_)));
        }

        for text in ["1", "-7", "2.5", "123456789012345678901234567890", "1e999"] {
            assert!(!matches!(from_json_spelled(&parse(text)), Value::Typed(_)));
            assert_eq!(
                to_json(&from_json_spelled(&parse(text)))
                    .unwrap()
                    .to_compact(),
                text
            );
        }

        assert_eq!(
            from_json_spelled(&parse("1.10")).unhinted(),
            &Value::Float(1.1)
        );
    }
}
