//! What hart 0 did, by who ran it: its cycles and its instructions, parted exactly into the handlers of the radio's
//! level, the level's task and what is below them.
//!
//! **A context's own clock** is the hart's counters without what ran above it ([`own`]): it stands while a handler runs
//! over the level's task. So a context adds the difference of two reads of its own clock, and no account knows of
//! another's edges.
//!
//! One writer an account: the contexts of one level, none of which interrupts another. Its reader is below it on the
//! same hart, or it is itself: a write comes between two instructions of a read whole or not at all, and the count of
//! the entries tells the reader that one came.
//!
//! Only a build of the `cpu-load` instrumentation class keeps them (`oer_cpu_load`): some forty instructions an entry of
//! the level and twenty one of a handler.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::Ticks;

/// The counter of the instructions that a hart retired.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Instructions {}

/// A stretch of a hart's work, or all of it since its counters began.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    pub cycles: Ticks<HartCycles, u64>,
    pub instructions: Ticks<Instructions, u64>,
}

impl Work {
    /// What came to `earlier` until this.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Self {
        Self {
            cycles: self.cycles.saturating_sub(earlier.cycles),
            instructions: self.instructions.saturating_sub(earlier.instructions),
        }
    }

    const fn with(self, more: Self) -> Self {
        Self {
            cycles: self.cycles.wrapping_add(more.cycles),
            instructions: self.instructions.wrapping_add(more.instructions),
        }
    }
}

/// An account at one read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spent {
    pub work: Work,
    /// How often its contexts were entered, wrapping.
    pub entries: u32,
}

impl Spent {
    /// What came to `earlier` until this.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Self {
        Self {
            work: self.work.since(earlier.work),
            entries: self.entries.wrapping_sub(earlier.entries),
        }
    }
}

/// The account of the contexts of one level.
pub struct WorkAccount {
    /// The cycles' low and high words, then the instructions'.
    words: [AtomicU32; 4],
    entries: AtomicU32,
}

impl WorkAccount {
    pub const fn new() -> Self {
        Self {
            words: [const { AtomicU32::new(0) }; 4],
            entries: AtomicU32::new(0),
        }
    }

    /// One entry more, which did `work`. The account's own level alone calls it.
    #[inline(always)]
    pub fn record(&self, work: Work) {
        let all = self.work().with(work);
        let [cycles, cycles_high] = crate::words::halves(all.cycles.count());
        let [instructions, instructions_high] = crate::words::halves(all.instructions.count());
        for (word, value) in
            self.words
                .iter()
                .zip([cycles, cycles_high, instructions, instructions_high])
        {
            // ORDERING: Relaxed: the store of the entries behind it is the one that tells of it.
            word.store(value, Ordering::Relaxed);
        }
        // ORDERING: Relaxed: this level alone writes it.
        let entries = self.entries.load(Ordering::Relaxed).wrapping_add(1);
        // ORDERING: Release: the words stay before it, for a reader that it interrupted.
        self.entries.store(entries, Ordering::Release);
    }

    /// The account now, read on its hart by its own level or by one below.
    #[inline(always)]
    pub fn read(&self) -> Spent {
        loop {
            // ORDERING: Acquire: the words are read behind it.
            let entries = self.entries.load(Ordering::Acquire);
            let work = self.work();
            // ORDERING: Relaxed: the words' own Acquire keeps it behind them.
            if self.entries.load(Ordering::Relaxed) == entries {
                return Spent { work, entries };
            }
        }
    }

    #[inline(always)]
    fn work(&self) -> Work {
        let [cycles, cycles_high, instructions, instructions_high] = &self.words;
        // ORDERING: Acquire: each before the read of the entries that ends the reader's round.
        let word = |word: &AtomicU32| u64::from(word.load(Ordering::Acquire));
        Work {
            cycles: Ticks::<_, u64>::new(word(cycles) | (word(cycles_high) << 32)),
            instructions: Ticks::<_, u64>::new(
                word(instructions) | (word(instructions_high) << 32),
            ),
        }
    }
}

impl Default for WorkAccount {
    fn default() -> Self {
        Self::new()
    }
}

/// The clock of a context that the contexts of `above` interrupt: the hart's, which `hart` reads, without theirs.
#[inline(always)]
pub fn own(above: &WorkAccount, hart: impl Fn() -> Work) -> Work {
    loop {
        let before = above.read();
        let now = hart();
        if above.read().entries == before.entries {
            return now.since(before.work);
        }
    }
}

