//! `cargo vendor-run`: a vendor procedure executed from its pinned bytes and
//! ours called by its real signature, each over the same device models on
//! a journal of its own, compared in two planes (`planes`): the accesses,
//! and what the code asks of time.
//!
//! An executed run, beside Blobray's static analyses
//! (`analysis/blobray-README.md`). It reads the pinned vendor files
//! from the host-wide store; its report goes in a pull request, as a stand
//! file does, and is no gate. The exit code of a comparison: 0 both planes
//! the same in every case, 1 a plane differs, 2 a side stopped before its
//! end, a callee-saved register changed or the tool could not run, 3 both
//! ran and neither made an access. `all` runs every comparison into one table
//! ([`table`]), a report whose exit code is 0 whatever they found.

#![forbid(unsafe_code)]

mod after;
mod blocks;
mod init_data;
mod ours;
mod pairs;
mod pbus_clear;
mod procedures;
mod registration;
mod report;
mod standing;
mod table;
mod time;
mod within;

use std::{io::Write as _, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use oer_analysis_journal_run::{
    image::Image,
    link::{self, Families},
    report::Verdict,
};
use oer_build_pins_artifacts::{Manifest, Origin};
use oer_build_repository_checkout::Checkout;
use oer_portable_values_address_space::{Address, Image as ImageSpace};

/// The chip whose ROM is run.
const CHIP: &str = "esp32s31";
/// The pinned artifact of the ROM.
const ROM: &str = "rom";
/// The pinned artifact of the PHY library.
const LIBRARY: &str = "libphy";
/// The pinned artifact of the MAC library.
const MAC_LIBRARY: &str = "libpp";
/// ESP-IDF's scripts of the ROM's names, which a link of a radio firmware
/// takes: a name one assigns is the ROM's, also where a library defines it.
///
/// SOURCE: ESP-IDF 4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d,
/// `components/esp_rom/CMakeLists.txt`: `rom.ld`, and at the ESP32-S31
/// `phy`, `coexist`, `net80211` and `pp`, without a condition.
/// The scripts it links by the configuration (the C library's, the
/// floating point's, the flash's) assign no name `libphy.a` or `libpp.a`
/// defines.
const ROM_SCRIPTS: [&str; 5] = [
    "esp-idf/components/esp_rom/esp32s31/ld/esp32s31.rom.ld",
    "esp-idf/components/esp_rom/esp32s31/ld/esp32s31.rom.phy.ld",
    "esp-idf/components/esp_rom/esp32s31/ld/esp32s31.rom.coexist.ld",
    "esp-idf/components/esp_rom/esp32s31/ld/esp32s31.rom.net80211.ld",
    "esp-idf/components/esp_rom/esp32s31/ld/esp32s31.rom.pp.ld",
];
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

/// The MAC library's sections that lie in families of their own: code placed
/// in IRAM by an option, and the texts of its log by their level.
///
/// SOURCE: ESP-IDF 4d59230ddff16327812782151ef0afef202dc6d7,
/// `components/esp_wifi/linker.lf`; the names the pinned `libpp.a` holds.
const MAC_LINKED_FAMILIES: Families<'static> = Families {
    code: &[
        ".iram1",
        ".wifi0iram",
        ".wifiextrairam",
        ".wifiorslpiram",
        ".wifirxiram",
        ".wifislpiram",
        ".wifislprxiram",
    ],
    data: &[
        ".dram1",
        ".rodata_wlog_debug",
        ".rodata_wlog_error",
        ".rodata_wlog_info",
        ".rodata_wlog_verbose",
        ".rodata_wlog_warning",
    ],
};

