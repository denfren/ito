#![allow(dead_code)]

use mlua::Lua;

pub fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).expect("register null");
    crate::scripting::codec::register_array(&lua).expect("register table.array");
    crate::scripting::yaml::register(&lua).expect("register yaml");
    lua
}

pub fn eval(subject: &str, script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    lua.load(script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("eval failed: {e}\nscript:\n{script}"))
}

pub fn raises(subject: &str, script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    match lua.load(script).exec() {
        Ok(()) => panic!("expected an error\nscript:\n{script}"),
        Err(e) => e.to_string(),
    }
}

pub fn edited(subject: &str, body: &str) -> String {
    eval(
        subject,
        &format!("local c = yaml.edit(subject)\n{body}\nreturn c:to_string()"),
    )
}

pub fn cases(cases: &[(&str, &str, &str)]) {
    for (subject, body, want) in cases {
        let got = edited(subject, body);
        assert_eq!(&got, want, "subject {subject:?}\nbody: {body}");
    }
}
