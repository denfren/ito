use crate::scripting::args::LuaExt;

pub fn register(lua: &mlua::Lua, current: &'static str) -> mlua::Result<()> {
    let module = lua.create_table()?;

    module.set(
        "version_check",
        lua.function("ito.version_check", move |_, req: mlua::Value| {
            let mlua::Value::String(req) = req else {
                return Err(mlua::Error::runtime(format!(
                    "ito.version_check: expected a string, got {}",
                    req.type_name()
                )));
            };
            version_check(&req.to_str()?, current).map_err(mlua::Error::runtime)
        })?,
    )?;

    lua.globals().set("ito", module)?;
    Ok(())
}

pub fn register_host_paths(
    lua: &mlua::Lua,
    root: std::path::PathBuf,
    script: std::path::PathBuf,
) -> mlua::Result<()> {
    let module: mlua::Table = lua.globals().get("fs")?;

    let root_string = root.to_string_lossy().into_owned();
    module.set(
        "require_root",
        lua.function("ito.require_root", move |_, ()| Ok(root_string.clone()))?,
    )?;

    let script_string = script.to_string_lossy().into_owned();
    module.set(
        "script",
        lua.function("ito.script", move |_, ()| Ok(script_string.clone()))?,
    )?;

    module.set(
        "require_dir",
        lua.function("ito.require_dir", |lua, ()| {
            let Some(chunk) = lua.inspect_stack(1, |d| d.source().source.map(|s| s.to_string()))
            else {
                return Ok(None);
            };
            Ok(chunk.and_then(|c| chunk_dir(&c)))
        })?,
    )?;

    Ok(())
}

pub fn register_host_pid(lua: &mlua::Lua) -> mlua::Result<()> {
    let module: mlua::Table = lua.globals().get("proc")?;

    module.set(
        "pid",
        lua.function("proc.pid", |_, ()| Ok(std::process::id()))?,
    )?;
    Ok(())
}

pub fn register_host_slug(lua: &mlua::Lua) -> mlua::Result<()> {
    let module: mlua::Table = lua.globals().get("ito")?;
    module.set(
        "slug",
        lua.function("ito.slug", |_, ()| {
            Ok(names::Generator::default()
                .next()
                .expect("names::Generator never returns None"))
        })?,
    )?;
    Ok(())
}

fn chunk_dir(chunk_name: &str) -> Option<String> {
    let path = std::path::Path::new(chunk_name.strip_prefix('@')?);
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
}

fn version_check(req: &str, current: &str) -> Result<(), String> {
    let version = semver::Version::parse(current).map_err(|e| {
        format!("ito.version_check: internal: bad running version {current:?}: {e}")
    })?;
    let requirement = semver::VersionReq::parse(req).map_err(|e| {
        format!("ito.version_check: {req:?} is not a valid version requirement: {e}")
    })?;
    if requirement.matches(&version) {
        Ok(())
    } else {
        Err(format!(
            "ito.version_check: this script requires ito {req} (compatible with \
             {requirement}), but the running ito is {current}; \
             upgrade ito or relax the requirement",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_within_leading_nonzero_matches() {
        assert!(version_check("0.2.1", "0.2.1").is_ok());
        assert!(version_check("0.2.1", "0.2.9").is_ok());
        assert!(version_check("0.2", "0.2.5").is_ok());
    }

    #[test]
    fn caret_rejects_breaking_bumps() {
        assert!(version_check("0.2.1", "0.3.0").is_err());
        assert!(version_check("0.2.1", "0.2.0").is_err());
        assert!(version_check("0.2.1", "1.0.0").is_err());
        assert!(version_check("1.2.3", "2.0.0").is_err());
    }

    #[test]
    fn one_x_series_allows_forward_minor() {
        assert!(version_check("1.2.3", "1.2.3").is_ok());
        assert!(version_check("1.2.3", "1.9.0").is_ok());
        assert!(version_check("1.2.3", "1.2.2").is_err());
    }

    #[test]
    fn explicit_requirement_strings() {
        assert!(version_check(">=0.2, <0.4", "0.3.0").is_ok());
        assert!(version_check(">=0.2, <0.4", "0.4.0").is_err());
        assert!(version_check("^0.2.1", "0.2.9").is_ok());
    }

    #[test]
    fn invalid_requirement_is_an_error() {
        assert!(version_check("not-a-version", "0.1.0").is_err());
    }

    #[test]
    fn chunk_dir_is_the_parent_of_the_named_path() {
        assert_eq!(
            chunk_dir("@/proj/sub/lib").as_deref(),
            Some("/proj/sub"),
            "extension-stripped chunk name"
        );
        assert_eq!(chunk_dir("@/proj/main.luau").as_deref(), Some("/proj"));
    }

    #[test]
    fn chunk_dir_declines_chunks_that_name_no_file() {
        assert_eq!(chunk_dir("=<label>"), None);

        assert_eq!(chunk_dir("@main"), None);
    }

    #[test]
    fn version_check_requires_a_string() {
        let lua = mlua::Lua::new();
        register(&lua, "0.10.0").unwrap();
        let err = lua.load("ito.version_check(0.10)").exec().unwrap_err();
        assert!(err.to_string().contains("expected a string"), "{err}");
        lua.load(r#"ito.version_check("0.10")"#).exec().unwrap();
    }

    #[test]
    fn host_paths_land_on_fs_and_pid_on_proc() {
        let lua = mlua::Lua::new();
        lua.globals()
            .set("fs", lua.create_table().unwrap())
            .unwrap();
        lua.globals()
            .set("proc", lua.create_table().unwrap())
            .unwrap();
        register_host_paths(&lua, "/r".into(), "/r/main.luau".into()).unwrap();
        register_host_pid(&lua).unwrap();
        lua.load(
            r#"
            assert(fs.require_root() == "/r")
            assert(fs.script() == "/r/main.luau")
            assert(proc.pid() > 0)
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn error_message_mentions_both_versions() {
        let err = version_check("0.3.0", "0.2.1").unwrap_err();
        assert!(err.contains("0.3.0"), "{err}");
        assert!(err.contains("0.2.1"), "{err}");
    }
}
