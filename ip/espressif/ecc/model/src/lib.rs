//! The ECC accelerator's host model (`ip/espressif/ecc`) for the journal of
//! register accesses, on the curve P-256: a start computes what the work mode
//! says of the memories' numbers, and its end comes after the time the
//! hardware takes.
//!
//! - **An end** sets the raw status and clears `START`; the memories hold the
//!   answers from then on. `INT_CLR` clears the status. The interrupt stands
//!   while the status and its enable do ([`Ecc::raises`]).
//! - **A store of the configuration over a running calculation** ends nothing:
//!   `START` reads what was stored, and the calculation goes on. A start over
//!   it spoils both: the answers are of no use.
//! - **The block's reset** ([`Ecc::reset`]), which is its chip's, ends a
//!   calculation with no status, and leaves every memory as it is.
//! - **What no source says is told apart from an answer**: a point off the
//!   curve, a number from p on, a mode this model has none of. The memories
//!   then hold [`NO_ANSWER`].
//! - **Whether another block may take the accelerator** ([`Ecc::is_free`]) is `FREE` as last
//!   stored, and one from the block's reset on.
//! - Every other word reads as written.
//!
//! SOURCE: `ip/espressif/ecc/facts/sources.toml`: `TRM_S31_V02_ECC` (the modes
//! and their memories) and `HW718_S31_ECC_20261222` (the borders, the store
//! over a running calculation, the reset, the times).
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

use core::cell::Cell;

use oer_ip_espressif_ecc_block::{
    Memory, Number, WORDS, WorkMode,
    registers::{conf, free, int_clr, int_ena, int_raw, int_st, k, px, py, qx, qy, qz},
};
use oer_portable_machine_model::{Answers, Read, Region, RunDuration, RunInstant, Write, offset};
use oer_portable_values_address_space::Offset;

mod arithmetic;
#[cfg(test)]
mod tests;

/// What each word of an answer holds that has no meaning.
pub const NO_ANSWER: u32 = 0xdead_beef;

/// How long the hardware takes for each calculation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pace {
    pub product: RunDuration,
    pub sum: RunDuration,
    pub check: RunDuration,
    pub modular: RunDuration,
}

impl Pace {
    /// From the 240 MHz reference, rounded up to a microsecond.
    pub const REFERENCE_240: Self = Self {
        product: RunDuration::from_micros(7_444),
        sum: RunDuration::from_micros(554),
        check: RunDuration::from_micros(16),
        modular: RunDuration::from_micros(4),
    };
    /// From the crystal, rounded up to a microsecond.
    pub const CRYSTAL: Self = Self {
        product: RunDuration::from_micros(44_663),
        sum: RunDuration::from_micros(3_324),
        check: RunDuration::from_micros(94),
        modular: RunDuration::from_micros(17),
    };

    /// The most from the reference at the highest protection level of the clock, rounded up to a
    /// microsecond (`HW734_S31_ECC_LEVELS_20261227`: one board at one temperature).
    pub const REFERENCE_240_PROTECTED: Self = Self {
        product: RunDuration::from_micros(19_256),
        sum: RunDuration::from_micros(1_439),
        check: RunDuration::from_micros(43),
        modular: RunDuration::from_micros(9),
    };
    /// The same from the crystal.
    pub const CRYSTAL_PROTECTED: Self = Self {
        product: RunDuration::from_micros(122_376),
        sum: RunDuration::from_micros(9_126),
        check: RunDuration::from_micros(265),
        modular: RunDuration::from_micros(50),
    };

    /// A mode this model does not compute takes the longest.
    const fn of(self, work: Option<WorkMode>) -> RunDuration {
        match work {
            Some(WorkMode::PointVerify) => self.check,
            Some(WorkMode::PointAdd) => self.sum,
            Some(WorkMode::ModMultiply) => self.modular,
            _ => self.product,
        }
    }
}

/// The work modes this model computes.
const COMPUTED: [WorkMode; 4] = [
    WorkMode::PointMultiply,
    WorkMode::PointVerify,
    WorkMode::PointAdd,
    WorkMode::ModMultiply,
];

/// Whether a started calculation ends by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ending {
    InTime,
    /// Never: what a wait's bound is for.
    Never,
}

/// What an end gives.
#[derive(Clone, Copy, Debug)]
struct Answer {
    x: Number,
    y: Number,
    on_curve: bool,
}

