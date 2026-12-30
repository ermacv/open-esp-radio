//! Whether a hart loads and stores a misaligned half, word and `f32` as an aligned one, in each
//! memory and over each end: of a line, of a page of the mapping, of the memory itself.

use std::collections::BTreeMap;

use oer_hil_host_harness::{Cause, Cx, Failure};
use oer_hil_services_hart_extensions::{
    Access, AskBuffers, Buffers, End, LINE, Look, PAGE, Ran, Reach, Record, STORED, TIMED, Which,
    pattern,
};

use crate::{ANSWER, CODE, INTERRUPT};

const LOADS: [Access; 5] = [
    Access::LoadHalf,
    Access::LoadWord,
    Access::LoadFloat,
    Access::LoadHalfByOctets,
    Access::LoadWordByOctets,
];
const STORES: [Access; 5] = [
    Access::StoreHalf,
    Access::StoreWord,
    Access::StoreFloat,
    Access::StoreHalfByOctets,
    Access::StoreWordByOctets,
];

/// The exception code of a load access fault (privileged ISA, table 3.6).
const LOAD_ACCESS_FAULT: u32 = 5;

/// The ends of the internal SRAM and the starts of the two windows of the mapping, with their
/// pages. SOURCE: `soc/espressif/esp32s31/facts/chip.toml`, `[memory]`.
const SRAM_END: u32 = 0x2f08_0000;
const PSRAM_WINDOW: u32 = 0x5000_0000;
const FLASH_WINDOW: u32 = 0x4000_0000;
const WINDOW_PAGES: u32 = 0x0400_0000 / PAGE;
/// The first page of the PSRAM that an image has: below it lies the bootstrap's probe page.
const PSRAM_FIRST: u32 = 1;

/// Where an access lies.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Place {
    Aligned,
    /// Inside a word: a half alone fits there misaligned.
    InAWord,
    /// Over the end of a word, inside a line.
    OverAWord,
    OverALine,
    OverAPage,
}

impl Place {
    const fn name(self) -> &'static str {
        match self {
            Self::Aligned => "aligned",
            Self::InAWord => "in-a-word",
            Self::OverAWord => "over-a-word",
            Self::OverALine => "over-a-line",
            Self::OverAPage => "over-a-page",
        }
    }

    /// Of `octets` at `at`, whose ends are powers of two, in a memory with pages or without.
    fn of(at: u32, octets: u32, paged: bool) -> Self {
        let over = |end: u32| (at & end.wrapping_sub(1)).saturating_add(octets) > end;
        if at.is_multiple_of(octets) {
            Self::Aligned
        } else if paged && over(PAGE) {
            Self::OverAPage
        } else if over(LINE) {
            Self::OverALine
        } else if over(4) {
            Self::OverAWord
        } else {
            Self::InAWord
        }
    }
}

/// The addresses at which `octets` are reached around `end`, the end of a line and perhaps of a
/// page: at each misalignment inside the line before it, and over the end.
fn around(end: u32, octets: u32) -> impl Iterator<Item = u32> {
    let inside = end.wrapping_sub(LINE - 8);
    let over = end.wrapping_add(1).wrapping_sub(octets);
    (inside..inside.wrapping_add(4)).chain(over..end)
}

/// What the twelve octets around `at` are to be, and what the access gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Expected {
    value: u32,
    octets: [u8; 12],
}

/// The low `octets` of `word`.
const fn low(word: u32, octets: usize) -> u32 {
    if octets == 2 { word & 0xffff } else { word }
}

/// What `access` at `at` is to leave, the octets around it being `found` before.
fn expected(access: Access, found: [u8; 12]) -> Expected {
    let count = access.octets();
    let mut octets = found;
    if access.stores() {
        for (to, from) in octets
            .iter_mut()
            .skip(4)
            .zip(STORED.to_le_bytes())
            .take(count)
        {
            *to = from;
        }
        return Expected { value: 0, octets };
    }
    let [_, _, _, _, a, b, c, d, ..] = found;
    Expected {
        value: low(u32::from_le_bytes([a, b, c, d]), count),
        octets,
    }
}

