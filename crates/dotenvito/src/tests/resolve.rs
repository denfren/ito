use std::collections::HashMap;

use crate::*;

fn doc(src: &str) -> Document {
    parse(
        src,
        &Dialect {
            bare_keys: BareKeys::Allow,
            ..Dialect::strict()
        },
    )
    .unwrap()
}

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn set(s: &str) -> Resolved {
    Resolved::Set(s.to_string())
}

#[test]
fn file_only_by_default() {
    let d = doc("A=1\nB=\"${A}-${A}\"\nC=${B}x\n");
    for scope in [Scope::Earlier, Scope::Any] {
        let r = d.resolve(&Resolver::new(scope)).unwrap();
        assert_eq!(r.get("C"), Some(&set("1-1x")), "{scope:?}");
        assert_eq!(r.len(), 3);
    }
}

#[test]
fn nothing_reads_the_process_environment() {
    assert!(std::env::var_os("PATH").is_some());
    let d = doc("A=${PATH}\n");
    let e = d.resolve(&Resolver::new(Scope::Earlier)).unwrap_err();
    assert!(
        matches!(e, ExpandError::Unset { ref name, .. } if name == "PATH"),
        "{e}"
    );
}

#[test]
fn unset_empty_and_the_operators() {
    let d = doc(
        "EMPTY=\nFULL=v\nA=${NOPE:-d}\nB=${NOPE-d}\nC=${EMPTY:-d}\nD=${EMPTY-d}\nE=${FULL:-d}\nF=${FULL:+alt}\nG=${EMPTY:+alt}\nH=${EMPTY+alt}\nI=${NOPE+alt}\nJ=${FULL:?m}\nK=${NOPE:-${FULL}!}\n",
    );
    let r = d.resolve(&Resolver::new(Scope::Any)).unwrap();
    let want = [
        ("A", "d"),
        ("B", "d"),
        ("C", "d"),
        ("D", ""),
        ("E", "v"),
        ("F", "alt"),
        ("G", ""),
        ("H", "alt"),
        ("I", ""),
        ("J", "v"),
        ("K", "v!"),
    ];
    for (k, v) in want {
        assert_eq!(r.get(k), Some(&set(v)), "{k}");
    }
}

