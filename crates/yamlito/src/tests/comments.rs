use crate::ast::{self, CommentSlot};
use crate::edit;
use crate::{Seg, parse};

fn get(src: &str, path: &[Seg<'_>], slot: CommentSlot) -> String {
    let t = parse(src).unwrap();
    match slot {
        CommentSlot::Leading => ast::leading_comment(&t, path),
        CommentSlot::Key => ast::key_comment(&t, path),
        _ => ast::trailing_comment(&t, path),
    }
    .unwrap()
    .unwrap_or_default()
}

fn set(src: &str, path: &[Seg<'_>], slot: CommentSlot, text: &str) -> String {
    let mut t = parse(src).unwrap();
    match slot {
        CommentSlot::Leading => edit::set_leading_comment(&mut t, path, text),
        CommentSlot::Key => edit::set_key_comment(&mut t, path, text),
        _ => edit::set_trailing_comment(&mut t, path, text),
    }
    .unwrap_or_else(|e| panic!("{src:?}: {e}"));
    t.emit()
}

#[test]
fn replacing_a_comment_keeps_its_padding_and_marker_spacing() {
    use CommentSlot::{Key, Leading, Trailing};
    let k = [Seg::key("k")];
    let cases: &[(&str, CommentSlot, &str, &str)] = &[
        ("k: v   #   spaced\n", Trailing, "y", "k: v   # y\n"),
        ("k: v\t# tab\n", Trailing, "y", "k: v\t# y\n"),
        ("k: v #nospace\n", Trailing, "bar", "k: v #bar\n"),
        ("k: v #\n", Trailing, "bar", "k: v # bar\n"),
        ("k: v  #\n", Trailing, "comment", "k: v  # comment\n"),
        ("k:  #\n  a: 1\n", Key, "y", "k:  # y\n  a: 1\n"),
        ("#\nk: v\n", Leading, "y", "# y\nk: v\n"),
        ("#\n#x\nk: v\n", Leading, "p\nq", "#p\n#q\nk: v\n"),
        ("k: v # x\n", Trailing, "", "k: v #\n"),
        ("k:    # x\n  a: 1\n", Key, "y", "k:    # y\n  a: 1\n"),
        ("k:\t#x\n  a: 1\n", Key, "bar", "k:\t#bar\n  a: 1\n"),
        ("- k:   # x\n    - 1\n", Key, "y", "- k:   # y\n    - 1\n"),
        ("k: |   # x\n  text\n", Key, "y", "k: |   # y\n  text\n"),
        ("#x\n#z\nk: v\n", Leading, "p\nq", "#p\n#q\nk: v\n"),
        ("# x\n# z\nk: v\n", Leading, "p\nq", "# p\n# q\nk: v\n"),
        ("#   x\nk: v\n", Leading, "y", "# y\nk: v\n"),
    ];
    for (src, slot, new, want) in cases {
        let path: &[Seg] = if src.starts_with("- ") {
            &[Seg::Index(0), Seg::key("k")]
        } else {
            &k
        };
        let got = get(src, path, *slot);
        assert_eq!(set(src, path, *slot, &got), *src, "set(get()) {src:?}");
        assert_eq!(set(src, path, *slot, new), *want, "{src:?} -> {new:?}");
    }
}

#[test]
fn a_comment_added_after_a_removal_gets_the_default_padding() {
    let mut t = parse("k: v     # x\nj: 1\n").unwrap();
    edit::remove_trailing_comment(&mut t, &[Seg::key("k")]).unwrap();
    edit::set_trailing_comment(&mut t, &[Seg::key("k")], "x").unwrap();
    assert_eq!(t.emit(), "k: v # x\nj: 1\n");
}

#[test]
fn a_fresh_comment_uses_the_default_convention() {
    use CommentSlot::{Key, Leading, Trailing};
    let a = [Seg::key("r"), Seg::key("a")];
    let r = [Seg::key("r")];
    assert_eq!(set("k: v\n", &[Seg::key("k")], Trailing, "x"), "k: v # x\n");
    assert_eq!(set("k: v\n", &[Seg::key("k")], Trailing, ""), "k: v #\n");
    assert_eq!(set("r:\n  a: 1\n", &r, Key, "x"), "r: # x\n  a: 1\n");
    assert_eq!(set("r:\n  a: 1\n", &r, Key, ""), "r: #\n  a: 1\n");
    assert_eq!(
        set("r:\n  a: 1\n", &a, Leading, "x\ny"),
        "r:\n  # x\n  # y\n  a: 1\n"
    );
    assert_eq!(set("k: v\n", &[Seg::key("k")], Leading, "x"), "# x\nk: v\n");
}
