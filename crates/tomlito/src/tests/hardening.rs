use crate::{ParseErrorKind, ParseOptions, Value, parse, parse_recover, parse_with};

#[test]
fn deep_nesting_hits_the_limit_instead_of_the_stack() {
    for open in ["[", "{a="] {
        let src = format!("x = {}", open.repeat(200_000));
        let e = parse(&src).err().unwrap();
        assert!(
            matches!(e.kind, ParseErrorKind::DepthLimit { .. }),
            "{open}"
        );
        let (tree, errs) = parse_recover(&src);
        assert_eq!(tree.emit(), src);
        assert!(!errs.is_empty());
    }
}

#[test]
fn long_dotted_keys_and_headers_hit_the_limit_instead_of_the_stack() {
    let long = vec!["a"; 200_000].join(".");
    for src in [
        format!("{long} = 1\n"),
        format!("[{long}]\n"),
        format!("[[{long}]]\n"),
        format!("x = {{{long} = 1}}\n"),
        format!("[t]\n{long} = 1\n"),
    ] {
        let e = parse(&src).err().unwrap();
        assert!(matches!(e.kind, ParseErrorKind::DepthLimit { .. }), "{e}");
        assert!(Value::parse(&src).is_err());
        let (tree, errs) = parse_recover(&src);
        assert_eq!(tree.emit(), src);
        assert!(!errs.is_empty());
    }
}

#[test]
fn key_depth_counts_with_bracket_depth_and_the_header() {
    let n = ParseOptions::default().max_depth;
    let keys = |k: usize| vec!["a"; k].join(".");

    assert!(parse(&format!("{} = 1\n", keys(n + 1))).is_ok());
    assert!(parse(&format!("{} = 1\n", keys(n + 2))).is_err());
    assert!(parse(&format!("[{}]\n", keys(n))).is_ok());
    assert!(parse(&format!("[{}]\n", keys(n + 1))).is_err());
    assert!(parse(&format!("[[{}]]\n", keys(n - 1))).is_ok());
    assert!(parse(&format!("[[{}]]\n", keys(n))).is_err());

    assert!(parse(&format!("[{}]\n{} = 1\n", keys(n / 2), keys(n / 2 + 1))).is_ok());
    assert!(parse(&format!("[{}]\n{} = 1\n", keys(n / 2), keys(n / 2 + 3))).is_err());

    assert!(parse(&format!("{} = [[1]]\n", keys(n - 1))).is_ok());
    assert!(parse(&format!("{} = [[[1]]]\n", keys(n - 1))).is_err());

    let src = format!("{} = 1\n", keys(n + 1));
    let v = Value::parse(&src).unwrap();
    drop(v);
}

#[test]
fn depth_just_inside_the_limit_parses() {
    let n = ParseOptions::default().max_depth;
    let src = format!("x = {}1{}\n", "[".repeat(n), "]".repeat(n));
    let t = parse(&src).unwrap();
    assert_eq!(t.emit(), src);
    let over = format!("x = {}1{}\n", "[".repeat(n + 1), "]".repeat(n + 1));
    assert!(parse(&over).is_err());
    let opts = ParseOptions::default().with_max_depth(n + 5);
    assert!(parse_with(&over, &opts).is_ok());
}

#[test]
fn odd_bytes_are_errors_not_panics() {
    for s in [
        "\0",
        "a = \"\0\"",
        "a = '\u{7f}'",
        "\u{feff}a = 1",
        "a = 1\u{feff}",
        "a\u{0}b = 1",
        "a = \"\\u{D800}\"",
        "a = \"\\uD800\"",
        "a = \"\\U00110000\"",
        "a = 1_",
        "a = 0x_1",
        "a = 1979-02-30",
        "a = 24:00:00",
        "= 1",
        "[]",
        "[[]]",
        "a = [,]",
        "a = {,}",
        "\r",
        "a\r= 1",
    ] {
        let (tree, _) = parse_recover(s);
        assert_eq!(tree.emit(), s, "{s:?}");
        if let Ok(t) = parse(s) {
            let _ = Value::from_tree(&t);
        }
    }
}

#[test]
fn bom_alone_and_empty_documents() {
    for s in ["", "\n", "\r\n", "# c", " \t\n", "\u{feff}"] {
        let (tree, _) = parse_recover(s);
        assert_eq!(tree.emit(), s);
    }
    assert!(parse("").is_ok());
}

#[test]
fn large_scalars() {
    let big = "a".repeat(5_000_000);
    let src = format!("k = \"{big}\"\n");
    let t = parse(&src).unwrap();
    assert_eq!(t.emit(), src);
    let digits = format!("n = {}\n", "9".repeat(10_000));

    if let Ok(t) = parse(&digits) {
        assert!(Value::from_tree(&t).is_err());
    }
}

#[test]
fn many_errors_are_bounded() {
    let src = "= \n".repeat(100_000);
    let (tree, errs) = parse_recover(&src);
    assert_eq!(tree.emit(), src);

    assert_eq!(errs.len(), ParseOptions::MAX_ERRORS + 1);
}

#[test]
fn unicode_keys_and_values_round_trip() {
    let src = "\"ключ\" = \"значение\"\n😀 = 1\n";
    let _ = parse(src);
    let ok = "\"ключ😀\" = \"значение\"\n[\"é\"]\n";
    let t = parse(ok).unwrap();
    assert_eq!(t.emit(), ok);
}