#[derive(Parser)]
#[command(about = "Run a vendor procedure from its pinned bytes against ours")]
struct Cli {
    /// The checkout whose pins are read; by default the one this tool was
    /// built from.
    #[arg(long)]
    root: Option<PathBuf>,
    /// What the devices measure in a comparison: by default `moving`. `all` makes each comparison
    /// in every daily world and takes none.
    #[arg(long, value_enum, global = true)]
    world: Option<registration::World>,
    /// What every word that no model answers holds as a comparison begins: by default ones. `all` begins each
    /// from both and takes none.
    #[arg(long, value_enum, global = true)]
    from: Option<registration::Start>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Comparison(Comparison),
    /// Every comparison in each daily world, the channel at each tuning: one table of
    /// their exit codes and counts (access blocks, write blocks, state
    /// words, time's partings) on stdout, as Markdown. A report: its exit code is 0
    /// whatever the comparisons found, 2 where the tool could not write
    /// or read a file it was named.
    All {
        /// A directory to write each comparison's report into
        /// (`<comparison>.txt`) and the table's rows (`table.tsv`).
        #[arg(long)]
        out: Option<PathBuf>,
        /// The rows of an earlier run (its `table.tsv`): each comparison
        /// whose exit code or counts changed since is marked.
        #[arg(long)]
        since: Option<PathBuf>,
    },
    /// The pinned artifacts the comparisons read, one id a line (for
    /// `cargo pins fetch --chip esp32s31`).
    Pins,
    /// A pair, or every pair: the vendor's function against ours from a
    /// stated start, each case read at the bus's level with its time, and
    /// whether both ended well and ours is what the pair's expectation
    /// computes from the vendor's steps. Exit 0 where every case holds, 1
    /// where one parts or a side stopped, 2 where the tool could not run.
    Pair {
        /// The pair; every pair when none is named.
        pair: Option<pairs::Paired>,
    },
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
    /// a zeroed `cal_data`.
    Registration,
    /// The ROM's `phy_dcode_cal_init` from the registration's memory,
    /// against our `dcode` after our registration.
    Dcode,
    /// The library's `phy_close_rf` run from the memory the registration
    /// left, against our `execute_rf_close_with_hal` after our
    /// registration.
    Close,
    /// The library's `phy_wakeup_init` after its `phy_close_rf`, from the
    /// registration's memory, against our `execute_rf_wake_with_hal` after
    /// our registration and our close.
    Wake,
    /// The library's `phy_chip_set_chan` from the registration's memory,
    /// against our `channel` after our registration, as `tuning` says.
    Channel {
        #[arg(long, value_enum, default_value_t = after::Tuning::Eleven)]
        tuning: after::Tuning,
    },
    /// The library's `phy_param_track_tot` from the registration's memory,
    /// against our `pass` after our registration.
    Pass,
    /// The library's `phy_param_track_tot` after `phy_track_temp_debug(2,
    /// 0)`, against our `pass` with the same debug policy: both calibration
    /// branches due.
    PassForced,
    /// The library's `phy_txdc_cal_init` from the registration's memory,
    /// against our `tx_dc` after our registration.
    TxDc,
    /// The library's `phy_rfpll_cap_track_new` after
    /// `phy_track_temp_debug(1, 0)`, against our `track_rfpll` with the
    /// same debug policy: the correction due.
    TrackRfpllForced,
    /// The library's `phy_tx_i2c_track`, against our `track_wifi_i2c`.
    TrackWifiI2c,
    /// The library's `phy_wifi_track_tx_power_new`, against our
    /// `track_tx_power`.
    TrackTxPower,
    /// The library's `phy_cal_param_track` after `phy_track_temp_debug(2,
    /// 0)`, against our `track_calibration` with the same debug policy:
    /// both its branches due.
    TrackCalibrationForced,
}

