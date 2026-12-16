use clap::{CommandFactory, Parser};
use ito::cli::ItoCli;
use ito::run::{self, Config, Engine, Outcome, RunError, Startup};

fn main() -> ! {
    let cli = ItoCli::parse();
    run::init_tracing(cli.common.verbose);
    run::main_with(async || run(cli).await)
}

async fn run(cli: ItoCli) -> Result<Outcome, RunError> {
    run::handle_info_flags(&cli.common, ItoCli::command())?;

    if cli.ai_skill_init {
        print!(include_str!("../ai-skill-bootstrap.md"));
        return Ok(Outcome::default());
    }

    let argv = cli.common.argv();
    let startup = Startup::begin(cli.common)?;
    let Some(script) = startup.script()? else {
        return Ok(Outcome::default());
    };

    let engine = Engine::build(&script, Config::ito(argv))?;

    engine.eval(&script).await?;
    Ok(Outcome::default())
}
