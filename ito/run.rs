use crate::scripting::args::LuaExt;
use std::path::{Path, PathBuf};

use crate::cli::{CommonArgs, ReportArgs};

use crate::scripting::{self as sl, Argv, Vfs};

pub struct RunError {
    pub code: i32,
    pub message: String,
}

impl RunError {
    pub fn script(message: String) -> Self {
        Self { code: 3, message }
    }
}

impl From<String> for RunError {
    fn from(message: String) -> Self {
        Self { code: 2, message }
    }
}

impl From<mlua::Error> for RunError {
    fn from(e: mlua::Error) -> Self {
        Self {
            code: 2,
            message: e.to_string(),
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Outcome {
    pub exit_code: bool,

    pub changed: bool,
}

impl Outcome {
    pub fn code(self) -> i32 {
        if self.exit_code && self.changed { 1 } else { 0 }
    }
}

pub fn main_with<F>(body: F) -> !
where
    F: AsyncFnOnce() -> Result<Outcome, RunError>,
{
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("failed to start async runtime: {e}");
            std::process::exit(2);
        }
    };
    let local = tokio::task::LocalSet::new();
    match local.block_on(&runtime, body()) {
        Ok(outcome) => std::process::exit(outcome.code()),
        Err(e) => {
            if !e.message.is_empty() {
                tracing::error!("{}", e.message);
            }
            std::process::exit(e.code);
        }
    }
}

pub struct Startup {
    common: CommonArgs,
    invocation_dir: PathBuf,

    pub working_dir: PathBuf,
}

pub fn handle_info_flags(common: &CommonArgs, command: clap::Command) -> Result<(), RunError> {
    if let Some(topic) = &common.doc {
        let topic = if topic.is_empty() {
            None
        } else {
            Some(topic.as_str())
        };

        crate::help::doc(
            command.get_name(),
            topic,
            common.doc_plain,
            common.doc_no_pager,
        )?;
        std::process::exit(0);
    }

    if let Some(shell) = common.completion {
        let mut command = command;
        let name = command.get_name().to_string();
        clap_complete::generate(
            clap_complete::Shell::from(shell),
            &mut command,
            name,
            &mut std::io::stdout(),
        );
        std::process::exit(0);
    }

    Ok(())
}

impl Startup {
    pub fn begin(common: CommonArgs) -> Result<Self, RunError> {
        let invocation_dir = std::env::current_dir().map_err(|e| format!("getcwd: {e}"))?;

        for dir in &common.directory {
            std::env::set_current_dir(dir).map_err(|e| format!("-C {}: {e}", dir.display()))?;
            let dir = dir.display();
            tracing::debug!(%dir, "Changed CWD");
        }
        let working_dir = std::env::current_dir().map_err(|e| format!("getcwd: {e}"))?;

        Ok(Self {
            common,
            invocation_dir,
            working_dir,
        })
    }

    pub fn script(&self) -> Result<Option<Script>, RunError> {
        let Some(arg) = self.common.script() else {
            tracing::debug!("No script specified");
            list_available_scripts(&self.working_dir, &self.program_name());
            return Ok(None);
        };

        let path = self.invocation_dir.join(arg);
        if !path.is_file() {
            return Err(format!("no script at '{}'", path.display()).into());
        }
        Ok(Some(Script::file(&path, &self.working_dir)?))
    }

    fn program_name(&self) -> String {
        std::env::args()
            .next()
            .as_deref()
            .map(Path::new)
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "ito".to_string())
    }
}

pub struct Script {
    label: String,

    source: String,

    require_root: PathBuf,

    abs_path: PathBuf,

    vfs_root: PathBuf,

    chunk_name: String,
}