impl Comparison {
    /// The comparison's name, its subcommand's.
    const fn name(&self) -> &'static str {
        match self {
            Self::PbusClear => "pbus-clear",
            Self::Registration => "registration",
            Self::Dcode => "dcode",
            Self::Close => "close",
            Self::Wake => "wake",
            Self::Channel { .. } => "channel",
            Self::Pass => "pass",
            Self::PassForced => "pass-forced",
            Self::TxDc => "tx-dc",
            Self::TrackRfpllForced => "track-rfpll-forced",
            Self::TrackWifiI2c => "track-wifi-i2c",
            Self::TrackTxPower => "track-tx-power",
            Self::TrackCalibrationForced => "track-calibration-forced",
        }
    }

    /// Every comparison the command line names, in the order of their subcommands, the channel at each
    /// tuning.
    fn every() -> Result<Vec<Self>, String> {
        use clap::{FromArgMatches as _, Subcommand as _, ValueEnum as _};
        let command = Self::augment_subcommands(clap::Command::new("vendor-run"));
        let mut every = Vec::new();
        for subcommand in command.get_subcommands() {
            let matches = command
                .clone()
                .try_get_matches_from(["vendor-run", subcommand.get_name()])
                .map_err(|error| error.to_string())?;
            match Self::from_arg_matches(&matches).map_err(|error| error.to_string())? {
                Self::Channel { tuning: _ } => every.extend(
                    after::Tuning::value_variants()
                        .iter()
                        .map(|&tuning| Self::Channel { tuning }),
                ),
                one => every.push(one),
            }
        }
        Ok(every)
    }

    /// Whether its devices measure anything: the comparison of the PBUS's clear has devices of its own.
    const fn measures(&self) -> bool {
        !matches!(self, Self::PbusClear)
    }

    /// The family a second entry compares; none for the first entries.
    const fn family(&self) -> Option<after::Family> {
        match self {
            Self::PbusClear | Self::Registration => None,
            Self::Dcode => Some(after::Family::Dcode),
            Self::Close => Some(after::Family::Close),
            Self::Wake => Some(after::Family::Wake),
            Self::Channel { tuning } => Some(after::Family::Channel(*tuning)),
            Self::Pass => Some(after::Family::Pass),
            Self::PassForced => Some(after::Family::PassForced),
            Self::TxDc => Some(after::Family::TxDc),
            Self::TrackRfpllForced => Some(after::Family::TrackRfpllForced),
            Self::TrackWifiI2c => Some(after::Family::TrackWifiI2c),
            Self::TrackTxPower => Some(after::Family::TrackTxPower),
            Self::TrackCalibrationForced => Some(after::Family::TrackCalibrationForced),
        }
    }
}

/// A comparison in a world, from a start.
struct Case {
    comparison: Comparison,
    world: registration::World,
    start: registration::Start,
}

impl Case {
    /// The table's cases: every comparison in each daily world from each start, one that measures nothing once.
    fn daily() -> Result<Vec<Self>, String> {
        let mut cases = Vec::new();
        for world in registration::World::DAILY {
            for start in registration::Start::EVERY {
                for comparison in Comparison::every()? {
                    let is_first =
                        (world, start) == (registration::World::Still, registration::Start::Zeros);
                    if comparison.measures() || is_first {
                        cases.push(Self {
                            comparison,
                            world,
                            start,
                        });
                    }
                }
            }
        }
        Ok(cases)
    }

    /// Its row's name and its report's.
    fn name(&self) -> String {
        let mut name = self.comparison.name().to_owned();
        if let Comparison::Channel { tuning } = &self.comparison {
            name.push_str(tuning.name());
        }
        if self.comparison.measures() {
            name.push('-');
            name.push_str(self.world.name());
            name.push('-');
            name.push_str(self.start.name());
        }
        name
    }
}

