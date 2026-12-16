use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::dotenv::register(&lua).unwrap();
    lua
}

fn eval_str(subject: &str, script: &str) -> Result<String, String> {
    let lua = lua();
    lua.globals()
        .set("subject", lua.create_string(subject).unwrap())
        .unwrap();
    lua.load(script)
        .eval::<Value>()
        .map(|v| match v {
            Value::String(s) => s.to_string_lossy().to_string(),
            Value::Boolean(b) => b.to_string(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Nil => "nil".to_string(),
            Value::LightUserData(_) => "null".to_string(),
            other => format!("{other:?}"),
        })
        .map_err(|e| e.to_string())
}

fn ok(subject: &str, script: &str) -> String {
    eval_str(subject, script).unwrap_or_else(|e| {
        panic!("expected ok, got error: {e}\nsubject: {subject:?}\nscript: {script}")
    })
}

fn err(subject: &str, script: &str) -> String {
    match eval_str(subject, script) {
        Ok(v) => panic!("expected error, got ok: {v:?}\nsubject: {subject:?}\nscript: {script}"),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// Parsing edge cases (strict dialect by default unless noted)
// ---------------------------------------------------------------------------

#[test]
fn parse_basic_grammar_and_dialects() {
    assert_eq!(
        ok(
            "A=1\nB=two\nC=\n",
            "local t = dotenv.parse(subject) return t.A .. '|' .. t.B .. '|' .. '[' .. t.C .. ']'"
        ),
        "1|two|[]"
    );
    assert_eq!(
        ok(
            "",
            "local t = dotenv.parse(subject) return tostring(next(t))"
        ),
        "nil"
    );
    assert_eq!(
        ok(
            "# only comment\n\n",
            "local t = dotenv.parse(subject) return tostring(next(t))"
        ),
        "nil"
    );
    assert_eq!(ok("export A=1\n", "return dotenv.parse(subject).A"), "1");
    assert_eq!(ok("\texport A=1\n", "return dotenv.parse(subject).A"), "1");
    assert_eq!(
        ok("exportA=1\n", "return dotenv.parse(subject).exportA"),
        "1"
    );

    // Strict rejects what lenient dialects read, and names a dialect in the hint
    let e = err("KEY\n", "return dotenv.parse(subject)");
    assert!(e.contains("compose"), "{e}");
    assert_eq!(
        ok(
            "KEY\n",
            "return tostring(dotenv.parse(subject, {dialect='compose'}).KEY == null)"
        ),
        "true"
    );
    let e = err("A =1\n", "return dotenv.parse(subject)");
    assert!(e.contains("compose") && e.contains("node"), "{e}");
    assert_eq!(
        ok(
            "A =1\n",
            "return dotenv.parse(subject, {dialect='compose'}).A"
        ),
        "1"
    );
    assert_eq!(
        ok("A= 1\n", "return dotenv.parse(subject, {dialect='node'}).A"),
        "1"
    );
    // Dotted/dashed keys are dialect-specific
    err("A.B=1\n", "return dotenv.parse(subject)");
    err("A-B=1\n", "return dotenv.parse(subject)");
    assert_eq!(
        ok(
            "A.B=1\n",
            "return dotenv.parse(subject, {dialect='compose'})['A.B']"
        ),
        "1"
    );
    assert_eq!(
        ok(
            "A-B=1\n",
            "return dotenv.parse(subject, {dialect='node'})['A-B']"
        ),
        "1"
    );
    // Empty key and whitespace in key
    for bad in ["=1\n", "A B=1\n"] {
        err(bad, "return dotenv.parse(subject)");
    }
    // Backticks are node-only
    err("A=`x`\n", "return dotenv.parse(subject)");
    assert_eq!(
        ok(
            "A=`x`\n",
            "return dotenv.parse(subject, {dialect='node'}).A"
        ),
        "x"
    );
    // References as literal text in node/systemd, and unexpanded error in strict
    assert_eq!(
        ok(
            "A=${B}\n",
            "return dotenv.parse(subject, {dialect='node'}).A"
        ),
        "${B}"
    );
    assert_eq!(
        ok(
            "A=${B}\n",
            "return dotenv.parse(subject, {dialect='systemd'}).A"
        ),
        "${B}"
    );
    assert_eq!(
        ok("A=$\n", "return dotenv.parse(subject, {dialect='node'}).A"),
        "$"
    );
    assert_eq!(
        ok("A=$9\n", "return dotenv.parse(subject, {dialect='node'}).A"),
        "$9"
    );
    let e = err("A=${B}\n", "return dotenv.parse(subject)");
    assert!(e.contains("expand"), "{e}");
}

#[test]
fn parse_quotes_escapes_comments_and_multiline() {
    // Comments: # begins a comment only at start or after whitespace
    assert_eq!(
        ok(
            "A=b#c\nB=b #c\nC=#c\n# full\n",
            "local t = dotenv.parse(subject) return t.A .. '|' .. t.B .. '|' .. t.C"
        ),
        "b#c|b|#c"
    );
    // Quotes suppress comment syntax
    assert_eq!(
        ok(
            "A=\"a # b\" # tail\nB='a # b' # tail\n",
            "local t = dotenv.parse(subject) return t.A .. '|' .. t.B"
        ),
        "a # b|a # b"
    );
    // Double-quoted escapes
    assert_eq!(
        ok(
            r#"A="a\nb\tc\r\"\\\$x""#,
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "a\nb\tc\r\"\\$x"
    );
    assert_eq!(
        ok(
            "A=\"\\$x\"\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "$x"
    );
    // Single quotes are literal
    assert_eq!(ok("A='a\\nb'\n", "return dotenv.parse(subject).A"), "a\\nb");
    assert_eq!(
        ok(
            "B=1\nA='${B}'\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "${B}"
    );
    // Multiline double quotes work in strict; multiline single needs node/posix
    assert_eq!(ok("A=\"x\ny\"\n", "return dotenv.parse(subject).A"), "x\ny");
    assert_eq!(
        ok("A=\"x\r\ny\"\r\n", "return dotenv.parse(subject).A"),
        "x\ny"
    );
    err("A='x\ny'\n", "return dotenv.parse(subject)");
    assert_eq!(
        ok(
            "A='x\ny'\n",
            "return dotenv.parse(subject, {dialect='node'}).A"
        ),
        "x\ny"
    );
    // Unquoted hash and backslash are literal
    assert_eq!(ok("A=a\\ b\n", "return dotenv.parse(subject).A"), "a\\ b");

    // Bad escapes, unterminated quotes, trailing text after a quote, line continuation
    for bad in [
        "A=\"\\q\"\n",
        "A=\"x\n",
        "A='x\n",
        "A=`x\n",
        "A=\"x\" y\n",
        "A=\"x\\\ny\"\n",
    ] {
        let e = err(bad, "return dotenv.parse(subject)");
        assert!(e.contains("dotenv.parse:"), "{bad:?}: {e}");
    }
    // Backtick unterminated in node should mention unterminated
    err("A=`x\n", "return dotenv.parse(subject, {dialect='node'})");
}

#[test]
fn parse_line_endings_bom_utf8_and_control_chars() {
    assert_eq!(
        ok(
            "A=1\r\nB=2\r\n",
            "local t = dotenv.parse(subject) return t.A .. t.B"
        ),
        "12"
    );
    err("A=1\rB=2\r", "return dotenv.parse(subject)");
    assert_eq!(ok("A=1", "return dotenv.parse(subject).A"), "1");
    // BOM accepted at offset zero in every dialect
    for d in ["strict", "compose", "node", "systemd", "posix"] {
        let script = format!("return dotenv.parse(subject, {{dialect='{d}'}}).A");
        assert_eq!(ok("\u{FEFF}A=1\n", &script), "1", "BOM in {d}");
    }
    // BOM in the middle is not special
    assert_eq!(
        ok("A=\u{FEFF}1\n", "return dotenv.parse(subject).A"),
        "\u{FEFF}1"
    );
    // Invalid UTF-8 reports line and column
    let e = err("", "return dotenv.parse('A=1\\nB=\\255\\n')");
    assert!(e.contains("UTF-8") && e.contains("line 2"), "{e}");
    // Control characters in values read back
    assert_eq!(ok("A=x\x01y\n", "return dotenv.parse(subject).A"), "x\x01y");
    // Whitespace-only and comment-only files parse to empty tables
    assert_eq!(
        ok(
            "  \n\t\n# c\n",
            "local t = dotenv.parse(subject) return tostring(next(t))"
        ),
        "nil"
    );
}

#[test]
fn parse_duplicate_keys_and_options() {
    let doc = "A=1\nB=2\nA=3\n";
    let e = err(doc, "return dotenv.parse(subject)");
    assert!(e.contains("A") && e.contains("1, 3"), "{e}");
    assert_eq!(
        ok(doc, "return dotenv.parse(subject, {duplicates='first'}).A"),
        "1"
    );
    assert_eq!(
        ok(doc, "return dotenv.parse(subject, {duplicates='last'}).A"),
        "3"
    );
    // Duplicates with null/bare values
    assert_eq!(
        ok(
            "A\n",
            "return tostring(dotenv.parse(subject, {dialect='compose'}).A == null)"
        ),
        "true"
    );
    // Option validation and unknown options
    for script in [
        "return dotenv.parse(subject, {dialect='bogus'})",
        "return dotenv.parse(subject, {duplicates='bogus'})",
        "return dotenv.parse(subject, {expand='bogus'})",
        "return dotenv.parse(subject, {expand='earlier', env={A=1}, precedence='file'})",
        "return dotenv.parse(subject, {unknown=true})",
        "return dotenv.parse(subject, 1)",
    ] {
        err("", script);
    }
}

#[test]
fn parse_expansion_operators_and_errors() {
    let doc = "SET=yes\nEMPTY=\nA=${SET:-d}\nB=${EMPTY:-d}\nC=${EMPTY-d}\nD=${UNSET:-d}\nE=${SET:+alt}\nF=${UNSET+alt}\n";
    // E is alt; F is empty; C is empty; B/D are d; A is yes -> compose expected directly
    assert_eq!(
        ok(
            doc,
            r#"local t = dotenv.parse(subject, {expand='earlier'})
            return table.concat({t.A, t.B, '[' .. t.C .. ']', t.D, t.E, '[' .. t.F .. ']'}, '|')"#
        ),
        "yes|d|[]|d|alt|[]"
    );
    // Question operators distinguish unset vs empty
    assert_eq!(
        ok(
            "E=\nA=${E?msg}\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        ""
    );
    assert!(
        err(
            "A=${U:?msg}\n",
            "return dotenv.parse(subject, {expand='earlier'})"
        )
        .contains("msg")
    );
    assert!(
        err(
            "E=\nA=${E:?msg}\n",
            "return dotenv.parse(subject, {expand='earlier'})"
        )
        .contains("msg")
    );
    // Nested defaults, bare references, escaped dollar, literal in single quotes
    assert_eq!(
        ok(
            "A=${U:-${V:-deep}}\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "deep"
    );
    assert_eq!(
        ok(
            "B=x\nA=$B-y\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "x-y"
    );
    assert_eq!(
        ok(
            "A=\\$B\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "$B"
    );
    assert_eq!(
        ok(
            "B=1\nA='${B}'\n",
            "return dotenv.parse(subject, {expand='earlier'}).A"
        ),
        "${B}"
    );
    // Bad expansion syntax
    for bad in [
        "A=$\n",
        "A=$9\n",
        "A=${B\n",
        "A=${}\n",
        "A=${B:!x}\n",
        "A=${B:=x}\n",
    ] {
        let e = err(bad, "return dotenv.parse(subject, {expand='earlier'})");
        assert!(e.contains("dotenv.parse:"), "{bad:?}: {e}");
    }
}

#[test]
fn parse_expansion_scope_env_and_precedence() {
    // Earlier forward reference fails; any resolves forward and detects cycles
    err(
        "A=${B}\nB=x\n",
        "return dotenv.parse(subject, {expand='earlier'})",
    );
    assert_eq!(
        ok(
            "A=${B}\nB=x\n",
            "return dotenv.parse(subject, {expand='any'}).A"
        ),
        "x"
    );
    let e = err(
        "A=${B}\nB=${A}\n",
        "return dotenv.parse(subject, {expand='any'})",
    );
    assert!(e.contains("A -> B -> A"), "{e}");
    let e = err(
        "A=${A}\n",
        "return dotenv.parse(subject, {expand='earlier'})",
    );
    assert!(e.contains("not set"), "{e}");
    // env requires both expand and precedence; precedence values control references
    let e = err(
        "A=${B}\n",
        "return dotenv.parse(subject, {expand='earlier', env={B='x'}})",
    );
    assert!(e.contains("precedence"), "{e}");
    let e = err(
        "A=1\n",
        "return dotenv.parse(subject, {env={B='x'}, precedence='file'})",
    );
    assert!(e.contains("expand"), "{e}");
    let e = err("A=1\n", "return dotenv.parse(subject, {precedence='file'})");
    assert!(e.contains("expand"), "{e}");
    assert_eq!(
        ok(
            "A=${B}\n",
            "return dotenv.parse(subject, {expand='earlier', env={B='e'}, precedence='file'}).A"
        ),
        "e"
    );
    assert_eq!(
        ok(
            "B=f\nA=${B}\n",
            "local t = dotenv.parse(subject, {expand='earlier', env={B='e'}, precedence='env'}) return t.A .. '|' .. t.B"
        ),
        "e|f"
    );
    // env values must be strings; env does not inject keys into the parsed table
    err(
        "A=1\n",
        "return dotenv.parse(subject, {expand='earlier', env={B=1}, precedence='file'})",
    );
    assert_eq!(
        ok(
            "A=${B}\n",
            "local t = dotenv.parse(subject, {expand='earlier', env={B='e', EXTRA='x'}, precedence='file'}) return tostring(t.EXTRA)"
        ),
        "nil"
    );
    // Empty env value is set for :- default, unset-like for - default
    assert_eq!(
        ok(
            "A=${B:-e}\n",
            "return dotenv.parse(subject, {expand='earlier', env={B=''}, precedence='file'}).A"
        ),
        "e"
    );
    assert_eq!(
        ok(
            "A=${B-e}\n",
            "return dotenv.parse(subject, {expand='earlier', env={B=''}, precedence='file'}).A"
        ),
        ""
    );
}

// ---------------------------------------------------------------------------
// Serialization edge cases
// ---------------------------------------------------------------------------

#[test]
fn to_string_roundtrip_sorting_and_quoting() {
    assert_eq!(
        ok("", "return dotenv.to_string({B='2', A='1'})"),
        "A=1\nB=2\n"
    );
    assert_eq!(ok("", "return '[' .. dotenv.to_string({}) .. ']'"), "[]");
    assert_eq!(
        ok("", "return dotenv.to_string({A=true, B=false})"),
        "A=true\nB=false\n"
    );
    assert_eq!(ok("", "return dotenv.to_string({A=1.5})"), "A=1.5\n");
    // null writes a bare key; strict refuses it, compose allows it
    err("", "return dotenv.to_string({A=null})");
    assert_eq!(
        ok("", "return dotenv.to_string({A=null}, {dialect='compose'})"),
        "A\n"
    );
    // Keys are quoted/escaped only as the dialect needs; strict rejects dotted keys
    err("", "return dotenv.to_string({['A.B']='1'})");
    assert_eq!(
        ok(
            "",
            "return dotenv.to_string({['A.B']='1'}, {dialect='compose'})"
        ),
        "A.B=1\n"
    );
    // Round-trip awkward values: spaces, quotes, hashes, dollars, newlines
    let round = ok(
        "",
        r#"local d = {a="x y", b="x#y", c="x\ny", d="$X", e="'q'", f='a"b', g="tab\there", h=""}
           local out = dotenv.to_string(d)
           local back = dotenv.parse(out)
           for k, v in pairs(d) do
             if back[k] ~= v then return "BAD " .. k .. "=" .. tostring(back[k]) end
           end
           return "ok""#,
    );
    assert_eq!(round, "ok");
}

#[test]
fn to_string_errors_and_options() {
    for script in [
        "return dotenv.to_string({A={1}})",
        "return dotenv.to_string({[1]='x'})",
        "return dotenv.to_string({A='\\255'})",
        "return dotenv.to_string({A='1'}, {expand='earlier'})",
        "return dotenv.to_string({A='1'}, {precedence='file'})",
        "return dotenv.to_string({A='1'}, {unknown=true})",
        "return dotenv.to_string('x')",
    ] {
        err("", script);
    }
    // dialect and duplicates are accepted options for to_string
    assert_eq!(
        ok("", "return dotenv.to_string({A='1'}, {duplicates='first'})"),
        "A=1\n"
    );
    assert_eq!(
        ok("", "return dotenv.to_string({A='1'}, {dialect='node'})"),
        "A=1\n"
    );
}

// ---------------------------------------------------------------------------
// Duplicate/expansion edge cases that expose real bugs
// ---------------------------------------------------------------------------

#[test]
fn bug_parse_duplicates_last_ignores_overridden_bad_expansion() {
    // duplicates = "last" picks A=2; the overridden A=${MISSING} should not be resolved.
    assert_eq!(
        ok(
            "A=${MISSING}\nA=2\n",
            "return dotenv.parse(subject, {expand='earlier', duplicates='last'}).A"
        ),
        "2"
    );
}

#[test]
fn bug_parse_duplicates_first_ignores_overridden_bad_expansion() {
    // duplicates = "first" picks A=1; the later A=${MISSING} should not be resolved.
    assert_eq!(
        ok(
            "A=1\nA=${MISSING}\n",
            "return dotenv.parse(subject, {expand='earlier', duplicates='first'}).A"
        ),
        "1"
    );
}

// ---------------------------------------------------------------------------
// Editing (dotenv.edit) edge cases
// ---------------------------------------------------------------------------

#[test]
fn edit_get_get_all_has_keys_and_entries() {
    let doc = "A=1 # one\nexport B=\"two\"\nC=${A}\n";
    assert_eq!(ok(doc, "return dotenv.edit(subject):get('A')"), "1");
    assert_eq!(
        ok(doc, "return tostring(dotenv.edit(subject):get('missing'))"),
        "nil"
    );
    assert_eq!(
        ok(
            doc,
            "return tostring(dotenv.edit(subject):has('A')) .. ':' .. tostring(dotenv.edit(subject):has('missing'))"
        ),
        "true:false"
    );
    assert_eq!(
        ok(
            doc,
            "local k = dotenv.edit(subject):keys() return #k .. ':' .. k[1] .. k[2] .. k[3]"
        ),
        "3:ABC"
    );
    err(doc, "return dotenv.edit(subject):get('C')");
    assert_eq!(
        ok(
            doc,
            "return dotenv.edit(subject, {expand='earlier'}):get('C')"
        ),
        "1"
    );

    let entries = ok(
        doc,
        r#"local es = dotenv.edit(subject):entries()
           return table.concat({
             es[1].key, es[1].line, tostring(es[1].exported), tostring(es[1].bare),
             tostring(es[1].value), es[1].quote, tostring(es[1].comment),
             es[2].key, tostring(es[2].exported), es[2].quote, es[2].value,
             es[3].key, tostring(es[3].has_expansion), tostring(es[3].value),
           }, '|')"#,
    );
    assert_eq!(
        entries,
        "A|1|false|false|1|unquoted|one|B|true|double|two|C|true|nil"
    );

    // Repeated keys are exposed by get_all/entries/keys and addressed by line
    let dup = "A=1\nA=2\n";
    err(dup, "return dotenv.edit(subject):get('A')");
    assert_eq!(
        ok(
            dup,
            "local t = dotenv.edit(subject):get_all('A') return #t .. ':' .. t[1] .. ':' .. t[2]"
        ),
        "2:1:2"
    );
    assert_eq!(
        ok(
            dup,
            "return dotenv.edit(subject, {duplicates='first'}):get('A')"
        ),
        "1"
    );
    assert_eq!(
        ok(
            dup,
            "return dotenv.edit(subject, {duplicates='last'}):get('A')"
        ),
        "2"
    );
    // Bare keys resolve to null in compose
    assert_eq!(
        ok(
            "KEY\n",
            "local t = dotenv.edit(subject, {dialect='compose'}):get_all('KEY') return tostring(t[1] == null)"
        ),
        "true"
    );
    // Multi-line entries are flagged; \n escapes are not
    assert_eq!(
        ok(
            "A=\"x\ny\"\nB=\"x\\ny\"\nC='a\nb'\n",
            "local es = dotenv.edit(subject, {dialect='node'}):entries() return tostring(es[1].multiline) .. ',' .. tostring(es[2].multiline) .. ',' .. tostring(es[3].multiline)"
        ),
        "true,false,true"
    );
}

#[test]
fn bug_edit_get_all_ignores_expand_option() {
    // get_all on a cursor opened with expand = "earlier" still tells the caller to pass expand
    assert_eq!(
        ok(
            "A=${B}\nB=x\n",
            "local c = dotenv.edit(subject, {expand='earlier'}) local t = c:get_all('A') return tostring(t[1])"
        ),
        "x"
    );
}

#[test]
fn bug_edit_get_unrelated_key_fails_on_unresolvable_other_key() {
    // Reading GOOD should not require resolving an unrelated BAD key
    assert_eq!(
        ok(
            "GOOD=1\nBAD=${NOPE}\n",
            "return dotenv.edit(subject, {expand='earlier'}):get('GOOD')"
        ),
        "1"
    );
}

#[test]
fn edit_set_preserves_spacing_export_and_quotes() {
    // Docs example: keep indentation, export, spacing and trailing comment
    assert_eq!(
        ok(
            "# db\nexport HOST=db   # primary\nPORT=5432\n",
            r#"return dotenv.edit(subject):set("HOST", "db2 (new)"):set("TIMEOUT", 30):remove("PORT"):to_string()"#
        ),
        "# db\nexport HOST='db2 (new)'   # primary\nTIMEOUT=30\n"
    );
    assert_eq!(
        ok(
            "  export A=1 # c\n",
            "return dotenv.edit(subject):set('A', 'x y'):to_string()"
        ),
        "  export A='x y' # c\n"
    );
    // Explicit quote styles, and values that cannot be represented fail without change
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set('A', 'a b', {quote='double'}):to_string()"
        ),
        "A=\"a b\"\n"
    );
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set('A', 'a b', {quote='single'}):to_string()"
        ),
        "A='a b'\n"
    );
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set('A', '', {quote='unquoted'}):to_string()"
        ),
        "A=\n"
    );
    for (value, quote) in [
        ("a b", "unquoted"),
        ("x #y", "unquoted"),
        ("x", "backtick"),
        ("x\ny", "single"),
        ("x\0y", "auto"),
    ] {
        let script = format!(
            "local c = dotenv.edit(subject) local ok = pcall(function() c:set('A', {:?}, {{quote={:?}}}) end) return tostring(ok) .. '|' .. c:to_string()",
            value, quote
        );
        assert_eq!(
            ok("A=1\n", &script),
            "false|A=1\n",
            "value {value:?} quote {quote}"
        );
    }
    // Newline in double quotes is possible; dollar text is preserved as literal
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set('A', 'x\\ny', {quote='double'}):to_string()"
        ),
        "A=\"x\\ny\"\n"
    );
    assert_eq!(
        ok(
            "A=1\n",
            "local c = dotenv.edit(subject) c:set('A', 'a $B c') local out = c:to_string() local back = dotenv.parse(out) return out:gsub('\\n','') .. '|' .. back.A"
        ),
        "A='a $B c'|a $B c"
    );
    // Numbers, booleans and null (bare) values
    assert_eq!(
        ok(
            "A=x\n",
            "return dotenv.edit(subject):set('A', true):to_string()"
        ),
        "A=true\n"
    );
    assert_eq!(
        ok(
            "A=x\n",
            "return dotenv.edit(subject):set('A', 1.5):to_string()"
        ),
        "A=1.5\n"
    );
    err("A=x\n", "return dotenv.edit(subject):set('A', null)");
    assert_eq!(
        ok(
            "A=x\n",
            "return dotenv.edit(subject, {dialect='compose'}):set('A', null):to_string()"
        ),
        "A\n"
    );
    // Appending separates with a newline but keeps a missing final newline missing
    assert_eq!(
        ok("A=1", "return dotenv.edit(subject):set('B', 2):to_string()"),
        "A=1\nB=2"
    );
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set('B', 2):to_string()"
        ),
        "A=1\nB=2\n"
    );
    // A key that the dialect cannot spell is refused
    err("A=1\n", "return dotenv.edit(subject):set('B.C', 2)");
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject, {dialect='compose'}):set('B.C', 2):to_string()"
        ),
        "A=1\nB.C=2\n"
    );
}

