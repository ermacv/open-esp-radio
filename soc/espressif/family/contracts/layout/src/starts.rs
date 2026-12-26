//! The count of the chip's starts, in reset-retained memory: the words the bootstrap
//! writes beside the boot's stage word ([`crate::boot_stage`]), right below it, and the
//! runtime reads.
//!
//! A start ends without a word where a watchdog expired, the supply fell or the
//! bootstrap itself failed. So the starts are counted and not their ends: the bootstrap
//! raises the number as soon as it holds the core beside the harts, which could write this
//! memory, and keeps the stage it found, which is where the start before this one ended.
//! The bootstrap alone writes these words. A start that ends before that is not counted.
//!
//! Beside them the bootstrap hands on where each hart stood when it was reset, as the mask
//! ROM kept it, and what it measured in this start: the slow clock's rate, and where the PSRAM
//! is read ([`PsramRead`]). A start clears both as it is counted, so what is read is this start's.
//! A start that the PSRAM refuses leaves its word too, for a host that asks a dark board.
//!
//! A word is checked by itself, since a reset may come between two of them and other
//! words have another writer: it lies beside its complement ([`checked`]). Memory without
//! power, all zeroes among it, holds none.

use core::num::NonZeroU32;

use crate::boot_stage::BootStage;

/// The number of a start since the count began, from one on.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Start(NonZeroU32);

