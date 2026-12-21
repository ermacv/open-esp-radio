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

//! What the flash controller's reset clears (tasks/711, Q-C3), over the
//! probe `esp32s31-flash-reset`. One case, in its order: the words, the
//! flash MMU and one word of the flash's window before; the pulse; the
//! words, the MMU and a word of a line not read before, after. Each answer
//! is bounded; one that does not come ends the case with the verdict that
//! names its step. The case ends with the board's reset. See the README.

use std::time::Duration;

use oer_hil_services_flash_reset::{
    FlashRead, MMU_CHUNK, MmuEntries, Pulse, Pulsed, ReadFlash, ReadMmu, ReadWords, Request, Words,
};
use oer_protocols_hil_protocol::{Endpoint, Service as _};
use oer_tools_hil_harness::{Case, Cx, Failure, Scenario};
use oer_tools_hil_link::CallError;

const SCENARIO: Scenario = Scenario::new("flash-reset", "esp32s31-flash-reset", &[Request::KEYS]);

/// The bound of each answer: every request is a few register reads or one
/// word of the window.
const ANSWER: Duration = Duration::from_secs(5);

/// The flash MMU's entries (`FLASH_MMU_WINDOW.entries`).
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

const CASES: &[Case] = &[Case {
    name: "flash-reset",
    run,
}];

fn main() -> oer_tools_hil_harness::Main {
    oer_tools_hil_harness::main(&SCENARIO, &[oer_tools_hil_harness::Group::any(CASES)])
}

/// The steps of the case, each the name of its verdict when its answer does
/// not come.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    WordsBefore,
    MmuBefore,
    FlashBefore,
    Pulse,
    WordsAfter,
    MmuAfter,
    FlashAfter,
}

impl Step {
    /// The verdict's name for an answer of this step that did not come.
    const fn stalled(self) -> &'static str {
        match self {
            Self::WordsBefore => "stalled-reading-the-words-before-the-reset",
            Self::MmuBefore => "stalled-reading-the-mmu-before-the-reset",
            Self::FlashBefore => "stalled-reading-the-flash-before-the-reset",
            Self::Pulse => "stalled-after-the-reset",
            Self::WordsAfter => "stalled-reading-the-words-after-the-reset",
            Self::MmuAfter => "stalled-reading-the-mmu-after-the-reset",
            Self::FlashAfter => "stalled-reading-the-flash",
        }
    }

    /// The verdict's name for a board that started again in this step: an
    /// exception's or a watchdog's reset.
    const fn restarted(self) -> &'static str {
        match self {
            Self::FlashAfter => "restarted-reading-the-flash",
            Self::Pulse => "restarted-after-the-reset",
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
        "spi0_ctrl2": format!("{:?}", words.cache_side_ctrl2),
        "spi0_timing_cali": format!("{:?}", words.cache_side_timing),
        "spi1": named(&COMMAND_PORT, &words.command_port),
        "flash_ctrl0_resets": format!("{:?}", words.resets),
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
    let before = ask(cx, Step::WordsBefore, ReadWords)?;
    cx.measure("before.words", words(&before));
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
    }
    let after = ask(cx, Step::WordsAfter, ReadWords)?;
    cx.measure("after.words", words(&after));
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

#[cfg(test)]
mod tests;
