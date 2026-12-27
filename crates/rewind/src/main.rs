//! `rewind.exe`: the command line and the boot service.

// Off Windows only the tests use most of this.
#![cfg_attr(not(windows), allow(dead_code))]

mod accounts;
mod bcd;
mod checks;
mod cli;
mod config;
mod names;
mod page_file;
mod password;
mod rights;
mod seal;
mod tool;
mod vhdx;
mod watch;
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
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == win::small::COMMAND)
    {
        let files: Vec<_> = std::env::args_os().skip(2).collect();
        return win::small::run(&files).into();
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
        Err(e) => {
            print_outcome(cli.json, &failed(format!("{e:#}")));
            return exit_code(&e).into();
        }
    };
    print_outcome(cli.json, &outcome);
    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// 3 is for nothing else. 2 is for a command that was not understood.
fn exit_code(error: &anyhow::Error) -> u8 {
    if error.is::<password::NotGiven>() {
        3
    } else {
        1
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
        Command::Accounts => {
            println!("{}", serde_json::to_string(&win::accounts::read_all()?)?);
            Ok(None)
        }
        Command::Service => win::service::run().map(|()| None),
        command => {
            let source = win::Source {
                stdin: cli.password_stdin,
                // With --json another program waits for the answer, and nobody sees a question.
                console: !cli.json,
            };
            win::run(command, !cli.no_restart, source).map(Some)
        }
    }
}

#[cfg(not(windows))]
fn run(_: &Cli) -> anyhow::Result<Option<Outcome>> {
    anyhow::bail!("Rewind only works on Windows.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn a_missing_password_has_its_own_exit_code() {
        for input in ["", "\n", "\r\n"] {
            let error = password::read_lines::<1>(input.as_bytes()).unwrap_err();
            assert_eq!(error.to_string(), "No password was given.");
            assert_eq!(exit_code(&error), 3);
            assert_eq!(exit_code(&error.context("Around it")), 3);
        }
        let missing = None::<u8>.context(password::NotGiven).unwrap_err();
        assert_eq!(exit_code(&missing), 3);
        assert_eq!(exit_code(&anyhow::anyhow!("The password is wrong.")), 1);
    }
}