/// The octets that `record` found around its place.
fn octets(record: &Record) -> [u8; 12] {
    let [a, b, c, _] = record.words.map(u32::to_le_bytes);
    let mut whole = [0; 12];
    for (to, from) in whole.iter_mut().zip([a, b, c].concat()) {
        *to = from;
    }
    whole
}

/// Whether a load of `octets` from `at` that is put together wrongly would show among `found`: no
/// two of the eight octets of the two words that it touches are alike.
fn tells(at: u32, found: [u8; 12]) -> bool {
    let from = 4_usize.saturating_sub((at % 4) as usize);
    let words = found.iter().skip(from).take(8);
    let different: std::collections::BTreeSet<_> = words.collect();
    different.len() == 8
}

/// One access that is made.
#[derive(Clone, Copy)]
struct Made {
    memory: &'static str,
    access: Access,
    at: u32,
}

/// Why `record` of `made` refutes the feature; none where it is right. `before` is what lay
/// around the place, none where only the record says it.
fn wrong(made: &Made, record: &Record, before: Option<[u8; 12]>) -> Option<String> {
    let found = octets(record);
    let right = expected(made.access, before.unwrap_or(found));
    let left = if made.access.stores() {
        0
    } else {
        record.value
    };
    let whole = record.end == End::Returned && record.interrupts == 0;
    (!whole || left != right.value || found != right.octets).then(|| {
        let Made { memory, access, at } = made;
        format!("{access:?} at {at:#010x} of the {memory}: expected {right:x?}, read {record:x?}")
    })
}

fn reach(
    cx: &mut Cx<'_>,
    hart: Which,
    access: Access,
    at: u32,
    look: Look,
) -> Result<Record, Failure> {
    match cx.call(
        Reach {
            hart,
            access,
            at,
            look,
        },
        ANSWER,
    )? {
        Ran::Done(record) => Ok(record),
        Ran::Refused(refusal) => Err(Failure::NotJudged(
            Cause::Evidence,
            format!("{access:?} at {at:#010x}: refused {refusal:?}"),
        )),
    }
}

/// Whether a word at `at` is there.
fn is_there(cx: &mut Cx<'_>, hart: Which, at: u32) -> Result<bool, Failure> {
    let record = reach(cx, hart, Access::LoadWord, at, Look::Alone)?;
    Ok(record.end == End::Returned)
}

/// The end of the pages of `window` that are mapped in a row from its page `first` on.
fn mapped(cx: &mut Cx<'_>, hart: Which, window: u32, first: u32) -> Result<u32, Failure> {
    for page in first..WINDOW_PAGES {
        let at = window.saturating_add(page.saturating_mul(PAGE));
        if !is_there(cx, hart, at)? {
            return Ok(at);
        }
    }
    Ok(window.saturating_add(WINDOW_PAGES * PAGE))
}

/// The end of a line of the flash around which a wrong load would show, of the lines that end at
/// one of `ends`; none where none has such octets.
fn telling(
    cx: &mut Cx<'_>,
    hart: Which,
    ends: impl Iterator<Item = u32>,
) -> Result<Option<u32>, Failure> {
    for end in ends {
        let mut all = true;
        for at in [end.wrapping_sub(LINE - 8), end.wrapping_sub(4)] {
            let record = reach(cx, hart, Access::LoadWord, at, Look::Around)?;
            all &= tells(at, octets(&record));
        }
        if all {
            return Ok(Some(end));
        }
    }
    Ok(None)
}

