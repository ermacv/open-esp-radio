//! `cargo vendor-run`: a vendor procedure executed from its pinned bytes and
//! ours called by its real signature, each over the same device models on
//! a journal of its own, compared in two planes (`planes`): the accesses,
//! and what the code asks of time.
//!
//! An executed run, beside Blobray's static analyses
//! (`tools/analysis/blobray-README.md`). It reads the pinned vendor files
//! from the host-wide store; its report goes in a pull request, as a stand
//! file does, and is no gate. The exit code of a comparison: 0 both planes
//! the same in every case, 1 a plane differs, 2 a side stopped before its
//! end or the tool could not run. The registration's: 0 it returned, 1 it
//! returned with callee-saved registers changed, 2 it stopped before its
//! return or could not be run.

#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::unreachable,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

mod after;
mod blocks;
mod derived;
mod init_data;
mod ours;
mod pbus_clear;
mod procedures;
mod registration;
mod report;
mod span;
mod time;

use std::{io::Write as _, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use oer_tools_analysis_journal_run::{
    image::Image,
    link::{self, Families},
    report::Verdict,
};
use oer_tools_pins_artifacts::{Manifest, Origin};
use oer_tools_repository_checkout::Checkout;

/// The chip whose ROM is run.
const CHIP: &str = "esp32s31";
/// The pinned artifact of the ROM.
const ROM: &str = "rom";
/// The pinned artifact of the PHY library.
const LIBRARY: &str = "libphy";
/// The ROM's function whose calls are taken as holds of `a0` microseconds:
/// its own code reads the CPU's counter, which is no instruction of the
/// set.
const HOLD: &str = "ets_delay_us";
/// The ROM's RAM sections the toolchain's families do not name: its stacks
/// (`.stack_pro` in the pinned ROM ELF).
const RAM_FAMILIES: [&str; 1] = [".stack"];
/// ESP-IDF's attribute sections of the library: code placed in IRAM, data
/// in DRAM.
///
/// SOURCE: ESP-IDF `components/esp_common/include/esp_attr.h`, `IRAM_ATTR`
/// (`.iram1`) and `DRAM_ATTR` (`.dram1`).
const LINKED_FAMILIES: Families<'static> = Families {
    code: &[".iram1"],
    data: &[".dram1"],
};

#[derive(Parser)]
#[command(about = "Run a vendor procedure from its pinned bytes against ours")]
struct Cli {
    /// The checkout whose pins are read; by default the one this tool was
    /// built from.
    #[arg(long)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    comparison: Comparison,
}

/// The comparisons: each names the vendor's function, our procedure and
/// the models' scripts.
#[derive(Subcommand)]
enum Comparison {
    /// The vendor's `phy_pbus_clear_reg` (complete rev0 ROM) against our
    /// `pbus_clear`.
    PbusClear,
    /// The library's `register_chipv7_phy` (pinned `libphy.a` linked over
    /// the ROM) run to its return, given ESP-IDF's default `init_data` and
    /// a zeroed `cal_data`. The power detector reads a parabola over the
    /// forced DCO codes, its least as `detector` says.
    Registration {
        #[arg(long, value_enum, default_value_t = registration::Detector::Near)]
        detector: registration::Detector,
    },
    /// The ROM's `phy_dcode_cal_init` from the registration's memory,
    /// against our `dcode` after our registration.
    Dcode,
    /// The library's `phy_close_rf` run from the memory the registration
    /// left, against our `execute_rf_close_with_hal` after our
    /// registration.
    Close,
    /// The library's `phy_chip_set_chan` from the registration's memory,
    /// against our `channel` after our registration, at `width`.
    Channel {
        #[arg(long, value_enum, default_value_t = after::Width::Twenty)]
        width: after::Width,
    },
    /// The library's `phy_param_track_tot` from the registration's memory,
    /// against our `pass` after our registration.
    Pass,
    /// The library's `phy_param_track_tot` after `phy_track_temp_debug(2,
    /// 0)`, against our `pass` with the same debug policy: both calibration
    /// branches due. The power detector reads a parabola over the forced
    /// DCO codes, its least as `detector` says.
    PassForced {
        #[arg(long, value_enum, default_value_t = registration::Detector::Near)]
        detector: registration::Detector,
    },
    /// The library's `phy_txdc_cal_init` from the registration's memory,
    /// against our `tx_dc` after our registration.
    TxDc,
    /// The library's `phy_rfpll_cap_track_new` from the registration's
    /// memory, against our `track_rfpll` after our registration.
    TrackRfpll,
    /// The library's `phy_rfpll_cap_track_new` after
    /// `phy_track_temp_debug(1, 0)`, against our `track_rfpll` with the
    /// same debug policy: the correction due.
    TrackRfpllForced,
    /// The library's `phy_tx_i2c_track`, against our `track_wifi_i2c`.
    TrackWifiI2c,
    /// The library's `phy_wifi_track_tx_power_new`, against our
    /// `track_tx_power`.
    TrackTxPower,
    /// The library's `phy_cal_param_track`, against our
    /// `track_calibration`.
    TrackCalibration,
    /// The library's `phy_cal_param_track` after `phy_track_temp_debug(2,
    /// 0)`, against our `track_calibration` with the same debug policy:
    /// both its branches due. The power detector reads a parabola over the
    /// forced DCO codes, its least as `detector` says.
    TrackCalibrationForced {
        #[arg(long, value_enum, default_value_t = registration::Detector::Near)]
        detector: registration::Detector,
    },
}

