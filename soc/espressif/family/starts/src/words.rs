//! The count of the chip's starts, in reset-retained memory: the words the bootstrap
//! writes beside the boot's stage word ([`crate::stage`]), right below it, and the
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
//! A start that refuses anywhere leaves its step and its reason ([`Refused`]) under its
//! own number, for the next one and its program.
//!
//! A word is checked by itself, since a reset may come between two of them and other
//! words have another writer: it lies beside its complement ([`checked`]). Memory without
//! power, all zeroes among it, holds none.

use core::num::NonZeroU32;

use crate::stage::BootStage;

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

/// The program counter each hart had at its last reset, by its number, as the chip's mask ROM
/// keeps it. Zero is none: the supply or a reset of the whole chip took it, or the hart's
/// recorder was off.
pub type Stood = [u32; 2];

/// The bootstrap's words of this start, as retained memory holds them. Every bit pattern is a
/// value; what is read of it is checked field by field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, bytemuck::AnyBitPattern)]
#[repr(C)]
pub struct StartWords {
    /// Its number, [`checked`].
    number: [u32; 2],
    /// The word of the stage that the start before this one reached last.
    found: u32,
    stood: Stood,
    /// The slow clock's rate in hertz, [`checked`].
    slow_clock: [u32; 2],
    /// The word of a [`PsramRead`], [`checked`].
    psram_read: [u32; 2],
    /// MEASURE: what the start found and did, [`checked`] each.
    seen: [[u32; 2]; 2],
    said: Said,
    refused: RefusedWords,
}

include!(concat!(env!("OUT_DIR"), "/start-words.rs"));

const _: () = {
    if size_of::<StartWords>() != START_WORDS_BYTES {
        panic!(
            "the bootstrap's words fill what the links keep for them below the boot's stage word"
        );
    }
};

/// What the bootstrap said on the console, under one check: a start that ends between its words
/// leaves none.
#[derive(Clone, Copy, Debug, Eq, PartialEq, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Said {
    texts: u32,
    next: u16,
    lost: u16,
    /// The complement of both words before it, one over the other.
    check: u32,
}

impl Said {
    const fn check(texts: u32, next: u16, lost: u16) -> u32 {
        !(texts ^ ((next as u32) << 16 | lost as u32))
    }
}

/// Why the bootstrap refused, under one check.
#[derive(Clone, Copy, Debug, Eq, PartialEq, bytemuck::AnyBitPattern)]
#[repr(C)]
struct RefusedWords {
    texts: u32,
    step: u32,
    reason: u32,
    /// The number of the start that refused.
    start: u32,
    /// The complement of the four, each turned by another number of bits.
    check: u32,
}

impl RefusedWords {
    const NONE: Self = Self {
        texts: 0,
        step: 0,
        reason: 0,
        start: 0,
        check: 0,
    };

    const fn check(self) -> u32 {
        !(self.texts
            ^ self.step.rotate_left(8)
            ^ self.reason.rotate_left(16)
            ^ self.start.rotate_left(24))
    }
}

/// The step of a start that refused and why, each by the number of its text in the
/// bootstrap's table. The host has the words, the chip none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused {
    /// The name of the table of texts, by which a later image tells whether it is its own.
    pub table: u32,
    pub step: u32,
    pub reason: u32,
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

impl StartWords {
    /// Of a memory that holds none.
    pub const NONE: Self = Self {
        number: [0; 2],
        found: 0,
        stood: [0; 2],
        slow_clock: [0; 2],
        psram_read: [0; 2],
        seen: [[0; 2]; 2],
        said: Said {
            texts: 0,
            next: 0,
            lost: 0,
            check: 0,
        },
        refused: RefusedWords::NONE,
    };

    /// The words of the start that finds these, the stage `found` and where each hart
    /// `stood`: its number is the next, or the first where these have none. Nothing is measured
    /// and nothing said yet.
    pub const fn started(self, found: Option<BootStage>, stood: Stood) -> Self {
        let start = match self.number() {
            Some(last) => last.next(),
            None => Start::FIRST,
        };
        Self {
            number: checked(start.get()),
            found: match found {
                Some(stage) => stage.word(),
                None => 0,
            },
            stood,
            refused: self.refused,
            ..Self::NONE
        }
    }

