//! `cargo vendor-run`: a vendor procedure executed from its pinned bytes and
//! ours called by its real signature, each over the same device models on
//! a journal of its own, compared in two planes (`planes`): the accesses,
//! and what the code asks of time.
//!
//! An executed run, beside Blobray's static analyses
//! (`tools/analysis/blobray-README.md`). It reads the pinned vendor files
//! from the host-wide store; its report goes in a pull request, as a stand
//! file does, and is no gate. The exit code: 0 both planes the same in
//! every case, 1 a plane differs, 2 a side stopped before its end or the
//! tool could not run.

#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::unreachable,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

mod link;
mod ours;
mod pbus_clear;
mod planes;
mod registration;
mod report;
mod rom;
mod vendor;

use std::{io::Write as _, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use oer_tools_pins_artifacts::{Manifest, Origin};
use oer_tools_repository_checkout::Checkout;

use report::Verdict;

/// The chip whose ROM is run.
const CHIP: &str = "esp32s31";
/// The pinned artifact of the ROM.
const ROM: &str = "rom";
/// The pinned artifact of the PHY library.
const LIBRARY: &str = "libphy";

#[derive(Parser)]
#[command(about = "Run a vendor procedure from its pinned bytes against ours")]
struct Cli {
    /// The checkout whose pins are read; by default the one this tool was
    /// built from.
    #[arg(long)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    consumer: Consumer,
}

/// The comparisons: each names the vendor's function, our procedure and
/// the models' scripts.
#[derive(Subcommand)]
enum Consumer {
    /// The vendor's `phy_pbus_clear_reg` (complete rev0 ROM) against our
    /// `pbus_clear`.
    PbusClear,
    /// The library's `register_chipv7_phy` (pinned `libphy.a` linked over
    /// the ROM) run until its first stop: what it reads that nothing
    /// defines.
    Registration,
}

/// A pinned file: its path in the store and its line in the report.
fn pinned(root: &std::path::Path, id: &str) -> Result<(PathBuf, String), String> {
    let path = oer_tools_pins_artifacts::artifacts::fetched(root, CHIP, id)
        .map_err(|error| error.to_string())?;
    let manifest = Manifest::load(root, CHIP).map_err(|error| error.to_string())?;
    let artifact = manifest.artifact(id).map_err(|error| error.to_string())?;
    let pin = match &artifact.origin {
        Origin::Fetched { sha256, .. } => sha256.clone(),
        Origin::Firmware(_) => return Err(format!("`{id}` is not a fetched artifact")),
    };
    Ok((path, format!("  pins   {id} {} {pin}\n", artifact.path)))
}

fn read(path: &std::path::Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn run(cli: &Cli) -> Result<(String, Verdict), String> {
    let checkout = match &cli.root {
        Some(root) => Checkout::new(root),
        None => Checkout::discover("vendor-run"),
    }
    .map_err(|error| error.to_string())?;
    let sram = oer_tools_chip_profile::Profile::tracked(CHIP)
        .map_err(|error| error.to_string())?
        .facts
        .memory
        .map(|memory| (memory.internal_sram.origin(), memory.internal_sram.end()))
        .ok_or("the chip's facts state no memory")?;
    let (rom_path, rom_pin) = pinned(&checkout.root, ROM)?;
    let rom_bytes = read(&rom_path)?;
    let mut out = String::new();
    out.push_str(&format!(
        "vendor-run {}\n{rom_pin}",
        match cli.consumer {
            Consumer::PbusClear => "pbus-clear",
            Consumer::Registration => "registration",
        },
    ));
    match cli.consumer {
        Consumer::PbusClear => {
            let rom = rom::Rom::load(&rom_bytes, None, sram).map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  rom    sections not placed: {}\n",
                rom.skipped.join(", ")
            ));
            let entry = rom
                .function(pbus_clear::VENDOR)
                .ok_or_else(|| format!("the ROM has no `{}`", pbus_clear::VENDOR))?;
            out.push_str(&format!(
                "  vendor {} @ {entry:#010x}, no argument\n  ours   {}\n",
                pbus_clear::VENDOR,
                pbus_clear::OURS
            ));
            let mut verdict = Verdict::Same;
            for case in pbus_clear::CASES {
                let compared = pbus_clear::compare(&rom, entry, case);
                verdict = verdict.max(report::case(&mut out, &compared, &|pc| {
                    rom.function_at(pc).map(|function| function.name.as_str())
                }));
            }
            out.push_str(&format!("verdict {verdict:?}\n"));
            Ok((out, verdict))
        }
        Consumer::Registration => {
            let (library_path, library_pin) = pinned(&checkout.root, LIBRARY)?;
            out.push_str(&library_pin);
            let elf = oer_tools_analysis_elf::Elf::executable(&rom_bytes)
                .map_err(|error| format!("the ROM: {error}"))?;
            let script = link::script(link::defined(&elf), sram.0, registration::VENDOR);
            let directory = checkout.root.join("target/vendor-run/registration");
            let library = link::link(&library_path, &script, &directory)
                .map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  link   {} (script and image, not in git)\n",
                directory.display()
            ));
            let image = rom::Rom::load(&rom_bytes, Some(&library), sram)
                .map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  image  sections not placed: {}\n",
                image.skipped.join(", ")
            ));
            let entry = image
                .function(registration::VENDOR)
                .ok_or_else(|| format!("the image has no `{}`", registration::VENDOR))?;
            out.push_str(&format!(
                "  vendor {} @ {entry:#010x}, init_data {:#010x}, cal_data {:#010x}, cal_mode {}\n",
                registration::VENDOR,
                registration::INIT_DATA,
                registration::CAL_DATA,
                registration::PHY_RF_CAL_FULL
            ));
            let ran = registration::run(&image, entry);
            let verdict = report::registration(&mut out, &ran, &|pc| {
                image.function_at(pc).map(|function| function.name.as_str())
            });
            out.push_str(&format!("verdict {verdict:?}\n"));
            Ok((out, verdict))
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let (text, code) = match run(&cli) {
        Ok((text, verdict)) => (
            text,
            match verdict {
                Verdict::Same => 0,
                Verdict::Differs => 1,
                Verdict::Stopped => 2,
            },
        ),
        Err(error) => (format!("vendor-run: {error}\n"), 2),
    };
    match std::io::stdout().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(2),
    }
}
