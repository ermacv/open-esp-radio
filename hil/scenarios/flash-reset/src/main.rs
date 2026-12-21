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

//! What the flash controller's reset clears (tasks/711, Q-C3) and the
//! flash driver's take after it (B2), over the probe
//! `esp32s31-flash-reset`. Two cases, each ending with the board's reset.
//! `flash-reset`, in its order: the words, the flash MMU and one word of
//! the flash's window before; the pulse; the words, the MMU and a word of
//! a line not read before, after. `take-after-reset`: a word of a flash
//! page read through one MMU entry; the pulse; the driver's take; the same
//! word read through another entry of that page. Each answer is bounded;
//! one that does not come ends the case with the verdict that names its
//! step. See the README.

use std::time::Duration;

use oer_hil_services_flash_reset::{
    Controller, FlashRead, Found, MMU_CHUNK, MmuEntries, Pulse, Pulsed, ReadFlash, ReadMmu,
    ReadRecord, ReadWords, RecordRead, Request, Start, Take, Taken, Words, WordsRead,
    words::{CACHE_SIDE, COMMAND_PORT, WordName},
};
use oer_protocols_hil_protocol::{Endpoint, Service as _};
use oer_tools_hil_harness::{Case, Cx, Failure, Scenario};
use oer_tools_hil_link::CallError;

const SCENARIO: Scenario = Scenario::new("flash-reset", "esp32s31-flash-reset", &[Request::KEYS]);

/// The bound of each answer: every request is a few register reads or one
/// word of the window.
const ANSWER: Duration = Duration::from_secs(5);

/// The flash MMU's entries (`oer_chips_esp32s31_drivers_flash::WINDOW`).
const ENTRIES: u16 = 1024;

/// `MMU_ITEM_CONTENT.VALID` (`spi-mem-c.toml`, bit 12) and `PADDR` (bits
/// 10:0).
const VALID: u32 = 1 << 12;
const PAGE: u32 = 0x7ff;

/// The window read before the pulse, at the page's start, and after it, at
/// a line of the same page the cache was not given.
const BEFORE_OFFSET: u32 = 0;
const AFTER_OFFSET: u32 = 0x8000;

/// The MMU's page (`mmu-page-bytes` of `chips/family/facts/layers/family.toml`).
const PAGE_BYTES: u32 = 0x1_0000;

const _: () = {
    if AFTER_OFFSET == BEFORE_OFFSET
        || !AFTER_OFFSET.is_multiple_of(4)
        || AFTER_OFFSET >= PAGE_BYTES
    {
        panic!("the read after the reset is a word of the page the read before did not touch");
    }
};

const CASES: &[Case] = &[
    Case {
        name: "flash-reset",
        run,
    },
    Case {
        name: "take-after-reset",
        run: take_after_reset,
    },
];

fn main() -> oer_tools_hil_harness::Main {
    oer_tools_hil_harness::main(&SCENARIO, &[oer_tools_hil_harness::Group::any(CASES)])
}

/// The steps of the case, each the name of its verdict when its answer does
/// not come.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    WordsBefore,
    RecordBefore,
    MmuBefore,
    FlashBefore,
    Pulse,
    WordsAfter,
    RecordAfter,
    MmuAfter,
    FlashAfter,
    Take,
    FlashTaken,
}

impl Step {
    /// The verdict's name for an answer of this step that did not come.
    const fn stalled(self) -> &'static str {
        match self {
            Self::WordsBefore => "stalled-reading-the-words-before-the-reset",
            Self::RecordBefore => "stalled-reading-the-record-before-the-reset",
            Self::MmuBefore => "stalled-reading-the-mmu-before-the-reset",
            Self::FlashBefore => "stalled-reading-the-flash-before-the-reset",
            Self::Pulse => "stalled-after-the-reset",
            Self::WordsAfter => "stalled-reading-the-words-after-the-reset",
            Self::RecordAfter => "stalled-reading-the-record-after-the-reset",
            Self::MmuAfter => "stalled-reading-the-mmu-after-the-reset",
            Self::FlashAfter => "stalled-reading-the-flash",
            Self::Take => "stalled-in-the-take",
            Self::FlashTaken => "stalled-reading-the-flash-after-the-take",
        }
    }

    /// The verdict's name for a board that started again in this step: an
    /// exception's or a watchdog's reset.
    const fn restarted(self) -> &'static str {
        match self {
            Self::FlashAfter => "restarted-reading-the-flash",
            Self::Pulse => "restarted-after-the-reset",
            Self::Take => "restarted-in-the-take",
            Self::FlashTaken => "restarted-reading-the-flash-after-the-take",
            _ => "restarted",
        }
    }
}