    /// These with the slow clock's rate, in hertz, that this start measured.
    pub const fn measured(self, slow_clock_hertz: u32) -> Self {
        Self {
            slow_clock: checked(slow_clock_hertz),
            ..self
        }
    }

    /// These with what this start found of the PSRAM's read point.
    pub const fn searched(self, found: PsramRead) -> Self {
        Self {
            psram_read: checked(found.word()),
            ..self
        }
    }

    /// MEASURE: these with the word `at` of what the start saw.
    pub const fn seeing(self, [first, second]: [Option<u32>; 2]) -> Self {
        let [was_first, was_second] = self.seen;
        Self {
            seen: [
                match first {
                    Some(word) => checked(word),
                    None => was_first,
                },
                match second {
                    Some(word) => checked(word),
                    None => was_second,
                },
            ],
            ..self
        }
    }

    /// MEASURE: what the start saw.
    pub const fn seen(self) -> [Option<u32>; 2] {
        let [first, second] = self.seen;
        [read(first), read(second)]
    }

    /// These with why this start refused; without a number of it, as they are.
    pub const fn refused_with(
        self,
        Refused {
            table,
            step,
            reason,
        }: Refused,
    ) -> Self {
        let Some(this) = self.number() else {
            return self;
        };
        let refused = RefusedWords {
            texts: table,
            step,
            reason,
            start: this.get(),
            check: 0,
        };
        Self {
            refused: RefusedWords {
                check: refused.check(),
                ..refused
            },
            ..self
        }
    }

    /// Why the start before this one refused; none where it did not, or was cut off.
    pub const fn last_refused(self) -> Option<Refused> {
        let (held, last) = match self.number() {
            Some(this) => (self.refused, this.before()),
            None => return None,
        };
        match last {
            Some(last) if held.start == last.get() && held.check == held.check() => Some(Refused {
                table: held.texts,
                step: held.step,
                reason: held.reason,
            }),
            _ => None,
        }
    }

    /// These with what the bootstrap said, before it enters the program.
    pub const fn said(self, Spoken { table, next, lost }: Spoken) -> Self {
        Self {
            said: Said {
                texts: table,
                next,
                lost,
                check: Said::check(table, next, lost),
            },
            ..self
        }
    }

    /// This start's number, as the bootstrap wrote it; none where no bootstrap of this
    /// contract did.
    pub const fn number(self) -> Option<Start> {
        match read(self.number) {
            Some(number) => Start::new(number),
            None => None,
        }
    }

    /// The stage the start before this one reached last; none where memory held none.
    pub const fn found(self) -> Option<BootStage> {
        BootStage::read(self.found)
    }

    /// Where each hart stood when it was reset into this start.
    pub const fn stood(self) -> Stood {
        self.stood
    }

    /// The slow clock's rate in hertz as this start measured it; none before it did.
    pub const fn slow_clock_hertz(self) -> Option<u32> {
        read(self.slow_clock)
    }

    /// What this start found of the PSRAM's read point; none before its search ended.
    pub const fn psram_read(self) -> Option<PsramRead> {
        match read(self.psram_read) {
            Some(word) => Some(PsramRead::read(word)),
            None => None,
        }
    }

    /// What the bootstrap of this start said; none before it left it.
    pub const fn spoken(self) -> Option<Spoken> {
        let Said {
            texts,
            next,
            lost,
            check,
        } = self.said;
        if check != Said::check(texts, next, lost) {
            return None;
        }
        Some(Spoken {
            table: texts,
            next,
            lost,
        })
    }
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

#[cfg(test)]
mod tests {
    use super::{Mark, PsramRead, Refused, Spoken, Start, StartWords, checked, read};
    use crate::stage::BootStage;

    #[test]
    fn each_start_has_the_next_number_and_keeps_where_the_last_one_ended() {
        let mut held = StartWords::NONE;
        for (count, stage) in [
            (1, None),
            (2, Some(BootStage::RuntimeEntered)),
            (3, Some(BootStage::Psram)),
        ] {
            held = held.started(stage, [count, 0]);
            assert_eq!(held.number().map(Start::get), Some(count));
            assert_eq!(held.found(), stage);
            assert_eq!(held.stood(), [count, 0]);
        }
    }