impl Script {
    fn file(path: &Path, vfs_root: &Path) -> Result<Self, RunError> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("script read error {}: {e}", path.display()))?;

        let abs = std::fs::canonicalize(abs_from(vfs_root, path))
            .unwrap_or_else(|_| abs_from(vfs_root, path));
        let require_root = abs
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| vfs_root.to_path_buf());

        let chunk_name = format!("@{}", abs.with_extension("").display());
        Ok(Self {
            label: path.display().to_string(),
            source: comment_out_shebang(source),
            require_root,
            abs_path: abs,
            vfs_root: vfs_root.to_path_buf(),
            chunk_name,
        })
    }

    pub fn vfs_root(&self) -> &Path {
        &self.vfs_root
    }

    pub fn abs_path(&self) -> &Path {
        &self.abs_path
    }

    pub fn require_root(&self) -> &Path {
        &self.require_root
    }
}

fn remove_random(lua: &mlua::Lua) -> Result<(), RunError> {
    let math: mlua::Table = lua.globals().get("math")?;
    math.raw_remove("random")?;
    math.raw_remove("randomseed")?;
    Ok(())
}

fn add_getenv(lua: &mlua::Lua) -> Result<(), RunError> {
    let os: mlua::Table = lua.globals().get("os")?;
    let getenv = lua.function("os.getenv", |_, name: String| Ok(std::env::var(name).ok()))?;
    os.raw_set("getenv", getenv)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fs {
    Rooted,

    Host,
}

pub struct Config {
    pub fs: Fs,

    pub host_io: bool,

    pub ambient: bool,

    pub print: bool,

    pub argv: Argv,
}

impl Config {
    pub fn ied(quiet: bool, report: &ReportArgs, argv: Argv) -> Self {
        Self {
            fs: Fs::Rooted,
            host_io: false,
            ambient: false,
            print: !(quiet || report.diff || report.changed),
            argv,
        }
    }

    pub fn ito(argv: Argv) -> Self {
        Self {
            fs: Fs::Host,
            host_io: true,
            ambient: true,
            print: true,
            argv,
        }
    }
}

pub struct Engine {
    lua: mlua::Lua,

    vfs: Option<Vfs>,

    tasks: Option<sl::task::Tasks>,
}

impl Engine {
    pub fn build(script: &Script, config: Config) -> Result<Self, RunError> {
        let lua = mlua::Lua::new();

        sl::require::register(&lua, script.require_root.clone())?;

        sl::null::register(&lua)?;
        sl::codec::register_array(&lua)?;
        sl::path::register(&lua)?;
        sl::json::register(&lua)?;
        sl::hcl::register(&lua)?;
        sl::toml::register(&lua)?;
        sl::dotenv::register(&lua)?;
        sl::yaml::register(&lua)?;
        sl::re::register(&lua)?;
        sl::time::register(&lua)?;

        sl::hash::register(&lua)?;
        sl::encoding::register(&lua)?;

        sl::ansible::register(&lua)?;
        sl::ito::register(&lua, env!("CARGO_PKG_VERSION"))?;
        sl::log::register(&lua)?;

        sl::print::register(&lua, config.print)?;

        sl::fmt::ansi::reset();
        sl::print::reset();
        sl::fmt::register(&lua)?;

        sl::cli::register(&lua, &config.argv.0)?;
        sl::argv::register(&lua, config.argv)?;

        let vfs = match config.fs {
            Fs::Rooted => {
                let vfs = Vfs::new(script.vfs_root())?;
                sl::vfs::register(&lua, &vfs)?;
                Some(vfs)
            }
            Fs::Host => {
                sl::rfs::register(&lua)?;
                None
            }
        };

        let tasks = if config.host_io {
            add_getenv(&lua)?;

            sl::ito::register_host_paths(
                &lua,
                script.require_root().to_path_buf(),
                script.abs_path().to_path_buf(),
            )?;

            sl::ito::register_host_slug(&lua)?;

            sl::hash::register_host_files(&lua)?;

            sl::ansible::register_host(&lua)?;

            sl::io::register(&lua)?;

            sl::time::register_host_time(&lua)?;

            sl::fmt::register_host(&lua)?;
            sl::proc::register(&lua)?;

            sl::ito::register_host_pid(&lua)?;
            sl::ssh::register(&lua)?;
            sl::aws::register(&lua)?;

            sl::http::register(&lua)?;

            sl::ui::register(&lua)?;

            sl::chan::register(&lua)?;
            Some(sl::task::register(&lua)?)
        } else {
            None
        };

        if !config.ambient {
            lua.globals().raw_remove("os")?;
            remove_random(&lua)?;
        }

        match config.fs {
            Fs::Rooted => sl::j2::register(
                &lua,
                vfs.as_ref().expect("a rooted fs built a VFS just above"),
            )?,
            Fs::Host => sl::j2::register_host(&lua)?,
        }

        lua.sandbox(true)?;

        Ok(Self { lua, vfs, tasks })
    }
}

impl Engine {
    pub async fn eval(&self, script: &Script) -> Result<mlua::Value, RunError> {
        let result = self.eval_inner(script).await;

        sl::ui::progress::teardown();
        result
    }

    async fn eval_inner(&self, script: &Script) -> Result<mlua::Value, RunError> {
        let fail = |e: mlua::Error| match sl::cli::exit_code(&e) {
            Some(code) => RunError {
                code,
                message: String::new(),
            },
            None => {
                let (message, traceback) = describe_script_error(&e);
                match traceback {
                    Some(traceback) => {
                        tracing::debug!("script error in {}\n{traceback}", script.label)
                    }
                    None => tracing::debug!("script error in {}", script.label),
                }
                RunError::script(message)
            }
        };

        let chunk_value: mlua::Value = self
            .lua
            .load(&script.source)
            .set_name(script.chunk_name.clone())
            .call_async(())
            .await
            .map_err(fail)?;

        let answer = match self.lua.globals().get::<mlua::Function>("main") {
            Ok(main_fn) => main_fn.call_async::<mlua::Value>(()).await.map_err(fail)?,
            Err(_) => chunk_value,
        };

        if let Some(tasks) = &self.tasks {
            tasks.drain().await.map_err(fail)?;
        }

        if sl::print::pipe_broken() {
            return Err(RunError {
                code: sl::print::SIGPIPE_EXIT,
                message: String::new(),
            });
        }
        Ok(answer)
    }

    pub fn vfs(&self) -> Option<&Vfs> {
        self.vfs.as_ref()
    }
}

fn describe_script_error(e: &mlua::Error) -> (String, Option<String>) {
    match e {
        mlua::Error::CallbackError { traceback, cause } => {
            let (message, inner) = describe_script_error(cause);

            (message, inner.or_else(|| Some(traceback.clone())))
        }
        mlua::Error::WithContext { context, cause } => {
            let (message, traceback) = describe_script_error(cause);
            (format!("{context}: {message}"), traceback)
        }
        mlua::Error::RuntimeError(text) => split_traceback(text),

        other => split_traceback(&other.to_string()),
    }
}

fn split_traceback(text: &str) -> (String, Option<String>) {
    match text.find("\nstack traceback:") {
        Some(at) => (
            text[..at].trim_end().to_string(),
            Some(text[at + 1..].trim_end().to_string()),
        ),
        None => (text.trim_end().to_string(), None),
    }
}

pub fn emit_reports(vfs: &Vfs, report: &ReportArgs) -> Result<Outcome, RunError> {
    let changed = vfs.changed().map_err(|e| format!("changed: {e}"))?;

    use std::io::Write;

    let werr = |what: &str, e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            RunError {
                code: sl::print::SIGPIPE_EXIT,
                message: String::new(),
            }
        } else {
            RunError::from(format!("write {what}: {e}"))
        }
    };
    let mut out = std::io::stdout().lock();
    if report.changed {
        for path in &changed {
            writeln!(out, "{path}").map_err(|e| werr("changed", e))?;
        }
    }
    if report.diff {
        write!(out, "{}", vfs.diff().map_err(|e| format!("diff: {e}"))?)
            .map_err(|e| werr("diff", e))?;
    }

    Ok(Outcome {
        exit_code: report.exit_code,
        changed: !changed.is_empty(),
    })
}

