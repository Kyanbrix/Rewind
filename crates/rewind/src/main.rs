//! `rewind.exe`: the command line and the boot service.

// Off Windows only the tests use most of this.
#![cfg_attr(not(windows), allow(dead_code))]

mod bcd;
mod checks;
mod cli;
mod config;
mod names;
mod password;
mod vhdx;
#[cfg(windows)]
mod win;
mod wire;

use clap::Parser;
use cli::Cli;
#[cfg(windows)]
use cli::Command;
use rewind_core::status::Outcome;
use std::process::ExitCode;

fn main() -> ExitCode {
    // The service stays in memory, so it does not build the whole command line first.
    #[cfg(windows)]
    if std::env::args().skip(1).eq(["service"]) {
        return match win::service::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                print_outcome(false, &failed(format!("{e:#}")));
                ExitCode::FAILURE
            }
        };
    }
    // Started by the service for long work.
    #[cfg(windows)]
    if std::env::args().skip(1).eq(["work"]) {
        return match win::work::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                print_outcome(false, &failed(format!("{e:#}")));
                ExitCode::FAILURE
            }
        };
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if !e.use_stderr() => e.exit(),
        Err(e) => {
            let _ = e.print();
            if std::env::args().any(|a| a == "--json") {
                print_outcome(true, &failed("The command was not understood.".into()));
            }
            return ExitCode::from(2);
        }
    };
    let outcome = match run(&cli) {
        Ok(Some(outcome)) => outcome,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => failed(format!("{e:#}")),
    };
    print_outcome(cli.json, &outcome);
    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn failed(message: String) -> Outcome {
    Outcome {
        ok: false,
        message,
        will_restart: false,
    }
}

fn print_outcome(json: bool, outcome: &Outcome) {
    if json {
        println!(
            "{}",
            serde_json::to_string(outcome).expect("an outcome is always valid JSON")
        );
        return;
    }
    println!(
        "{}{}",
        if outcome.ok { "" } else { "ERROR: " },
        outcome.message
    );
    if outcome.will_restart {
        println!("The PC restarts in a few seconds.");
    }
}

/// `None` when the command already printed its own result.
#[cfg(windows)]
fn run(cli: &Cli) -> anyhow::Result<Option<Outcome>> {
    match &cli.command {
        Command::Status => {
            let status = win::status::read()?;
            if cli.json {
                println!("{}", serde_json::to_string(&status)?);
            } else {
                print!("{}", cli::status_text(&status));
            }
            Ok(None)
        }
        Command::Service => win::service::run().map(|()| None),
        command => win::run(command, !cli.no_restart, cli.password_stdin).map(Some),
    }
}

#[cfg(not(windows))]
fn run(_: &Cli) -> anyhow::Result<Option<Outcome>> {
    anyhow::bail!("Rewind only works on Windows.")
}
