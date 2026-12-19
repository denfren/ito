#[test]
fn conformance() {
    super::common::run_corpus("conformance", super::common::tomlito_decode);
}

fn parse_kind(kind: tomlito::ParseErrorKind) -> String {
    use tomlito::ParseErrorKind;
    match kind {
        ParseErrorKind::Syntax => "syntax".into(),
        ParseErrorKind::DepthLimit { max_depth } => format!("depth-limit({max_depth})"),
        ParseErrorKind::TooManyErrors => "too-many-errors".into(),
        ParseErrorKind::TooLarge => "too-large".into(),
        _ => "unknown".into(),
    }
}

fn value_kind(kind: tomlito::ValueErrorKind) -> String {
    use tomlito::ValueErrorKind;
    match kind {
        ValueErrorKind::Recovered => "recovered".into(),
        ValueErrorKind::InvalidScalar => "invalid-scalar".into(),
        ValueErrorKind::DuplicateKey => "duplicate-key".into(),
        ValueErrorKind::Redefined => "redefined".into(),
        ValueErrorKind::NotATable => "not-a-table".into(),
        ValueErrorKind::TooLarge => "too-large".into(),
        _ => "unknown".into(),
    }
}

fn error_golden(case: &super::common::Case) -> String {
    let Ok(src) = std::str::from_utf8(&case.toml) else {
        return format!("{} - utf-8", case.id);
    };
    match tomlito::parse(src) {
        Err(e) => {
            let (line, col) = e.line_col(src);
            format!("{} {line}:{col} {}", case.id, parse_kind(e.kind))
        }
        Ok(tree) => match tomlito::Value::from_tree(&tree) {
            Err(e) => {
                let (line, col) = e.line_col(src);
                format!("{} {line}:{col} {}", case.id, value_kind(e.kind))
            }
            Ok(_) => panic!("invalid case {} was accepted", case.id),
        },
    }
}

#[test]
fn invalid_cases_have_expected_error_goldens() {
    let mut actual = std::collections::BTreeSet::new();
    let mut checked = 0;
    for case in super::common::cases() {
        if case.valid {
            continue;
        }
        checked += 1;
        actual.insert(error_golden(&case));
    }
    assert_eq!(checked, 467);
    ito_testkit::check_list_checked(
        "TOMLITO_BLESS",
        &ito_testkit::tests_dir!().join("invalid-errors.txt"),
        "# Golden error locations for every invalid case in files-toml-1.1.0.\n\
         # Format: <case id> <line>:<col> <kind> (or \"- utf-8\" for invalid byte sequences).\n\
         # Regenerate: TOMLITO_BLESS=1 cargo test --test conformance\n",
        &actual,
        checked,
        467,
    );
}

#[test]
fn normalize_does_not_treat_a_non_string_type_as_a_tagged_scalar() {
    use serde_json::json;
    let table = json!({"type": 1, "value": "1.0"});
    assert_eq!(super::common::normalize(&table), table);
    let tagged = json!({"type": "float", "value": "1.0"});
    assert_eq!(
        super::common::normalize(&tagged),
        json!({"type": "float", "value": "1.0"})
    );
    let datetime = json!({"type": "date-local", "value": "1979-05-27"});
    assert_eq!(super::common::normalize(&datetime), datetime);
}
