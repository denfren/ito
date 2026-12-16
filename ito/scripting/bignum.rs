use crate::scripting::opts::{Kind, Opts, Spec};
use crate::scripting::value::{EXACT_INT, Value};

pub(crate) const SPEC: Spec = ("big_numbers", Kind::Enum(&["error", "string"]));

pub(crate) const HINT: &str = "(the option `big_numbers = \"string\"` keeps it as a string)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Big {
    #[default]
    Error,
    Str,

    Raw,
}

impl Big {
    pub(crate) fn of(o: &Opts) -> Big {
        match o.str("big_numbers") {
            Some("string") => Big::Str,
            _ => Big::Error,
        }
    }
}

pub(crate) fn at(path: &str) -> String {
    if path.is_empty() {
        String::new()
    } else {
        format!(" at `{path}`")
    }
}

pub(crate) fn integer(i: i64, spelling: &str) -> Value {
    if i.unsigned_abs() <= EXACT_INT as u64 {
        Value::Int(i)
    } else {
        Value::BigInt {
            spelling: spelling.to_string(),
            value: Some(i),
        }
    }
}

pub(crate) fn big_integer(spelling: &str) -> Value {
    Value::BigInt {
        spelling: spelling.to_string(),
        value: None,
    }
}

pub(crate) fn plain_text(
    spelling: &str,
    float: bool,
    path: &str,
    big: Big,
) -> Result<String, String> {
    match big {
        Big::Str => Ok(spelling.to_string()),
        Big::Error if float => Err(format!(
            "number {spelling} is outside the range of a double{} {HINT}",
            at(path)
        )),
        Big::Error => Err(format!(
            "integer {spelling}{} is beyond 2^53, which a Luau number cannot hold exactly {HINT}",
            at(path)
        )),
        Big::Raw => Err(format!(
            "number {spelling}{} has no Luau number that holds it exactly; read its text with `c:get_raw(path)`",
            at(path)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_beyond_2_53_are_big_with_their_spelling() {
        assert_eq!(integer(5, "5"), Value::Int(5));
        assert_eq!(
            integer(1 << 60, "0x1000000000000000"),
            Value::BigInt {
                spelling: "0x1000000000000000".into(),
                value: Some(1 << 60)
            }
        );
        assert_eq!(
            big_integer(&format!("1{}", "0".repeat(30))),
            Value::BigInt {
                spelling: format!("1{}", "0".repeat(30)),
                value: None
            }
        );
    }

    #[test]
    fn the_option_decides_text_or_error() {
        let e = plain_text("0x10", false, "a.b", Big::Error).unwrap_err();
        assert!(e.contains("at `a.b`") && e.contains("big_numbers"), "{e}");
        assert_eq!(plain_text("0x10", false, "", Big::Str).unwrap(), "0x10");
        assert!(
            plain_text("1e999", true, "", Big::Error)
                .unwrap_err()
                .contains("outside the range of a double")
        );
        assert!(
            plain_text("9", false, "x", Big::Raw)
                .unwrap_err()
                .contains("c:get_raw")
        );
    }
}