/// A pinned file: its path in the store and its line in the report.
fn pinned(root: &std::path::Path, id: &str) -> Result<(PathBuf, String), String> {
    let path = oer_build_pins_artifacts::artifacts::fetched(root, CHIP, id)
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

fn text(path: &std::path::Path) -> Result<String, String> {
    String::from_utf8(read(path)?).map_err(|_| format!("{}: not UTF-8", path.display()))
}

/// The chip's internal SRAM, its first address and the one past its end:
/// the chip facts' words, one step inside.
fn sram() -> Result<(Address<ImageSpace>, Address<ImageSpace>), String> {
    oer_build_chip_profile::Profile::tracked(CHIP)
        .map_err(|error| error.to_string())?
        .facts
        .memory
        .map(|memory| {
            (
                Address::new(memory.internal_sram.origin()),
                Address::new(memory.internal_sram.end()),
            )
        })
        .ok_or_else(|| "the chip's facts state no memory".to_owned())
}

/// A vendor's library linked over the ROM.
#[derive(Clone, Copy)]
enum Library {
    /// `libphy.a`, for the registration, what follows it and the PHY's pairs.
    Phy,
    /// `libpp.a`, for the pairs of the MAC: the names of the other libraries
    /// stand at zero (the pairs' functions reach none).
    Mac,
}

/// The image of `library` over the ROM, bound as the vendor's firmware binds
/// them ([`ROM_SCRIPTS`]), its pins' lines and the directory of its link.
fn linked(root: &std::path::Path, library: Library) -> Result<(Image, String), String> {
    let (id, families, outside, entry, more, directory, missing) = match library {
        Library::Phy => (
            LIBRARY,
            LINKED_FAMILIES,
            &registration::OUTSIDE[..],
            registration::FUNCTION,
            &[][..],
            "target/vendor-run/registration",
            link::Missing::Refused,
        ),
        Library::Mac => (
            MAC_LIBRARY,
            MAC_LINKED_FAMILIES,
            &pairs::mac_start::OUTSIDE[..],
            pairs::mac_stop::PAIR.vendor,
            // The other pairs' functions are roots of the link too.
            &[
                pairs::mac_quiet::PAIR.vendor,
                pairs::mac_interrupt::PAIR.vendor,
                pairs::chain_started::PAIR.vendor,
                pairs::chain_taken_back::WAITS.vendor,
                pairs::tx_ended::SINGLE.vendor,
                pairs::tx_errors::TX_ERROR.vendor,
                pairs::tx_errors::RTS_ERROR.vendor,
                pairs::mac_start::PAIR.vendor,
                pairs::mac_tx_program::PAIR.vendor,
                pairs::move_powers::PAIR.vendor,
                pairs::interface_edca::PAIR.vendor,
                pairs::interface_end::PAIR.vendor,
                pairs::scan_rule::PAIR.vendor,
                pairs::foreign_words::PAIR.vendor,
                pairs::station_rule_end::PAIR.vendor,
                pairs::MAC_INSTALLER,
                pairs::he_leave::PAIR.vendor,
                pairs::he_co_hosted::PAIR.vendor,
                pairs::bssid_set::PAIR.vendor,
                pairs::trigger_answers::TID_CLEAR.vendor,
                pairs::trigger_answers::TID_SET.vendor,
                pairs::trigger_answers::RU_POWER.vendor,
                pairs::trigger_answers::NARROW_RU.vendor,
                pairs::trigger_answers::TB_CARE.vendor,
                pairs::trigger_answers::UL_MU.vendor,
                pairs::trigger_queue::PAIR.vendor,
                pairs::ring_published::PAIR.vendor,
                pairs::second_bank::ADDED.vendor,
                pairs::second_bank::ENDED.vendor,
                pairs::he_packet_padding::PAIR.vendor,
                pairs::sounding_report::PAIR.vendor,
                pairs::he_rts_threshold::PAIR.vendor,
                pairs::he_rts_threshold::FILLS,
            ][..],
            "target/vendor-run/mac",
            link::Missing::AtZero,
        ),
    };
    let sram = sram()?;
    let (rom_path, mut pins) = pinned(root, ROM)?;
    let rom_bytes = read(&rom_path)?;
    let (library_path, pin) = pinned(root, id)?;
    pins.push_str(&pin);
    let mut scripts = Vec::new();
    for id in ROM_SCRIPTS {
        let (path, pin) = pinned(root, id)?;
        pins.push_str(&pin);
        scripts.push(text(&path)?);
    }
    let rom = oer_analysis_riscv_program::rv32::executable(&rom_bytes)
        .map_err(|error| format!("the ROM: {error}"))?;
    let scripts: Vec<&str> = scripts.iter().map(String::as_str).collect();
    let assigned = link::assigned(&rom, &scripts).map_err(|error| error.to_string())?;
    let mut script = link::script(
        // A name given from outside is not the base image's.
        link::defined(&rom).filter(|(name, _)| !outside.iter().any(|(given, _)| given == name)),
        &assigned,
        outside,
        sram.0,
        entry,
        families,
    )
    .map_err(|error| error.to_string())?;
    for root in more {
        script.push_str(&format!("EXTERN({root})\n"));
    }
    let directory = root.join(directory);
    let library = link::link(&library_path, &script, &directory, missing)
        .map_err(|error| error.to_string())?;
    pins.push_str(&format!(
        "  link   {} (script and image, not in git)\n",
        directory.display()
    ));
    let image = Image::load(&rom_bytes, Some(&library), sram, &RAM_FAMILIES)
        .map_err(|error| error.to_string())?;
    Ok((image, pins))
}

/// Run `comparison` over the pins of `root`'s checkout (by default this
/// tool's): its report and its judgement.
fn compare(
    root: Option<&std::path::Path>,
    comparison: &Comparison,
    (world, start): (registration::World, registration::Start),
) -> Result<(String, report::Judged), String> {
    let checkout = match root {
        Some(root) => Checkout::new(root),
        None => Checkout::discover("vendor-run"),
    }
    .map_err(|error| error.to_string())?;
    let mut out = format!("vendor-run {}\n", comparison.name());
    match comparison {
        Comparison::PbusClear => {
            let (rom_path, rom_pin) = pinned(&checkout.root, ROM)?;
            out.push_str(&rom_pin);
            let rom = Image::load(&read(&rom_path)?, None, sram()?, &RAM_FAMILIES)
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
            let mut judged = report::Judged {
                verdict: Verdict::Same,
                counts: report::Counts::default(),
            };
            for case in pbus_clear::CASES {
                let compared = pbus_clear::compare(&rom, entry, rom.function(HOLD), case);
                let one = report::case(&mut out, &compared, &|pc| {
                    rom.function_at(pc).map(|function| function.name.as_str())
                });
                judged = report::Judged {
                    verdict: judged.verdict.max(one.verdict),
                    counts: judged.counts.and(one.counts),
                };
            }
            out.push_str(&format!("verdict {:?}\n", judged.verdict));
            Ok((out, judged))
        }
        Comparison::Registration
        | Comparison::Dcode
        | Comparison::Close
        | Comparison::Wake
        | Comparison::Channel { .. }
        | Comparison::Pass
        | Comparison::PassForced
        | Comparison::TxDc
        | Comparison::TrackRfpllForced
        | Comparison::TrackWifiI2c
        | Comparison::TrackTxPower
        | Comparison::TrackCalibrationForced => {
            let (mut image, pins) = linked(&checkout.root, Library::Phy)?;
            out.push_str(&pins);
            let (init_path, init_pin) = pinned(&checkout.root, init_data::ARTIFACT)?;
            out.push_str(&init_pin);
            let table = init_data::table(&text(&init_path)?)?;
            registration::give(&mut image, table).map_err(|error| error.to_string())?;
            if let Some(family) = comparison.family() {
                image = family.given(image)?;
            }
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
                "  world  {}, from {}\n",
                world.name(),
                start.name()
            ));
            let names = |pc| image.function_at(pc).map(|function| function.name.as_str());
            let compared = match comparison.family() {
                None => {
                    out.push_str(&format!("  ours   {}\n", registration::PROCEDURE));
                    registration::compare(&image, entry, image.function(HOLD), (world, start))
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
                    after::compare(
                        &image,
                        entry,
                        &between,
                        then,
                        family,
                        image.function(HOLD),
                        (world, start),
                    )
                }
            };
            let judged = report::registration(&mut out, &compared, &names);
            out.push_str(&format!("verdict {:?}\n", judged.verdict));
            Ok((out, judged))
        }
    }
}