impl Start {
    /// The first of a count: the memory held none before it.
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    /// The start `number` names; zero names none.
    pub const fn new(number: u32) -> Option<Self> {
        match NonZeroU32::new(number) {
            Some(number) => Some(Self(number)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The start after this one. After the last number the count begins anew.
    pub const fn next(self) -> Self {
        match self.0.checked_add(1) {
            Some(next) => Self(next),
            None => Self::FIRST,
        }
    }

    /// The start before this one; the first has none.
    pub const fn before(self) -> Option<Self> {
        match self.0.get().checked_sub(1) {
            Some(before) => Self::new(before),
            None => None,
        }
    }
}

/// `word` as retained memory holds it, beside its complement.
pub const fn checked(word: u32) -> [u32; 2] {
    [word, !word]
}

/// The word [`checked`] wrote, or none where memory holds anything else.
pub const fn read(held: [u32; 2]) -> Option<u32> {
    let [word, complement] = held;
    if complement == !word {
        Some(word)
    } else {
        None
    }
}

/// The name of a runtime's word, which its complement carries: where another image left a word
/// of its own at that place, a first start after a write of the flash reads none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mark(u32);

impl Mark {
    pub const fn new(name: [u8; 4]) -> Self {
        Self(u32::from_be_bytes(name))
    }

    /// `word` under this name, as retained memory holds it.
    pub const fn on(self, word: u32) -> [u32; 2] {
        [word, !word ^ self.0]
    }

    /// The word that [`Self::on`] wrote under this name; none where memory holds anything else.
    pub const fn read(self, held: [u32; 2]) -> Option<u32> {
        let [word, complement] = held;
        read([word, complement ^ self.0])
    }
}

/// The bootstrap's words: this start's number, checked, the stage found, where each hart
/// stood, the slow clock's rate in hertz, checked, what it found of the PSRAM's read
/// point, checked, and what it said on the console, two words under one check.
pub type StartWords = [u32; 12];

/// The program counter each hart had at its last reset, by its number, as the chip's mask ROM
/// keeps it. Zero is none: the supply or a reset of the whole chip took it, or the hart's
/// recorder was off.
pub type Stood = [u32; 2];

/// The words of the start that finds `held`, the stage `found` and where each hart
/// `stood`: its number is the
/// next, or the first where `held` is none. No rate is measured yet.
pub const fn started(held: StartWords, found: Option<BootStage>, stood: Stood) -> StartWords {
    let [number, complement, ..] = held;
    let start = match read([number, complement]) {
        Some(number) => match Start::new(number) {
            Some(last) => last.next(),
            None => Start::FIRST,
        },
        None => Start::FIRST,
    };
    let [number, complement] = checked(start.get());
    let found = match found {
        Some(stage) => stage.word(),
        None => 0,
    };
    let [first, second] = stood;
    [
        number, complement, found, first, second, 0, 0, 0, 0, 0, 0, 0,
    ]
}

/// This start's number, as the bootstrap wrote it; none where no bootstrap of this
/// contract did.
pub const fn number(held: StartWords) -> Option<Start> {
    let [number, complement, ..] = held;
    match read([number, complement]) {
        Some(number) => Start::new(number),
        None => None,
    }
}

/// The stage the start before this one reached last; none where memory held none.
pub const fn found(held: StartWords) -> Option<BootStage> {
    let [_, _, found, ..] = held;
    BootStage::read(found)
}

/// Where each hart stood when it was reset into this start.
pub const fn stood(held: StartWords) -> Stood {
    let [_, _, _, first, second, ..] = held;
    [first, second]
}

/// `held` with the slow clock's rate, in hertz, that this start measured.
pub const fn measured(held: StartWords, slow_clock_hertz: u32) -> StartWords {
    let [
        number,
        number_complement,
        found,
        first,
        second,
        _,
        _,
        rest @ ..,
    ] = held;
    let [read, read_complement, table, spoken, check] = rest;
    let [rate, complement] = checked(slow_clock_hertz);
    [
        number,
        number_complement,
        found,
        first,
        second,
        rate,
        complement,
        read,
        read_complement,
        table,
        spoken,
        check,
    ]
}

/// What a start found of the PSRAM's read point: points by their numbers in the chip's walk,
/// and the temperature sensor's code beside them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsramRead {
    /// It is read at `chosen`, the middle of the run of good points from `first` to `last`.
    At {
        first: u8,
        last: u8,
        chosen: u8,
        sensor: u8,
    },
    /// The longest run of good points was too short, and the start ended.
    TooNarrow { first: u8, last: u8, sensor: u8 },
    /// No point was good, and the start ended.
    Nowhere { sensor: u8 },
}

impl PsramRead {
    /// The octet of a point that there is not: no walk is as long.
    const NONE: u8 = u8::MAX;

    /// It as one word.
    pub const fn word(self) -> u32 {
        u32::from_le_bytes(match self {
            Self::At {
                first,
                last,
                chosen,
                sensor,
            } => [sensor, first, last, chosen],
            Self::TooNarrow {
                first,
                last,
                sensor,
            } => [sensor, first, last, Self::NONE],
            Self::Nowhere { sensor } => [sensor, Self::NONE, Self::NONE, Self::NONE],
        })
    }

    /// What [`Self::word`] wrote.
    pub const fn read(word: u32) -> Self {
        match word.to_le_bytes() {
            [sensor, Self::NONE, ..] => Self::Nowhere { sensor },
            [sensor, first, last, Self::NONE] => Self::TooNarrow {
                first,
                last,
                sensor,
            },
            [sensor, first, last, chosen] => Self::At {
                first,
                last,
                chosen,
                sensor,
            },
        }
    }
}

/// `held` with what this start found of the PSRAM's read point.
pub const fn searched(held: StartWords, found: PsramRead) -> StartWords {
    let [
        number,
        number_complement,
        stage,
        first,
        second,
        rate,
        rate_complement,
        _,
        _,
        table,
        spoken,
        check,
    ] = held;
    let [read, complement] = checked(found.word());
    [
        number,
        number_complement,
        stage,
        first,
        second,
        rate,
        rate_complement,
        read,
        complement,
        table,
        spoken,
        check,
    ]
}

/// What the bootstrap leaves of the console's frames to the program that it enters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spoken {
    /// The name of its table of texts.
    pub table: u32,
    /// The number of the start's next frame.
    pub next: u16,
    /// The lines that were lost and that the host was not told of; no more than fit.
    pub lost: u16,
}

/// `held` with what the bootstrap said, before it enters the program.
pub const fn said(held: StartWords, Spoken { table, next, lost }: Spoken) -> StartWords {
    let [
        number,
        number_complement,
        stage,
        first,
        second,
        rate,
        rate_complement,
        read,
        read_complement,
        ..,
    ] = held;
    let spoken = (next as u32) << 16 | lost as u32;
    [
        number,
        number_complement,
        stage,
        first,
        second,
        rate,
        rate_complement,
        read,
        read_complement,
        table,
        spoken,
        !(table ^ spoken),
    ]
}

/// What [`said`] left; none where the bootstrap left nothing of this start.
pub const fn spoken(held: StartWords) -> Option<Spoken> {
    let [.., table, spoken, check] = held;
    if check != !(table ^ spoken) {
        return None;
    }
    let [high1, high0, low1, low0] = spoken.to_be_bytes();
    Some(Spoken {
        table,
        next: u16::from_be_bytes([high1, high0]),
        lost: u16::from_be_bytes([low1, low0]),
    })
}

/// What this start found of the PSRAM's read point; none before its search ended.
pub const fn psram_read(held: StartWords) -> Option<PsramRead> {
    let [_, _, _, _, _, _, _, word, complement, ..] = held;
    match read([word, complement]) {
        Some(word) => Some(PsramRead::read(word)),
        None => None,
    }
}

/// The slow clock's rate in hertz as this start measured it; none before it did.
pub const fn slow_clock_hertz(held: StartWords) -> Option<u32> {
    let [_, _, _, _, _, rate, complement, ..] = held;
    read([rate, complement])
}

#[cfg(test)]
mod tests {
    use super::{
        Mark, PsramRead, Spoken, Start, StartWords, checked, found, measured, number, psram_read,
        read, said, searched, slow_clock_hertz, spoken, started, stood,
    };
    use crate::boot_stage::BootStage;

