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
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Read, Region, RunDuration, RunInstant, Write, offset,
};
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

/// The accelerator's memories.
const MEMORIES: [Memory; 6] = [
    Memory::K,
    Memory::Px,
    Memory::Py,
    Memory::Qx,
    Memory::Qy,
    Memory::Qz,
];

/// Where the word `index` of `memory` lies in the block.
fn place(memory: Memory, index: usize) -> Offset {
    let start = match memory {
        Memory::K => offset!(k::OFFSET),
        Memory::Px => offset!(px::OFFSET),
        Memory::Py => offset!(py::OFFSET),
        Memory::Qx => offset!(qx::OFFSET),
        Memory::Qy => offset!(qy::OFFSET),
        Memory::Qz => offset!(qz::OFFSET),
    };
    Offset::of_usize(index.saturating_mul(k::STRIDE))
        .and_then(|beyond| start.checked_add(beyond))
        .unwrap_or(start)
}

/// The first words of `memory` in `block`.
fn first(block: &BlockWords<'_>, memory: Memory) -> Number {
    let mut number = arithmetic::ZERO;
    for (index, word) in number.iter_mut().enumerate() {
        *word = block.word(place(memory, index));
    }
    number
}

/// `number` stands in the first words of `memory` in `block`.
fn put(block: &mut BlockWords<'_>, memory: Memory, number: &Number) {
    for (index, word) in number.iter().enumerate() {
        block.set(place(memory, index), *word);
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
    /// `FREE`: another block may take the accelerator.
    free: Cell<bool>,
    enabled: Cell<bool>,
    raw: Cell<bool>,
    on_curve: Cell<bool>,
    running: Cell<Running>,
}

impl Ecc {
    /// The accelerator at the journal's `region`.
    pub fn new(region: Region, pace: Pace) -> Self {
        Self {
            region,
            pace,
            ending: Cell::new(Ending::InTime),
            free: Cell::new(true),
            enabled: Cell::new(false),
            raw: Cell::new(false),
            on_curve: Cell::new(false),
            running: Cell::new(Running::No),
        }
    }

    /// Every word of every memory in `block` is `word`: what an earlier user left.
    pub fn fill(block: &mut BlockWords<'_>, word: u32) {
        for memory in MEMORIES {
            for index in 0..k::COUNT {
                block.set(place(memory, index), word);
            }
        }
    }

    /// From now on a calculation ends as `ending` says.
    pub fn ends(&self, ending: Ending) {
        self.ending.set(ending);
    }

    /// The block's reset, at `now`: its memories keep what they hold.
    pub fn reset(&self, block: &mut BlockWords<'_>, now: RunInstant) {
        self.settle(block, now);
        self.running.set(Running::No);
        block.set(offset!(conf::OFFSET), 0);
        block.set(offset!(int_ena::OFFSET), 0);
        self.free.set(true);
        self.enabled.set(false);
        self.raw.set(false);
    }

    /// Whether the interrupt stands at `now`.
    pub fn raises(&self, now: RunInstant) -> bool {
        self.enabled.get() && (self.raw.get() || self.has_ended(now))
    }

    /// Whether another block may take the accelerator, also in the middle of a calculation.
    pub fn is_free(&self) -> bool {
        self.free.get()
    }

    /// Whether a calculation runs at `now`.
    pub fn runs(&self, now: RunInstant) -> bool {
        matches!(self.running.get(), Running::Until { .. }) && !self.has_ended(now)
    }

    /// Whether a calculation's time has passed by `now`, and nothing reached the block since.
    fn has_ended(&self, now: RunInstant) -> bool {
        matches!(self.running.get(), Running::Until { end: Some(end), .. } if end <= now)
    }

    /// The first words of `memory` in `block`, as the hardware holds them at `now`.
    pub fn number(&self, block: &mut BlockWords<'_>, memory: Memory, now: RunInstant) -> Number {
        self.settle(block, now);
        first(block, memory)
    }

    /// A calculation whose time has passed by `now` ends.
    fn settle(&self, block: &mut BlockWords<'_>, now: RunInstant) {
        if let Running::Until {
            end: Some(end),
            answer,
        } = self.running.get()
            && end <= now
        {
            put(block, Memory::Px, &answer.x);
            put(block, Memory::Py, &answer.y);
            self.on_curve.set(answer.on_curve);
            block.put(offset!(conf::OFFSET), conf::START_MASK, 0);
            self.raw.set(true);
            self.running.set(Running::No);
        }
    }

    /// What `work` gives of the memories in `block` as they are.
    fn compute(block: &BlockWords<'_>, work: Option<WorkMode>) -> Answer {
        let (k, x, y) = (
            first(block, Memory::K),
            first(block, Memory::Px),
            first(block, Memory::Py),
        );
        let q = [Memory::Qx, Memory::Qy, Memory::Qz].map(|memory| first(block, memory));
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
            Some(WorkMode::ModMultiply)
                if block.word(offset!(conf::OFFSET)) & conf::MOD_BASE_MASK != 0 =>
            {
                Answer {
                    x,
                    y: arithmetic::modular(&x, &y).unwrap_or(none),
                    on_curve: false,
                }
            }
            _ => coordinates(None),
        }
    }

    /// Told of `write`, when it is one of the block's.
    pub fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.region != self.region {
            return;
        }
        self.settle(block, write.now);
        // What came of a calculation that ended before the write lies under it.
        block.set(write.offset, write.word);
        if write.offset == offset!(free::OFFSET) {
            self.free.set(write.word & free::FREE_MASK != 0);
        } else if write.offset == offset!(int_ena::OFFSET) {
            self.enabled
                .set(write.word & int_ena::CALC_DONE_INT_ENA_MASK != 0);
        } else if write.offset == offset!(int_clr::OFFSET) {
            if write.value & int_clr::CALC_DONE_INT_CLR_MASK != 0 {
                self.raw.set(false);
            }
        } else if write.offset == offset!(conf::OFFSET) {
            if write.word & conf::START_MASK != 0 {
                self.start(block, write.now);
            }
        } else {
            // It reads as written.
        }
    }

    fn start(&self, block: &BlockWords<'_>, now: RunInstant) {
        let conf = block.word(offset!(conf::OFFSET));
        let code = (conf & conf::WORK_MODE_MASK) >> conf::WORK_MODE_MASK.trailing_zeros();
        let work = COMPUTED.into_iter().find(|work| work.bits().get() == code);
        let disturbed = matches!(self.running.get(), Running::Until { .. });
        let answer = Self::compute(block, if disturbed { None } else { work });
        let end = match self.ending.get() {
            Ending::Never => None,
            Ending::InTime => now.checked_add(self.pace.of(work)),
        };
        self.running.set(Running::Until { end, answer });
    }

    /// `read` comes: when it is one of the block's, its status bits are put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != self.region {
            return;
        }
        self.settle(block, read.now);
        let bit = |set: bool, mask: u32| if set { mask } else { 0 };
        if read.offset == offset!(int_raw::OFFSET) {
            let raw = bit(self.raw.get(), int_raw::CALC_DONE_INT_RAW_MASK);
            block.set(read.offset, raw);
        } else if read.offset == offset!(int_st::OFFSET) {
            let raised = self.raw.get() && self.enabled.get();
            block.set(read.offset, bit(raised, int_st::CALC_DONE_INT_ST_MASK));
        } else if read.offset == offset!(free::OFFSET) {
            block.set(read.offset, bit(self.free.get(), free::FREE_MASK));
        } else if read.offset == offset!(conf::OFFSET) {
            let result = bit(self.on_curve.get(), conf::VERIFICATION_RESULT_MASK);
            block.put(read.offset, conf::VERIFICATION_RESULT_MASK, result);
        } else {
            // It reads as it stands.
        }
    }
}

/// The accelerator alone in a journal.
impl Answers for Ecc {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == self.region).then_some(&oer_ip_espressif_ecc_block::facts::FACTS)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        Self::read(self, block, read);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        Self::written(self, block, write);
    }
}
