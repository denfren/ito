use crate::{Document, ParseErrorKind::*};

type Golden = (crate::ParseErrorKind, u32, (u32, u32), &'static str);

fn check(src: &str, want: &[Golden]) {
    let got: Vec<_> = Document::parse_recover(src)
        .diagnostics()
        .into_iter()
        .map(|e| (e.kind, u32::from(e.offset), e.line_col(src), e.message))
        .collect();
    let want: Vec<_> = want
        .iter()
        .map(|&(k, o, lc, m)| (k, o, lc, m.to_string()))
        .collect();
    assert_eq!(got, want, "diagnostics of {src:?}");
}

#[test]
fn structure() {
    check(
        "a = 1 2\n",
        &[(Syntax, 6, (1, 6), "unexpected input after the expression")],
    );
    check(
        "a =\n",
        &[(Syntax, 3, (1, 3), "expected a value after `=`")],
    );
    check(
        "}\n",
        &[(Syntax, 0, (1, 0), "expected an attribute or block")],
    );
    check(
        "1 = 2\n",
        &[(Syntax, 0, (1, 0), "expected an attribute or block")],
    );
    check(
        "a b\n",
        &[(Syntax, 3, (1, 3), "expected a block label or `{`")],
    );
    check(
        "b {\n",
        &[(Syntax, 4, (2, 0), "unclosed block: expected `}`")],
    );
    check(
        "b {\n  a = 1\n",
        &[(Syntax, 12, (3, 0), "unclosed block: expected `}`")],
    );
    check(
        "b { a = 1, c = 2 }\n",
        &[(Syntax, 9, (1, 9), "unexpected input after the expression")],
    );
}

#[test]
fn expressions() {
    check(
        "a = (1\n",
        &[
            (
                Syntax,
                4,
                (1, 4),
                "this value has an unclosed or mismatched bracket",
            ),
            (Syntax, 6, (1, 6), "expected `)`"),
        ],
    );
    check(
        "a = [1,\n",
        &[
            (
                Syntax,
                4,
                (1, 4),
                "this value has an unclosed or mismatched bracket",
            ),
            (Syntax, 7, (1, 7), "expected `]`"),
        ],
    );
    check(
        "a = 1 +\n",
        &[(Syntax, 7, (1, 7), "expected an expression")],
    );
    check(
        "a = 0x\n",
        &[(Syntax, 5, (1, 5), "unexpected input after the expression")],
    );
}

#[test]
fn strings_and_templates() {
    check(
        "a = \"x\n",
        &[
            (Syntax, 4, (1, 4), "unterminated string"),
            (Syntax, 6, (1, 6), "unterminated string"),
        ],
    );
    check(
        "a = \"\\q\"\n",
        &[(Syntax, 5, (1, 5), "invalid escape sequence")],
    );
    check(
        "a = \"${}\"\n",
        &[(Syntax, 5, (1, 5), "empty interpolation")],
    );
    check(
        "a = \"${\"\n",
        &[
            (Syntax, 4, (1, 4), "unterminated string"),
            (
                Syntax,
                5,
                (1, 5),
                "unclosed template sequence: expected `}`",
            ),
        ],
    );
    check(
        "a = <<EOT\nx\n",
        &[
            (Syntax, 4, (1, 4), "unterminated heredoc"),
            (Syntax, 12, (3, 0), "unterminated heredoc"),
        ],
    );
    check(
        "b \"x${y}\" {}\n",
        &[(
            Syntax,
            2,
            (1, 2),
            "a block label cannot contain `${…}` or `%{…}`",
        )],
    );
}

#[test]
fn depth_limit_has_its_own_kind() {
    let src = format!("a = {}1{}\n", "(".repeat(200), ")".repeat(200));
    let errors = Document::parse_recover(&src).diagnostics();
    let first = &errors[0];
    assert_eq!(first.kind, DepthLimit { max_depth: 128 });
    assert_eq!(first.message, "nesting is too deep");
    assert_eq!(first.line_col(&src), (1, 132));
}

#[test]
fn layers_are_reported_separately() {
    let d = Document::parse_recover("a = \"\\q\"\n");
    assert!(d.structure_errors().is_empty());
    assert_eq!(d.diagnostics().len(), 1);
}

#[test]
fn parse_strict_returns_the_first_diagnostic() {
    let e = Document::parse("a =\n").unwrap_err();
    assert_eq!((e.kind, u32::from(e.offset)), (Syntax, 3));
    assert_eq!(e.to_string(), "expected a value after `=` at byte 3");
}

#[test]
fn decode_errors_carry_a_position() {
    let d = Document::parse_recover("a = foo\n");
    assert!(d.diagnostics().is_empty());
    let e = d.value().unwrap_err();
    assert_eq!(u32::from(e.offset), 4);
    assert!(!e.message.is_empty());
}

#[test]
fn directive_pairing() {
    let ok = "a = \"%{if x}y%{else}z%{endif} %{for i in l}${i}%{endfor}\"\n";
    assert!(Document::parse_recover(ok).diagnostics().is_empty());

    let nested = "a = \"%{for i in l}%{if i}${i}%{endif}%{endfor}\"\n";
    assert!(Document::parse_recover(nested).diagnostics().is_empty());

    check(
        "a = \"x%{endif}\"\n",
        &[(Syntax, 6, (1, 6), "`%{endif}` without a matching `%{if}`")],
    );
    check(
        "a = \"%{if x}y\"\n",
        &[(
            Syntax,
            5,
            (1, 5),
            "`%{if}` is never closed: expected `%{endif}`",
        )],
    );
    check(
        "a = \"%{for i in l}y\"\n",
        &[(
            Syntax,
            5,
            (1, 5),
            "`%{for}` is never closed: expected `%{endfor}`",
        )],
    );
    check(
        "a = \"%{if x}%{else}%{else}%{endif}\"\n",
        &[(
            Syntax,
            19,
            (1, 19),
            "`%{else}` appears twice in one `%{if}`",
        )],
    );
    check(
        "a = \"%{else}\"\n",
        &[(Syntax, 5, (1, 5), "`%{else}` without a matching `%{if}`")],
    );
    check(
        "a = \"%{for i in l}%{endif}\"\n",
        &[
            (
                Syntax,
                5,
                (1, 5),
                "`%{for}` is never closed: expected `%{endfor}`",
            ),
            (
                Syntax,
                18,
                (1, 18),
                "`%{endif}` while a `%{for}` is open: expected `%{endfor}`",
            ),
        ],
    );
    check(
        "a = <<EOT\n%{if x}\nEOT\n",
        &[(
            Syntax,
            10,
            (2, 0),
            "`%{if}` is never closed: expected `%{endif}`",
        )],
    );
}