/// Every comparison, its report written into `out` where named; the
/// table, marked against the rows of `since` where named, and its exit
/// code.
fn all(
    root: Option<&std::path::Path>,
    out: Option<&std::path::Path>,
    since: Option<&std::path::Path>,
) -> Result<(String, u8), String> {
    let mut rows = Vec::new();
    for case in Case::daily()? {
        let (text, ran) = match compare(root, &case.comparison, (case.world, case.start)) {
            Ok((text, judged)) => (
                text,
                table::Ran::Judged {
                    code: report::code(judged.verdict),
                    counts: judged.counts,
                },
            ),
            Err(error) => (format!("vendor-run: {error}\n"), table::Ran::Failed),
        };
        if let Some(out) = out {
            write(&out.join(format!("{}.txt", case.name())), &text)?;
        }
        rows.push(table::Row {
            name: case.name(),
            ran,
        });
    }
    // The pairs: one row each, its report beside the comparisons'.
    match pair_runs(root, None) {
        Ok(runs) => {
            for (pair, ran) in runs {
                let (text, ran) = match ran {
                    Ok((text, parted, cases)) => (
                        text,
                        table::Ran::Paired {
                            code: u8::from(parted > 0),
                            cases,
                            parted,
                            differences: pair.differences(),
                        },
                    ),
                    Err(error) => (format!("vendor-run: {error}\n"), table::Ran::Failed),
                };
                if let Some(out) = out {
                    write(&out.join(format!("pair-{}.txt", pair.name())), &text)?;
                }
                rows.push(table::Row {
                    name: format!("{}{}", table::PAIR, pair.name()),
                    ran,
                });
            }
        }
        Err(error) => {
            if let Some(out) = out {
                write(&out.join("pairs.txt"), &format!("vendor-run: {error}\n"))?;
            }
            for pair in pairs::Paired::ALL {
                rows.push(table::Row {
                    name: format!("{}{}", table::PAIR, pair.name()),
                    ran: table::Ran::Failed,
                });
            }
        }
    }
    if let Some(out) = out {
        write(&out.join("table.tsv"), &table::rows(&rows))?;
    }
    let base = match since {
        Some(path) => Some(table::Base::of(&text(path)?)),
        None => None,
    };
    let own = pairs::Paired::ALL
        .iter()
        .filter_map(|pair| Some((pair.name(), pair.starts().why()?)));
    let mut text = table::markdown(&rows, base.as_ref());
    text.push_str(&table::own_starts(own));
    Ok((text, 0))
}

