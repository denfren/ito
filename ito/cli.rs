use std::path::PathBuf;

use clap::{Args, Parser, ValueEnum};

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl From<Shell> for clap_complete::Shell {
    fn from(s: Shell) -> Self {
        match s {
            Shell::Bash => clap_complete::Shell::Bash,
            Shell::Zsh => clap_complete::Shell::Zsh,
            Shell::Fish => clap_complete::Shell::Fish,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct CommonArgs {
    #[arg(
        short = 'v',
        long = "verbose",
        action = clap::ArgAction::Count,
        global = true,
        help = "Increase log verbosity (-v debug, -vv trace; default: info). Logs go to stderr; ITO_LOG/RUST_LOG override. -v also logs the stack traceback of a script error.",
    )]
    pub verbose: u8,

    #[arg(
        short = 'C',
        long = "directory",
        value_name = "DIR",
        action = clap::ArgAction::Append,
        global = true,
        help = "Change to DIR before doing anything else (what `fs` paths resolve against; the `fs` root under ied). Repeatable; each is relative to the previous one. SCRIPT is still resolved against the directory you invoked from.",
    )]
    pub directory: Vec<PathBuf>,

    #[arg(long = "doc", value_name = "TOPIC", num_args = 0..=1, default_missing_value = "")]
    pub doc: Option<String>,

    #[arg(long = "doc-plain", requires = "doc")]
    pub doc_plain: bool,

    #[arg(long = "doc-no-pager", requires = "doc")]
    pub doc_no_pager: bool,

    #[arg(long = "completion", value_name = "SHELL", value_enum)]
    pub completion: Option<Shell>,

    #[arg(
        value_name = "SCRIPT",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub script_and_args: Vec<String>,
}

#[derive(Args, Debug, Clone, Default)]
pub struct ReportArgs {
    #[arg(
        short = 'w',
        long = "write",
        display_order = 0,
        help = "Apply the buffered writes to disk after the script returns. Without it nothing is written, so a run is a preview by default."
    )]
    pub write: bool,

    #[arg(
        short = 'd',
        long = "diff",
        display_order = 1,
        help = "Print a unified diff of buffered writes against disk (to stdout). Implies -q. Mutually exclusive with --list-changed."
    )]
    pub diff: bool,

    #[arg(
        short = 'l',
        long = "list-changed",
        display_order = 2,
        conflicts_with = "diff",
        help = "Print the script-visible path of each changed file (to stdout). Implies -q. Mutually exclusive with --diff."
    )]
    pub changed: bool,

    #[arg(
        short = 'e',
        long = "exit-code",
        display_order = 4,
        help = "Exit 1 if there were changes, 0 if none (2 still means error). Like `git diff --exit-code`."
    )]
    pub exit_code: bool,
}

#[derive(Parser, Debug)]
#[command(
    name = "ied",
    override_usage = "ied [OPTIONS] [SCRIPT [ARGS]...]",
    version,
    about = "Edit files reproducibly with a restricted Luau script",
    long_about = "Edit files reproducibly with a restricted Luau script.\n\n\
        The script's `fs` is rooted at the working directory (see -C). Writes are buffered rather than applied, and nothing reaches disk \
        unless you pass --write: by default a run is a preview, which is what \
        makes it safe to use as a linter or config check. Use --diff, \
        --list-changed and --exit-code to inspect the pending changes, in any \
        combination with --write.\n\n\
        A run depends only on the working directory's state and the script, so \
        anything ambient is absent: the clock, the environment, commands, \
        the network, and paths outside the working directory. Use `ito` for \
        those."
)]
pub struct IedCli {
    #[command(flatten)]
    pub common: CommonArgs,

    #[command(flatten, next_help_heading = "Output")]
    pub report: ReportArgs,

    #[arg(
        short = 'q',
        long = "quiet",
        help_heading = "Output",
        display_order = 3,
        help = "Silence the script's print() output. Implied by --diff and --list-changed."
    )]
    pub quiet: bool,
}

#[derive(Parser, Debug)]
#[command(
    name = "ito",
    override_usage = "ito [OPTIONS] [SCRIPT [ARGS]...]",
    version,
    about = "Run a Luau script",
    long_about = "Run a Luau script.\n\n\
        Relative `fs` paths \
        resolve against the working directory (see -C), absolute paths and \
        `..` reach outside it, and traversals report absolute paths. \
        Writes go to disk as they happen, not at the end: this run can also \
        spawn subprocesses, and buffering writes they cannot see would be a \
        promise that a single `process` call breaks. Because nothing is held \
        back there is nothing to preview, so the --write/--diff/--list-changed \
        flags do not exist here.\n\n\
        It can run local commands (proc), run them remotely (ssh), query AWS \
        (aws), and overlap any of that concurrently (task), passing values between tasks \
        over channels (chan).\n\n\
        Flags go before SCRIPT; everything after it is the script's own, so a \
        `#!/usr/bin/env -S ito` script owns its whole command line.\n\n\
        Use `ied` for reproducible, previewable edits."
)]
pub struct ItoCli {
    #[command(flatten)]
    pub common: CommonArgs,

    #[arg(long = "ai-skill-init")]
    pub ai_skill_init: bool,
}

impl CommonArgs {
    pub fn script(&self) -> Option<&str> {
        self.script_and_args.first().map(String::as_str)
    }

    pub fn argv(&self) -> crate::scripting::Argv {
        crate::scripting::Argv(self.script_and_args.iter().skip(1).cloned().collect())
    }
}