    #[test]
    fn a_count_that_memory_does_not_hold_begins_anew() {
        let [seven, complement] = checked(7);
        for number in [
            [0; 2],
            [u32::MAX; 2],
            [seven, 0],
            [seven, complement ^ 1],
            [0, !0],
        ] {
            let torn = StartWords {
                number,
                ..StartWords::NONE
            };
            assert_eq!(torn.number(), None, "{torn:x?}");
            assert_eq!(torn.started(None, [0; 2]).number(), Some(Start::FIRST));
        }
        assert_eq!(read(checked(0)), Some(0), "a word that is zero is one");
    }

    /// The rate that is read is this start's: the one before it left none behind.
    #[test]
    fn a_rate_is_the_start_s_that_measured_it() {
        let first = StartWords::NONE.started(None, [1, 2]);
        assert_eq!(first.slow_clock_hertz(), None);
        let told = first.measured(152_286);
        assert_eq!(told.slow_clock_hertz(), Some(152_286));
        assert_eq!(told.number(), Some(Start::FIRST));
        let mut torn = told;
        torn.slow_clock[0] ^= 1;
        assert_eq!(torn.slow_clock_hertz(), None, "a torn word");
        assert_eq!(told.stood(), [1, 2]);
        let next = told.started(Some(BootStage::Handoff), [0; 2]);
        assert_eq!(next.slow_clock_hertz(), None);
        assert_eq!(next.measured(1).found(), Some(BootStage::Handoff));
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
        let measured = StartWords::NONE.started(None, [1, 2]).measured(152_286);
        assert_eq!(measured.psram_read(), None);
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
            let told = measured.searched(found);
            assert_eq!(told.psram_read(), Some(found));
            assert_eq!(told.slow_clock_hertz(), Some(152_286));
            assert_eq!((told.number(), told.stood()), (Some(Start::FIRST), [1, 2]));
            assert_eq!(told.started(None, [0; 2]).psram_read(), None);
        }
    }

    /// What the bootstrap said is read beside what it measured, and never of the start before:
    /// a program that finds nothing begins the sequence itself.
    #[test]
    fn what_was_said_is_the_start_s_that_said_it() {
        let found = PsramRead::Nowhere { sensor: 3 };
        let held = StartWords::NONE
            .started(None, [1, 2])
            .measured(152_286)
            .searched(found);
        assert_eq!(held.spoken(), None);
        let left = Spoken {
            table: 0x5e01_a9c3,
            next: 0x0102,
            lost: 7,
        };
        let told = held.said(left);
        assert_eq!(told.spoken(), Some(left));
        // Nothing else of the words changed, and what is measured later does not touch it.
        let held_again = StartWords {
            said: held.said,
            ..told
        };
        assert_eq!(held_again, held);
        assert_eq!(told.measured(1).searched(found).spoken(), Some(left));
        assert_eq!(told.started(None, [0; 2]).spoken(), None);
        let mut torn = told;
        torn.said.lost ^= 1;
        assert_eq!(torn.spoken(), None);
    }

    /// A start that refused tells the next one its step and its reason, and no later one; what is
    /// torn or was never written tells nothing.
    #[test]
    fn why_a_start_refused_is_told_to_the_next_one_alone() {
        let why = Refused {
            table: 0x5e01_a9c3,
            step: 0x0102,
            reason: 0x0304,
        };
        assert_eq!(StartWords::NONE.refused_with(why), StartWords::NONE);
        let held = StartWords::NONE.started(None, [1, 2]).measured(152_286);
        let told = held.refused_with(why);
        assert_eq!(told.slow_clock_hertz(), Some(152_286));
        assert_eq!(told.last_refused(), None, "it is of this start");
        let next = |held: StartWords| held.started(Some(BootStage::Init), [0; 2]);
        assert_eq!(next(held).last_refused(), None);
        assert_eq!(next(told).last_refused(), Some(why));
        assert_eq!(next(told).measured(1).last_refused(), Some(why));
        assert_eq!(next(next(told)).last_refused(), None);
        // One that refuses too is told in its place.
        let again = Refused { reason: 5, ..why };
        assert_eq!(
            next(next(told).refused_with(again)).last_refused(),
            Some(again)
        );
        for torn in [
            Refused { table: 0, ..why },
            Refused { step: 0, ..why },
            Refused { reason: 0, ..why },
            Refused {
                step: why.reason,
                reason: why.step,
                ..why
            },
        ] {
            let mut held = held.refused_with(torn);
            held.refused.check = told.refused.check;
            assert_eq!(next(held).last_refused(), None, "{torn:?}");
        }
    }
}
