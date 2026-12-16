use tomlito::{Float, Integer, Table, Value as T};

use crate::scripting::bignum;
use crate::scripting::value::{Typed, Value};

const WHAT: &str = "toml serialize error";

pub fn from_toml(v: &T) -> Value {
    match v {
        T::String(s) => Value::Str(s.clone()),
        T::Integer(i) => bignum::integer(i.value(), i.spelling()),
        T::Float(f) => Value::Float(f.value()),
        T::Bool(b) => Value::Bool(*b),
        T::Datetime(d) => Value::Typed(Typed::Toml(*d)),
        T::Array(items) => Value::Array(items.iter().map(from_toml).collect()),
        T::Table(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.to_string(), from_toml(v)))
                .collect(),
        ),

        #[allow(unreachable_patterns)]
        _ => Value::Null,
    }
}

pub fn to_toml(v: &Value) -> Result<T, String> {
    to_toml_at(v, &mut String::new())
}

fn to_toml_at(v: &Value, path: &mut String) -> Result<T, String> {
    Ok(match v {
        Value::Null => {
            let at = if path.is_empty() {
                String::new()
            } else {
                format!(" at `{path}`")
            };
            return Err(format!("{WHAT}{at}: TOML has no null"));
        }
        Value::Bool(b) => T::Bool(*b),
        Value::Int(i) => T::Integer(Integer::new(*i)),

        Value::BigInt { spelling, value } => {
            match Integer::from_spelling(spelling).or_else(|| value.map(Integer::new)) {
                Some(i) => T::Integer(i),
                None => {
                    return Err(format!(
                        "{WHAT}{}: the integer {spelling} is beyond 64 bits, which TOML cannot hold",
                        bignum::at(path)
                    ));
                }
            }
        }
        Value::BigFloat(spelling) => {
            return Err(format!(
                "{WHAT}{}: the number {spelling} is outside the range of a double",
                bignum::at(path)
            ));
        }
        Value::Float(f) => T::Float(Float::new(*f)),
        Value::Str(s) => T::String(s.clone()),

        Value::Typed(Typed::Toml(d)) => T::Datetime(*d),

        Value::Typed(Typed::TomlLayout(_, inner)) => to_toml_at(inner, path)?,
        Value::Typed(t) => return Err(t.refuse(WHAT, path, "toml")),
        Value::Array(items) => {
            let base = path.len();
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push_str(&format!("[{}]", i + 1));
                out.push(to_toml_at(item, path)?);
                path.truncate(base);
            }
            T::Array(out)
        }
        Value::Object(entries) => {
            let base = path.len();
            let mut table = Table::new();
            for (k, item) in entries {
                if base > 0 {
                    path.push('.');
                }
                path.push_str(k);
                table.insert(k.clone(), to_toml_at(item, path)?);
                path.truncate(base);
            }
            T::Table(table)
        }
    })
}

pub fn kind_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) | Value::Float(_) | Value::BigInt { .. } | Value::BigFloat(_) => "number",
        Value::Str(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "table",
        Value::Typed(Typed::TomlLayout(_, inner)) => kind_name(inner),
        Value::Typed(t) => t.type_name(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(entries: Vec<(&str, Value)>) -> Value {
        Value::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    #[test]
    fn datetimes_are_typed_values_and_parse_to_text() {
        let t = T::parse("a = 1979-05-27T07:32:00Z\nb = 07:32:00\nc = 1979-05-27\nd = 1979-05-27 07:32:00.5+02:00\n").unwrap();
        let v = from_toml(&t);
        for (k, text) in [
            ("a", "1979-05-27T07:32:00Z"),
            ("b", "07:32:00"),
            ("c", "1979-05-27"),
            ("d", "1979-05-27T07:32:00.5+02:00"),
        ] {
            match v.get(k) {
                Some(Value::Typed(t)) => assert_eq!(t.plain(), text, "{k}"),
                other => panic!("{k}: {other:?}"),
            }
        }
    }

    #[test]
    fn big_integers_keep_their_spelling() {
        let t = T::parse("[t]\nn = 0x7fff_ffff_ffff_ffff\n").unwrap();
        assert_eq!(
            from_toml(&t),
            obj(vec![(
                "t",
                obj(vec![(
                    "n",
                    Value::BigInt {
                        spelling: "0x7fff_ffff_ffff_ffff".into(),
                        value: Some(i64::MAX)
                    }
                )])
            )])
        );

        let out = to_toml(&from_toml(&t)).unwrap().to_toml_string().unwrap();
        assert!(out.contains("0x7fff_ffff_ffff_ffff"), "{out}");
    }

    #[test]
    fn scalars_arrays_tables() {
        let t =
            T::parse("i = 0x10\nf = 1.5\nb = true\ns = 'x'\nl = [1, \"a\"]\n[t]\nk = 1\n").unwrap();
        assert_eq!(
            from_toml(&t),
            obj(vec![
                ("i", Value::Int(16)),
                ("f", Value::Float(1.5)),
                ("b", Value::Bool(true)),
                ("s", Value::Str("x".into())),
                (
                    "l",
                    Value::Array(vec![Value::Int(1), Value::Str("a".into())])
                ),
                ("t", obj(vec![("k", Value::Int(1))])),
            ])
        );
    }

    #[test]
    fn null_is_an_error_with_the_path() {
        let v = obj(vec![(
            "a",
            obj(vec![("b", Value::Array(vec![Value::Int(1), Value::Null]))]),
        )]);
        assert_eq!(
            to_toml(&v).unwrap_err(),
            "toml serialize error at `a.b[2]`: TOML has no null"
        );
        assert_eq!(
            to_toml(&Value::Null).unwrap_err(),
            "toml serialize error: TOML has no null"
        );
    }

    #[test]
    fn strings_stay_strings() {
        let v = obj(vec![("d", Value::Str("1979-05-27".into()))]);
        let out = to_toml(&v).unwrap().to_toml_string().unwrap();
        assert_eq!(out, "d = \"1979-05-27\"\n");
    }

    #[test]
    fn nan_and_inf_are_toml_floats() {
        let v = obj(vec![
            ("n", Value::Float(f64::NAN)),
            ("i", Value::Float(f64::NEG_INFINITY)),
        ]);
        let out = to_toml(&v).unwrap().to_toml_string().unwrap();
        assert_eq!(out, "n = nan\ni = -inf\n");
    }

    fn date(y: u16, m: u8, d: u8) -> Value {
        Value::Typed(Typed::Toml(tomlito::Datetime::from(
            tomlito::Date::new(y, m, d).unwrap(),
        )))
    }

    #[test]
    fn typed_dates_are_written_as_literals_at_any_depth() {
        let v = obj(vec![
            ("d", date(2024, 1, 2)),
            (
                "l",
                Value::Array(vec![
                    date(2024, 1, 2),
                    Value::Int(1),
                    Value::Str("x".into()),
                ]),
            ),
            (
                "t",
                obj(vec![("n", obj(vec![("when", date(1979, 5, 27))]))]),
            ),
        ]);
        let out = to_toml(&v).unwrap().to_toml_string().unwrap();
        assert_eq!(
            out,
            "d = 2024-01-02\nl = [2024-01-02, 1, \"x\"]\n\n[t.n]\nwhen = 1979-05-27\n"
        );

        let back = T::parse(&out).unwrap();
        assert_eq!(from_toml(&back).get("d"), Some(&date(2024, 1, 2)));
    }

    #[test]
    fn kind_name_of_a_typed_value() {
        assert_eq!(kind_name(&date(2024, 1, 2)), "toml.date");
    }
}
