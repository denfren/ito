use crate::ast::CORE_PREFIX;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Plain {
    Null,

    Bool(bool),

    Int(i64),

    Float(f64),

    String(String),
}

pub(crate) fn infer_plain(s: &str) -> Plain {
    if s.is_empty() {
        return Plain::Null;
    }
    if is_null(s) {
        return Plain::Null;
    }
    if let Some(b) = parse_bool(s) {
        return Plain::Bool(b);
    }
    if let Some(n) = parse_int(s) {
        return Plain::Int(n);
    }
    if let Some(f) = parse_float(s) {
        return Plain::Float(f);
    }
    Plain::String(s.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Core {
    Str,
    Int,
    Float,
    Bool,
    Null,
    Map,
    Seq,
}

impl Core {
    pub(crate) fn of(name: &str) -> Option<Self> {
        Some(match name.strip_prefix(CORE_PREFIX)? {
            "str" => Core::Str,
            "int" => Core::Int,
            "float" => Core::Float,
            "bool" => Core::Bool,
            "null" => Core::Null,
            "map" => Core::Map,
            "seq" => Core::Seq,
            _ => return None,
        })
    }
}

pub(crate) fn typed(core: Core, text: &str) -> Option<Plain> {
    let inferred = infer_plain(text);
    match core {
        Core::Null => (inferred == Plain::Null).then_some(Plain::Null),
        Core::Bool => matches!(inferred, Plain::Bool(_)).then_some(inferred),
        Core::Int => matches!(inferred, Plain::Int(_)).then_some(inferred),
        Core::Float => match inferred {
            Plain::Float(_) => Some(inferred),
            _ => decimal_integer_as_float(text).map(Plain::Float),
        },
        Core::Str | Core::Map | Core::Seq => None,
    }
}

fn decimal_integer_as_float(text: &str) -> Option<f64> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(crate) fn out_of_range_number(s: &str) -> Option<&'static str> {
    match infer_plain(s) {
        Plain::String(_) if is_int_syntax(s) => Some("integer"),
        Plain::Float(f) if f.is_infinite() && !s.contains(['i', 'I']) => Some("float"),
        _ => None,
    }
}

fn is_int_syntax(s: &str) -> bool {
    if let Some(rest) = s.strip_prefix("0x") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(rest) = s.strip_prefix("0o") {
        return !rest.is_empty() && rest.bytes().all(|b| (b'0'..=b'7').contains(&b));
    }
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !(digits.len() > 1 && digits.as_bytes()[0] == b'0')
}

fn is_null(s: &str) -> bool {
    matches!(s, "~" | "null" | "Null" | "NULL")
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

fn parse_int(s: &str) -> Option<i64> {
    if let Some(rest) = s.strip_prefix("0x") {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return i64::from_str_radix(rest, 16).ok();
        }
        return None;
    }

    if let Some(rest) = s.strip_prefix("0o") {
        if !rest.is_empty() && rest.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return i64::from_str_radix(rest, 8).ok();
        }
        return None;
    }

    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    if digits.len() > 1 && digits.as_bytes()[0] == b'0' {
        return None;
    }

    s.parse().ok()
}