    #[test]
    fn each_start_has_the_next_number_and_keeps_where_the_last_one_ended() {
        let mut held: StartWords = [0; 12];
        for (count, stage) in [
            (1, None),
            (2, Some(BootStage::RuntimeEntered)),
            (3, Some(BootStage::Psram)),
        ] {
            held = started(held, stage, [count, 0]);
            assert_eq!(number(held).map(Start::get), Some(count));
            assert_eq!(found(held), stage);
            assert_eq!(stood(held), [count, 0]);
        }
    }

    #[test]
    fn a_count_that_memory_does_not_hold_begins_anew() {
        let [seven, complement] = checked(7);
        for torn in [
            [0; 12],
            [u32::MAX; 12],
            [seven, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            [seven, complement ^ 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            [0, !0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ] {
            assert_eq!(number(torn), None, "{torn:x?}");
            assert_eq!(number(started(torn, None, [0; 2])), Some(Start::FIRST));
        }
        assert_eq!(read(checked(0)), Some(0), "a word that is zero is one");
    }

    /// The rate that is read is this start's: the one before it left none behind.
    #[test]
    fn a_rate_is_the_start_s_that_measured_it() {
        let first = started([0; 12], None, [1, 2]);
        assert_eq!(slow_clock_hertz(first), None);
        let told = measured(first, 152_286);
        assert_eq!(slow_clock_hertz(told), Some(152_286));
        assert_eq!(number(told), Some(Start::FIRST));
        assert_eq!(stood(told), [1, 2]);
        let next = started(told, Some(BootStage::Handoff), [0; 2]);
        assert_eq!(slow_clock_hertz(next), None);
        assert_eq!(found(measured(next, 1)), Some(BootStage::Handoff));
    }

    #[test]
    fn a_word_is_read_under_its_own_name_alone() {
        let (well, other) = (Mark::new(*b"WELL"), Mark::new(*b"FREE"));
        for word in [0, 7, u32::MAX] {
            assert_eq!(well.read(well.on(word)), Some(word));
            assert_eq!(well.read(other.on(word)), None);
            assert_eq!(well.read(checked(word)), None, "a word without a name");
        }
        for held in [[0; 2], [u32::MAX; 2]] {
            assert_eq!(well.read(held), None);
        }
    }

    #[test]
    fn the_number_after_the_last_is_the_first() {
        let last = Start::new(u32::MAX).unwrap();
        assert_eq!(last.next(), Start::FIRST);
        assert_eq!(Start::FIRST.before(), None);
        assert_eq!(Start::FIRST.next().before(), Some(Start::FIRST));
    }

    /// What a start found of the PSRAM's read point is read as it was left, beside the rate,
    /// and the next start has none of it.
    #[test]
    fn a_read_point_is_the_start_s_that_searched_it() {
        let measured = measured(started([0; 12], None, [1, 2]), 152_286);
        assert_eq!(psram_read(measured), None);
        for found in [
            PsramRead::At {
                first: 7,
                last: 22,
                chosen: 15,
                sensor: 69,
            },
            PsramRead::TooNarrow {
                first: 11,
                last: 18,
                sensor: 255,
            },
            PsramRead::Nowhere { sensor: 0 },
        ] {
            let told = searched(measured, found);
            assert_eq!(psram_read(told), Some(found));
            assert_eq!(slow_clock_hertz(told), Some(152_286));
            assert_eq!((number(told), stood(told)), (Some(Start::FIRST), [1, 2]));
            assert_eq!(psram_read(started(told, None, [0; 2])), None);
        }
    }

    /// What the bootstrap said is read beside what it measured, and never of the start before:
    /// a program that finds nothing begins the sequence itself.
    #[test]
    fn what_was_said_is_the_start_s_that_said_it() {
        let found = PsramRead::Nowhere { sensor: 3 };
        let held = searched(measured(started([0; 12], None, [1, 2]), 152_286), found);
        assert_eq!(spoken(held), None);
        let left = Spoken {
            table: 0x5e01_a9c3,
            next: 0x0102,
            lost: 7,
        };
        let told = said(held, left);
        assert_eq!(spoken(told), Some(left));
        assert_eq!(psram_read(told), Some(found));
        assert_eq!(slow_clock_hertz(told), Some(152_286));
        assert_eq!((number(told), stood(told)), (Some(Start::FIRST), [1, 2]));
        // What is measured later does not touch it.
        assert_eq!(spoken(searched(measured(told, 1), found)), Some(left));
        assert_eq!(spoken(started(told, None, [0; 2])), None);
        let [rest @ .., check] = told;
        let [a, b, c, d, e, f, g, h, i, j, k] = rest;
        assert_eq!(spoken([a, b, c, d, e, f, g, h, i, j, k ^ 1, check]), None);
    }
}