/// A calculation.
#[derive(Clone, Copy, Debug)]
enum Running {
    /// None: the last one's end was read, or none began.
    No,
    /// It ends at `end`, or never, with this answer.
    Until {
        end: Option<RunInstant>,
        answer: Answer,
    },
}

/// The accelerator.
pub struct Ecc {
    region: Region,
    pace: Pace,
    ending: Cell<Ending>,
    memories: [Cell<[u32; k::COUNT]>; 6],
    /// `CONF` as it was last stored.
    conf: Cell<u32>,
    /// `FREE`: another block may take the accelerator.
    free: Cell<bool>,
    enabled: Cell<bool>,
    raw: Cell<bool>,
    on_curve: Cell<bool>,
    running: Cell<Running>,
}

impl Ecc {
    /// The accelerator at the journal's `region`, its memories zero.
    pub fn new(region: Region, pace: Pace) -> Self {
        Self {
            region,
            pace,
            ending: Cell::new(Ending::InTime),
            memories: [const { Cell::new([0; k::COUNT]) }; 6],
            conf: Cell::new(0),
            free: Cell::new(true),
            enabled: Cell::new(false),
            raw: Cell::new(false),
            on_curve: Cell::new(false),
            running: Cell::new(Running::No),
        }
    }

    /// Every word of every memory is `word`: what an earlier user left.
    pub fn fill(&self, word: u32) {
        for memory in &self.memories {
            memory.set([word; k::COUNT]);
        }
    }

    /// From now on a calculation ends as `ending` says.
    pub fn ends(&self, ending: Ending) {
        self.ending.set(ending);
    }

    /// The block's reset, at `now`.
    pub fn reset(&self, now: RunInstant) {
        self.settle(now);
        self.running.set(Running::No);
        self.conf.set(0);
        self.free.set(true);
        self.enabled.set(false);
        self.raw.set(false);
    }

    /// Whether the interrupt stands at `now`.
    pub fn raises(&self, now: RunInstant) -> bool {
        self.settle(now);
        self.enabled.get() && self.raw.get()
    }

    /// Whether another block may take the accelerator, also in the middle of a calculation.
    pub fn is_free(&self) -> bool {
        self.free.get()
    }

    /// Whether a calculation runs at `now`.
    pub fn runs(&self, now: RunInstant) -> bool {
        self.settle(now);
        matches!(self.running.get(), Running::Until { .. })
    }

    /// The first words of `memory`, as the hardware holds them at `now`.
    pub fn number(&self, memory: Memory, now: RunInstant) -> Number {
        self.settle(now);
        self.first(memory)
    }

    fn cell(&self, memory: Memory) -> &Cell<[u32; k::COUNT]> {
        let [k, px, py, qx, qy, qz] = &self.memories;
        match memory {
            Memory::K => k,
            Memory::Px => px,
            Memory::Py => py,
            Memory::Qx => qx,
            Memory::Qy => qy,
            Memory::Qz => qz,
        }
    }

    fn first(&self, memory: Memory) -> Number {
        let words = self.cell(memory).get();
        let mut number = arithmetic::ZERO;
        for (word, held) in number.iter_mut().zip(words) {
            *word = held;
        }
        number
    }

    fn put(&self, memory: Memory, number: &Number) {
        let mut words = self.cell(memory).get();
        for (held, word) in words.iter_mut().zip(number) {
            *held = *word;
        }
        self.cell(memory).set(words);
    }

    /// A calculation whose time has passed by `now` ends.
    fn settle(&self, now: RunInstant) {
        if let Running::Until {
            end: Some(end),
            answer,
        } = self.running.get()
            && end <= now
        {
            self.put(Memory::Px, &answer.x);
            self.put(Memory::Py, &answer.y);
            self.on_curve.set(answer.on_curve);
            self.conf.set(self.conf.get() & !conf::START_MASK);
            self.raw.set(true);
            self.running.set(Running::No);
        }
    }

    /// The memory and the word a byte offset lies in.
    fn place(at: Offset) -> Option<(Memory, usize)> {
        let at = usize::try_from(at.get()).ok()?;
        [
            (Memory::K, k::OFFSET),
            (Memory::Px, px::OFFSET),
            (Memory::Py, py::OFFSET),
            (Memory::Qx, qx::OFFSET),
            (Memory::Qy, qy::OFFSET),
            (Memory::Qz, qz::OFFSET),
        ]
        .into_iter()
        .find_map(|(memory, start)| {
            let index = at.checked_sub(start)? / k::STRIDE;
            (index < k::COUNT).then_some((memory, index))
        })
    }

