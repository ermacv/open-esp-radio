//! `cargo vendor-check`: the vendor verification application. It compares vendor revisions, records and
//! checks provenance, runs the typed scenarios, builds the comparison probes
//! and checks host stands, carries
//! symbol lineage and audits the PHY archive. The gate runs it as a process.
#![expect(
    clippy::allow_attributes_without_reason,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::use_debug,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod copies;
mod lineage;
mod phy_archive;
mod run;
mod workspace;
use oer_tools_repository_checkout::Checkout;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(about = "Vendor verification: pins, provenance and scenarios")]
struct Cli {
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare two revisions of a vendor archive function by function, or
    /// every pinned artifact with its namesake in `--baseline`.
    Diff {
        #[arg(long)]
        chip: String,
        #[arg(long, requires = "new", conflicts_with = "baseline")]
        old: Option<PathBuf>,
        #[arg(long, requires = "old")]
        new: Option<PathBuf>,
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Also list unchanged functions.
        #[arg(long)]
        all: bool,
    },
    /// Compare the MMIO behavior of every function the chip's pinned ROM
    /// and a pinned library both define, against a built vendor firmware
    /// image where one links it; writes `target/verification/<chip>/copies.json`.
    Copies {
        #[arg(long)]
        chip: String,
        #[command(flatten)]
        budget: copies::Budget,
    },
    /// Record reviewed code fingerprints of cited vendor functions.
    Provenance {
        #[arg(long)]
        chip: String,
        /// Functions whose pinned code was reviewed: symbols, or the
        /// `artifact[member]::symbol` form `check provenance` prints.
        #[arg(long, value_delimiter = ',')]
        accept: Vec<String>,
        /// Recompute the registry from the current citations.
        #[arg(long)]
        rebuild: bool,
        /// Directory of the revision the facts were observed in, for
        /// `--rebuild`.
        #[arg(long, requires = "rebuild")]
        baseline: Option<PathBuf>,
        /// Print each accepted function's annotated pinned code before
        /// recording it.
        #[arg(long, requires = "accept")]
        show: bool,
    },
    /// Build the typed vendor scenarios, then run one scenario with the
    /// forwarded arguments (for example `gain --library ...`).
    #[command(disable_help_flag = true)]
    Scenario {
        #[arg(long)]
        chip: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Build the chip's Rust comparison probe images.
    Probes {
        #[arg(long)]
        chip: String,
        #[arg(long)]
        list_roles: bool,
    },
    Check {
        #[command(subcommand)]
        check: Check,
    },
    /// Carry source function names from the earliest archive revision to
    /// the last one.
    Lineage(lineage::Arguments),
    /// Audit the symbols of a PHY archive (an rlib); each `--source` names
    /// a crate the source-only code may call into.
    PhyArchive {
        archive: PathBuf,
        #[arg(long = "source", value_name = "CRATE")]
        sources: Vec<String>,
    },
}

#[derive(Subcommand)]
enum Check {
    /// Check that every vendor function production and the register model
    /// cite is registered with its reviewed, still pinned code; fetches the
    /// pins first when one is missing. Every verified chip without `--chip`.
    Provenance {
        #[arg(long)]
        chip: Option<String>,
    },
    /// Build every verified chip's comparison probe images.
    Probes,
    /// Clippy and the tests of each verified chip's vendor host stands, at
    /// the workspace's lint levels: an error fails, a warning (such as an
    /// existing panic site) does not.
    HostStands,
}

/// The chips with pinned vendor artifacts.
fn verified_chips(ctx: &Checkout) -> Result<Vec<String>> {
    oer_tools_pins_artifacts::artifacts::project::projects(&ctx.root)
}

fn provenance(parent: oer_tools_os_process::Parent, ctx: &Checkout, chip: &str) -> Result<()> {
    if !oer_tools_pins_artifacts::artifacts::unfetched(&ctx.root, chip)?.is_empty() {
        oer_tools_pins_artifacts::artifacts::fetch_vendor_sources(&ctx.root, chip)?;
    }
    oer_tools_vendor_provenance::registry::check(parent, &ctx.root, chip)
}

/// Clippy of a host stand's manifest, at the workspace's lint levels.
const STAND_CLIPPY: [&str; 4] = ["clippy", "--locked", "--all-targets", "--manifest-path"];

fn host_stands(ctx: &Checkout) -> Result<()> {
    for chip in verified_chips(ctx)? {
        for stand in workspace::host_stands(&ctx.root, &chip)? {
            for manifest in [stand.library, stand.program] {
                let manifest = ctx.root.join(manifest);
                oer_tools_os_process::run(
                    oer_tools_repository_toolchain::cargo_in(&ctx.root)
                        .args(STAND_CLIPPY)
                        .arg(&manifest),
                )?;
                oer_tools_os_process::run(
                    oer_tools_repository_toolchain::cargo_in(&ctx.root)
                        .args(["test", "--locked", "--no-fail-fast", "--manifest-path"])
                        .arg(&manifest),
                )?;
            }
        }
    }
    Ok(())
}

fn run(parent: oer_tools_os_process::Parent) -> Result<ExitCode> {
    let cli = Cli::parse();
    let ctx = match cli.root {
        Some(root) => Checkout::new(root)?,
        None => Checkout::discover("vendor-check")?,
    };
    let _signals = oer_tools_os_process::install_signal_handlers()?;
    match cli.command {
        Command::Lineage(arguments) => lineage::run(parent, arguments)?,
        Command::PhyArchive { archive, sources } => {
            let sources: Vec<_> = sources
                .iter()
                .map(|source| source.replace('-', "_"))
                .collect();
            phy_archive::audit_phy(parent, &ctx, &archive, &sources)?
        }
        Command::Diff {
            chip,
            old,
            new,
            baseline,
            all,
        } => oer_tools_vendor_provenance::diff::run(&ctx.root, &chip, old, new, baseline, all)?,
        Command::Copies { chip, budget } => copies::run(&ctx.root, &chip, &budget)?,
        Command::Provenance {
            chip,
            accept,
            rebuild,
            baseline,
            show,
        } => {
            let show_code = |symbol: &str| -> oer_tools_vendor_provenance::Result<()> {
                let code = run::scenario::run(&ctx, &chip, &["show".into(), symbol.into()])?;
                if code == ExitCode::SUCCESS {
                    Ok(())
                } else {
                    Err(format!("scenario show {symbol} failed").into())
                }
            };
            oer_tools_vendor_provenance::registry::update(
                parent,
                &ctx.root,
                &chip,
                &accept,
                rebuild,
                baseline,
                show.then_some(&show_code as &oer_tools_vendor_provenance::registry::Show<'_>),
            )?
        }
        Command::Scenario { chip, args } => {
            return run::scenario::run(&ctx, &chip, &args);
        }
        Command::Probes { chip, list_roles } => run::probes::run(&ctx, &chip, list_roles)?,
        Command::Check { check } => match check {
            Check::Provenance { chip: Some(chip) } => provenance(parent, &ctx, &chip)?,
            Check::Provenance { chip: None } => {
                for chip in verified_chips(&ctx)? {
                    provenance(parent, &ctx, &chip)?;
                }
            }
            Check::Probes => {
                for chip in verified_chips(&ctx)? {
                    run::probes::run(&ctx, &chip, false)?;
                }
            }
            Check::HostStands => host_stands(&ctx)?,
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    oer_tools_os_process::route(vendor)
}

fn vendor(parent: oer_tools_os_process::Parent) -> ExitCode {
    if oer_tools_repository_command_tree::requested() {
        use clap::CommandFactory as _;
        let tree = oer_tools_repository_command_tree::command_tree(
            &Cli::command(),
            &[String::from("vendor-check")],
        );
        return match oer_tools_repository_command_tree::json(&tree) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("vendor-check: {error}");
                ExitCode::FAILURE
            }
        };
    }
    match run(parent) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("vendor-check: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_is_rejected_and_scenario_arguments_are_forwarded() {
        assert!(Cli::try_parse_from(["vendor-check", "evidence"]).is_err());
        let cli = Cli::try_parse_from([
            "vendor-check",
            "scenario",
            "--chip",
            "esp32s31",
            "all",
            "--production",
            "probe.elf",
            "--output",
            "runs",
        ])
        .expect("scenario arguments parse");
        let Command::Scenario { chip, args } = cli.command else {
            panic!("scenario command")
        };
        assert_eq!(chip, "esp32s31");
        assert_eq!(
            args,
            ["all", "--production", "probe.elf", "--output", "runs"].map(OsString::from)
        );
    }

    #[test]
    fn a_host_stand_keeps_the_workspace_lint_levels() {
        // A warning, such as an existing panic site, never fails the check.
        assert!(!STAND_CLIPPY.iter().any(|arg| *arg == "-D" || *arg == "--"));
    }
}
