use clap::{CommandFactory, Parser};
use ito::cli::IedCli;
use ito::run::{self, Config, Engine, Outcome, RunError, Startup};

fn main() -> ! {
    let cli = IedCli::parse();
    run::init_tracing(cli.common.verbose);
    run::main_with(async || run(cli).await)
}

async fn run(cli: IedCli) -> Result<Outcome, RunError> {
    run::handle_info_flags(&cli.common, IedCli::command())?;

    let argv = cli.common.argv();
    let startup = Startup::begin(cli.common)?;
    let Some(script) = startup.script()? else {
        return Ok(Outcome::default());
    };

    let engine = Engine::build(&script, Config::ied(cli.quiet, &cli.report, argv))?;

    engine.eval(&script).await?;

    let vfs = engine
        .vfs()
        .expect("ied buffers writes, so a VFS was built");
    let outcome = run::emit_reports(vfs, &cli.report)?;
    run::flush_writes(vfs, &cli.report)?;
    Ok(outcome)
}