    /// What `work` gives of the memories as they are.
    fn compute(&self, work: Option<WorkMode>) -> Answer {
        let (k, x, y) = (
            self.first(Memory::K),
            self.first(Memory::Px),
            self.first(Memory::Py),
        );
        let q = [Memory::Qx, Memory::Qy, Memory::Qz].map(|memory| self.first(memory));
        let none = [NO_ANSWER; WORDS];
        let coordinates = |point: Option<(Number, Number)>| {
            let (x, y) = point.unwrap_or((none, none));
            Answer {
                x,
                y,
                on_curve: false,
            }
        };
        match work {
            Some(WorkMode::PointMultiply) => coordinates(arithmetic::product(&k, &x, &y)),
            Some(WorkMode::PointAdd) => {
                let [qx, qy, qz] = &q;
                coordinates(arithmetic::sum((&x, &y), [qx, qy, qz]))
            }
            Some(WorkMode::PointVerify) => Answer {
                x,
                y,
                on_curve: arithmetic::is_on_curve(&x, &y),
            },
            Some(WorkMode::ModMultiply) if self.conf.get() & conf::MOD_BASE_MASK != 0 => Answer {
                x,
                y: arithmetic::modular(&x, &y).unwrap_or(none),
                on_curve: false,
            },
            _ => coordinates(None),
        }
    }

    /// Told of `write`, when it is one of the block's.
    pub fn written(&self, write: &Write) {
        if write.region != self.region {
            return;
        }
        self.settle(write.now);
        if let Some((memory, index)) = Self::place(write.offset) {
            let mut words = self.cell(memory).get();
            if let Some(word) = words.get_mut(index) {
                *word = write.word;
            }
            self.cell(memory).set(words);
        } else if write.offset == offset!(free::OFFSET) {
            self.free.set(write.word & free::FREE_MASK != 0);
        } else if write.offset == offset!(int_ena::OFFSET) {
            self.enabled
                .set(write.word & int_ena::CALC_DONE_INT_ENA_MASK != 0);
        } else if write.offset == offset!(int_clr::OFFSET) {
            if write.value & int_clr::CALC_DONE_INT_CLR_MASK != 0 {
                self.raw.set(false);
            }
        } else if write.offset == offset!(conf::OFFSET) {
            self.conf.set(write.word);
            if write.word & conf::START_MASK != 0 {
                self.start(write.now);
            }
        } else {
            // It reads as written.
        }
    }

    fn start(&self, now: RunInstant) {
        let code =
            (self.conf.get() & conf::WORK_MODE_MASK) >> conf::WORK_MODE_MASK.trailing_zeros();
        let work = COMPUTED.into_iter().find(|work| work.bits().get() == code);
        let disturbed = matches!(self.running.get(), Running::Until { .. });
        let answer = self.compute(if disturbed { None } else { work });
        let end = match self.ending.get() {
            Ending::Never => None,
            Ending::InTime => now.checked_add(self.pace.of(work)),
        };
        self.running.set(Running::Until { end, answer });
    }

    /// The word `read` gets, or `None` when it is not the block's.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.region != self.region {
            return None;
        }
        self.settle(read.now);
        if let Some((memory, index)) = Self::place(read.offset) {
            return self.cell(memory).get().get(index).copied();
        }
        let bit = |set: bool, mask: u32| if set { mask } else { 0 };
        Some(if read.offset == offset!(int_raw::OFFSET) {
            bit(self.raw.get(), int_raw::CALC_DONE_INT_RAW_MASK)
        } else if read.offset == offset!(int_st::OFFSET) {
            bit(
                self.raw.get() && self.enabled.get(),
                int_st::CALC_DONE_INT_ST_MASK,
            )
        } else if read.offset == offset!(free::OFFSET) {
            bit(self.free.get(), free::FREE_MASK)
        } else if read.offset == offset!(conf::OFFSET) {
            (self.conf.get() & !conf::VERIFICATION_RESULT_MASK)
                | bit(self.on_curve.get(), conf::VERIFICATION_RESULT_MASK)
        } else {
            read.written()
        })
    }
}

/// The accelerator alone in a journal.
impl Answers for Ecc {
    fn written(&self, write: &Write) {
        self.written(write);
    }

    fn answer(&self, read: &Read) -> u32 {
        self.answer(read).unwrap_or_else(|| read.written())
    }
}