#[test]
fn edit_set_duplicates_lines_and_option_validation() {
    let dup = "A=1\nB=2\nA=3\n";
    err(dup, "return dotenv.edit(subject):set('A', 9)");
    assert_eq!(
        ok(
            dup,
            "return dotenv.edit(subject):set('A', 9, {line=3}):to_string()"
        ),
        "A=1\nB=2\nA=9\n"
    );
    assert_eq!(
        ok(
            dup,
            "return dotenv.edit(subject):remove('A', {line=1}):to_string()"
        ),
        "B=2\nA=3\n"
    );
    err(dup, "return dotenv.edit(subject):set('A', 9, {line=2})");
    err("A=1\n", "return dotenv.edit(subject):set('A', 2, {line=2})");
    // Option validation (unknown keys, bad ranges, bad enums)
    for script in [
        "return dotenv.edit(subject):set('A', 2, {quote='bogus'})",
        "return dotenv.edit(subject):set('A', 2, {line=0})",
        "return dotenv.edit(subject):set('A', 2, {bogus=1})",
        "return dotenv.edit(subject):set('A', 2, 1)",
    ] {
        err("A=1\n", script);
    }
    // get_all with repeated unwrapped values works
    assert_eq!(
        ok(
            "A=1\nA=2\n",
            "local t = dotenv.edit(subject):get_all('A') return #t .. ':' .. tostring(t[1]) .. ':' .. tostring(t[2])"
        ),
        "2:1:2"
    );
}

