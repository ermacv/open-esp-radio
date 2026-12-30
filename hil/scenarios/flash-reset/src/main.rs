#![forbid(unsafe_code)]

//! What the flash controller's reset clears and the
//! flash driver's take after it, over the probe
//! `esp32s31-flash-reset`. Three cases, each ending with the board's reset.
//! `flash-reset`, in its order: the words, the flash MMU and one word of
//! the flash's window before; the pulse; the words, each of which is the
//! reset that the facts tell, and the MMU after; a word of a line not read
//! before, whose load ends the boot by an access fault. `take-after-reset`: a word of a flash
//! page read through one MMU entry; the pulse; the driver's take; the same
//! word read through another entry of that page. `load-with-the-bus-shut`
//! (Q3): a flash page read by loads while core 0's instruction fetch is
//! suspended, against the command port's read of it, asked twice in one
//! session with two ways to open the instruction bus again; what the loads
//! read is judged by the record the device keeps over a reset, the opening
//! by whether the device came back. Each answer is bounded; but for that
//! request's, one that does not come ends the case with the verdict that
//! names its step. See the README.

use std::time::Duration;

use oer_board_host_link::CallError;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Scenario};
use oer_hil_services_flash_reset::{
    Bus, Controller, Ctrl1, Ctrl2, FlashRead, Found, MMU_CHUNK, MmuEntries, Opening, PageRead,
    Pulse, Pulsed, Read, ReadFlash, ReadMmu, ReadPage, ReadRecord, ReadShut, ReadShutRecord,
    ReadWords, RecordRead, Request, ShutRead, ShutRecord, ShutRecordRead, ShutStep, Start, Take,
    Taken, TimingCali, Words, WordsRead,
    words::{CACHE_SIDE, COMMAND_PORT, WordName},
};
use oer_protocols_host_link_wire::{Service as _, Whole};

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::{Index, bits::U32};

mod facts;

use facts::{Compared, Facts};

const SCENARIO: Scenario = Scenario::new("flash-reset", "esp32s31-flash-reset", &[Request::KEYS]);

/// The bound of each answer: every request is a few register reads or one
/// word of the window.
const ANSWER: Duration = Duration::from_secs(5);

/// The flash MMU's entries (`oer_soc_espressif_esp32s31_drivers_flash::WINDOW`).
const ENTRIES: usize = 1024;

/// An entry of the flash MMU.
type Entry = Index<ENTRIES>;

/// `MMU_ITEM_CONTENT.VALID` (`ip/espressif/spi-mem-c/facts/type.toml`, bit 12) and `PADDR` (bits
/// 10:0).
const VALID: u32 = 1 << 12;
const PAGE_BITS: u32 = 11;

/// A page of the flash, as an entry names it.
type Page = U32<PAGE_BITS>;

/// The window read before the pulse, at the page's start, and after it, at
/// a line of the same page the cache was not given.
const BEFORE_OFFSET: Offset = Offset::new(0);
const AFTER_OFFSET: Offset = Offset::new(0x8000);

/// The MMU's page (`mmu-page-bytes` of `soc/espressif/family/facts/layers/family.toml`).
const PAGE_BYTES: Offset = Offset::new(0x1_0000);

const _: () = {
    if AFTER_OFFSET.get() == BEFORE_OFFSET.get()
        || !AFTER_OFFSET.get().is_multiple_of(4)
        || AFTER_OFFSET.get() >= PAGE_BYTES.get()
    {
        panic!("the read after the reset is a word of the page the read before did not touch");
    }
};

