//! `cargo lint`: Clippy's passes over the three lists of the root manifest.
//! The first holds the rules of all code and of all tests
//! (`[workspace.lints]`) over every target of the packages named; then each
//! package's code, without its tests, is held by the rules of all code
//! (`[workspace.metadata.open-radio.code-lints]`), an image's with its own
//! too (`image-lints`). This program reads the workspace and starts Cargo;
//! what the passes are is the library beside it.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::{CommandFactory as _, Parser, Subcommand};
use oer_os_process::{Parent, Program};
use oer_tools_lint::{passes, workspace};

#[derive(Parser)]
#[command(about = "Clippy's passes: the rules of all code and tests, of code alone, of an image's")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// A package to check; the whole workspace when none is named.
    #[arg(short, long = "package", value_name = "PACKAGE")]
    packages: Vec<String>,
    /// Cargo's `--locked`.
    #[arg(long, global = true)]
    locked: bool,
    /// Cargo's `--offline`.
    #[arg(long, global = true)]
    offline: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Print what an image's code is given after `--`, one word a line.
    Flags,
    /// Print the packages that are an image's code, one a line.
    Packages,
}

fn main() -> oer_os_process::stub::Role<ExitCode> {
    oer_os_process::route(tool)
}

/// Cargo with the command's own flags after its subcommand's arguments.
fn cargo(parent: Parent, arguments: &[String], cli: &Cli) -> Program {
    let mut command = Program::new(oer_build_repository_toolchain::cargo_program(parent));
    let (before, after) = arguments
        .iter()
        .position(|argument| argument == "--")
        .map_or((arguments, [].as_slice()), |at| arguments.split_at(at));
    command.args(before);
    if cli.locked {
        command.arg("--locked");
    }
    if cli.offline {
        command.arg("--offline");
    }
    command.args(after);
    command
}

fn run(parent: Parent, cli: &Cli) -> oer_os_process::Result<ExitCode> {
    let metadata = oer_os_process::capture(
        parent,
        &mut cargo(
            parent,
            &["metadata", "--format-version=1", "--no-deps"].map(String::from),
            cli,
        ),
    )?;
    let workspace = workspace(&metadata.stdout)?;
    match cli.command {
        Some(Command::Flags) => {
            for word in workspace.image_flags() {
                println!("{word}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Packages) => {
            for name in workspace.image_packages() {
                println!("{name}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        None => {}
    }
    let passes = passes(&workspace, &cli.packages)?;
    let mut clean = true;
    eprintln!("lint: the rules of all code and of all tests");
    if let Err(error) = oer_os_process::run(parent, &mut cargo(parent, &passes.common, cli)) {
        eprintln!("lint: {error}");
        clean = false;
    }
    for (what, pass) in [
        ("the rules of all code without its tests", passes.code),
        ("the same and an image's own", passes.image),
    ] {
        let Some(pass) = pass else { continue };
        eprintln!("lint: {what}");
        if let Err(error) = oer_os_process::run(parent, &mut cargo(parent, &pass, cli)) {
            eprintln!("lint: {error}");
            clean = false;
        }
    }
    Ok(if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn tool(parent: Parent) -> ExitCode {
    if oer_os_command_line::requested() {
        let tree = oer_os_command_line::command_tree(&Cli::command(), &[String::from("lint")]);
        return match oer_os_command_line::json(&tree) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("lint: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let cli = Cli::parse();
    match run(parent, &cli) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("lint: {error}");
            ExitCode::FAILURE
        }
    }
}