#[test]
fn edit_set_raw_and_remove_edge_cases() {
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set_raw('A', '\"x y\"'):to_string()"
        ),
        "A=\"x y\"\n"
    );
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):set_raw('B', 'x'):to_string()"
        ),
        "A=1\nB=x\n"
    );
    assert_eq!(
        ok(
            "A=1\nB=2\nA=3\n",
            "return dotenv.edit(subject):set_raw('A', '9', {line=3}):to_string()"
        ),
        "A=1\nB=2\nA=9\n"
    );
    // Raw text must read back as exactly one value of the key
    for bad in ["\"x", "1\nB=2", " 2 ", "2 # c"] {
        let script = format!(
            "local c = dotenv.edit(subject) local ok = pcall(function() c:set_raw('A', {:?}) end) return tostring(ok) .. '|' .. c:to_string()",
            bad
        );
        assert_eq!(ok("A=1\n", &script), "false|A=1\n", "raw {bad:?}");
    }
    // Remove: absent errors, duplicates need line, last line without newline stays newline-free
    err("A=1\n", "return dotenv.edit(subject):remove('B')");
    assert_eq!(
        ok(
            "A=1",
            "return '[' .. dotenv.edit(subject):remove('A'):to_string() .. ']'"
        ),
        "[]"
    );
    assert_eq!(
        ok(
            "A=1\nB=2",
            "return dotenv.edit(subject):remove('B'):to_string()"
        ),
        "A=1"
    );
    assert_eq!(
        ok(
            "A=1\nB=2\n",
            "return dotenv.edit(subject):remove('B'):to_string()"
        ),
        "A=1\n"
    );
    assert_eq!(
        ok(
            "# lead\nA=1\nB=2\n",
            "return dotenv.edit(subject):remove('A'):to_string()"
        ),
        "# lead\nB=2\n"
    );
    // Options validation on remove
    err(
        "A=1\n",
        "return dotenv.edit(subject):remove('A', {bogus=1})",
    );
    err("A=1\n", "return dotenv.edit(subject):remove('A', {line=0})");
    assert_eq!(
        ok(
            "A=1\n",
            "return dotenv.edit(subject):remove('A', {quote='single'}):to_string()"
        ),
        ""
    );
}