const CASES: &[Case] = &[
    Case {
        name: "flash-reset",
        within: Duration::from_secs(300),
        run,
    },
    Case {
        name: "take-after-reset",
        within: Duration::from_secs(300),
        run: take_after_reset,
    },
    Case {
        name: "load-with-the-bus-shut",
        within: Duration::from_secs(300),
        run: load_with_the_bus_shut,
    },
];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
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
    ShutRecord,
    Page,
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
            Self::ShutRecord => "stalled-answering-the-record",
            Self::Page => "stalled-answering-a-page",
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
fn ask<E: Whole>(cx: &mut Cx<'_>, step: Step, request: E) -> Result<E::Response<'static>, Failure> {
    let device = cx.device("dut")?;
    match device.request(request, ANSWER) {
        Ok(response) => Ok(response),
        Err(error) => {
            let named = missing(step, &error);
            if let Some(verdict) = named {
                cx.measure("verdict", serde_json::json!(verdict));
                return Err(Failure::Fail(format!("{verdict}: {error}")));
            }
            Err(Failure::NotJudged(
                Cause::Link,
                format!("{step:?}: {error}"),
            ))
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
) -> Result<Vec<u32>, Failure> {
    let mut values = Vec::with_capacity(names.len());
    while values.len() < names.len() {
        let first = u16::try_from(values.len()).map_err(|_| Failure::Defect("record".into()))?;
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
    values.truncate(names.len());
    Ok(values)
}

/// Both controllers' recorded words.
struct Records {
    cache_side: Vec<u32>,
    command_port: Vec<u32>,
}

impl Records {
    fn read(cx: &mut Cx<'_>, step: Step) -> Result<Self, Failure> {
        Ok(Self {
            cache_side: read_record(cx, step, Controller::CacheSide, CACHE_SIDE)?,
            command_port: read_record(cx, step, Controller::CommandPort, COMMAND_PORT)?,
        })
    }

    fn measured(&self) -> serde_json::Value {
        serde_json::json!({
            "spi0": named(CACHE_SIDE, &self.cache_side),
            "spi1": named(COMMAND_PORT, &self.command_port),
        })
    }
}

/// Every word of the two controllers read behind the reset, against the reset the facts tell.
fn compared(facts: &Facts, words: &Words, records: &Records) -> Compared {
    fn lanes<const N: usize>(names: [&str; N], values: [u32; N]) -> Vec<(&str, u32)> {
        names.into_iter().zip(values).collect()
    }
    let mut compared = Compared::default();
    compared.words(&facts.cache_side, CACHE_SIDE, &records.cache_side);
    compared.words(&facts.command_port, COMMAND_PORT, &records.command_port);
    for (register, lanes) in [
        (
            "spi_mem_ctrl1",
            lanes(Ctrl1::FIELDS, words.cache_side_ctrl1.0),
        ),
        (
            "spi_mem_ctrl2",
            lanes(Ctrl2::FIELDS, words.cache_side_ctrl2.0),
        ),
        (
            "spi_mem_timing_cali",
            lanes(TimingCali::FIELDS, words.cache_side_timing.0),
        ),
    ] {
        compared.fields(&facts.cache_side, register, &lanes);
    }
    compared
}

/// The first two valid entries that map one flash page, the later first:
/// the entry to read through before the reset, and the one after the take.
/// The cache keeps a line by its address in the window, so the word read
/// through one entry is not in the cache for the other.
fn two_entries_of_one_page(valid: &[(Entry, Page)]) -> Option<(Entry, Entry)> {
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
fn valid_entries(entries: &[u32]) -> (Vec<(Entry, Page)>, usize) {
    let valid = Entry::every()
        .zip(entries)
        .filter(|(_, content)| *content & VALID != 0)
        .map(|(index, content)| (index, Page::field::<0>(*content)))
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
            .map(|(entry, page)| serde_json::json!({"entry": entry.get(), "page": page.get()}))
            .collect::<Vec<_>>(),
        "invalid": invalid,
    })
}

/// Every entry of the MMU, chunk by chunk.
fn read_mmu(cx: &mut Cx<'_>, step: Step) -> Result<Vec<u32>, Failure> {
    let chunk = u16::try_from(MMU_CHUNK).map_err(|_| Failure::Defect("chunk".into()))?;
    let mut entries = Vec::with_capacity(ENTRIES);
    let mut first = 0_u16;
    while usize::from(first) < ENTRIES {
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
    let facts = Facts::read().map_err(|why| Failure::NotJudged(Cause::Stand, why))?;
    let before = read_words(cx, Step::WordsBefore)?;
    cx.measure("before.words", words(&before));
    let records = Records::read(cx, Step::RecordBefore)?;
    cx.measure("before.record", records.measured());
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
            entry: entry.to_u16(),
            offset: BEFORE_OFFSET.get(),
        },
    )?;
    cx.measure("before.flash", flash(read));
    let page = match read {
        FlashRead::Read { address, .. } => address,
        FlashRead::OutOfWindow => {
            return Err(Failure::Fail(
                "the entry's page is out of the window".into(),
            ));
        }
    };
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
    let records = Records::read(cx, Step::RecordAfter)?;
    cx.measure("after.record", records.measured());
    let compared = compared(&facts, &after, &records);
    cx.measure(
        "after.facts",
        serde_json::json!({
            "equal": compared.equal,
            "untold": compared.untold,
            "differ": compared.differ,
        }),
    );
    let entries = read_mmu(cx, Step::MmuAfter)?;
    cx.measure("after.mmu", mmu(&entries));
    faults(cx, entry, page.saturating_add(AFTER_OFFSET.get()))?;
    if compared.differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "behind the reset: {}",
            compared.differ.join("; ")
        )))
    }
}