pub fn flush_writes(vfs: &Vfs, report: &ReportArgs) -> Result<(), RunError> {
    if report.write {
        vfs.flush()?;
    }
    Ok(())
}

pub fn init_tracing(verbosity: u8) {
    use tracing_subscriber::EnvFilter;

    let from_env = |var: &str| -> Option<EnvFilter> {
        let text = std::env::var(var).ok()?;
        match EnvFilter::try_new(&text) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("warning: ignoring invalid {var}={text:?}: {e}");
                None
            }
        }
    };
    let filter = from_env("ITO_LOG")
        .or_else(|| from_env("RUST_LOG"))
        .unwrap_or_else(|| {
            let level = match verbosity {
                0 => "info",
                1 => "debug",
                _ => "trace",
            };

            EnvFilter::new(format!("warn,rustls_platform_verifier=off,ito={level}"))
        });
    let ansi = sl::fmt::ansi::detect(true);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(|| sl::ui::progress::SuspendedStderr)
        .with_ansi(ansi)
        .with_target(false)
        .without_time()
        .try_init()
        .ok();
}

fn list_available_scripts(root: &Path, program: &str) {
    use std::collections::BTreeSet;

    let mut paths: BTreeSet<String> = BTreeSet::new();

    for subdir in &["", "ito", ".ito"] {
        let Ok(entries) = std::fs::read_dir(root.join(subdir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let fname = fname.to_string_lossy();

            if fname.starts_with('.') || !entry.path().is_file() {
                continue;
            }
            if fname.ends_with(".lua") || fname.ends_with(".luau") {
                let prefix = if subdir.is_empty() {
                    "./".to_string()
                } else {
                    format!("{subdir}/")
                };
                paths.insert(format!("{prefix}{fname}"));
            }
        }
    }

    if paths.is_empty() {
        println!("No scripts found in {}.", root.display());
        println!("Write one and run it by path, e.g. `{program} ./build.luau`.");
    } else {
        println!("Scripts in {}:", root.display());
        for path in &paths {
            println!("  {program} {path}");
        }
    }
    println!();
    println!(
        "Run `{program} --help` for CLI usage, `{program} --doc` for scripting documentation."
    );
}

fn abs_from(base: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn comment_out_shebang(mut source: String) -> String {
    if source.starts_with("#!") {
        source.replace_range(..2, "--");
    }
    source
}

#[cfg(test)]
mod script_error_tests {
    use super::*;

    #[test]
    fn runtime_error_drops_the_traceback() {
        let e = mlua::Error::RuntimeError(
            "x.luau:3: boom\nstack traceback:\n\tx.luau:3: in main".into(),
        );
        let (message, traceback) = describe_script_error(&e);
        assert_eq!(message, "x.luau:3: boom");
        assert_eq!(
            traceback.as_deref(),
            Some("stack traceback:\n\tx.luau:3: in main")
        );
    }

    #[test]
    #[allow(clippy::arc_with_non_send_sync)]
    fn callback_error_reports_its_cause() {
        let e = mlua::Error::CallbackError {
            traceback: "stack traceback:\n\t[C]: in ?".into(),
            cause: std::sync::Arc::new(mlua::Error::RuntimeError("no terminal to ask".into())),
        };
        let (message, traceback) = describe_script_error(&e);
        assert_eq!(message, "no terminal to ask");
        assert_eq!(traceback.as_deref(), Some("stack traceback:\n\t[C]: in ?"));
    }

    #[test]
    fn plain_message_has_no_traceback() {
        let (message, traceback) =
            describe_script_error(&mlua::Error::RuntimeError("plain".into()));
        assert_eq!(message, "plain");
        assert!(traceback.is_none());
    }
}
