//! `cargo hil`: the HIL scenarios are the workspace packages whose metadata
//! says `[package.metadata.open-radio] hil-scenario = true`; their names
//! drop the `oer-hil-scenarios-` prefix. `list` prints them, `run NAME`
//! builds and runs that scenario's program with the arguments that follow.
//! The tool knows no scenario, image or result: the program's own exit code
//! is its verdict (0 pass, 1 fail, 2 incomplete). The program runs in a
//! process group the tool owns: a signal to the tool stops the group, with
//! the grace of a tool that ends a stand session
//! ([`oer_tools_os_process::grace::ENDS_A_STAND_SESSION`]), and the group
//! dies with the tool however it ends.
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::process::ExitCode;

use oer_tools_os_process::{Parent, Program, deadline::Deadline, ending::Ending, grace::Grace};

use clap::{Parser, Subcommand};

mod scenarios;

#[derive(Parser)]
#[command(name = "cargo hil", about = "List and run the HIL scenarios")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print every scenario with its description.
    List,
    /// Build and run one scenario's program; ARGUMENTS go to it (`--help`
    /// shows its own).
    Run {
        scenario: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
}

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    oer_tools_os_process::route(hil)
}

fn hil(parent: Parent) -> ExitCode {
    match run(parent, Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(parent: Parent, cli: Cli) -> scenarios::Result<ExitCode> {
    let _signals = oer_tools_os_process::install_signal_handlers()?;
    let root = oer_tools_repository_checkout::Checkout::discover("cargo hil")?.root;
    let found = scenarios::discover(&scenarios::metadata(parent, &root)?)?;
    match cli.command {
        Command::List => {
            for scenario in &found {
                println!("{:<24} {}", scenario.name, scenario.description);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Run {
            scenario,
            arguments,
        } => {
            let scenario = scenarios::find(&found, &scenario)?;
            let mut command =
                Program::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            command
                .current_dir(&root)
                .args([
                    "run",
                    "--quiet",
                    "--profile",
                    "tools",
                    "-p",
                    &scenario.package,
                    "--",
                ])
                .args(arguments);
            // A stopped scenario finishes its session: it ends its
            // operations, brings the board back and releases its lease.
            owned(
                parent,
                &mut command,
                oer_tools_os_process::grace::ENDS_A_STAND_SESSION,
            )
        }
    }
}

/// Run `command` in an owned process group to its end; its exit code, in
/// every outcome. A cancelled tool gives the group `grace` before it kills
/// it, and says so when it had to. Its parent is the stub under `parent`.
fn owned(parent: Parent, command: &mut Program, grace: Grace) -> scenarios::Result<ExitCode> {
    let mut child = oer_tools_os_process::owned::Child::spawn_with_grace(parent, command, grace)?;
    let outcome = child.wait_or_end(Deadline::never())?;
    match outcome.ending() {
        Some(Ending::Killed { grace, .. }) => eprintln!(
            "cargo hil: the scenario did not end within its grace of {} s and was killed",
            grace.duration().as_secs()
        ),
        Some(Ending::Unseen {
            grace, unlisted, ..
        }) => eprintln!(
            "cargo hil: the scenario's group could not be listed ({}) and was killed at the \
             end of its grace of {} s",
            unlisted.error(),
            grace.duration().as_secs()
        ),
        Some(Ending::ExitedBefore(_) | Ending::WithinGrace(_)) | None => {}
    }
    Ok(oer_tools_os_process::exit_code(outcome.status()))
}
