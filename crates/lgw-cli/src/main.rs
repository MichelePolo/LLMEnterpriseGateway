//! `lgw`: installs and manages LLM Enterprise Gateway on a host (ADR-0044). It asks no
//! questions, can be run again, has a JSON output fixed by a schema and stable codes, and
//! never prints a secret (docs/spec/lgw.md).

mod api;
mod backup;
mod caddy;
mod check;
mod cli;
mod client;
mod confine;
mod database;
mod diagnose;
mod dir;
mod docker;
mod field;
mod host;
mod images;
mod install;
mod outbound;
mod plan;
mod receipt;
mod reconfigure;
mod registry;
mod release;
mod render;
mod report;
mod services;
mod status;
#[cfg(test)]
mod testing;
mod upgrade;
mod verify;
mod wait;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use clap::error::ErrorKind;
use serde_json::json;

use crate::cli::{Cli, Cmd, ReceiptCmd};
use crate::dir::InstallDir;
use crate::report::{Code, Command, Failure, Report};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let report = match Cli::try_parse_from(&args) {
        // The sentinel of `lgw confine` reports to the relay, not on stdout.
        Ok(Cli {
            command: Cmd::Sentinel(sentinel),
            ..
        }) => return confine::sentinel::run(&sentinel),
        Ok(cli) => {
            let json = cli.json;
            let report = run(cli);
            emit(&report, json);
            report
        }
        Err(e) => return usage_error(&e, &args),
    };
    ExitCode::from(report.exit_code())
}

fn run(cli: Cli) -> Report {
    let dir = InstallDir::new(&cli.dir);
    match cli.command {
        Cmd::Version => images::version(),
        Cmd::Check(args) => match plan::Plan::from_args(&args) {
            Ok(plan) => check::run(&dir, &plan, &host::System),
            Err(f) => Report::failure(Command::Check, f),
        },
        Cmd::Install(args) => {
            install::run(&dir, &args, &host::System, Duration::from_secs(cli.timeout))
        }
        Cmd::Status => status::status(&dir).unwrap_or_else(|f| Report::failure(Command::Status, f)),
        Cmd::Reload => caddy::reload(&dir).unwrap_or_else(|f| Report::failure(Command::Reload, f)),
        Cmd::Reconfigure(args) => reconfigure::run(
            &dir,
            &args,
            cli.confirm,
            &host::System,
            Duration::from_secs(cli.timeout),
        ),
        Cmd::Upgrade(args) => {
            upgrade::upgrade(&dir, &args, &host::System, Duration::from_secs(cli.timeout))
        }
        Cmd::Rollback => upgrade::rollback(
            &dir,
            cli.confirm,
            &host::System,
            Duration::from_secs(cli.timeout),
        ),
        Cmd::Backup(args) => {
            backup::backup(&dir, &args).unwrap_or_else(|f| Report::failure(Command::Backup, f))
        }
        Cmd::Restore(args) => backup::restore(
            &dir,
            &args,
            cli.confirm,
            &host::System,
            Duration::from_secs(cli.timeout),
        )
        .unwrap_or_else(|f| Report::failure(Command::Restore, f)),
        Cmd::Logs(args) => {
            status::logs(&dir, &args).unwrap_or_else(|f| Report::failure(Command::Logs, f))
        }
        Cmd::Api(args) => {
            api::run(&dir, &args).unwrap_or_else(|f| Report::failure(Command::Api, f))
        }
        Cmd::Uninstall(args) => status::uninstall(&dir, &args, cli.confirm)
            .unwrap_or_else(|f| Report::failure(Command::Uninstall, f)),
        Cmd::Field(args) => field::run(&args, std::io::stdin()),
        Cmd::Client(args) => client::run(&dir, &args),
        Cmd::Confine(args) => confine::run(&dir, &args, Duration::from_secs(cli.timeout)),
        Cmd::Diagnose(args) => {
            diagnose::run(&dir, &args).unwrap_or_else(|f| Report::failure(Command::Diagnose, f))
        }
        Cmd::Verify(args) => verify::run(&dir, &args, Duration::from_secs(cli.timeout))
            .unwrap_or_else(|f| Report::failure(Command::Verify, f)),
        Cmd::Receipt(ReceiptCmd::Verify(args)) => receipt::run(&args),
        Cmd::Sentinel(_) => Report::failure(
            Command::Confine,
            Failure::internal("the sentinel runs before the commands"),
        ),
    }
}

fn emit(report: &Report, json: bool) {
    let (stdout, stderr) = if json {
        (format!("{}\n", report.to_json()), report.to_text().1)
    } else {
        report.to_text()
    };
    // A closed pipe is not worth a panic: the exit code still tells the outcome.
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    let _ = std::io::stderr().write_all(stderr.as_bytes());
}

/// Options clap refuses. With `--json` and a known command the agent gets the usual
/// object with `usage.invalid`; otherwise clap's own message. Exit code 2 in both cases,
/// as the contract says.
fn usage_error(e: &clap::Error, args: &[OsString]) -> ExitCode {
    if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        let _ = e.print();
        return ExitCode::SUCCESS;
    }
    let json = args.iter().any(|a| a == "--json");
    match command_in(args) {
        Some(command) if json => {
            let reason = e.kind().to_string();
            let failure = Failure::new(
                Code::UsageInvalid,
                format!("Opzioni o argomenti non validi: {reason}."),
                format!("Controlla le opzioni con lgw {} --help.", command.as_str()),
            )
            .with_details(
                json!({ "reason": e.render().to_string().lines().next().unwrap_or_default() }),
            );
            let report = Report::failure(command, failure);
            emit(&report, true);
            ExitCode::from(report.exit_code())
        }
        _ => {
            let _ = e.print();
            ExitCode::from(Code::UsageInvalid.exit())
        }
    }
}

/// The command named in the arguments: the first word that is not an option or the value
/// of a global option.
fn command_in(args: &[OsString]) -> Option<Command> {
    let mut words = args.iter().skip(1).map(|a| a.to_string_lossy());
    while let Some(word) = words.next() {
        if word == "--dir" || word == "--timeout" {
            words.next();
        } else if !word.starts_with('-') {
            return Command::from_word(&word);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn the_command_is_found_past_the_global_options() {
        assert_eq!(
            command_in(&words("lgw --dir /srv/lgw --json check --tls off")),
            Some(Command::Check)
        );
        assert_eq!(
            command_in(&words("lgw --timeout 10 api GET /x")),
            Some(Command::Api)
        );
        assert_eq!(
            command_in(&words("lgw --dir check")),
            None,
            "check is the value of --dir"
        );
        assert_eq!(
            command_in(&words("lgw --json receipt verify x")),
            Some(Command::ReceiptVerify)
        );
        assert_eq!(command_in(&words("lgw frobnicate")), None);
    }
}