/// The cycles of one access, by the timed row, of each kind and place.
type Times = BTreeMap<(&'static str, String, Place), Vec<u32>>;

struct Session {
    hart: Which,
    times: Times,
    wrong: Vec<String>,
    made: u32,
}

impl Session {
    /// Make each of `accesses` around `end` in `memory`.
    fn around(
        &mut self,
        cx: &mut Cx<'_>,
        (memory, end, paged): (&'static str, u32, bool),
        accesses: &[Access],
        ours: bool,
    ) -> Result<(), Failure> {
        for access in accesses.iter().copied() {
            let width = if access.octets() == 2 { 2 } else { 4 };
            // The first row of a kind fetches its own code: it is thrown away.
            let first = end.wrapping_sub(LINE - 8);
            reach(cx, self.hart, access, first, Look::Around)?;
            for at in around(end, width) {
                let record = reach(cx, self.hart, access, at, Look::Around)?;
                let made = Made { memory, access, at };
                let before = ours.then(|| {
                    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
                        .map(|octet| pattern(at.wrapping_sub(4).wrapping_add(octet)))
                });
                self.wrong.extend(wrong(&made, &record, before));
                self.made = self.made.saturating_add(1);
                let [.., cycles] = record.words;
                let place = Place::of(at, width, paged);
                self.times
                    .entry((memory, format!("{access:?}"), place))
                    .or_default()
                    .push(cycles);
            }
        }
        Ok(())
    }

    fn told(&self) -> serde_json::Value {
        let times = self.times.iter().map(|((memory, access, place), cycles)| {
            serde_json::json!({
                "memory": memory,
                "access": access,
                "place": place.name(),
                "cycles-of-the-row": cycles,
            })
        });
        serde_json::json!({
            "made": self.made,
            "accesses-in-a-row": TIMED,
            "times": times.collect::<Vec<_>>(),
        })
    }
}

/// Reach over each end and inside each line on `hart`, and then over the end of each memory.
pub(crate) fn run(cx: &mut Cx<'_>, hart: Which) -> Result<(), Failure> {
    let name = format!("{hart:?}").to_lowercase();
    let Buffers { sram, psram } = cx.call(AskBuffers {}, ANSWER)?;
    let mut session = Session {
        hart,
        times: Times::new(),
        wrong: Vec::new(),
        made: 0,
    };
    let both = [LOADS, STORES].concat();
    session.around(cx, ("sram", sram, false), &both, true)?;
    // The end of the line before it, and the page's own.
    session.around(cx, ("psram", psram.wrapping_sub(LINE), true), &both, true)?;
    session.around(cx, ("psram", psram, true), &both, true)?;

    let flash = mapped(cx, hart, FLASH_WINDOW, 0)?;
    let first = FLASH_WINDOW + LINE;
    let lines = (first..flash.min(FLASH_WINDOW + PAGE)).step_by(LINE as usize);
    let line = telling(cx, hart, lines.filter(|end| !end.is_multiple_of(PAGE)))?;
    let pages = (FLASH_WINDOW + PAGE..flash).step_by(PAGE as usize);
    let page = telling(cx, hart, pages)?;
    for end in [line, page].into_iter().flatten() {
        session.around(cx, ("flash", end, true), &LOADS, false)?;
    }

    let mut ends = Vec::new();
    let psram_end = mapped(cx, hart, PSRAM_WINDOW, PSRAM_FIRST)?;
    for (memory, end) in [("sram", SRAM_END), ("psram", psram_end), ("flash", flash)] {
        for at in end.wrapping_sub(3)..end {
            let record = reach(cx, hart, Access::LoadWord, at, Look::Alone)?;
            ends.push(serde_json::json!({
                "memory": memory,
                "at": format!("{at:#010x}"),
                "left": beyond(&record),
            }));
        }
    }
    cx.measure(format!("misaligned-{name}"), session.told());
    cx.measure(format!("misaligned-{name}-ends"), ends.into());
    cx.measure(
        format!("misaligned-{name}-flash"),
        serde_json::json!({
            "mapped-to": format!("{flash:#010x}"),
            "line": line.map(|end| format!("{end:#010x}")),
            "page": page.map(|end| format!("{end:#010x}")),
        }),
    );
    if !session.wrong.is_empty() {
        return Err(Failure::Fail(session.wrong.join("; ")));
    }
    if line.is_none() || page.is_none() {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("no end in the flash tells a wrong load: a line {line:x?}, a page {page:x?}"),
        ));
    }
    Ok(())
}

