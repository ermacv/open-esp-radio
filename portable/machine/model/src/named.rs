//! An access of the record named by a typed read: which word a test asks about, and what it reads there.
//!
//! A test over registers has no offset, mask or shift of its own. It gives the read that it means, as the code
//! under test would make it, and [`JournalLog::writes_of`] and [`JournalLog::changes_of`] answer for the word
//! that this read reaches.

use alloc::vec::Vec;
use core::cell::Cell;

use oer_portable_machine_mmio::{Fence, Instance, hook::Hook};
use oer_portable_values_address_space::Offset;

use super::{Access, Answers, Direction, Entry, EntryIndex, JournalLog, Region, Width, byte_shift};

/// What a typed read is made over to be named: a block is placed over it as over a journal
/// (`Block::hooked`). It has one word at a time, which every read finds.
#[derive(Debug)]
pub struct Probe {
    word: Cell<u32>,
    /// The first access made over it.
    reached: Cell<Option<Reached>>,
    accesses: Cell<usize>,
}

/// The one word or byte that a read reaches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Reached {
    region: Region,
    offset: Offset,
    width: Width,
}

impl Probe {
    const fn of(word: u32) -> Self {
        Self {
            word: Cell::new(word),
            reached: Cell::new(None),
            accesses: Cell::new(0),
        }
    }

    fn reach(&self, region: Region, offset: usize, width: Width) {
        if let (None, Some(offset)) = (self.reached.get(), Offset::of_usize(offset)) {
            self.reached.set(Some(Reached {
                region,
                offset,
                width,
            }));
        }
        self.accesses.set(self.accesses.get().saturating_add(1));
    }

    /// A write is no read: it is counted, so that the read is refused.
    fn wrote(&self) {
        self.accesses.set(usize::MAX);
    }
}

impl Hook for Probe {
    type Memory = Region;

    fn memory<I: Instance>(&self) -> Region {
        Region::of::<I>()
    }

    fn load(&self, region: Region, offset: usize) -> u32 {
        self.reach(region, offset, Width::Word);
        self.word.get()
    }

    fn store(&self, _: Region, _: usize, _: u32) {
        self.wrote();
    }

    fn load_byte(&self, region: Region, offset: usize) -> u32 {
        self.reach(region, offset, Width::Byte);
        Offset::of_usize(offset).map_or(0, |offset| self.word.get() >> byte_shift(offset) & 0xff)
    }

    fn store_byte(&self, _: Region, _: usize, _: u32) {
        self.wrote();
    }

    fn fence(&self, _: Fence) {}
}

impl Reached {
    /// The register that `read` reads: the test fails where it reads none or several, or writes.
    #[expect(
        clippy::panic,
        reason = "the failure of the test that asks: no word stands for its question"
    )]
    fn by<R>(read: &impl Fn(&Probe) -> R) -> Self {
        let probe = Probe::of(0);
        read(&probe);
        match (probe.reached.get(), probe.accesses.get()) {
            (Some(reached), 1) => reached,
            _ => panic!("an access is named by one read of one register, and by no write"),
        }
    }

    /// What of `access` reaches the register: the bits of its word and what they are. None where it is another's.
    fn of(self, access: &Access) -> Option<(u32, u32)> {
        let word = |offset: Offset| offset.get() / 4;
        if access.region != self.region || word(access.offset) != word(self.offset) {
            return None;
        }
        let lane = |offset| 0xff << byte_shift(offset);
        let (bits, value) = match access.width {
            Width::Word => (u32::MAX, access.value),
            Width::Byte => (
                lane(access.offset),
                access.value << byte_shift(access.offset),
            ),
        };
        let own = match self.width {
            Width::Word => u32::MAX,
            Width::Byte => lane(self.offset),
        };
        (bits & own != 0).then_some((bits, value))
    }
}

impl<A: Answers, M: Copy> JournalLog<A, M> {
    /// Each write of the register that `read` reads, by what `read` reads in what was stored.
    ///
    /// The register is learnt of `read` itself, made over a [`Probe`]: a test names a field and never its place. A
    /// register that no code reads is named by its typed writer instead, on the expected side of
    /// [`compare_runs`](super::compare_runs).
    pub fn writes_of<R>(&self, read: impl Fn(&Probe) -> R) -> Vec<(EntryIndex, R)> {
        self.seen(&read)
            .into_iter()
            .filter(|(_, direction, _)| *direction == Direction::Write)
            .map(|(at, _, read)| (at, read))
            .collect()
    }

    /// The same, and only those whose answer is another than the one before, which a write or a read gave. A first
    /// access that is a write has none before it, and is given.
    pub fn changes_of<R: PartialEq + Clone>(
        &self,
        read: impl Fn(&Probe) -> R,
    ) -> Vec<(EntryIndex, R)> {
        let mut before = None;
        let mut changes = Vec::new();
        for (at, direction, now) in self.seen(&read) {
            if direction == Direction::Write && before.as_ref() != Some(&now) {
                changes.push((at, now.clone()));
            }
            before = Some(now);
        }
        changes
    }

    /// Every access of the register that `read` reads, in order, by what `read` reads in it.
    fn seen<R>(&self, read: &impl Fn(&Probe) -> R) -> Vec<(EntryIndex, Direction, R)> {
        let register = Reached::by(read);
        let mut word = 0;
        let mut seen = Vec::new();
        for (index, entry) in self.entries().into_iter().enumerate() {
            let Entry::Access(access) = entry else {
                continue;
            };
            let Some((bits, value)) = register.of(&access) else {
                continue;
            };
            word = word & !bits | value & bits;
            let now = read(&Probe::of(word));
            seen.push((EntryIndex::new(index), access.direction, now));
        }
        seen
    }
}