/// The case's failure for `error` at `step`: a missing answer or another
/// boot is the step's named verdict, the rest as the harness names them.
fn missing(step: Step, error: &CallError) -> Option<&'static str> {
    match error {
        CallError::Unconfirmed { .. } => Some(step.stalled()),
        CallError::Rebooted { .. } => Some(step.restarted()),
        _ => None,
    }
}

/// Ask `request` at `step`; a missing answer is measured as the case's
/// verdict and fails it.
fn ask<E: Endpoint>(cx: &mut Cx<'_>, step: Step, request: E) -> Result<E::Response, Failure> {
    let device = cx.device("dut")?;
    match device.request(request, ANSWER) {
        Ok(response) => Ok(response),
        Err(error) => {
            let named = missing(step, &error);
            if let Some(verdict) = named {
                cx.measure("verdict", serde_json::json!(verdict));
                return Err(Failure::Fail(format!("{verdict}: {error}")));
            }
            Err(Failure::Incomplete(format!("{step:?}: {error}")))
        }
    }
}

/// The words as measured, each in hex.
fn words(words: &Words) -> serde_json::Value {
    const CACHE_SIDE: [&str; 8] = [
        "CTRL",
        "USER",
        "USER1",
        "USER2",
        "RD_STATUS",
        "CLOCK",
        "DIN_MODE",
        "DIN_NUM",
    ];
    const COMMAND_PORT: [&str; 6] = ["CTRL", "CLOCK", "USER", "USER1", "USER2", "TIMING_CALI"];
    let named = |names: &[&str], values: &[u32]| {
        names
            .iter()
            .zip(values)
            .map(|(name, value)| {
                (
                    (*name).to_owned(),
                    serde_json::json!(format!("{value:#010x}")),
                )
            })
            .collect::<serde_json::Map<_, _>>()
    };
    serde_json::json!({
        "spi0": named(&CACHE_SIDE, &words.cache_side),
        "spi0_ctrl1": format!("{:?}", words.cache_side_ctrl1),
        "spi0_ctrl2": format!("{:?}", words.cache_side_ctrl2),
        "spi0_timing_cali": format!("{:?}", words.cache_side_timing),
        "spi1": named(&COMMAND_PORT, &words.command_port),
        "flash_ctrl0_resets": format!("{:?}", words.resets),
    })
}

/// The words at `step`. The driver holds the controllers only after a
/// take, which no case asks the words after.
fn read_words(cx: &mut Cx<'_>, step: Step) -> Result<Words, Failure> {
    match ask(cx, step, ReadWords)? {
        WordsRead::Read(words) => Ok(words),
        WordsRead::Driven => Err(Failure::Fail(format!(
            "{step:?}: the driver holds the controllers"
        ))),
    }
}

/// A recorded word's name as measured: its reader's, in capitals, and its
/// index in an array.
fn name(word: &WordName) -> String {
    let register = word
        .reader
        .strip_prefix("read_")
        .unwrap_or(word.reader)
        .to_uppercase();
    match word.index {
        Some(index) => format!("{register}[{index}]"),
        None => register,
    }
}