fn parse_float(s: &str) -> Option<f64> {
    match s {
        ".nan" | ".NaN" | ".NAN" => return Some(f64::NAN),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => return Some(f64::NEG_INFINITY),
        _ => {}
    }

    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let had_int = i > int_start;
    let mut had_dot = false;
    if i < bytes.len() && bytes[i] == b'.' {
        had_dot = true;
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let had_frac = i > frac_start;
        if !had_int && !had_frac {
            return None;
        }
    } else if !had_int {
        return None;
    }
    let mut had_exp = false;
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        had_exp = true;
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    if i != bytes.len() {
        return None;
    }
    if !had_dot && !had_exp {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use crate::Value;
    use crate::ast::{AstNode, Node, Scalar, Stream};

    fn first_scalar(src: &'static str) -> Scalar {
        let tree = crate::parse(src).expect("parse");
        let stream = Stream::cast(tree.root().clone()).expect("stream");
        let doc = stream.documents().next().expect("doc");
        let root = doc.root_node().expect("root");
        fn find(node: Node) -> Option<Scalar> {
            match node {
                Node::Scalar(s) => Some(s),
                Node::BlockMapping(m) => m.entries().next().and_then(|e| e.value()).and_then(find),
                Node::BlockSequence(s) => s.entries().next().and_then(|e| e.value()).and_then(find),
                _ => None,
            }
        }
        find(root).expect("scalar")
    }

    fn v(src: &'static str) -> Value {
        Value::from_node(&Node::Scalar(first_scalar(src))).expect("value")
    }

    #[test]
    fn null_tilde() {
        assert_eq!(v("~\n"), Value::Null);
    }
    #[test]
    fn null_lower() {
        assert_eq!(v("null\n"), Value::Null);
    }
    #[test]
    fn null_cap() {
        assert_eq!(v("Null\n"), Value::Null);
    }
    #[test]
    fn null_upper() {
        assert_eq!(v("NULL\n"), Value::Null);
    }

    #[test]
    fn bool_true_lower() {
        assert_eq!(v("true\n"), Value::Bool(true));
    }
    #[test]
    fn bool_true_cap() {
        assert_eq!(v("True\n"), Value::Bool(true));
    }
    #[test]
    fn bool_true_upper() {
        assert_eq!(v("TRUE\n"), Value::Bool(true));
    }
    #[test]
    fn bool_false_lower() {
        assert_eq!(v("false\n"), Value::Bool(false));
    }
    #[test]
    fn bool_false_cap() {
        assert_eq!(v("False\n"), Value::Bool(false));
    }
    #[test]
    fn bool_false_upper() {
        assert_eq!(v("FALSE\n"), Value::Bool(false));
    }

    #[test]
    fn int_zero() {
        assert_eq!(v("0\n"), Value::Integer(0));
    }
    #[test]
    fn int_positive() {
        assert_eq!(v("42\n"), Value::Integer(42));
    }
    #[test]
    fn int_negative() {
        assert_eq!(v("-7\n"), Value::Integer(-7));
    }
    #[test]
    fn int_hex() {
        assert_eq!(v("0x1A\n"), Value::Integer(26));
    }
    #[test]
    fn int_octal() {
        assert_eq!(v("0o17\n"), Value::Integer(15));
    }

    #[test]
    fn leading_zero_decimal_is_a_string_per_documented_deviation() {
        // YAML 1.2.2 Core's `[-+]?[0-9]+` would read `0755` as the integer 755.
        // yamlito deliberately treats a leading-zero decimal as a string; this
        // test names and pins that deviation.
        assert_eq!(v("0755\n"), Value::String("0755".into()));
        assert_eq!(v("0123\n"), Value::String("0123".into()));
        assert_eq!(v("-0755\n"), Value::String("-0755".into()));
        assert_eq!(
            super::infer_plain("0755"),
            super::Plain::String("0755".into())
        );
        assert_eq!(v("0o755\n"), Value::Integer(493));
        assert_eq!(v("0x1F\n"), Value::Integer(31));
    }

    #[test]
    fn int_overflow_is_plain_text_and_out_of_range() {
        let text = "99999999999999999999";
        assert_eq!(super::infer_plain(text), super::Plain::String(text.into()));
        assert_eq!(super::out_of_range_number(text), Some("integer"));
        let scalar = first_scalar("99999999999999999999\n");
        let err = Value::from_node(&Node::Scalar(scalar)).unwrap_err();
        assert_eq!(err.kind, crate::ValueErrorKind::NumberOutOfRange);
    }

    #[test]
    fn float_decimal() {
        assert_eq!(v("1.5\n"), Value::Float(1.5));
    }
    #[test]
    fn float_negative() {
        assert_eq!(v("-0.5\n"), Value::Float(-0.5));
    }
    #[test]
    fn float_exponent() {
        assert_eq!(v("1e3\n"), Value::Float(1000.0));
    }
    #[test]
    fn float_leading_dot() {
        assert_eq!(v(".5\n"), Value::Float(0.5));
    }
    #[test]
    fn float_trailing_dot() {
        assert_eq!(v("5.\n"), Value::Float(5.0));
    }

    #[test]
    fn float_nan() {
        match v(".nan\n") {
            Value::Float(f) => assert!(f.is_nan()),
            other => panic!("expected NaN, got {other:?}"),
        }
    }

    #[test]
    fn float_inf() {
        assert_eq!(v(".inf\n"), Value::Float(f64::INFINITY));
    }

    #[test]
    fn float_neg_inf() {
        assert_eq!(v("-.inf\n"), Value::Float(f64::NEG_INFINITY));
    }

    #[test]
    fn string_bareword() {
        assert_eq!(v("hello\n"), Value::String("hello".into()));
    }
    #[test]
    fn string_dash_word() {
        assert_eq!(v("-foo\n"), Value::String("-foo".into()));
    }
    #[test]
    fn string_mixed() {
        assert_eq!(v("3abc\n"), Value::String("3abc".into()));
    }

    #[test]
    fn single_quoted_is_string() {
        assert_eq!(v("'42'\n"), Value::String("42".into()));
    }

    #[test]
    fn double_quoted_is_string() {
        assert_eq!(v("\"true\"\n"), Value::String("true".into()));
    }

    #[test]
    fn literal_block_is_string() {
        assert_eq!(v("|\n  123\n"), Value::String("123\n".into()));
    }

    #[test]
    fn a_tag_counts() {
        assert_eq!(v("!!str 42\n"), Value::String("42".into()));
        assert_eq!(v("k: !!float 1\n"), Value::Float(1.0));
        assert_eq!(v("k: !!int '7'\n"), Value::Integer(7));
        assert_eq!(super::infer_plain("42"), super::Plain::Int(42));
    }

    #[test]
    fn plain_yes_no_not_bool() {
        assert_eq!(v("yes\n"), Value::String("yes".into()));
        assert_eq!(v("No\n"), Value::String("No".into()));
        assert_eq!(v("ON\n"), Value::String("ON".into()));
        assert_eq!(v("off\n"), Value::String("off".into()));
    }

    #[test]
    fn plain_empty_is_null() {
        let tree = crate::parse("key:\n").unwrap();
        let stream = Stream::cast(tree.root().clone()).unwrap();
        let doc = stream.documents().next().unwrap();
        let map = match doc.root_node().unwrap() {
            Node::BlockMapping(m) => m,
            _ => panic!(),
        };
        let entry = map.entries().next().unwrap();

        let value = entry.value().expect("value node");
        match value {
            Node::Scalar(s) => {
                assert!(s.is_null());
                assert_eq!(Value::from_node(&Node::Scalar(s)).unwrap(), Value::Null);
            }
            other => panic!("expected null scalar, got {other:?}"),
        }
    }
}
