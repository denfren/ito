use crate::scripting::args::LuaExt;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicU8, Ordering};

use mlua::{Lua, Table, Value};

use super::def;

const AUTO: u8 = 0;
const ON: u8 = 1;
const OFF: u8 = 2;

const AUTO_ERR: u8 = 3;

static MODE: AtomicU8 = AtomicU8::new(AUTO);

static DETECT: AtomicU8 = AtomicU8::new(0);

pub fn reset() {
    MODE.store(AUTO, Ordering::Relaxed);
    DETECT.store(0, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    match MODE.load(Ordering::Relaxed) {
        ON => true,
        OFF => false,
        m => DETECT.load(Ordering::Relaxed) == 1 && detect(m == AUTO_ERR),
    }
}

pub fn enabled_stderr() -> bool {
    match MODE.load(Ordering::Relaxed) {
        ON => true,
        OFF => false,
        _ => DETECT.load(Ordering::Relaxed) == 1 && detect(true),
    }
}

pub fn enabled_for(tty: bool) -> bool {
    match MODE.load(Ordering::Relaxed) {
        ON => true,
        OFF => false,
        _ => DETECT.load(Ordering::Relaxed) == 1 && detect_with(tty),
    }
}

pub(crate) fn detect(stderr: bool) -> bool {
    let tty = if stderr {
        std::io::stderr().is_terminal()
    } else {
        std::io::stdout().is_terminal()
    };
    detect_with(tty)
}

fn detect_with(tty: bool) -> bool {
    if let Some(v) = std::env::var_os("CLICOLOR_FORCE")
        && v != "0"
    {
        return true;
    }
    if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if std::env::var_os("CLICOLOR").is_some_and(|v| v == "0") {
        return false;
    }
    tty
}

const COLORS: &[(&str, u8)] = &[
    ("black", 30),
    ("red", 31),
    ("green", 32),
    ("yellow", 33),
    ("blue", 34),
    ("magenta", 35),
    ("cyan", 36),
    ("white", 37),
];

const ATTRS: &[(&str, u8, u8)] = &[
    ("bold", 1, 22),
    ("dim", 2, 22),
    ("italic", 3, 23),
    ("underline", 4, 24),
    ("reverse", 7, 27),
    ("strike", 9, 29),
];

const SYMBOLS: &[(&str, &str, u8, &str)] = &[
    ("ok", "✔", 32, "[ok]"),
    ("fail", "✘", 31, "[fail]"),
    ("warn", "!", 33, "[warn]"),
    ("info", "ℹ", 36, "[info]"),
];

pub fn register(lua: &Lua, fmt: &Table, string: &Table) -> mlua::Result<()> {
    for &(name, code) in COLORS {
        def(fmt, string, name, style_fn(lua, code, 39)?)?;
        def(
            fmt,
            string,
            &format!("bright_{name}"),
            style_fn(lua, code + 60, 39)?,
        )?;

        def(
            fmt,
            string,
            &format!("bg_{name}"),
            style_fn(lua, code + 10, 49)?,
        )?;
        def(
            fmt,
            string,
            &format!("bg_bright_{name}"),
            style_fn(lua, code + 70, 49)?,
        )?;
    }

    for &(name, set, unset) in ATTRS {
        def(fmt, string, name, style_fn(lua, set, unset)?)?;
    }

    def(
        fmt,
        string,
        "if_color",
        lua.function("fmt.if_color", |_, (s, alt): (String, Option<String>)| {
            Ok(if enabled() {
                s
            } else {
                alt.unwrap_or_default()
            })
        })?,
    )?;
    def(
        fmt,
        string,
        "if_nocolor",
        lua.function("fmt.if_nocolor", |_, (s, alt): (String, Option<String>)| {
            Ok(if enabled() {
                alt.unwrap_or_default()
            } else {
                s
            })
        })?,
    )?;

    for &(name, glyph, code, plain) in SYMBOLS {
        fmt.set(
            name,
            lua.function(format!("fmt.{name}"), move |_, ()| {
                Ok(if enabled() {
                    format!("\u{1b}[{code}m{glyph}\u{1b}[39m")
                } else {
                    plain.to_string()
                })
            })?,
        )?;
    }

    fmt.set(
        "colors",
        lua.function("fmt.colors", |_, args: mlua::Variadic<Value>| {
            if args.len() > 1 {
                return Err(mlua::Error::runtime(format!(
                    "fmt.colors: expected at most 1 argument, got {}",
                    args.len()
                )));
            }
            match args.first() {
                None => {}
                Some(Value::Nil) => MODE.store(AUTO, Ordering::Relaxed),
                Some(Value::Boolean(true)) => MODE.store(ON, Ordering::Relaxed),
                Some(Value::Boolean(false)) => MODE.store(OFF, Ordering::Relaxed),
                Some(Value::String(s)) => match &*s.to_str()? {
                    "stdout" => MODE.store(AUTO, Ordering::Relaxed),
                    "stderr" => MODE.store(AUTO_ERR, Ordering::Relaxed),
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "fmt.colors: unknown stream {other:?}; \
                             expected \"stdout\" or \"stderr\""
                        )));
                    }
                },
                Some(other) => {
                    return Err(mlua::Error::runtime(format!(
                        "fmt.colors: expected a boolean, nil or a stream name, got {}",
                        other.type_name()
                    )));
                }
            }
            Ok(enabled())
        })?,
    )?;

    Ok(())
}

