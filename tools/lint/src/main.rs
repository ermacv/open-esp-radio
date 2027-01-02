//! `cargo lint`: Clippy's passes over the three lists of the root manifest.
//! The first holds the rules of all code and of all tests
//! (`[workspace.lints]`) over every target of the packages named; then each
//! package's code, without its tests, is held by the rules of all code
//! (`[workspace.metadata.open-radio.code-lints]`), an image's with its own
//! too (`image-lints`). With `--chip` it is an image's pass alone, for the
//! chip's target: the code the host's passes do not compile. This program
//! reads the workspace and starts Cargo; what the passes are is the library
//! beside it.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::{CommandFactory as _, Parser, Subcommand};
use oer_host_os_process::{Parent, Program};
use oer_tools_lint::{chip_passes, passes, workspace};

#[derive(Parser)]
#[command(about = "Clippy's passes: the rules of all code and tests, of code alone, of an image's")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// A package to check; the whole workspace when none is named.
    #[arg(short, long = "package", value_name = "PACKAGE")]
    packages: Vec<String>,
    /// Check the packages named for the chip's target instead of the host's.
    #[arg(long)]
    chip: bool,
    /// With `--chip`: features of the packages, Cargo's `--features`.
    #[arg(long, requires = "chip", value_delimiter = ',')]
    features: Vec<String>,
    /// With `--chip`: Cargo's `--no-default-features`.
    #[arg(long, requires = "chip")]
    no_default_features: bool,
    /// With `--chip`: a `cfg` the code is compiled with, as `cargo fw cfgs`
    /// prints an instrumented image's.
    #[arg(long = "cfg", requires = "chip", value_name = "NAME")]
    cfgs: Vec<String>,
    /// With `--chip`: Cargo's `--target-dir`, for a build with `--cfg`.
    #[arg(long, requires = "chip")]
    target_dir: Option<std::path::PathBuf>,
    /// With `--chip`: Cargo's `--message-format`.
    #[arg(long, requires = "chip")]
    message_format: Option<String>,
    /// With `--chip`: more for Clippy, after an image's rules.
    #[arg(last = true, requires = "chip")]
    more: Vec<String>,
    /// Cargo's `--locked`.
    #[arg(long, global = true)]
    locked: bool,
    /// Cargo's `--offline`.
    #[arg(long, global = true)]
    offline: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Print the packages that are an image's code, one a line.
    Packages,
}

fn main() -> oer_host_os_process::stub::Role<ExitCode> {
    oer_host_os_process::route(tool)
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

/// The passes for the chip: its code is compiled by nothing the host runs. Each runs whatever one
/// before it finds; whether all are clean.
fn chip(
    parent: Parent,
    workspace: &oer_tools_lint::Workspace,
    cli: &Cli,
) -> oer_host_os_process::Result<bool> {
    let mut clean = true;
    for pass in chip_passes(workspace, &cli.packages, &cli.features, &cli.more)? {
        if let Err(error) = chip_pass(parent, pass, cli) {
            eprintln!("lint: {error}");
            clean = false;
        }
    }
    Ok(clean)
}

/// One pass for the chip.
fn chip_pass(parent: Parent, mut pass: Vec<String>, cli: &Cli) -> oer_host_os_process::Result<()> {
    let mut own = Vec::new();
    if cli.no_default_features {
        own.push(String::from("--no-default-features"));
    }
    if let Some(format) = &cli.message_format {
        own.push(format!("--message-format={format}"));
    }
    pass.splice(1..1, own);
    let mut command = cargo(parent, &pass, cli);
    // The bootstrap embeds a packed runtime; an empty one suffices to check
    // its code.
    command.env("PSRAM_RUNTIME_BIN", "/dev/null");
    if let Some(directory) = &cli.target_dir {
        command.env("CARGO_TARGET_DIR", directory);
    }
    if !cli.cfgs.is_empty() {
        let flags: Vec<String> = cli
            .cfgs
            .iter()
            .flat_map(|name| [String::from("--cfg"), name.clone()])
            .collect();
        command.env("RUSTFLAGS", flags.join(" "));
    }
    oer_host_os_process::run(parent, &mut command)
}

fn run(parent: Parent, cli: &Cli) -> oer_host_os_process::Result<ExitCode> {
    let metadata = oer_host_os_process::capture(
        parent,
        &mut cargo(
            parent,
            &["metadata", "--format-version=1", "--no-deps"].map(String::from),
            cli,
        ),
    )?;
    let workspace = workspace(&metadata.stdout)?;
    match cli.command {
        Some(Command::Packages) => {
            for name in workspace.image_packages() {
                println!("{name}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        None => {}
    }
    if cli.chip {
        return Ok(if chip(parent, &workspace, cli)? {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let passes = passes(&workspace, &cli.packages)?;
    let mut clean = true;
    eprintln!("lint: the rules of all code and of all tests");
    if let Err(error) = oer_host_os_process::run(parent, &mut cargo(parent, &passes.common, cli)) {
        eprintln!("lint: {error}");
        clean = false;
    }
    for (what, pass) in [
        ("the rules of all code without its tests", passes.code),
        ("the same and an image's own", passes.image),
    ] {
        let Some(pass) = pass else { continue };
        eprintln!("lint: {what}");
        if let Err(error) = oer_host_os_process::run(parent, &mut cargo(parent, &pass, cli)) {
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
    if oer_host_os_command_line::requested() {
        let tree = oer_host_os_command_line::command_tree(&Cli::command(), &[String::from("lint")]);
        return match oer_host_os_command_line::json(&tree) {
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