#[cfg(all(feature = "chip", oer_cpu_load))]
mod kept {
    use super::{Spent, Ticks, Work, WorkAccount, own};

    oer_soc_espressif_family_platform_runtime::placed_static! {
        /// The handlers of the radio's level.
        static HANDLERS: WorkAccount = WorkAccount::new(), in critical_data "account_handlers";
        /// The level's task.
        static LEVEL: WorkAccount = WorkAccount::new(), in critical_data "account_level";
    }

    /// The hart's two counters since its start.
    #[inline(always)]
    fn hart() -> Work {
        Work {
            cycles: Ticks::<_, u64>::new(oer_portable_machine_riscv::cycle64().count()),
            instructions: Ticks::<_, u64>::new(oer_portable_machine_riscv::instret64()),
        }
    }

    #[inline(always)]
    pub(super) fn in_handler<R>(run: impl FnOnce() -> R) -> R {
        let begun = hart();
        let left = run();
        HANDLERS.record(hart().since(begun));
        left
    }

    #[inline(always)]
    pub(super) fn in_level<R>(run: impl FnOnce() -> R) -> R {
        let begun = own(&HANDLERS, hart);
        let left = run();
        LEVEL.record(own(&HANDLERS, hart).since(begun));
        left
    }

    /// Hart 0's account at one read, by a task of its executor.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct HartAccount {
        /// All that the hart did, its wait's cycles with it where they count there.
        pub all: Work,
        /// Of it the radio's level, and the handlers above.
        pub level: Spent,
        pub handlers: Spent,
    }

    /// Hart 0's account now, which the caller runs on. An entry that comes between its three reads is in one of them and
    /// not in another: a reader takes the difference over a window of many.
    pub fn account_of(_: &oer_portable_machine_riscv::OnHart<0>) -> HartAccount {
        HartAccount {
            level: LEVEL.read(),
            handlers: HANDLERS.read(),
            all: hart(),
        }
    }
}
#[cfg(all(feature = "chip", oer_cpu_load))]
pub use kept::{HartAccount, account_of};

/// A handler of the radio's level on hart 0, whose work is `run`: counted in a build of the class, and nothing but `run`
/// in any other.
#[cfg(feature = "chip")]
#[inline(always)]
pub fn in_handler<R>(run: impl FnOnce() -> R) -> R {
    #[cfg(oer_cpu_load)]
    return kept::in_handler(run);
    #[cfg(not(oer_cpu_load))]
    run()
}

/// An entry of the level's task, as [`in_handler`].
#[cfg(feature = "chip")]
#[inline(always)]
pub(crate) fn in_level<R>(run: impl FnOnce() -> R) -> R {
    #[cfg(oer_cpu_load)]
    return kept::in_level(run);
    #[cfg(not(oer_cpu_load))]
    run()
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use super::*;

    const fn work(cycles: u64, instructions: u64) -> Work {
        Work {
            cycles: Ticks::<_, u64>::new(cycles),
            instructions: Ticks::<_, u64>::new(instructions),
        }
    }

    #[test]
    fn entries_add_up_past_a_word() {
        let account = WorkAccount::new();
        account.record(work(u64::from(u32::MAX), 7));
        account.record(work(2, 1 << 33));
        let expected = Spent {
            work: work((1 << 32) + 1, (1 << 33) + 7),
            entries: 2,
        };
        assert_eq!(account.read(), expected);
    }

    #[test]
    fn a_clock_of_ones_own_stands_while_a_handler_runs() {
        let handlers = WorkAccount::new();
        let begun = own(&handlers, || work(100, 50));
        // A handler of 30 cycles and 10 instructions comes in the middle of a stretch of 100 and 60.
        handlers.record(work(30, 10));
        let ended = own(&handlers, || work(200, 110));
        assert_eq!(ended.since(begun), work(70, 50));
    }

    #[test]
    fn a_handler_between_the_two_reads_of_a_clock_is_seen() {
        let handlers = WorkAccount::new();
        let reads = Cell::new(0);
        let now = own(&handlers, || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                // It comes behind the read of its account: 40 cycles that this read has and the account had not.
                handlers.record(work(40, 20));
            }
            work(140, 70)
        });
        assert_eq!(now, work(100, 50));
        assert_eq!(reads.get(), 2, "the round is made again");
    }
}