#[test]
fn edit_roundtrip_bom_crlf_missing_newline_and_cursor_tostring() {
    // BOM, CRLF and quoting survive edits
    assert_eq!(
        ok(
            "\u{FEFF}A=1\r\nB=2\r\n",
            "return dotenv.edit(subject):set('A', 'x y'):to_string():gsub('\\r\\n', '<CRLF>')"
        ),
        "\u{FEFF}A='x y'<CRLF>B=2<CRLF>"
    );
    // Removing entries preserves CRLF
    assert_eq!(
        ok(
            "A=1\r\nB=2\r\n",
            "return dotenv.edit(subject):remove('A'):to_string():gsub('\\r\\n', '<CRLF>')"
        ),
        "B=2<CRLF>"
    );
    // Tostring(cursor) matches to_string
    assert_eq!(
        ok(
            "A=1\n",
            "local c = dotenv.edit(subject) return tostring(c) == c:to_string() and 'same' or 'diff'"
        ),
        "same"
    );
    // Untouched text round-trips byte-for-byte
    for d in [
        "A=1",
        "A=1\n\n# c\n",
        "\u{FEFF}A=\"x\r\ny\"\r\n",
        "  export A=1  # c\n",
    ] {
        assert_eq!(
            ok(
                d,
                "return dotenv.edit(subject):to_string() == subject and 'same' or 'diff'"
            ),
            "same",
            "doc {d:?}"
        );
    }
    // Open errors are prefixed and bad options are validated on open too
    err("A=1\rB=2\r", "return dotenv.edit(subject)");
    err("A=1\n", "return dotenv.edit(subject, {dialect='bogus'})");
    err("A=1\n", "return dotenv.edit(subject, {duplicates='bogus'})");
}