/// Read the flash at `address`, a word of `entry`'s page, behind the reset and without the
/// set-up: the board ends by the load's access fault there and starts again. Every other end
/// fails.
///
/// SOURCE: HW_S31_FLASH_RESET_WORDS_20261221.
fn faults(cx: &mut Cx<'_>, entry: Entry, address: u32) -> Result<(), Failure> {
    // What an earlier boot told of its own end is not this one's.
    let heard = cx.heard()?.len();
    let request = ReadFlash {
        entry: entry.to_u16(),
        offset: AFTER_OFFSET.get(),
    };
    let (verdict, ended) = match cx.device("dut")?.request(request, ANSWER) {
        Ok(read) => {
            cx.measure("after.flash", flash(read));
            cx.reset()?;
            (
                "answered-behind-the-reset",
                Err("the flash is read behind its controllers' reset".to_owned()),
            )
        }
        Err(CallError::Rebooted { .. }) => {
            cx.follow_restart()?;
            match facts::ended_by_the_load(cx.heard()?.get(heard..).unwrap_or_default(), address) {
                Ok(()) => ("faulted-at-the-load", Ok(())),
                Err(reason) => (Step::FlashAfter.restarted(), Err(reason)),
            }
        }
        Err(error) => {
            let Some(verdict) = missing(Step::FlashAfter, &error) else {
                return Err(Failure::NotJudged(
                    Cause::Link,
                    format!("the flash: {error}"),
                ));
            };
            (verdict, Err(error.to_string()))
        }
    };
    cx.measure("verdict", serde_json::json!(verdict));
    ended.map_err(|reason| Failure::Fail(format!("{verdict}: {reason}")))
}

/// `page` as the request carries it.
fn sent(page: Page) -> Result<u16, Failure> {
    u16::try_from(page.get()).map_err(|_| Failure::Defect("a page past the request's".into()))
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
            entry: before_entry.to_u16(),
            offset: AFTER_OFFSET.get(),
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
            entry: after_entry.to_u16(),
            offset: AFTER_OFFSET.get(),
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

/// The two pages of the shut reads and where in them, in the MMU's pages:
/// the application's first page, which the loader maps, and the flash's
/// first page, which no entry maps, at the loader's image (0x2000 on) in it.
const FIRST_PAGE: Page = Page::constant::<1>();
const SECOND_PAGE: Page = Page::constant::<0>();

/// The shut reads of one session: the name each one's verdicts carry, the
/// opening asked and the place in the pages. The second reads another flash
/// page, which no load of the boot has read.
const SHUT_READS: [(&str, Opening, Offset); 2] = [
    ("read-back", Opening::ReadBack, Offset::new(0x3000)),
    (
        "read-back-and-settle",
        Opening::ReadBackAndSettle,
        Offset::new(0x3400),
    ),
];

/// A line of the data cache, in words.
const LINE_WORDS: usize = 16;

/// The words of each of the shut reads.
struct ShutPages {
    first: Vec<u32>,
    second: Vec<u32>,
    open: Vec<u32>,
    kept: Vec<u32>,
    shut: Vec<u32>,
    reopened: Vec<u32>,
}

/// `words` line by line of the data cache.
fn lines(words: &[u32]) -> Vec<Vec<u32>> {
    let mut lines = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if index % LINE_WORDS == 0 {
            lines.push(Vec::with_capacity(LINE_WORDS));
        }
        if let Some(line) = lines.last_mut() {
            line.push(*word);
        }
    }
    lines
}

