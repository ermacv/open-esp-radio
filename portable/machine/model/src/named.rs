//! An access of the record named by a typed read: which word a test asks about, and what it reads there.
//!
//! A test over registers has no offset, mask or shift of its own. It gives the read that it means, as the code
//! under test would make it, and [`JournalLog::writes_of`], [`JournalLog::changes_of`] and [`JournalLog::told`]
//! answer for the word that this read reaches. A strobe, which nothing reads, is named by its typed store.

use alloc::vec::Vec;
use core::cell::Cell;

use oer_portable_machine_mmio::{Fence, Instance, hook::Hook};
use oer_portable_values_address_space::Offset;

use super::{
    Access, Answers, Direction, Entry, EntryIndex, JournalBlock, JournalLog, Region, Width,
    byte_shift,
};

/// What a typed access is made over to be named: a block is placed over it as over a journal
/// (`Block::hooked`). It has one word at a time, which every read finds.
#[derive(Debug)]
pub struct Probe {
    word: Cell<u32>,
    /// The first access made over it, and what it stored where it was a store.
    reached: Cell<Option<(Reached, Option<u32>)>>,
    accesses: Cell<usize>,
}

/// The one word or byte that an access reaches.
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

    fn reach(&self, region: Region, offset: usize, width: Width, stored: Option<u32>) {
        if let (None, Some(offset)) = (self.reached.get(), Offset::of_usize(offset)) {
            let reached = Reached {
                region,
                offset,
                width,
            };
            self.reached.set(Some((reached, stored)));
        }
        self.accesses.set(self.accesses.get().saturating_add(1));
    }
}

impl Hook for Probe {
    type Memory = Region;

    fn memory<I: Instance>(&self) -> Region {
        Region::of::<I>()
    }

    fn load(&self, region: Region, offset: usize) -> u32 {
        self.reach(region, offset, Width::Word, None);
        self.word.get()
    }

    fn store(&self, region: Region, offset: usize, value: u32) {
        self.reach(region, offset, Width::Word, Some(value));
    }

    fn load_byte(&self, region: Region, offset: usize) -> u32 {
        self.reach(region, offset, Width::Byte, None);
        Offset::of_usize(offset).map_or(0, |offset| self.word.get() >> byte_shift(offset) & 0xff)
    }

    fn store_byte(&self, region: Region, offset: usize, value: u32) {
        self.reach(region, offset, Width::Byte, Some(value));
    }

    fn fence(&self, _: Fence) {}
}

/// What a typed access names.
#[derive(Clone, Copy)]
struct Named {
    reached: Reached,
    /// The value that it stores: then it names the stores of this value alone.
    stored: Option<u32>,
}

impl Named {
    /// What `access` names: the test fails where it makes none or several.
    #[expect(
        clippy::panic,
        reason = "the failure of the test that asks: no word stands for its question"
    )]
    fn by<R>(access: &impl Fn(&Probe) -> R) -> Self {
        let probe = Probe::of(0);
        access(&probe);
        match (probe.reached.get(), probe.accesses.get()) {
            (Some((reached, stored)), 1) => Self { reached, stored },
            _ => panic!("an access is named by one read or one store of one register"),
        }
    }

    /// Whether `access` is one that it names.
    fn is(self, access: &Access) -> bool {
        self.reached.of(access).is_some()
            && self
                .stored
                .is_none_or(|stored| access.direction == Direction::Write && access.value == stored)
    }
}

impl Reached {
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

/// Where an access goes: a word of a block, told apart from every other and of no number that a test could take
/// from it. Two bytes of one word are two places.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Place {
    region: Region,
    offset: Offset,
}

impl Place {
    /// The place that `access`, one read or one store, reaches.
    pub fn of<R>(access: impl Fn(&Probe) -> R) -> Self {
        let Reached { region, offset, .. } = Named::by(&access).reached;
        Self { region, offset }
    }

    /// The place of the register whose generated offset is `offset` (`offset!(register::OFFSET)`), for a list of
    /// places in a constant. No test gives a number of its own here: the layer tests hold that.
    pub const fn at(region: Region, offset: Offset) -> Self {
        Self { region, offset }
    }

    /// The store of `word`, whole, here: what a test compares a store with where a source gives the word and not its
    /// fields. The test cites it.
    pub const fn stores(self, word: u32) -> Access {
        Access {
            region: self.region,
            offset: self.offset,
            width: Width::Word,
            direction: Direction::Write,
            value: word,
        }
    }

    /// The block that has it.
    pub const fn region(self) -> Region {
        self.region
    }
}

impl Ord for Place {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        let of = |place: &Self| (place.region.base(), place.region.bytes(), place.offset);
        of(self).cmp(&of(other))
    }
}

