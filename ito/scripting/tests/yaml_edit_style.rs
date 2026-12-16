use super::yaml_common::{cases, eval, raises};

#[test]
fn style_names_each_scalar_and_collection_style() {
    let got = eval(
        "a: plain\nb: 'single'\nc: \"double\"\nd: |\n  lit\ne: >\n  fold\nf: [1]\ng:\n  - 1\nh: {k: v}\ni:\n  k: v\nj: *x\n",
        r#"local c = yaml.edit(subject)
           local out = {}
           for _, k in ipairs({"a", "b", "c", "d", "e", "f", "g", "h", "i", "j"}) do
             table.insert(out, tostring(c:style({k})))
           end
           table.insert(out, tostring(c:style({"nope"})))
           return table.concat(out, ",")"#,
    );
    assert_eq!(
        got,
        "plain,single,double,literal,folded,flow,block,flow,block,alias,nil"
    );
}

#[test]
fn scalar_styles_convert_through_the_decoded_text() {
    cases(&[
        (
            "a: hello\n",
            r#"c:set_style({"a"}, "single")"#,
            "a: 'hello'\n",
        ),
        (
            "a: hello\n",
            r#"c:set_style({"a"}, "double")"#,
            "a: \"hello\"\n",
        ),
        (
            "a: 'hello'\n",
            r#"c:set_style({"a"}, "plain")"#,
            "a: hello\n",
        ),
        (
            "a: 'it''s'\n",
            r#"c:set_style({"a"}, "double")"#,
            "a: \"it's\"\n",
        ),
        (
            "a: \"say \\\"x\\\"\"\n",
            r#"c:set_style({"a"}, "single")"#,
            "a: 'say \"x\"'\n",
        ),
        ("a: hello\n", r#"c:set_style({"a"}, "plain")"#, "a: hello\n"),
        (
            "- x\n- y\n",
            r#"c:set_style({2}, "double")"#,
            "- x\n- \"y\"\n",
        ),
        (
            "a: hi # c\n",
            r#"c:set_style({"a"}, "single")"#,
            "a: 'hi' # c\n",
        ),
    ]);
}

#[test]
fn a_style_that_would_retype_the_value_is_refused() {
    let e = raises(
        "a: '42'\n",
        r#"yaml.edit(subject):set_style({"a"}, "plain")"#,
    );
    assert!(e.contains("yaml.edit:"), "{e}");

    let e = raises(
        "a: 42\n",
        r#"yaml.edit(subject):set_style({"a"}, "double")"#,
    );
    assert!(e.contains("yaml.edit:"), "{e}");
    let kept = eval(
        "a: '42'\n",
        r#"local c = yaml.edit(subject) pcall(function() c:set_style({"a"}, "plain") end) return c:to_string()"#,
    );
    assert_eq!(kept, "a: '42'\n");
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_style({"a"}, "wavy")"#);
    assert!(e.contains("unknown style `wavy`"), "{e}");
}

#[test]
fn collection_styles_block_and_flow() {
    cases(&[
        (
            "a: {x: 1, y: [2, 3]}\n",
            r#"c:set_style({"a"}, "block")"#,
            "a:\n  x: 1\n  y: [2, 3]\n",
        ),
        (
            "a:\n  - 1\n  - 2\n",
            r#"c:set_style({"a"}, "flow")"#,
            "a: [1, 2]\n",
        ),
        (
            "a:\n  x: 1\n",
            r#"c:set_style({"a"}, "flow")"#,
            "a: {x: 1}\n",
        ),
        (
            "a:\n  x: 1\n",
            r#"c:set_style({"a"}, "block")"#,
            "a:\n  x: 1\n",
        ),
        ("- a\n- b\n", r#"c:set_style({}, "flow")"#, "[a, b]\n"),
        (
            "a:\n  b:\n    - 1\n",
            r#"c:set_style({"a", "b"}, "flow"):layout({indent = 4})"#,
            "a:\n  b: [1]\n",
        ),
    ]);

    let got = eval(
        "a:\n  x: 1\n  y: [2]\n",
        r#"local c = yaml.edit(subject)
           local before = yaml.to_string(c:parse({"a"}))
           c:set_style({"a"}, "flow")
           return tostring(before == yaml.to_string(c:parse({"a"})))"#,
    );
    assert_eq!(got, "true");
}

#[test]
fn comments_are_carried_by_a_style_conversion() {
    cases(&[(
        "a:\n  - 1 # one\n  - 2\n",
        r#"c:set_style({"a"}, "flow")"#,
        "a: [\n  1, # one\n  2\n  ]\n",
    )]);
}

#[test]
fn placement_moves_the_value_below_or_up() {
    cases(&[
        ("a: 1\n", r#"c:set_placement({"a"}, "next")"#, "a:\n  1\n"),
        ("a:\n  1\n", r#"c:set_placement({"a"}, "same")"#, "a: 1\n"),
        ("- a: 1\n", r#"c:set_placement({1}, "next")"#, "-\n  a: 1\n"),
        (
            "a: 1 # c\n",
            r#"c:set_placement({"a"}, "next")"#,
            "a:\n  1 # c\n",
        ),
    ]);
    let got = eval(
        "a: 1\nb:\n  2\nc:\n",
        r#"local c = yaml.edit(subject)
           return tostring(c:placement({"a"})) .. tostring(c:placement({"b"})) .. tostring(c:placement({"c"}))"#,
    );
    assert_eq!(got, "samenextnil");

    let e = raises(
        "a:\n  b: 1\n",
        r#"yaml.edit(subject):set_placement({"a"}, "same")"#,
    );
    assert!(e.contains("cannot start on the key's line"), "{e}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_placement({"a"}, "up")"#);
    assert!(e.contains("unknown placement `up`"), "{e}");
}

#[test]
fn anchors_are_read_written_renamed_and_removed() {
    cases(&[
        (
            "a: 1\nb: [2]\n",
            r#"c:set_anchor({"b"}, "list")"#,
            "a: 1\nb: &list [2]\n",
        ),
        ("a: &x 1\n", r#"c:set_anchor({"a"}, "y")"#, "a: &y 1\n"),
        ("a: &x 1\n", r#"c:remove_anchor({"a"})"#, "a: 1\n"),
        ("a: 1\n", r#"c:remove_anchor({"a"})"#, "a: 1\n"),
        (
            "a:\n  b: 1\n",
            r#"c:set_anchor({"a"}, "m")"#,
            "a: &m\n  b: 1\n",
        ),
    ]);
    let got = eval(
        "a: &x 1\nb: *x\nc: 2\n",
        r#"local c = yaml.edit(subject)
           return tostring(c:anchor({"a"})) .. "," .. tostring(c:anchor({"c"})) .. "," .. tostring(c:anchor({"b"}))"#,
    );
    assert_eq!(got, "x,nil,nil");
}

#[test]
fn an_edit_does_not_check_references_decoding_does() {
    let got = eval(
        "a: &x 1\nb: *x\n",
        r#"local c = yaml.edit(subject)
           c:remove_anchor({"a"})
           local ok, err = pcall(yaml.parse, c:to_string())
           return c:to_string() .. tostring(ok) .. (tostring(err):match("alias") or "?")"#,
    );
    assert_eq!(got, "a: 1\nb: *x\nfalsealias");
}

#[test]
fn an_anchored_scalar_keeps_its_anchor_when_written() {
    cases(&[("a: &x 1\n", r#"c:set({"a"}, 2)"#, "a: &x 2\n")]);
}

#[test]
fn a_tag_stays_while_the_value_fits_it() {
    cases(&[("a: !!str 1\n", r#"c:set({"a"}, "2")"#, "a: !!str '2'\n")]);
}

#[test]
fn readers_take_only_a_path_and_writers_are_set_and_remove() {
    for call in [
        r#"yaml.edit(subject):anchor({"a"}, "x")"#,
        r#"yaml.edit(subject):style({"a"}, "single")"#,
        r#"yaml.edit(subject):placement({"a"}, "next")"#,
    ] {
        let e = raises("a: 1\n", call);
        assert!(e.contains("unexpected argument"), "{call}: {e}");
    }
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_anchor({"a"}, nil)"#);
    assert!(e.contains("remove_anchor"), "{e}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_anchor({"a"}, 1)"#);
    assert!(e.contains("must be a string"), "{e}");
}