/// `values` as measured, each in hex beside its name of `names`.
fn named(names: &[WordName], values: &[u32]) -> serde_json::Value {
    names
        .iter()
        .zip(values)
        .map(|(word, value)| (name(word), serde_json::json!(format!("{value:#010x}"))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Every recorded word of `controller`, chunk by chunk.
fn read_record(
    cx: &mut Cx<'_>,
    step: Step,
    controller: Controller,
    names: &[WordName],
) -> Result<serde_json::Value, Failure> {
    let mut values = Vec::with_capacity(names.len());
    while values.len() < names.len() {
        let first =
            u16::try_from(values.len()).map_err(|_| Failure::Incomplete("record".into()))?;
        match ask(cx, step, ReadRecord { controller, first })? {
            RecordRead::Read { values: read, .. } => values.extend_from_slice(&read),
            RecordRead::OutOfList => {
                return Err(Failure::Fail(format!("{step:?}: word {first} refused")));
            }
            RecordRead::Driven => {
                return Err(Failure::Fail(format!(
                    "{step:?}: the driver holds the controllers"
                )));
            }
        }
    }
    Ok(named(names, &values))
}

/// Both controllers' records at `step`.
fn read_records(cx: &mut Cx<'_>, step: Step) -> Result<serde_json::Value, Failure> {
    Ok(serde_json::json!({
        "spi0": read_record(cx, step, Controller::CacheSide, CACHE_SIDE)?,
        "spi1": read_record(cx, step, Controller::CommandPort, COMMAND_PORT)?,
    }))
}

/// The first two valid entries that map one flash page, the later first:
/// the entry to read through before the reset, and the one after the take.
/// The cache keeps a line by its address in the window, so the word read
/// through one entry is not in the cache for the other.
fn two_entries_of_one_page(valid: &[(u16, u32)]) -> Option<(u16, u16)> {
    valid.iter().enumerate().find_map(|(index, (first, page))| {
        valid
            .get(index.saturating_add(1)..)?
            .iter()
            .find(|(_, other)| other == page)
            .map(|(second, _)| (*second, *first))
    })
}

/// What a take found, as measured.
fn start(start: Start) -> serde_json::Value {
    let found = |found| match found {
        Found::Equal => "equal",
        Found::Differs => "differs",
    };
    serde_json::json!({
        "controllers": found(start.controllers),
        "clock": found(start.clock),
    })
}

/// The valid entries of the MMU as `(entry, physical page)`, and the count
/// of the others.
fn valid_entries(entries: &[u32]) -> (Vec<(u16, u32)>, usize) {
    let valid = (0..)
        .zip(entries)
        .filter(|(_, content)| *content & VALID != 0)
        .map(|(index, content)| (index, content & PAGE))
        .collect::<Vec<_>>();
    let invalid = entries.len().saturating_sub(valid.len());
    (valid, invalid)
}

/// The MMU as measured: its valid entries and the count of the others.
fn mmu(entries: &[u32]) -> serde_json::Value {
    let (valid, invalid) = valid_entries(entries);
    serde_json::json!({
        "valid": valid
            .iter()
            .map(|(entry, page)| serde_json::json!({"entry": entry, "page": page}))
            .collect::<Vec<_>>(),
        "invalid": invalid,
    })
}

/// Every entry of the MMU, chunk by chunk.
fn read_mmu(cx: &mut Cx<'_>, step: Step) -> Result<Vec<u32>, Failure> {
    let chunk = u16::try_from(MMU_CHUNK).map_err(|_| Failure::Incomplete("chunk".into()))?;
    let mut entries = Vec::with_capacity(usize::from(ENTRIES));
    let mut first = 0;
    while first < ENTRIES {
        match ask(cx, step, ReadMmu { first })? {
            MmuEntries::Read { entries: read, .. } => entries.extend_from_slice(&read),
            MmuEntries::OutOfWindow => {
                return Err(Failure::Fail(format!("{step:?}: chunk {first} refused")));
            }
            MmuEntries::Driven => {
                return Err(Failure::Fail(format!(
                    "{step:?}: the driver holds the controllers"
                )));
            }
        }
        first = first.saturating_add(chunk);
    }
    Ok(entries)
}

fn flash(read: FlashRead) -> serde_json::Value {
    match read {
        FlashRead::Read { address, value } => serde_json::json!({
            "address": format!("{address:#010x}"),
            "value": format!("{value:#010x}"),
        }),
        FlashRead::OutOfWindow => serde_json::json!("out-of-window"),
    }
}

fn run(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let before = read_words(cx, Step::WordsBefore)?;
    cx.measure("before.words", words(&before));
    let record = read_records(cx, Step::RecordBefore)?;
    cx.measure("before.record", record);
    let entries = read_mmu(cx, Step::MmuBefore)?;
    cx.measure("before.mmu", mmu(&entries));
    let Some(&(entry, _)) = valid_entries(&entries).0.first() else {
        return Err(Failure::Fail(
            "no valid flash MMU entry to read through".into(),
        ));
    };
    let read = ask(
        cx,
        Step::FlashBefore,
        ReadFlash {
            entry,
            offset: BEFORE_OFFSET,
        },
    )?;
    cx.measure("before.flash", flash(read));
    match ask(cx, Step::Pulse, Pulse)? {
        Pulsed::Done {
            words: pulsed,
            cycles,
        } => {
            cx.measure(
                "pulse",
                serde_json::json!({"words": words(&pulsed), "masked_cycles": cycles}),
            );
        }
        Pulsed::HeldOut(resets) => {
            cx.measure("verdict", serde_json::json!("held-out"));
            return Err(Failure::Fail(format!("a reset is held out: {resets:?}")));
        }
        Pulsed::Driven => {
            return Err(Failure::Fail("the driver holds the controllers".into()));
        }
    }
    let after = read_words(cx, Step::WordsAfter)?;
    cx.measure("after.words", words(&after));
    let record = read_records(cx, Step::RecordAfter)?;
    cx.measure("after.record", record);
    let entries = read_mmu(cx, Step::MmuAfter)?;
    cx.measure("after.mmu", mmu(&entries));
    let read = ask(
        cx,
        Step::FlashAfter,
        ReadFlash {
            entry,
            offset: AFTER_OFFSET,
        },
    )?;
    cx.measure("after.flash", flash(read));
    cx.measure("verdict", serde_json::json!("answered"));
    cx.reset()?;
    Ok(())
}

/// The word a flash read answered, or the case's failure.
fn word(step: Step, read: FlashRead) -> Result<u32, Failure> {
    match read {
        FlashRead::Read { value, .. } => Ok(value),
        FlashRead::OutOfWindow => Err(Failure::Fail(format!("{step:?}: out of the window"))),
    }
}

/// The verdict of the read after the take against the read before the
/// reset: the same word of the flash, through another entry.
fn read_verdict(before: u32, after: u32) -> Result<&'static str, String> {
    if after == before {
        Ok("read")
    } else {
        Err(format!(
            "the word reads {after:#010x} after the take and {before:#010x} before the reset"
        ))
    }
}

fn take_after_reset(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let entries = read_mmu(cx, Step::MmuBefore)?;
    cx.measure("before.mmu", mmu(&entries));
    let Some((before_entry, after_entry)) = two_entries_of_one_page(&valid_entries(&entries).0)
    else {
        return Err(Failure::Fail(
            "no two flash MMU entries map one page: no word to compare".into(),
        ));
    };
    let read = ask(
        cx,
        Step::FlashBefore,
        ReadFlash {
            entry: before_entry,
            offset: AFTER_OFFSET,
        },
    )?;
    cx.measure("before.flash", flash(read));
    let before = word(Step::FlashBefore, read)?;
    match ask(cx, Step::Pulse, Pulse)? {
        Pulsed::Done {
            words: pulsed,
            cycles,
        } => {
            cx.measure(
                "pulse",
                serde_json::json!({"words": words(&pulsed), "masked_cycles": cycles}),
            );
        }
        Pulsed::HeldOut(resets) => {
            cx.measure("verdict", serde_json::json!("held-out"));
            return Err(Failure::Fail(format!("a reset is held out: {resets:?}")));
        }
        Pulsed::Driven => {
            return Err(Failure::Fail("the driver holds the controllers".into()));
        }
    }
    match ask(cx, Step::Take, Take)? {
        Taken::Done {
            first,
            second,
            cycles,
        } => {
            cx.measure(
                "take",
                serde_json::json!({
                    "first": start(first),
                    "second": start(second),
                    "masked_cycles": cycles,
                }),
            );
        }
        Taken::Failed => {
            cx.measure("verdict", serde_json::json!("take-failed"));
            return Err(Failure::Fail("a take's wait failed".into()));
        }
        Taken::Driven => {
            return Err(Failure::Fail("the driver holds the controllers".into()));
        }
    }
    let read = ask(
        cx,
        Step::FlashTaken,
        ReadFlash {
            entry: after_entry,
            offset: AFTER_OFFSET,
        },
    )?;
    cx.measure("after.flash", flash(read));
    let after = word(Step::FlashTaken, read)?;
    match read_verdict(before, after) {
        Ok(verdict) => cx.measure("verdict", serde_json::json!(verdict)),
        Err(differs) => {
            cx.measure("verdict", serde_json::json!("read-another-word"));
            return Err(Failure::Fail(differs));
        }
    }
    cx.reset()?;
    Ok(())
}

#[cfg(test)]
mod tests;