impl Comparison {
    /// What the power detector reads: a parabola where the TX DC search
    /// through it is compared, every sample zero elsewhere.
    const fn detector(&self) -> registration::Detector {
        match self {
            Self::Registration { detector }
            | Self::PassForced { detector }
            | Self::TrackCalibrationForced { detector } => *detector,
            _ => registration::Detector::Quiet,
        }
    }

    /// The family a second entry compares; none for the first entries.
    const fn family(&self) -> Option<after::Family> {
        match self {
            Self::PbusClear | Self::Registration { .. } => None,
            Self::Dcode => Some(after::Family::Dcode),
            Self::Close => Some(after::Family::Close),
            Self::Channel { width } => Some(after::Family::Channel(*width)),
            Self::Pass => Some(after::Family::Pass),
            Self::PassForced { .. } => Some(after::Family::PassForced),
            Self::TxDc => Some(after::Family::TxDc),
            Self::TrackRfpll => Some(after::Family::TrackRfpll),
            Self::TrackRfpllForced => Some(after::Family::TrackRfpllForced),
            Self::TrackWifiI2c => Some(after::Family::TrackWifiI2c),
            Self::TrackTxPower => Some(after::Family::TrackTxPower),
            Self::TrackCalibration => Some(after::Family::TrackCalibration),
            Self::TrackCalibrationForced { .. } => Some(after::Family::TrackCalibrationForced),
        }
    }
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

/// The address of `function`, the vendor's function whose calls are the
/// case's spans of kind "same result", where the case names one; the head
/// line naming it is added to `out`.
fn spanned(image: &Image, out: &mut String, function: Option<&str>) -> Result<Option<u32>, String> {
    let Some(function) = function else {
        return Ok(None);
    };
    let at = image
        .function(function)
        .ok_or_else(|| format!("the image has no `{function}`"))?;
    out.push_str(&format!(
        "  span   {} = {function} @ {at:#010x}, compared by its state at its end\n",
        span::NAME
    ));
    Ok(Some(at))
}

fn run(cli: &Cli) -> Result<(String, u8), String> {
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
        match cli.comparison {
            Comparison::PbusClear => "pbus-clear",
            Comparison::Registration { .. } => "registration",
            Comparison::Dcode => "dcode",
            Comparison::Close => "close",
            Comparison::Channel { .. } => "channel",
            Comparison::Pass => "pass",
            Comparison::PassForced { .. } => "pass-forced",
            Comparison::TxDc => "tx-dc",
            Comparison::TrackRfpll => "track-rfpll",
            Comparison::TrackRfpllForced => "track-rfpll-forced",
            Comparison::TrackWifiI2c => "track-wifi-i2c",
            Comparison::TrackTxPower => "track-tx-power",
            Comparison::TrackCalibration => "track-calibration",
            Comparison::TrackCalibrationForced { .. } => "track-calibration-forced",
        },
    ));
    match cli.comparison {
        Comparison::PbusClear => {
            let rom = Image::load(&rom_bytes, None, sram, &RAM_FAMILIES)
                .map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  rom    sections not placed: {}\n",
                rom.skipped.join(", ")
            ));
            let entry = rom
                .function(pbus_clear::FUNCTION)
                .ok_or_else(|| format!("the ROM has no `{}`", pbus_clear::FUNCTION))?;
            out.push_str(&format!(
                "  vendor {} @ {entry:#010x}, no argument\n  ours   {}\n",
                pbus_clear::FUNCTION,
                pbus_clear::PROCEDURE
            ));
            let mut verdict = Verdict::Same;
            for case in pbus_clear::CASES {
                let compared = pbus_clear::compare(&rom, entry, rom.function(HOLD), case);
                verdict = verdict.max(report::case(&mut out, &compared, &|pc| {
                    rom.function_at(pc).map(|function| function.name.as_str())
                }));
            }
            out.push_str(&format!("verdict {verdict:?}\n"));
            Ok((out, report::code(verdict)))
        }
        Comparison::Registration { .. }
        | Comparison::Dcode
        | Comparison::Close
        | Comparison::Channel { .. }
        | Comparison::Pass
        | Comparison::PassForced { .. }
        | Comparison::TxDc
        | Comparison::TrackRfpll
        | Comparison::TrackRfpllForced
        | Comparison::TrackWifiI2c
        | Comparison::TrackTxPower
        | Comparison::TrackCalibration
        | Comparison::TrackCalibrationForced { .. } => {
            let (library_path, library_pin) = pinned(&checkout.root, LIBRARY)?;
            out.push_str(&library_pin);
            let elf = oer_tools_analysis_riscv_program::rv32::executable(&rom_bytes)
                .map_err(|error| format!("the ROM: {error}"))?;
            let script = link::script(
                link::defined(&elf),
                &registration::OUTSIDE,
                sram.0,
                registration::FUNCTION,
                LINKED_FAMILIES,
            )
            .map_err(|error| error.to_string())?;
            let directory = checkout.root.join("target/vendor-run/registration");
            let library = link::link(&library_path, &script, &directory)
                .map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  link   {} (script and image, not in git)\n",
                directory.display()
            ));
            let (init_path, init_pin) = pinned(&checkout.root, init_data::ARTIFACT)?;
            out.push_str(&init_pin);
            let source = String::from_utf8(read(&init_path)?)
                .map_err(|_| format!("{}: not UTF-8", init_path.display()))?;
            let table = init_data::table(&source)?;
            let mut image = Image::load(&rom_bytes, Some(&library), sram, &RAM_FAMILIES)
                .map_err(|error| error.to_string())?;
            registration::give(&mut image, table).map_err(|error| error.to_string())?;
            out.push_str(&format!(
                "  image  sections not placed: {}\n",
                image.skipped.join(", ")
            ));
            let entry = image
                .function(registration::FUNCTION)
                .ok_or_else(|| format!("the image has no `{}`", registration::FUNCTION))?;
            out.push_str(&format!(
                "  vendor {} @ {entry:#010x}, init_data {:#010x}, cal_data {:#010x}, cal_mode {}\n",
                registration::FUNCTION,
                registration::INIT_DATA,
                registration::CAL_DATA,
                registration::PHY_RF_CAL_FULL
            ));
            out.push_str(&format!(
                "  power detector {:?}\n",
                cli.comparison.detector()
            ));
            let names = |pc| image.function_at(pc).map(|function| function.name.as_str());
            let compared = match cli.comparison.family() {
                None => {
                    out.push_str(&format!("  ours   {}\n", registration::PROCEDURE));
                    let span = spanned(&image, &mut out, Some(span::FUNCTION))?;
                    registration::compare(
                        &image,
                        entry,
                        image.function(HOLD),
                        registration::Setup {
                            span,
                            detector: cli.comparison.detector(),
                        },
                    )
                }
                Some(family) => {
                    let mut between = Vec::new();
                    for &(function, arguments) in family.between() {
                        let at = image
                            .function(function)
                            .ok_or_else(|| format!("the image has no `{function}`"))?;
                        out.push_str(&format!(
                            "  then   {function} @ {at:#010x}, arguments {arguments:?}\n"
                        ));
                        between.push((at, arguments));
                    }
                    let then = image
                        .function(family.function())
                        .ok_or_else(|| format!("the image has no `{}`", family.function()))?;
                    out.push_str(&format!(
                        "  then   {} @ {then:#010x}, arguments {:?}\n  ours   {} then {}\n",
                        family.function(),
                        family.arguments(),
                        registration::PROCEDURE,
                        family.procedure()
                    ));
                    let span = spanned(&image, &mut out, family.span())?;
                    after::compare(
                        &image,
                        entry,
                        &between,
                        then,
                        family,
                        image.function(HOLD),
                        registration::Setup {
                            span,
                            detector: cli.comparison.detector(),
                        },
                    )
                }
            };
            let verdict = report::registration(&mut out, &compared, &names);
            out.push_str(&format!("verdict {verdict:?}\n"));
            Ok((out, report::code(verdict)))
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let (text, code) = match run(&cli) {
        Ok(done) => done,
        Err(error) => (format!("vendor-run: {error}\n"), 2),
    };
    match std::io::stdout().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(2),
    }
}
