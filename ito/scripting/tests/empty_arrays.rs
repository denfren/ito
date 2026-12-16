use mlua::Lua;

use crate::scripting::Argv;

#[test]
fn empty_lists_are_arrays_in_every_module() {
    let _cwd = crate::scripting::CWD_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    let previous = std::env::current_dir().unwrap();
    std::env::set_current_dir(dir.path()).unwrap();

    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    crate::scripting::dotenv::register(&lua).unwrap();
    crate::scripting::re::register(&lua).unwrap();
    crate::scripting::fmt::register(&lua).unwrap();
    crate::scripting::rfs::register(&lua).unwrap();
    crate::scripting::argv::register(&lua, Argv::default()).unwrap();

    let src = r#"
local function enc(v) return json.to_string({a = v}) end
local results = {
  argv = enc(argv),
  fs_list = enc(fs.list("empty")),
  fs_glob = enc(fs.glob("*.nomatch")),
  walk_dirs = enc(fs.walk("empty")[1].dirs),
  walk_files = enc(fs.walk("empty")[1].files),
  find = enc(fs.finder("empty"):find()),
  grep = enc(fs.finder("empty"):grep("x")),
  grep_files = enc(fs.finder("empty"):grep_files("x")),
  re_find_all = enc(re.find_all("a", "b")),
  re_captures_all = enc(re.captures_all("a", "b")),
  lines = enc((""):lines()),
  yaml_parse = enc(yaml.parse("[]")),
  json_docs = enc(json.parse("[]", {documents = false})),
  json_select = enc(json.edit('{"a": []}'):select({"zz", any})),
  json_items = enc(json.edit('{"a": []}'):items({"a"})),
  json_keys = enc(json.edit('{"a": []}'):get({"a"}):keys()),
  json_trivia = enc(json.edit('{"a": []}'):trivia_inside({"a"})),
  toml_items = enc(toml.edit("a = []"):items({"a"})),
  yaml_items = enc(yaml.edit("a: []"):items({"a"})),
  yaml_fix_skipped = enc(yaml.edit("a: 1\n"):fix("trim_trailing_whitespace").skipped),
  hcl_items = enc(hcl.edit("a = []"):items({"a"})),
  dotenv_keys = enc(dotenv.edit(""):keys()),
  dotenv_entries = enc(dotenv.edit(""):entries()),
  dotenv_get_all = enc(dotenv.edit(""):get_all("X")),
}
for k, v in pairs(results) do
  if v ~= '{"a":[]}' then error(k .. " -> " .. v) end
end
"#;
    let result = lua.load(src).exec();
    let _ = std::env::set_current_dir(previous);
    result.unwrap();
}