/// How a shut read's request ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ending {
    Answered(ShutRead),
    /// The device started again before it answered.
    Restarted,
    /// No answer within its bound; the board was reset.
    Stalled,
}

/// What the loads read with the bus shut, by the record alone. `equal` says
/// that they read the flash: every other name is a doubt or a refusal. How
/// the bus opened afterwards is no part of it.
fn loads_verdict(record: &ShutRecord, pages: &ShutPages) -> Result<&'static str, &'static str> {
    let first = lines(&pages.first);
    let second = lines(&pages.second);
    let blank = |line: &Vec<u32>| line.iter().all(|word| *word == 0 || *word == u32::MAX);
    if record.step == ShutStep::Refused {
        Err("suspension-refused")
    } else if record.step < ShutStep::Compared {
        Err("loads-not-ended")
    } else if record.while_loading != Some(Bus::Shut) {
        Err("bus-not-shut")
    } else if second.is_empty() || second.iter().any(blank) {
        // A line of zeros or of an erased flash is no evidence of a read.
        Err("no-reference")
    } else if first
        .iter()
        .zip(&second)
        .any(|(first, second)| first == second)
    {
        // A line kept of the first page would pass for the second's.
        Err("pages-alike")
    } else if pages.open != pages.first {
        Err("open-loads-read-another-word")
    } else if pages.kept != pages.first {
        // The cache did not answer with its lines: a hit cannot be told.
        Err("kept-lines-not-shown")
    } else if pages.shut == pages.first {
        Err("answered-from-the-cache")
    } else if pages.shut != pages.second {
        Err("another-word-with-the-bus-shut")
    } else if record.equal != [u32::MAX; 2] || record.differs.is_some() {
        // The device's own comparison, before the bus opened, says otherwise.
        Err("record-disagrees-with-its-words")
    } else {
        Ok("equal")
    }
}

/// Whether the opening is enough for a caller whose code is fetched over
/// the bus: the request came back, and loads read the page again. What the
/// loads read with the bus shut is no part of it.
fn opening_verdict(
    ending: Ending,
    record: &ShutRecord,
    pages: &ShutPages,
) -> Result<&'static str, &'static str> {
    match ending {
        Ending::Answered(ShutRead::Done) => {
            if record.after_opening != Some(Bus::Open) {
                Err("returned-with-the-bus-reading-shut")
            } else if pages.reopened == pages.second {
                Ok("returned")
            } else {
                Err("returned-and-read-another-word")
            }
        }
        Ending::Answered(_) => Err("not-asked"),
        Ending::Restarted | Ending::Stalled if record.step < ShutStep::Compared => {
            Err("ended-before-the-opening")
        }
        Ending::Restarted if record.step == ShutStep::Compared => Err("faulted-at-the-return"),
        Ending::Stalled if record.step == ShutStep::Compared => Err("stalled-at-the-return"),
        Ending::Restarted | Ending::Stalled => Err("ended-after-the-return"),
    }
}

/// A page's words, as measured.
fn page(words: &[u32]) -> serde_json::Value {
    words
        .iter()
        .map(|word| serde_json::json!(format!("{word:#010x}")))
        .collect::<Vec<_>>()
        .into()
}