impl PartialOrd for Place {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl core::fmt::Debug for Place {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}+{:#x}", self.region.name(), self.offset.get())
    }
}

impl Access {
    /// Where it went.
    pub const fn place(&self) -> Place {
        Place {
            region: self.region,
            offset: self.offset,
        }
    }

    /// What `read` reads in it: none where it is of another register, or no store that `read` makes. A byte's is
    /// read in a word of zeros beside it.
    pub fn by<R>(&self, read: impl Fn(&Probe) -> R) -> Option<R> {
        let named = Named::by(&read);
        let (bits, value) = named.reached.of(self)?;
        named.is(self).then(|| read(&Probe::of(value & bits)))
    }

    /// Whether the two are of one place and one value: the one reads back what the other stored.
    pub fn has_the_word_of(&self, other: &Self) -> bool {
        self.place() == other.place() && self.width == other.width && self.value == other.value
    }
}

impl<A: Answers, M: Copy> JournalLog<A, M> {
    /// Every word that the blocks hold now, by its place.
    pub fn words(&self) -> Vec<(Place, u32)> {
        let memories = self.memories().into_iter();
        memories
            .flat_map(|(region, words)| {
                words.into_iter().enumerate().filter_map(move |(at, word)| {
                    let offset = Offset::of_usize(at.checked_mul(4)?)?;
                    Some((Place { region, offset }, word))
                })
            })
            .collect()
    }

    /// Each write of the register that `read` reads, by what `read` reads in what was stored.
    ///
    /// The register is learnt of `read` itself, made over a [`Probe`]: a test names a field and never its place. A
    /// strobe, which nothing reads, is named by its typed store, and the writes are those of the value that it
    /// stores.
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

    /// Every write of the record, in order, each by the one of `accesses` that names it: what the code did, whole.
    /// The test fails at a write that none names.
    #[expect(
        clippy::panic,
        reason = "the failure of the test that asks: a write that it did not name is what it looks for"
    )]
    pub fn told<R>(&self, accesses: &[fn(&Probe) -> R]) -> Vec<(EntryIndex, R)> {
        let named: Vec<_> = accesses.iter().map(|by| Named::by(by)).collect();
        let mut told: Vec<(EntryIndex, R)> =
            accesses.iter().flat_map(|by| self.writes_of(by)).collect();
        told.sort_by_key(|(at, _)| *at);
        for (index, entry) in self.entries().into_iter().enumerate() {
            let Entry::Access(access) = entry else {
                continue;
            };
            let names = named.iter().filter(|named| named.is(&access)).count();
            if access.direction == Direction::Write && names != 1 {
                panic!(
                    "a write is named by one of the test's accesses, and entry {index} by {names}: {access:x?}"
                );
            }
        }
        told
    }

    /// Store `word`, whole, in the register that `read` reads: a vendor's word, on the expected side of
    /// [`compare_runs`](super::compare_runs), where its fields are not told apart. The test cites it.
    pub fn store_whole<R>(&self, read: impl Fn(&Probe) -> R, word: u32) {
        self.repeat(&Place::of(read).stores(word));
    }

    /// Make `access` here, as the record of another journal has it: a store of its word, a load of its place.
    pub fn repeat(&self, access: &Access) {
        let block = self
            .standing()
            .iter()
            .position(|held| held.region == access.region)
            .map(|index| JournalBlock { index })
            .or_else(|| self.made(access.region, self.fill.get()));
        let Some(block) = block else {
            return;
        };
        match access.direction {
            Direction::Write => self.write_at(block, access.offset, access.width, access.value),
            Direction::Read => {
                self.read_at(block, access.offset, access.width);
            }
        }
    }

    /// The word that stands at `place` now, unrecorded; none where no block was reached there.
    pub fn stands_at(&self, place: Place) -> Option<u32> {
        self.word(place.region, place.offset)
    }

    /// Every access that `read` names, in order, by what `read` reads in it.
    fn seen<R>(&self, read: &impl Fn(&Probe) -> R) -> Vec<(EntryIndex, Direction, R)> {
        let named = Named::by(read);
        let register = named.reached;
        let mut word = 0;
        let mut seen = Vec::new();
        for (index, entry) in self.entries().into_iter().enumerate() {
            let Entry::Access(access) = entry else {
                continue;
            };
            let Some((bits, value)) = register.of(&access) else {
                continue;
            };
            if !named.is(&access) {
                continue;
            }
            word = word & !bits | value & bits;
            let now = read(&Probe::of(word));
            seen.push((EntryIndex::new(index), access.direction, now));
        }
        seen
    }
}
