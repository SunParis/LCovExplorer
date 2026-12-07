use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use lcov_explorer::config::{Inputs, Run};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Analyze(Inputs),
}

fn main() -> Result<()> {
    let Command::Analyze(inputs) = Cli::parse().command;
    let (_run, _model) = Run::load(inputs)?;
    bail!("analysis pipeline is not yet connected")
}
