use crate::{Seg, ast, edit, parse};

fn path<'a>(p: &[&'a str]) -> Vec<Seg<'a>> {
    p.iter().map(|k| Seg::key(k)).collect::<Vec<_>>()
}

#[test]
fn replacing_a_comment_keeps_its_padding_and_marker_spacing() {
    let cases: &[(&str, &[&str], bool, &str, &str)] = &[
        ("k = 1   #   spaced\n", &["k"], false, "y", "k = 1   # y\n"),
        ("k = 1\t# tab\n", &["k"], false, "y", "k = 1\t# y\n"),
        ("k = 1 #nospace\n", &["k"], false, "bar", "k = 1 #bar\n"),
        ("k = 1 #\n", &["k"], false, "bar", "k = 1 # bar\n"),
        ("k = 1  #\n", &["k"], false, "bar", "k = 1  # bar\n"),
        ("[t]  #\nk = 1\n", &["t"], false, "y", "[t]  # y\nk = 1\n"),
        ("#\nk = 1\n", &["k"], true, "y", "# y\nk = 1\n"),
        ("#\n#x\nk = 1\n", &["k"], true, "p\nq", "#p\n#q\nk = 1\n"),
        (
            "[t]   # x\nk = 1\n",
            &["t"],
            false,
            "y",
            "[t]   # y\nk = 1\n",
        ),
        ("#x\n#z\nk = 1\n", &["k"], true, "p\nq", "#p\n#q\nk = 1\n"),
        (
            "# x\n# z\nk = 1\n",
            &["k"],
            true,
            "p\nq",
            "# p\n# q\nk = 1\n",
        ),
        ("#   x\nk = 1\n", &["k"], true, "y", "# y\nk = 1\n"),
    ];
    for (src, p, leading, new, want) in cases {
        let p = path(p);
        let t = parse(src).unwrap();
        let got = if *leading {
            ast::leading_comment(&t, &p)
        } else {
            ast::trailing_comment(&t, &p)
        }
        .unwrap()
        .unwrap_or_default();
        for (text, expect) in [(got.as_str(), *src), (*new, *want)] {
            let mut t = parse(src).unwrap();
            if *leading {
                edit::set_leading_comment(&mut t, &p, text).unwrap();
            } else {
                edit::set_trailing_comment(&mut t, &p, text).unwrap();
            }
            assert_eq!(t.emit(), expect, "{src:?} <- {text:?}");
        }
    }
}

#[test]
fn a_comment_added_after_a_removal_gets_the_default_padding() {
    let mut t = parse("k = 1     # x\nj = 1\n").unwrap();
    edit::remove_trailing_comment(&mut t, &path(&["k"])).unwrap();
    edit::set_trailing_comment(&mut t, &path(&["k"]), "x").unwrap();
    assert_eq!(t.emit(), "k = 1 # x\nj = 1\n");
}

#[test]
fn a_fresh_comment_uses_the_default_convention() {
    let set = |src: &str, p: &[&str], leading: bool, text: &str| {
        let mut t = parse(src).unwrap();
        if leading {
            edit::set_leading_comment(&mut t, &path(p), text).unwrap();
        } else {
            edit::set_trailing_comment(&mut t, &path(p), text).unwrap();
        }
        t.emit()
    };
    assert_eq!(set("k = 1\n", &["k"], false, "x"), "k = 1 # x\n");
    assert_eq!(set("k = 1\n", &["k"], false, ""), "k = 1 #\n");
    assert_eq!(set("[t]\nk = 1\n", &["t"], false, "x"), "[t] # x\nk = 1\n");
    assert_eq!(set("k = 1\n", &["k"], true, "x\ny"), "# x\n# y\nk = 1\n");
    assert_eq!(
        set("[t]\n  k = 1\n", &["t", "k"], true, "x\ny"),
        "[t]\n  # x\n  # y\n  k = 1\n"
    );
}