/// The image a pair of the PHY's runs in, its PHY state pointer on the pair's
/// block, its pins' lines, and the installer's address.
fn pair_image(root: &std::path::Path) -> Result<(Image, String, Address<ImageSpace>), String> {
    let (image, pins) = linked(root, Library::Phy)?;
    let image = pairs::with_state_block(image)?;
    let installer = image
        .function(pairs::INSTALLER)
        .ok_or_else(|| format!("the image has no `{}`", pairs::INSTALLER))?;
    Ok((image, pins, installer))
}

/// A pair run: its report, how many of its cases do not hold and how many it
/// has; or why the tool could not run it.
type PairRun = Result<(String, usize, usize), String>;

/// Each pair of `which` (every pair when none).
fn pair_runs(
    root: Option<&std::path::Path>,
    which: Option<pairs::Paired>,
) -> Result<Vec<(pairs::Paired, PairRun)>, String> {
    let checkout = match root {
        Some(root) => Checkout::new(root),
        None => Checkout::discover("vendor-run"),
    }
    .map_err(|error| error.to_string())?;
    let pairs = which.map_or_else(|| pairs::Paired::ALL.to_vec(), |pair| vec![pair]);
    // Each start's image is made once, where a pair of it runs.
    let (mut phy, mut mac) = (None, None);
    let mut out = Vec::new();
    for pair in pairs {
        let (image, pins, installer) = match pair.start() {
            pairs::Start::RomInLibrary | pairs::Start::InLibrary => {
                if phy.is_none() {
                    phy = Some(pair_image(&checkout.root)?);
                }
                phy.as_ref()
                    .map(|(image, pins, installer)| (image, pins, Some(*installer)))
            }
            pairs::Start::Mac | pairs::Start::Rom => {
                if mac.is_none() {
                    mac = Some(linked(&checkout.root, Library::Mac)?);
                }
                mac.as_ref().map(|(image, pins)| (image, pins, None))
            }
            pairs::Start::MacInstalled => {
                if mac.is_none() {
                    mac = Some(linked(&checkout.root, Library::Mac)?);
                }
                let (image, pins) = mac.as_ref().ok_or("no image")?;
                let installer = image
                    .function(pairs::MAC_INSTALLER)
                    .ok_or_else(|| format!("the image has no `{}`", pairs::MAC_INSTALLER))?;
                Some((image, pins, Some(installer)))
            }
        }
        .ok_or("no image")?;
        let ran = image
            .function(pair.vendor())
            .ok_or_else(|| format!("the image has no `{}`", pair.vendor()))
            .and_then(|entry| pair.report(image, (installer, entry), image.function(HOLD)))
            .map(|(text, parted, cases)| {
                (
                    format!("vendor-run pair {}\n{pins}{text}", pair.name()),
                    parted,
                    cases,
                )
            });
        out.push((pair, ran));
    }
    Ok(out)
}