#[test]
fn unset_reference_and_required_errors_carry_positions() {
    let d = doc("A=1\nB=\"x ${NOPE}\"\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert_eq!(
        e,
        ExpandError::Unset {
            name: "NOPE".into(),
            at: Location { line: 2, column: 6 }
        }
    );
    let d = doc("A=1\nB=${NOPE:?need ${A} of them}\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert_eq!(
        e,
        ExpandError::Required {
            name: "NOPE".into(),
            message: "need 1 of them".into(),
            at: Location { line: 2, column: 3 }
        }
    );

    let mut d = doc("A=1\nB=${NOPE}\n");
    d.set("A", NewValue::Literal("a\nb")).unwrap();
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert!(
        matches!(
            e,
            ExpandError::Unset {
                at: Location { line: 2, column: 3 },
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn bare_keys_resolve_from_the_env_only_when_given_one() {
    let d = doc("BARE\nOTHER=${BARE:-unset}\n");
    let r = d.resolve(&Resolver::new(Scope::Earlier)).unwrap();
    assert_eq!(r.get("BARE"), Some(&Resolved::Unset));
    assert_eq!(r.get("OTHER"), Some(&set("unset")));
    assert_eq!(r.clone().into_map().len(), 1);

    let e = env(&[("BARE", "from-env")]);
    let r = d
        .resolve(&Resolver::new(Scope::Earlier).with_env(&e, Precedence::File))
        .unwrap();
    assert_eq!(r.get("BARE"), Some(&set("from-env")));
    assert_eq!(r.get("OTHER"), Some(&set("from-env")));

    let e = env(&[]);
    let r = d
        .resolve(&Resolver::new(Scope::Earlier).with_env(&e, Precedence::File))
        .unwrap();
    assert_eq!(r.get("BARE"), Some(&Resolved::Unset));
}

#[test]
fn env_precedence_is_explicit_and_only_changes_references() {
    let d = doc("A=file\nB=${A}\n");
    let e = env(&[("A", "env")]);
    let file = d
        .resolve(&Resolver::new(Scope::Any).with_env(&e, Precedence::File))
        .unwrap();
    assert_eq!(
        (file.get("A"), file.get("B")),
        (Some(&set("file")), Some(&set("file")))
    );
    let envw = d
        .resolve(&Resolver::new(Scope::Any).with_env(&e, Precedence::Env))
        .unwrap();
    assert_eq!(
        (envw.get("A"), envw.get("B")),
        (Some(&set("file")), Some(&set("env")))
    );
}

#[test]
fn env_values_are_never_expanded_again() {
    let e = env(&[("RAW", "$HOME and ${X:-y} and $$")]);
    let d = doc("A=${RAW}\nB=\"<${RAW}>\"\nHOME=/h\n");
    for prec in [Precedence::File, Precedence::Env] {
        let r = d
            .resolve(&Resolver::new(Scope::Any).with_env(&e, prec))
            .unwrap();
        assert_eq!(
            r.get("A"),
            Some(&set("$HOME and ${X:-y} and $$")),
            "{prec:?}"
        );
        assert_eq!(
            r.get("B"),
            Some(&set("<$HOME and ${X:-y} and $$>")),
            "{prec:?}"
        );
    }

    let d = doc("A='$B'\nB=1\nC=${A}\n");
    let r = d.resolve(&Resolver::new(Scope::Any)).unwrap();
    assert_eq!(r.get("C"), Some(&set("$B")));

    let e = env(&[("BARE", "${B}")]);
    let r = doc("BARE\nB=1\n")
        .resolve(&Resolver::new(Scope::Any).with_env(&e, Precedence::File))
        .unwrap();
    assert_eq!(r.get("BARE"), Some(&set("${B}")));
}

#[test]
fn earlier_scope_sees_only_what_is_above() {
    let d = doc("B=${A:-none}\nA=1\nC=${A}\nA=2\nD=${A}\n");
    let r = d
        .resolve(&Resolver::new(Scope::Earlier).duplicates(Duplicates::Last))
        .unwrap();
    assert_eq!(r.get("B"), Some(&set("none")));
    assert_eq!(r.get("C"), Some(&set("1")));
    assert_eq!(r.get("D"), Some(&set("2")));
    assert_eq!(r.get("A"), Some(&set("2")));
    let keys: Vec<_> = r.iter().map(|(k, _)| k).collect();
    assert_eq!(keys, ["B", "C", "A", "D"], "ordered by the chosen entry");
}

#[test]
fn self_reference_needs_earlier_and_an_env() {
    let d = doc("PATH=${PATH}:/x\n");
    let e = env(&[("PATH", "/bin")]);
    let r = d
        .resolve(&Resolver::new(Scope::Earlier).with_env(&e, Precedence::File))
        .unwrap();
    assert_eq!(r.get("PATH"), Some(&set("/bin:/x")));
    let err = d
        .resolve(&Resolver::new(Scope::Any).with_env(&e, Precedence::File))
        .unwrap_err();
    assert!(
        matches!(err, ExpandError::Cycle { ref path, .. } if path == &["PATH", "PATH"]),
        "{err}"
    );
    assert!(err.to_string().contains("Scope::Earlier"));

    assert!(matches!(
        d.resolve(&Resolver::new(Scope::Earlier)).unwrap_err(),
        ExpandError::Unset { .. }
    ));
}

#[test]
fn cycles_are_detected_with_their_path() {
    let d = doc("A=${B}\nB=${C}\nC=${A}\nD=ok\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    let ExpandError::Cycle { path, at } = e else {
        panic!("{e}")
    };
    assert_eq!(path, ["A", "B", "C", "A"]);
    assert_eq!(at.line, 3);

    let d = doc("A=${B:-${A}}\nB=x\n");
    assert_eq!(
        d.resolve(&Resolver::new(Scope::Any)).unwrap().get("A"),
        Some(&set("x"))
    );
    let d = doc("A=${B:-${A}}\n");
    assert!(matches!(
        d.resolve(&Resolver::new(Scope::Any)).unwrap_err(),
        ExpandError::Cycle { .. }
    ));

    let d = doc("A=${A}\n");
    let e = env(&[("A", "e")]);
    let r = d
        .resolve(&Resolver::new(Scope::Any).with_env(&e, Precedence::Env))
        .unwrap();
    assert_eq!(r.get("A"), Some(&set("e")));
}

#[test]
fn deep_chains_error_instead_of_overflowing() {
    let mut src = String::new();
    for i in (1..2000).rev() {
        src.push_str(&format!("K{i}=${{K{}}}\n", i - 1));
    }
    src.push_str("K0=x\n");
    let d = doc(&src);
    assert!(matches!(
        d.resolve(&Resolver::new(Scope::Any)).unwrap_err(),
        ExpandError::TooDeep { .. }
    ));

    let mut fwd = String::from("K0=x\n");
    for i in 1..2000 {
        fwd.push_str(&format!("K{i}=${{K{}}}\n", i - 1));
    }
    let d = doc(&fwd);
    for scope in [Scope::Earlier, Scope::Any] {
        let r = d.resolve(&Resolver::new(scope)).unwrap();
        assert_eq!(r.get("K1999"), Some(&set("x")), "{scope:?}");
    }
}

#[test]
fn duplicates_policy() {
    let d = doc("A=1\nA=2\nB=${A}\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert!(
        matches!(e, ExpandError::DuplicateKey(ref k) if k.key == "A" && k.lines == [1, 2]),
        "{e}"
    );
    let first = d
        .resolve(&Resolver::new(Scope::Any).duplicates(Duplicates::First))
        .unwrap();
    assert_eq!(
        (first.get("A"), first.get("B")),
        (Some(&set("1")), Some(&set("1")))
    );
    let last = d
        .resolve(&Resolver::new(Scope::Any).duplicates(Duplicates::Last))
        .unwrap();
    assert_eq!(
        (last.get("A"), last.get("B")),
        (Some(&set("2")), Some(&set("2")))
    );
}

#[test]
fn entry_expand_sees_only_its_env() {
    let d = doc("A=${X}-${Y:-y}\nBARE\n");
    let e = env(&[("X", "x"), ("BARE", "b")]);
    assert_eq!(d.get("A").unwrap().unwrap().expand(&e).unwrap(), set("x-y"));
    assert_eq!(
        d.get("BARE").unwrap().unwrap().expand(&e).unwrap(),
        set("b")
    );
    assert_eq!(
        d.get("BARE").unwrap().unwrap().expand(&env(&[])).unwrap(),
        Resolved::Unset
    );
    let fe = FnEnv(|n: &str| (n == "X").then(|| "fx".to_string()));
    assert_eq!(
        d.get("A").unwrap().unwrap().expand(&fe).unwrap(),
        set("fx-y")
    );
}

#[test]
fn non_colon_required_accepts_an_empty_value_and_rejects_an_unset_one() {
    let d = doc("EMPTY=\nA=${EMPTY?m}\n");
    let r = d.resolve(&Resolver::new(Scope::Any)).unwrap();
    assert_eq!(r.get("A"), Some(&set("")));

    let d = doc("A=1\nB=${NOPE?m}\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert_eq!(
        e,
        ExpandError::Required {
            name: "NOPE".into(),
            message: "m".into(),
            at: Location { line: 2, column: 3 }
        }
    );

    let d = doc("EMPTY=\nA=${EMPTY:?m}\n");
    let e = d.resolve(&Resolver::new(Scope::Any)).unwrap_err();
    assert_eq!(
        e,
        ExpandError::Required {
            name: "EMPTY".into(),
            message: "m".into(),
            at: Location { line: 2, column: 3 }
        }
    );
}

#[test]
fn diamond_references_are_memoised() {
    let mut src = String::new();
    for i in (0..12).rev() {
        src.push_str(&format!("K{i}=${{K{}}}${{K{}}}\n", i + 1, i + 1));
    }
    src.push_str("K12=${LEAF}\nLEAF\n");
    let calls = std::cell::Cell::new(0usize);
    let env = FnEnv(|name: &str| {
        if name == "LEAF" {
            calls.set(calls.get() + 1);
            Some("x".to_string())
        } else {
            None
        }
    });
    let d = doc(&src);
    let r = d
        .resolve(&Resolver::new(Scope::Any).with_env(&env, Precedence::File))
        .unwrap();
    assert_eq!(r.get("K0"), Some(&set(&"x".repeat(1 << 12))));
    assert_eq!(
        calls.get(),
        1,
        "a diamond chain evaluates its leaf once when memoised"
    );
}