pub fn register_host(lua: &Lua, fmt: &Table) -> mlua::Result<()> {
    DETECT.store(1, Ordering::Relaxed);

    fmt.set(
        "is_tty",
        lua.function("fmt.is_tty", |_, stream: Option<String>| {
            Ok(match stream.as_deref().unwrap_or("stdout") {
                "stdout" => std::io::stdout().is_terminal(),
                "stderr" => std::io::stderr().is_terminal(),
                "stdin" => std::io::stdin().is_terminal(),
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "fmt.is_tty: unknown stream {other:?}; \
                         expected \"stdout\", \"stderr\" or \"stdin\""
                    )));
                }
            })
        })?,
    )?;

    Ok(())
}

fn style_fn(lua: &Lua, set: u8, unset: u8) -> mlua::Result<mlua::Function> {
    lua.function(
        "fmt.style",
        move |_, (s, args): (String, mlua::Variadic<Value>)| {
            let on = match args.as_slice() {
                [] => true,
                [Value::Nil] => false,
                [Value::Boolean(b)] => *b,
                [other] => {
                    return Err(mlua::Error::runtime(format!(
                        "expected a boolean, got {}",
                        other.type_name()
                    )));
                }
                _ => return Err(mlua::Error::runtime("expected at most 1 extra argument")),
            };
            Ok(if enabled() && on {
                format!("\u{1b}[{set}m{s}\u{1b}[{unset}m")
            } else {
                s
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::TEST_LOCK as LOCK;

    fn lua_with_styles() -> Lua {
        let lua = Lua::new();
        super::super::register(&lua).unwrap();
        lua
    }

    fn eval<T: mlua::FromLua>(lua: &Lua, src: &str) -> T {
        lua.load(src).eval().unwrap()
    }

    #[test]
    fn on_wraps_off_is_identity() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        assert!(!eval::<bool>(&lua, "return fmt.colors(false)"));
        assert_eq!(eval::<String>(&lua, r#"return ("x"):red()"#), "x");
        assert!(eval::<bool>(&lua, "return fmt.colors(true)"));
        assert_eq!(
            eval::<String>(&lua, r#"return ("x"):red()"#),
            "\u{1b}[31mx\u{1b}[39m"
        );

        assert_eq!(
            eval::<String>(&lua, r#"return fmt.red("x")"#),
            "\u{1b}[31mx\u{1b}[39m"
        );
    }

    #[test]
    fn auto_is_off_without_host_detection() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();

        assert!(!eval::<bool>(&lua, "return fmt.colors()"));
        assert!(!eval::<bool>(&lua, r#"return fmt.colors("stderr")"#));
        assert_eq!(eval::<String>(&lua, r#"return ("x"):green()"#), "x");
    }

    #[test]
    fn nil_resets_to_auto_and_bare_call_reads() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        lua.load("fmt.colors(true)").exec().unwrap();
        assert!(eval::<bool>(&lua, "return fmt.colors()"));
        assert!(eval::<bool>(&lua, "return fmt.colors()"));
        assert!(!eval::<bool>(&lua, "return fmt.colors(nil)"));
    }

    #[test]
    fn colors_rejects_bad_arguments() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        for src in [
            r#"fmt.colors("yes")"#,
            "fmt.colors(1)",
            "fmt.colors(true, false)",
        ] {
            assert!(lua.load(src).exec().is_err(), "{src}");
        }
    }

    #[test]
    fn nesting_keeps_both_styles() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        lua.load("fmt.colors(true)").exec().unwrap();
        assert_eq!(
            eval::<String>(&lua, r#"return ("x"):red():bold()"#),
            "\u{1b}[1m\u{1b}[31mx\u{1b}[39m\u{1b}[22m"
        );
    }

    #[test]
    fn bright_and_background_codes() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        lua.load("fmt.colors(true)").exec().unwrap();
        let cases = [
            (r#"("x"):bright_red()"#, "\u{1b}[91mx\u{1b}[39m"),
            (r#"("x"):bg_red()"#, "\u{1b}[41mx\u{1b}[49m"),
            (r#"("x"):bg_bright_white()"#, "\u{1b}[107mx\u{1b}[49m"),
            (r#"("x"):underline()"#, "\u{1b}[4mx\u{1b}[24m"),
        ];
        for (src, want) in cases {
            assert_eq!(
                eval::<String>(&lua, &format!("return {src}")),
                want,
                "{src}"
            );
        }
    }

    #[test]
    fn if_color_and_if_nocolor_pick_opposite_branches() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        let src = r#"return ("Y"):if_color("N") .. ("Y"):if_nocolor("N")"#;
        lua.load("fmt.colors(true)").exec().unwrap();
        assert_eq!(eval::<String>(&lua, src), "YN");
        lua.load("fmt.colors(false)").exec().unwrap();
        assert_eq!(eval::<String>(&lua, src), "NY");

        assert_eq!(eval::<String>(&lua, r#"return ("x"):if_color()"#), "");
        assert_eq!(eval::<String>(&lua, r#"return ("x"):if_nocolor()"#), "x");
    }

    #[test]
    fn symbols_follow_the_switch() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();
        lua.load("fmt.colors(true)").exec().unwrap();
        assert_eq!(
            eval::<String>(&lua, "return fmt.ok()"),
            "\u{1b}[32m✔\u{1b}[39m"
        );
        lua.load("fmt.colors(false)").exec().unwrap();
        assert_eq!(eval::<String>(&lua, "return fmt.ok()"), "[ok]");
        assert_eq!(eval::<String>(&lua, "return fmt.fail()"), "[fail]");
    }

    #[test]
    fn style_argument_semantics() {
        let _g = LOCK.lock().unwrap();
        reset();
        let lua = lua_with_styles();

        lua.load("fmt.colors(false)").exec().unwrap();
        assert_eq!(eval::<String>(&lua, r#"return ("x"):red(true)"#), "x");
        lua.load("fmt.colors(true)").exec().unwrap();
        assert_eq!(eval::<String>(&lua, r#"return ("x"):red(false)"#), "x");

        assert_eq!(eval::<String>(&lua, r#"local v; return ("x"):red(v)"#), "x");
        assert_eq!(
            eval::<String>(&lua, r#"return ("x"):red()"#),
            "\u{1b}[31mx\u{1b}[39m"
        );

        assert!(lua.load(r#"return ("x"):red(1)"#).exec().is_err());
    }

    #[test]
    fn detect_precedence() {
        let _g = LOCK.lock().unwrap();

        let saved: Vec<_> = ["CLICOLOR_FORCE", "NO_COLOR", "CLICOLOR"]
            .iter()
            .map(|k| (*k, std::env::var_os(k)))
            .collect();
        let clear = || {
            for (k, _) in &saved {
                unsafe { std::env::remove_var(k) };
            }
        };

        clear();
        assert!(detect_with(true));
        assert!(!detect_with(false));

        unsafe { std::env::set_var("NO_COLOR", "1") };
        assert!(!detect_with(true), "NO_COLOR disables");

        unsafe { std::env::set_var("CLICOLOR_FORCE", "1") };
        assert!(detect_with(false), "CLICOLOR_FORCE outranks NO_COLOR");

        clear();
        unsafe { std::env::set_var("CLICOLOR", "0") };
        assert!(!detect_with(true), "CLICOLOR=0 disables");

        clear();
        unsafe { std::env::set_var("CLICOLOR_FORCE", "0") };
        assert!(detect_with(true), "CLICOLOR_FORCE=0 does not disable");
        assert!(!detect_with(false), "CLICOLOR_FORCE=0 does not force");

        clear();
        unsafe { std::env::set_var("NO_COLOR", "") };
        assert!(detect_with(true), "empty NO_COLOR does not disable");
        assert!(!detect_with(false), "empty NO_COLOR still falls through");

        clear();
        for (k, v) in saved {
            if let Some(v) = v {
                unsafe { std::env::set_var(k, v) };
            }
        }
    }
}