/// The reports of the pairs of `which`, and the exit code: 0 where every
/// case holds, 1 where one does not, 2 where the tool could not run a pair.
fn pair_reports(
    root: Option<&std::path::Path>,
    which: Option<pairs::Paired>,
) -> Result<(String, u8), String> {
    let mut out = String::new();
    let mut code = 0;
    for (pair, ran) in pair_runs(root, which)? {
        match ran {
            Ok((text, parted, _)) => {
                out.push_str(&text);
                code = code.max(u8::from(parted > 0));
            }
            Err(error) => {
                out.push_str(&format!("vendor-run pair {}: {error}\n", pair.name()));
                code = 2;
            }
        }
    }
    Ok((out, code))
}

fn write(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
    }
    std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Why a command takes no `--world` and no `--from`.
const NO_WORLD: &str = "`--world` and `--from` are of a comparison whose devices measure";

fn run(cli: &Cli) -> Result<(String, u8), String> {
    let is_placed = cli.world.is_some() || cli.from.is_some();
    match &cli.command {
        Command::Comparison(comparison) => {
            if is_placed && !comparison.measures() {
                return Err(NO_WORLD.to_owned());
            }
            let world = cli.world.unwrap_or(registration::World::Moving);
            let start = cli.from.unwrap_or(registration::Start::Ones);
            compare(cli.root.as_deref(), comparison, (world, start))
                .map(|(text, judged)| (text, report::code(judged.verdict)))
        }
        _ if is_placed => Err(NO_WORLD.to_owned()),
        Command::All { out, since } => all(cli.root.as_deref(), out.as_deref(), since.as_deref()),
        Command::Pins => Ok((
            format!(
                "{ROM}\n{LIBRARY}\n{MAC_LIBRARY}\n{}\n{}\n",
                init_data::ARTIFACT,
                ROM_SCRIPTS.join("\n")
            ),
            0,
        )),
        Command::Pair { pair } => pair_reports(cli.root.as_deref(), *pair),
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

#[cfg(test)]
mod tests;
