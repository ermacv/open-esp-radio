//! `cargo vendor-check`: the vendor verification application. It compares vendor revisions, records and
//! checks provenance, compares the ROM's and the libraries' copies of a
//! function, carries symbol lineage and audits the PHY archive.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod copies;
mod interrupts;
mod lineage;
mod peripherals;
mod phy_archive;
use oer_build_repository_checkout::Checkout;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(about = "Vendor verification: pins, provenance and copies")]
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
    /// Check the number of every interrupt source of the chip's rows against the vendor's
    /// pinned list; fetches the pins first when one is missing.
    Interrupts {
        #[arg(long)]
        chip: String,
    },
    /// Check the tree of the chip's peripherals against the vendor's pinned lists: every base,
    /// every request to a DMA controller, every gate of a sleep's maps; fetches the pins first
    /// when one is missing.
    Peripherals {
        #[arg(long)]
        chip: String,
    },
    /// Check that every vendor function production and the register model
    /// cite is registered with its reviewed, still pinned code; fetches the
    /// pins first when one is missing. Every verified chip without `--chip`.
    Provenance {
        #[arg(long)]
        chip: Option<String>,
    },
}

/// The chips with pinned vendor artifacts.
fn verified_chips(ctx: &Checkout) -> Result<Vec<String>> {
    oer_build_pins_artifacts::artifacts::project::projects(&ctx.root)
}

/// Fetch the pins of `chip` when one is missing.
fn fetched(parent: oer_host_os_process::Parent, ctx: &Checkout, chip: &str) -> Result<()> {
    if !oer_build_pins_artifacts::artifacts::unfetched(&ctx.root, chip)?.is_empty() {
        oer_build_pins_artifacts::artifacts::fetch_vendor_sources(parent, &ctx.root, chip)?;
    }
    Ok(())
}

fn provenance(parent: oer_host_os_process::Parent, ctx: &Checkout, chip: &str) -> Result<()> {
    fetched(parent, ctx, chip)?;
    oer_tools_vendor_provenance::registry::check(parent, &ctx.root, chip)
}

fn run(parent: oer_host_os_process::Parent) -> Result<ExitCode> {
    let cli = Cli::parse();
    let ctx = match cli.root {
        Some(root) => Checkout::new(root)?,
        None => Checkout::discover("vendor-check")?,
    };
    let _signals = oer_host_os_process::install_signal_handlers()?;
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
        Command::Copies { chip, budget } => copies::run(&ctx.root, &chip, budget)?,
        Command::Provenance {
            chip,
            accept,
            rebuild,
            baseline,
        } => oer_tools_vendor_provenance::registry::update(
            parent, &ctx.root, &chip, &accept, rebuild, baseline,
        )?,
        Command::Check { check } => match check {
            Check::Interrupts { chip } => {
                fetched(parent, &ctx, &chip)?;
                interrupts::check(&ctx.root, &chip)?;
            }
            Check::Peripherals { chip } => {
                fetched(parent, &ctx, &chip)?;
                peripherals::check(&ctx.root, &chip)?;
            }
            Check::Provenance { chip: Some(chip) } => provenance(parent, &ctx, &chip)?,
            Check::Provenance { chip: None } => {
                for chip in verified_chips(&ctx)? {
                    provenance(parent, &ctx, &chip)?;
                }
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> oer_host_os_process::stub::Role<ExitCode> {
    // The heap's limit, first: a program the stub starts runs without it.
    if let Err(error) = oer_host_os_process::heap::limit(oer_host_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return oer_host_os_process::stub::Role::Tool(ExitCode::FAILURE);
    }
    oer_host_os_process::route(vendor)
}

fn vendor(parent: oer_host_os_process::Parent) -> ExitCode {
    if oer_host_os_command_line::requested() {
        use clap::CommandFactory as _;
        let tree = oer_host_os_command_line::command_tree(
            &Cli::command(),
            &[String::from("vendor-check")],
        );
        return match oer_host_os_command_line::json(&tree) {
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
    fn evidence_is_rejected() {
        assert!(Cli::try_parse_from(["vendor-check", "evidence"]).is_err());
    }
}