// ---------------------------------------------------------------------------
// Cardinality transitions: 0 <-> 1 <-> 2 for entry lists and key maps
// ---------------------------------------------------------------------------

#[test]
fn edit_and_to_string_cardinality_transitions() {
    // Entry list and file text: empty -> one -> two -> one -> empty
    assert_eq!(
        ok("", "return dotenv.edit(subject):set('A', 1):to_string()"),
        "A=1\n"
    );
    assert_eq!(
        ok(
            "",
            "local c = dotenv.edit(subject) c:set('A', 1) c:set('B', 2) return c:to_string()"
        ),
        "A=1\nB=2\n"
    );
    assert_eq!(
        ok(
            "",
            "local c = dotenv.edit(subject) local ok = {#c:keys()} c:set('A', 1) table.insert(ok, #c:keys()) c:set('B', 2) table.insert(ok, #c:keys()) c:remove('A') table.insert(ok, #c:keys()) c:remove('B') table.insert(ok, #c:keys()) return table.concat(ok, ',') .. '|' .. c:to_string()"
        ),
        "0,1,2,1,0|"
    );
    assert_eq!(
        ok(
            "",
            "local c = dotenv.edit(subject) c:set('A', 1) c:set('B', 2) c:remove('A') return c:to_string()"
        ),
        "B=2\n"
    );

    // Single-line file without a final newline: one -> two -> one -> empty
    assert_eq!(
        ok("A=1", "return dotenv.edit(subject):set('B', 2):to_string()"),
        "A=1\nB=2"
    );
    assert_eq!(
        ok(
            "A=1",
            "local c = dotenv.edit(subject) c:set('B', 2) c:remove('B') return c:to_string()"
        ),
        "A=1"
    );
    assert_eq!(
        ok("A=1", "return dotenv.edit(subject):remove('A'):to_string()"),
        ""
    );
    assert_eq!(
        ok(
            "A=1",
            "local c = dotenv.edit(subject) c:remove('A') c:set('B', 2) return c:to_string()"
        ),
        "B=2\n"
    );

    // CRLF and BOM survive 1 -> 2 -> 1 -> 0
    assert_eq!(
        ok(
            "A=1\r\n",
            "return dotenv.edit(subject):set('B', 2):to_string()"
        ),
        "A=1\r\nB=2\r\n"
    );
    assert_eq!(
        ok(
            "A=1\r\n",
            "local c = dotenv.edit(subject) c:set('B', 2) c:remove('A') return c:to_string()"
        ),
        "B=2\r\n"
    );
    assert_eq!(
        ok(
            "A=1\r\n",
            "local c = dotenv.edit(subject) c:set('B', 2) c:remove('A') c:remove('B') return c:to_string()"
        ),
        ""
    );
    assert_eq!(
        ok(
            "\u{FEFF}A=1",
            "return dotenv.edit(subject):set('B', 2):to_string()"
        ),
        "\u{FEFF}A=1\nB=2"
    );
    assert_eq!(
        ok(
            "\u{FEFF}A=1",
            "local c = dotenv.edit(subject) c:set('B', 2) c:remove('B') return c:to_string()"
        ),
        "\u{FEFF}A=1"
    );
    assert_eq!(
        ok(
            "\u{FEFF}A=1",
            "local c = dotenv.edit(subject) c:set('B', 2) c:remove('A') c:remove('B') return c:to_string()"
        ),
        "\u{FEFF}"
    );

    // Comments and bare-key maps keep their place across 0 -> 1 -> 2 -> 0/1
    assert_eq!(
        ok("# c", "return dotenv.edit(subject):set('A', 1):to_string()"),
        "# c\nA=1"
    );
    assert_eq!(
        ok(
            "# c",
            "local c = dotenv.edit(subject) c:set('A', 1) c:remove('A') return c:to_string()"
        ),
        "# c"
    );
    assert_eq!(
        ok(
            "A\n",
            "local c = dotenv.edit(subject, {dialect='compose'}) c:set('B', 2) return c:to_string()"
        ),
        "A\nB=2\n"
    );
    assert_eq!(
        ok(
            "A\n",
            "local c = dotenv.edit(subject, {dialect='compose'}) c:set('B', 2) c:remove('A') c:remove('B') return c:to_string()"
        ),
        ""
    );

    // Key-map serialization: 0, 1, 2 entries
    assert_eq!(ok("", "return '[' .. dotenv.to_string({}) .. ']'"), "[]");
    assert_eq!(ok("", "return dotenv.to_string({A='1'})"), "A=1\n");
    assert_eq!(
        ok("", "return dotenv.to_string({B='2', A='1'})"),
        "A=1\nB=2\n"
    );
    assert_eq!(
        ok(
            "",
            "local t = dotenv.parse(dotenv.to_string({B='2', A='1'})) return t.A .. '|' .. t.B"
        ),
        "1|2"
    );
}
