use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use mlua::Lua;

const DIALECTS: [&str; 5] = ["strict", "compose", "node", "systemd", "posix"];

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::dotenv::register(&lua).unwrap();
    lua
}

fn files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().unwrap() != "README.md" {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

const PROBE: &str = r#"
local out = {}
local function say(s) table.insert(out, (s:gsub("\n", "\\n"))) end
local function edit(t) return dotenv.edit(t, {dialect = dialect}) end

local ok, c = pcall(edit, text)
if not ok then
  say("refused: " .. tostring(c):gsub("^runtime error: ", ""):gsub("\nstack traceback.*", ""))
  return table.concat(out, "\n")
end
if c:to_string() ~= text then say("BAD round trip changed the text") end
local ents = c:entries()
say("parses: " .. #ents .. " entries")

local offs, pos = {1}, 1
while true do
  local nl = text:find("\n", pos, true)
  if not nl then break end
  pos = nl + 1
  table.insert(offs, pos)
end

for i, e in ents do
  local nxt = ents[i + 1]
  local lo = offs[e.line]
  local hi = nxt and (offs[nxt.line] - 1) or #text
  local function check(kind, fn)
    local cur = edit(text)
    local okE, err = pcall(fn, cur)
    if not okE then
      say("edit refused: " .. kind .. " " .. e.key .. " line " .. e.line .. ": "
        .. tostring(err):gsub("^runtime error: ", ""):gsub("\nstack traceback.*", ""))
      return
    end
    local res = cur:to_string()
    local head, tail = text:sub(1, lo - 1), text:sub(hi + 1)
    local inside = res:sub(1, #head) == head and (#tail == 0 or res:sub(-#tail) == tail)
      and #res >= #head + #tail
    if kind == "remove" then inside = inside and #res < #text end
    -- Removing the last entry of a file without a final newline takes the
    -- newline before it too, so the file still ends without one.
    if kind == "remove" and not nxt and text:sub(-1) ~= "\n" and lo > 1 then
      inside = res == head:gsub("\r?\n$", "")
    end
    if not inside then say("BAD " .. kind .. " " .. e.key .. " line " .. e.line .. " touched bytes outside its entry") end
    if not pcall(edit, res) then say("BAD " .. kind .. " " .. e.key .. " line " .. e.line .. " left text that does not parse") end
  end
  local sel = {line = e.line}
  check("set-same", function(cur) if e.value ~= nil then cur:set(e.key, e.value, sel) end end)
  check("set-nasty", function(cur) cur:set(e.key, "a b #c $d 'q' \"dq\" \\ end", sel) end)
  check("set-empty", function(cur) cur:set(e.key, "", sel) end)
  check("remove", function(cur) cur:remove(e.key, sel) end)
end

local cur = edit(text)
local okA, errA = pcall(function() cur:set("NEW_KEY", "new value") end)
if okA then
  if text:sub(-1) == "\n" and cur:to_string():sub(1, #text) ~= text then say("BAD append changed the original text") end
else
  say("append refused: " .. tostring(errA):gsub("^runtime error: ", ""):gsub("\nstack traceback.*", ""))
end
return table.concat(out, "\n")
"#;

#[test]
fn every_fixture_in_every_dialect() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dotenv");
    let all = files(&root);
    assert!(all.len() >= 30, "fixtures went missing: {}", all.len());
    let mut report = String::new();
    let mut broken = Vec::new();
    for path in &all {
        let name = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(path).unwrap();
        for d in DIALECTS {
            let lua = lua();
            lua.globals()
                .set("text", lua.create_string(&bytes).unwrap())
                .unwrap();
            lua.globals().set("dialect", d).unwrap();
            let out: String = lua
                .load(PROBE)
                .eval()
                .unwrap_or_else(|e| panic!("{name} [{d}]: {e}"));

            writeln!(report, "{name} [{d}]").unwrap();
            for line in out.lines() {
                writeln!(report, "  {line}").unwrap();
                if line.starts_with("BAD") {
                    broken.push(format!("{name} [{d}]: {line}"));
                }
            }
        }
    }
    assert!(
        broken.is_empty(),
        "invariants broken:\n{}",
        broken.join("\n")
    );
    insta::assert_snapshot!("dotenv_fixtures", report);
}