/// What a load over the end of a memory left.
fn beyond(record: &Record) -> String {
    match record.end {
        End::Returned => format!("the word {:#010x}", record.value),
        End::Trapped { cause, value, .. }
            if cause & INTERRUPT == 0 && cause & CODE == LOAD_ACCESS_FAULT =>
        {
            format!("an access fault at {value:#010x}")
        }
        End::Trapped { cause, pc, value } => {
            format!("mcause {cause:#010x}, mepc {pc:#010x}, mtval {value:#010x}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_the_widest_end_that_an_access_crosses() {
        let page = 0x5003_0000;
        for (at, octets, paged, place) in [
            (page, 4, true, Place::Aligned),
            (page + 2, 2, true, Place::Aligned),
            (page + 1, 2, true, Place::InAWord),
            (page + 3, 2, true, Place::OverAWord),
            (page + 2, 4, true, Place::OverAWord),
            (page + 63, 2, true, Place::OverALine),
            (page + 61, 4, true, Place::OverALine),
            (page - 1, 2, true, Place::OverAPage),
            (page - 3, 4, true, Place::OverAPage),
            (page - 3, 4, false, Place::OverALine),
        ] {
            assert_eq!(Place::of(at, octets, paged), place, "{at:#x}, {octets}");
        }
    }

    #[test]
    fn every_misalignment_is_reached_inside_the_line_and_over_its_end() {
        let reached = |octets| around(0x100, octets).collect::<Vec<_>>();
        assert_eq!(reached(2), [0xc8, 0xc9, 0xca, 0xcb, 0xff]);
        assert_eq!(reached(4), [0xc8, 0xc9, 0xca, 0xcb, 0xfd, 0xfe, 0xff]);
    }

    const FOUND: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

    fn record(value: u32, octets: [u8; 12]) -> Record {
        let [a, b, c, d, e, f, g, h, i, j, k, l] = octets;
        Record {
            value,
            words: [
                u32::from_le_bytes([a, b, c, d]),
                u32::from_le_bytes([e, f, g, h]),
                u32::from_le_bytes([i, j, k, l]),
                99,
            ],
            end: End::Returned,
            interrupts: 0,
        }
    }

    #[test]
    fn a_wrong_value_a_changed_octet_and_a_trap_each_refute() {
        let made = |access| Made {
            memory: "sram",
            access,
            at: 0x2f00_0101,
        };
        let is_wrong =
            |access, record: &Record| wrong(&made(access), record, Some(FOUND)).is_some();
        let loaded = record(0x0807_0605, FOUND);
        assert!(!is_wrong(Access::LoadWord, &loaded));
        assert!(!is_wrong(Access::LoadHalf, &record(0x0605, FOUND)));
        assert!(is_wrong(Access::LoadWord, &record(0x0807_0604, FOUND)));
        let mut stored = FOUND;
        stored[4] = 0xd4;
        stored[5] = 0xc3;
        assert!(!is_wrong(Access::StoreHalf, &record(0, stored)));
        assert!(is_wrong(Access::StoreWord, &record(0, stored)));
        stored[6] ^= 1;
        assert!(
            is_wrong(Access::StoreHalf, &record(0, stored)),
            "an octet beside it"
        );
        let trapped = Record {
            end: End::Trapped {
                cause: 4,
                pc: 0,
                value: 0,
            },
            ..loaded
        };
        assert!(is_wrong(Access::LoadWord, &trapped));
    }

    #[test]
    fn only_octets_that_differ_tell_a_wrong_load() {
        assert!(tells(0x4000_0001, FOUND));
        let mut alike = FOUND;
        alike[8] = alike[4];
        assert!(!tells(0x4000_0001, alike));
        // Outside of the two words that are touched.
        let mut beside = FOUND;
        beside[11] = beside[4];
        assert!(tells(0x4000_0001, beside));
    }

    #[test]
    fn a_fault_beyond_a_memory_is_told_from_a_word() {
        assert_eq!(beyond(&record(7, FOUND)), "the word 0x00000007");
        let fault = Record {
            end: End::Trapped {
                cause: 0x3800_0005,
                pc: 1,
                value: 0x2f08_0000,
            },
            ..record(0, FOUND)
        };
        assert_eq!(beyond(&fault), "an access fault at 0x2f080000");
    }
}
