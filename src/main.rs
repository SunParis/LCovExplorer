//! Runs coverage analysis from the command line. Reports go to standard output,
//! while prompts and tool diagnostics go to standard error.
//! Exit codes 3 and 4 identify ambiguous targets and empty selections.

#![warn(missing_docs)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use lcov_explorer::{
    analysis,
    config::{Inputs, Outcome, Run},
    source::Source,
};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Analyze(Inputs),
}

fn choose(options: &str, count: usize) -> Result<Option<usize>> {
    if !io::stdin().is_terminal() {
        return Ok(None);
    }
    eprintln!("Select a component:\n{options}");
    loop {
        eprint!("Enter a number from 1 to {count}: ");
        io::stderr().flush()?;
        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 {
            return Ok(None);
        }
        if let Ok(number) = input.trim().parse::<usize>()
            && (1..=count).contains(&number)
        {
            return Ok(Some(number - 1));
        }
    }
}

fn run() -> Result<ExitCode> {
    let Command::Analyze(inputs) = Cli::parse().command;
    let private = inputs
        .model
        .canonicalize()
        .context("locate model configuration")?;
    let (run, model) = Run::load(inputs)?;
    let tree = Source::open(&run.source, &[private])?;
    match analysis::analyze(&run, &tree, &model, choose)? {
        Outcome::Complete(report) => {
            print!("{report}");
            Ok(ExitCode::SUCCESS)
        }
        Outcome::Clarification(options) => {
            println!("Clarification required\n{options}");
            Ok(ExitCode::from(3))
        }
        Outcome::NoCandidates(reason) => {
            println!("No candidate\n{reason}");
            Ok(ExitCode::from(4))
        }
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("Analysis failed: {error:#}");
        ExitCode::FAILURE
    })
}
