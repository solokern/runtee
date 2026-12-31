//! `runtee -- cargo test`: a short summary for the reader, the full log on disk.

#![forbid(unsafe_code)]

mod args;
mod commands;
mod config;
mod exit;
mod json;
mod output;
mod text;

use args::Command;
use exit::Failure;
use std::process::ExitCode;

const HELP: &str = include_str!("../assets/help.txt");
const AGENT_GUIDE: &str = include_str!("../assets/agent-guide.md");
const SCHEMA: &str = include_str!("../assets/v1.output.schema.json");
const VERSION: &str = concat!("runtee ", env!("CARGO_PKG_VERSION"), "\n");

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let wants_json = args::wants_json(&args);
    let result = args::parse(args).and_then(|command| match command {
        Command::Run(run) => commands::run(run),
        Command::Inspect(inspect) => commands::inspect(&inspect),
        Command::Clean(clean) => commands::clean(&clean),
        Command::Config { json } => commands::config(json),
        Command::Schema => Ok(say(SCHEMA)),
        Command::AgentGuide => Ok(say(AGENT_GUIDE)),
        Command::Help => Ok(say(HELP)),
        Command::Version => Ok(say(VERSION)),
    });
    match result {
        Ok(code) => code,
        Err(failure) => report(&failure, wants_json),
    }
}

fn say(text: &str) -> ExitCode {
    output::print(text);
    ExitCode::SUCCESS
}

fn report(failure: &Failure, as_json: bool) -> ExitCode {
    output::warn(&failure.message);
    if as_json {
        output::print(&json::failure(failure));
    }
    ExitCode::from(failure.kind.code())
}
