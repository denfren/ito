#[test]
fn corpus_round_trips() {
    for c in crate::tests::common::cases() {
        let Ok(src) = std::str::from_utf8(&c.toml) else {
            continue;
        };
        let (tree, errors) = crate::parse_recover(src);
        assert_eq!(
            tree.emit(),
            src,
            "{}: parse_recover must tile the source",
            c.id
        );
        if c.valid {
            assert!(
                errors.is_empty(),
                "{}: valid input has errors: {errors:?}",
                c.id
            );
            let strict = crate::parse(src).unwrap_or_else(|e| panic!("{}: {e}", c.id));
            assert_eq!(strict.emit(), src, "{}", c.id);
        } else if !errors.is_empty() {
            assert!(crate::parse(src).is_err(), "{}", c.id);
        }
    }
}

#[test]
fn invalid_structure_report() {
    let mut passed = Vec::new();
    for c in crate::tests::common::cases()
        .into_iter()
        .filter(|c| !c.valid)
    {
        if let Ok(src) = std::str::from_utf8(&c.toml)
            && crate::parse(src).is_ok()
        {
            passed.push(c.id);
        }
    }
    eprintln!(
        "accepted by the structure layer ({}): {passed:#?}",
        passed.len()
    );
}