fn read_page(cx: &mut Cx<'_>, read: Read) -> Result<Vec<u32>, Failure> {
    let PageRead {
        read: answered,
        words,
    } = ask(cx, Step::Page, ReadPage { read })?;
    if answered == read {
        Ok(words.concat())
    } else {
        Err(Failure::Fail(format!("asked {read:?}, got {answered:?}")))
    }
}

/// The host's number of a shut read: the running boot's low half, and the
/// read's place in the session.
fn run_number(boot_id: u64, index: u32) -> u32 {
    let [a, b, c, d, ..] = boot_id.to_le_bytes();
    u32::from_le_bytes([a, b, c, d]).wrapping_add(index)
}

/// Ask one shut read and continue on the boot that runs after it.
fn ask_shut(cx: &mut Cx<'_>, request: ReadShut) -> Result<Ending, Failure> {
    match cx.device("dut")?.request(request, ANSWER) {
        Ok(answer) => Ok(Ending::Answered(answer)),
        Err(CallError::Rebooted { .. }) => {
            cx.follow_restart()?;
            Ok(Ending::Restarted)
        }
        Err(CallError::Unconfirmed { .. }) => {
            cx.reset()?;
            Ok(Ending::Stalled)
        }
        Err(error) => Err(Failure::NotJudged(
            Cause::Link,
            format!("the shut read: {error}"),
        )),
    }
}

/// The record of the read numbered `run`.
fn read_shut_record(cx: &mut Cx<'_>, run: u32) -> Result<ShutRecord, Failure> {
    match ask(cx, Step::ShutRecord, ReadShutRecord)? {
        ShutRecordRead::Read(record) if record.run == run => Ok(record),
        other => Err(Failure::Fail(format!(
            "no record of the read {run:#010x}: {other:?}"
        ))),
    }
}

fn load_with_the_bus_shut(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut refused = Vec::new();
    for (index, (name, opening, offset)) in (0..).zip(SHUT_READS) {
        let run = run_number(cx.boot()?.boot_id, index);
        let ending = ask_shut(
            cx,
            ReadShut {
                run,
                opening,
                first: sent(FIRST_PAGE)?,
                second: sent(SECOND_PAGE)?,
                offset: offset.get(),
            },
        )?;
        cx.measure(
            format!("{name}.ending"),
            serde_json::json!(format!("{ending:?}")),
        );
        let record = read_shut_record(cx, run)?;
        cx.measure(
            format!("{name}.record"),
            serde_json::json!({
                "step": format!("{:?}", record.step),
                "while-loading": format!("{:?}", record.while_loading),
                "after-opening": format!("{:?}", record.after_opening),
                "equal": record.equal.map(|mask| format!("{mask:#010x}")),
                "differs": format!("{:x?}", record.differs),
                "cycles": {
                    "open": record.cycles.open, "kept": record.cycles.kept,
                    "shut": record.cycles.shut, "reopened": record.cycles.reopened,
                },
            }),
        );
        let pages = ShutPages {
            first: read_page(cx, Read::FirstByCommand)?,
            second: read_page(cx, Read::SecondByCommand)?,
            open: read_page(cx, Read::Open)?,
            kept: read_page(cx, Read::Kept)?,
            shut: read_page(cx, Read::Shut)?,
            reopened: read_page(cx, Read::Reopened)?,
        };
        for (read, words) in [
            ("first-by-command", &pages.first),
            ("second-by-command", &pages.second),
            ("open", &pages.open),
            ("kept", &pages.kept),
            ("shut", &pages.shut),
            ("reopened", &pages.reopened),
        ] {
            cx.measure(format!("{name}.page.{read}"), page(words));
        }
        for (of, verdict) in [
            ("loads", loads_verdict(&record, &pages)),
            ("opening", opening_verdict(ending, &record, &pages)),
        ] {
            let (Ok(word) | Err(word)) = verdict;
            cx.measure(format!("{name}.verdict.{of}"), serde_json::json!(word));
            if verdict.is_err() {
                refused.push(format!("{name}: {of}: {word}"));
            }
        }
    }
    cx.reset()?;
    if refused.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refused.join("; ")))
    }
}

#[cfg(test)]
mod tests;
