//! The register journal for tests: an ordered record of register accesses
//! over host memory, the device models that answer its reads, and the
//! comparison of two runs.
//!
//! A test makes a [`JournalLog`] with its [`Answers`] (its device models)
//! and places register blocks over it through
//! `portable/machine/mmio`'s hooked placement (`Block::hooked`), whose type
//! names the instance. The journal has one memory an instance, made as the
//! first block stands over it: every word begins from the chip's facts, at zero
//! where there are none, or at the fill that the test says ([`JournalLog::fill`]). So
//! several blocks or parts of one instance stand over one memory, as they
//! stand over the device's words, and none stands over another's. Code that is
//! executed and reaches the blocks by address finds only the memories that are
//! there: its test makes them before ([`JournalLog::block`]). Each access is then an [`Access`]: the memory's
//! region, the byte offset, its width, its direction and its value.
//!
//! A region is a value of the instance it stands for ([`Region::of`]): its base
//! address and its bytes, by which two are the same, and a name for a
//! difference's message alone.
//!
//! - The memory of a block is what its device holds. A write stores its value
//!   there, then the answers are told of it ([`Answers::written`]); before a
//!   read they may change it ([`Answers::read`]), and the read finds what stands
//!   there. Each is lent the words of the block the access reaches
//!   ([`BlockWords`]) and of no other, with the run's time; what one device
//!   needs of another the composition passes, named. So a model keeps no
//!   copy of its words.
//! - What an earlier stage left in a block a test says before its run
//!   ([`JournalLog::lend`]): no entry, and no model is told of a write.
//! - A chip's models give what its facts say of each word ([`Answers::facts`],
//!   [`WordFacts`]). A memory then begins at the reset, no write reaches a bit
//!   that only the hardware writes, and what starts something reads zero. A bit
//!   of the hardware's whose value the facts do not give is unknown until the
//!   block's model says it ([`BlockWords::put`]), and a read of its word fails
//!   the test. A model has the value from a `SOURCE:`, or asks its test for it.
//! - A fill that a test says is every bit of every word, whatever the facts say:
//!   for a test that holds an operation against memories of zeroes and of ones.
//!
//! - An access is named by a typed read ([`JournalLog::writes_of`],
//!   [`JournalLog::changes_of`]): the read says which register and which field, so
//!   a test has no offset, mask or shift of its own.
//! - A fence the code asks of one of its blocks (`Block::order`) is an entry
//!   among the accesses it orders ([`Entry::Fence`]), so that two runs of which
//!   one lost a fence, or has it elsewhere, differ. A fence asked of the
//!   processor and of no block leaves nothing.
//! - A test's mark ([`JournalLog::mark`]), a value of the test's own type,
//!   takes its place among the accesses and takes part in equality: a
//!   procedure's edge is one.
//! - A label ([`JournalLog::label`]) names the step of the run that begins
//!   at the next entry, for the message of a difference only.
//!
//! **The run's time.** A run has one time, the journal's, and the code under
//! test is lent the journal itself for it: its settle counter
//! (`SettleCounter`), its clock and its timer (`Clock`, `Timer`). What the
//! code asks of it is an entry of the record ([`Asked`]): a hold, a bounded
//! poll, a timer's wait, each with its length and where it was asked. So a
//! wait that is lost, shorter or elsewhere parts two runs. Two things move
//! it: a sample of the counter, one microsecond each, and a timer's wait, to
//! its end. A device model reads it with each access ([`Write::now`],
//! [`Read::now`]): a device ready after a time is ready after that many
//! microseconds. The test reads and moves it by [`JournalLog::time`]. Between
//! two waits the code takes no device time: what depends on how long the code
//! runs against the hardware is outside the model and is the stand's.
//!
//! Code that waits by reading its clock until an instant has come has a clock
//! that moves at each reading, [`JournalLog::read_time`]. It tells the clock
//! nothing, so nothing it asks can stand in the record; what it did does:
//! readings with no entry between them are one [`Entry::Spun`], the time from
//! the first to the last. One reading alone leaves none.
//!
//! Two runs over the same models are compared by [`compare_runs`], each run
//! on a journal whose models the same constructor made; it names the first
//! entry where they part and the step it lies in. [`compare_runs_by`]
//! compares them by a view of the caller's, keeping the steps' labels.
//!
//! The record is safe code: the memories are cells, and the journal is
//! neither `Send` nor `Sync`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod host_idle;
mod named;
pub mod preempted;

pub use named::{Place, Probe};

use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::{cell::Cell, fmt::Debug};

use oer_portable_machine_mmio::{Fence, Instance, hook::Hook};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_time_values::{Deadlines, DomainDuration, DomainInstant, Instant};
use oer_portable_values_address_space::{Address, Image, Offset};

/// The [`Offset`] of a block's generated byte offset (a `usize`, such as a
/// register's `OFFSET`), made in a const block: a build refuses one that
/// does not fit 32 bits. Its reader depends on `oer-portable-values-address-space`.
#[macro_export]
macro_rules! offset {
    ($offset:expr) => {
        const {
            match ::oer_portable_values_address_space::Offset::of_usize($offset) {
                Some(offset) => offset,
                None => panic!("a block's offset fits 32 bits"),
            }
        }
    };
}

/// The domain of a journal's time: the one the code under test is lent as
/// its counter, clock and timer, in whole microseconds from zero when the
/// journal is made.
#[derive(Clone, Copy, Debug)]
pub enum RunClock {}

impl Deadlines for RunClock {}

/// An instant of a journal's time: the microseconds its counter stood at.
pub type RunInstant = DomainInstant<RunClock>;

/// A length of a journal's time.
pub type RunDuration = DomainDuration<RunClock>;

/// The counter a journal lends to a settle: a step a microsecond of
/// [`RunClock`].
#[derive(Clone, Copy, Debug)]
pub enum RunSteps {}

/// What the code under test asked of time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    /// A settle's hold: this long, whatever the hardware does.
    Hold(RunDuration),
    /// A bounded poll: at most this long.
    Poll(RunDuration),
    /// A timer's wait: from where it was asked to its instant, none where
    /// that had come.
    Wait(RunDuration),
}

/// The time of a run, which its test reads and moves ([`JournalLog::time`]).
/// The code under test is lent the journal and not this: what it asks stands
/// in the record.
#[derive(Debug)]
pub struct RunTime {
    now: Cell<RunInstant>,
}

impl Default for RunTime {
    fn default() -> Self {
        Self {
            now: Cell::new(RunInstant::EPOCH),
        }
    }
}

impl RunTime {
    /// The time since the journal was made.
    pub fn now(&self) -> RunInstant {
        self.now.get()
    }

    /// Move the time on by `length`, as the hardware's own or a preemption
    /// would, no further than its range's end.
    pub fn advance(&self, length: RunDuration) {
        self.now.set(self.now.get().saturating_add(length));
    }
}

/// The run's instant `now` as code reads it in the domain it is written in: the run has one time, whose microseconds
/// each of them counts.
fn read_as<D: Deadlines>(now: RunInstant) -> DomainInstant<D> {
    DomainInstant::from_micros(now.as_micros())
}

/// The length `asked` of code's own domain as the run's.
const fn of_the_run<D>(asked: DomainDuration<D>) -> RunDuration {
    RunDuration::from_micros(asked.as_micros())
}

/// How far one reading moves the time.
const A_READING: RunDuration = RunDuration::from_micros(1);

/// The run's time as a clock that moves a microsecond at each reading, and
/// whose readings in a row stand in the record ([`JournalLog::read_time`]).
pub struct ReadTime<'log, A: Answers, M = Unmarked> {
    log: &'log JournalLog<A, M>,
}

/// Of whatever domain it is lent for: the code under test says whose deadlines it
/// keeps, and the run has one time.
impl<D: Deadlines, A: Answers, M: Copy> Clock<D> for ReadTime<'_, A, M> {
    fn now(&self) -> DomainInstant<D> {
        read_as(self.log.reading())
    }
}

/// Readings of [`ReadTime`] with no entry between them.
#[derive(Clone, Copy)]
struct Readings {
    /// The first one's time.
    from: RunInstant,
    /// The entries of the record behind the last one: while there are no more, the next
    /// reading is of this row, and the record's last entry is its own where it has one.
    entries: usize,
}

/// The place of one entry in a journal's record ([`JournalLog::entries`]):
/// what a reader that keeps another list beside the entries names an entry
/// by.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EntryIndex(usize);

impl EntryIndex {
    /// The entry at `index` of the record.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Its place in the record, to read the record's entry there.
    pub const fn get(self) -> usize {
        self.0
    }

    /// The entry after it: a reader's count of the entries made so far is
    /// the place of the next.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// The byte offset mmio's hooked placement hands the journal, as an
/// [`Offset`]: its low 32 bits.
///
/// PROOF: mmio hands a hook only offsets below [`Instance::BYTES`] of the
/// memory's instance, rounded up to whole words, and
/// [`Region::of`] refuses a region that does not end inside the 32-bit
/// space, so its bytes are below 2^32 and their whole words at most 2^32:
/// every offset handed is below 2^32 and keeps all its bits. Above, it
/// would keep its low 32 bits.
fn handed(offset: usize) -> Offset {
    let [b0, b1, b2, b3, ..] = offset.to_le_bytes();
    Offset::new(u32::from_le_bytes([b0, b1, b2, b3]))
}

/// The width of one access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Width {
    /// A whole 32-bit word.
    Word,
    /// One byte register inside a word.
    Byte,
}

/// The direction of one access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    /// A read, with the value it was answered.
    Read,
    /// A write, with the value written.
    Write,
}

/// A region of the address space a journal's memory stands for: its base
/// address and its bytes, and a name for a difference's message alone.
/// Two regions are the same when their base and their bytes are.
#[derive(Clone, Copy)]
pub struct Region {
    name: Name,
    base: Address<Image>,
    bytes: Offset,
}

/// Where a region's name is from.
#[derive(Clone, Copy)]
enum Name {
    Said(&'static str),
    /// The path of the instance's type, whose last word it is.
    OfType(fn() -> &'static str),
}

impl PartialEq for Region {
    fn eq(&self, other: &Self) -> bool {
        self.base == other.base && self.bytes == other.bytes
    }
}

impl Eq for Region {}

impl Debug for Region {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Region")
            .field("name", &self.name())
            .field("base", &self.base)
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl Region {
    /// The region of the instance `I`. An instance that does not end inside the 32-bit space does not build.
    pub const fn of<I: Instance>() -> Self {
        const {
            let base = match Address::of_usize(I::BASE) {
                Some(base) => base,
                None => panic!("an instance's base fits 32 bits"),
            };
            let bytes = match Offset::of_usize(I::BYTES) {
                Some(bytes) => bytes,
                None => panic!("an instance's bytes fit 32 bits"),
            };
            match Self::new("", base, bytes) {
                Some(region) => Self {
                    name: Name::OfType(core::any::type_name::<I>),
                    ..region
                },
                None => panic!("an instance ends inside the 32-bit space"),
            }
        }
    }

    /// The region of `bytes` bytes from `base`, named `name`: none where it
    /// does not end inside the 32-bit space.
    pub const fn new(name: &'static str, base: Address<Image>, bytes: Offset) -> Option<Self> {
        match base.checked_add(bytes) {
            Some(_) => Some(Self {
                name: Name::Said(name),
                base,
                bytes,
            }),
            None => None,
        }
    }

    /// Its name, for a message.
    pub fn name(self) -> &'static str {
        match self.name {
            Name::Said(name) => name,
            Name::OfType(path) => path().rsplit("::").next().unwrap_or_default(),
        }
    }

    /// Whether an address lies in both.
    fn overlaps(self, other: Self) -> bool {
        let last = |region: Self| {
            region
                .base
                .checked_add(Offset::new(region.bytes.get().checked_sub(1)?))
        };
        match (last(self), last(other)) {
            (Some(ours), Some(theirs)) => self.base <= theirs && other.base <= ours,
            _ => false,
        }
    }

    /// Its base address.
    pub const fn base(self) -> Address<Image> {
        self.base
    }

    /// Its bytes.
    pub const fn bytes(self) -> Offset {
        self.bytes
    }

    /// The offset of each of its words, the last one's too where its bytes end inside it.
    pub fn words(self) -> impl Iterator<Item = Offset> {
        (0..self.bytes.get().div_ceil(4)).map(|word| Offset::new(word.saturating_mul(4)))
    }
}

/// The region of a memory a journal does not hold: a [`JournalBlock`] of
/// another journal, or an instance whose addresses another region of this one has already
/// ([`first_difference`] takes an access of it for a difference).
const UNHELD: Region = Region {
    name: Name::Said("unheld"),
    base: Address::new(0),
    bytes: Offset::new(0),
};

/// One access, in the order it was made. Its place and its value are no numbers to a test, which reads them by a
/// register's name ([`Access::by`], [`Access::place`]).
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Access {
    /// The region of the memory it reached.
    pub region: Region,
    /// Its byte offset from the block's base.
    offset: Offset,
    /// Word or byte.
    pub width: Width,
    /// Read or write.
    pub direction: Direction,
    /// The value read or written; a byte's is zero-extended.
    value: u32,
}

/// An access with its place and its value as numbers: for the tool that compares our run with the vendor's code, which
/// writes at addresses of its own. The layer tests hold that no other package takes one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawAccess {
    /// The region of the memory it reached.
    pub region: Region,
    /// Its byte offset from the block's base.
    pub offset: Offset,
    /// Word or byte.
    pub width: Width,
    /// Read or write.
    pub direction: Direction,
    /// The value read or written; a byte's is zero-extended.
    pub value: u32,
}

/// The access as a message gives it, its place and its value in hexadecimal: `Write WIFI_MAC+0x0c4 0x10000000`.
impl Debug for Access {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self {
            region,
            offset,
            width,
            direction,
            value,
        } = self;
        write!(
            formatter,
            "{direction:?} {}+{:#05x} {value:#010x}",
            region.name(),
            offset.get()
        )?;
        match width {
            Width::Word => Ok(()),
            Width::Byte => formatter.write_str(" (a byte)"),
        }
    }
}

impl Access {
    /// The same access with its numbers ([`RawAccess`]).
    pub const fn with_numbers(self) -> RawAccess {
        let Self {
            region,
            offset,
            width,
            direction,
            value,
        } = self;
        RawAccess {
            region,
            offset,
            width,
            direction,
            value,
        }
    }
}

impl RawAccess {
    /// The access that a record holds for these numbers.
    pub const fn recorded(self) -> Access {
        let Self {
            region,
            offset,
            width,
            direction,
            value,
        } = self;
        Access {
            region,
            offset,
            width,
            direction,
            value,
        }
    }
}

/// One entry of a journal's record: an access, a fence, what was asked of
/// time or spent by reading it, or a mark of the test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry<M> {
    /// A register access.
    Access(Access),
    /// A fence the code asked of one of its blocks between two accesses.
    Fence(Fence),
    /// What the code asked of the run's time between two accesses.
    Asked(Asked),
    /// The time the code spent in readings of its clock with nothing between
    /// them ([`JournalLog::read_time`]): it was told nobody, and is seen.
    Spun(RunDuration),
    /// A mark the test made between two accesses.
    Mark(M),
}

/// What stands between two accesses of a record.
#[derive(Clone, Copy)]
enum Between<M> {
    Fence(Fence),
    Asked(Asked),
    Spun(RunDuration),
    Mark(M),
}

impl<M> Between<M> {
    fn entry(self) -> Entry<M> {
        match self {
            Self::Fence(fence) => Entry::Fence(fence),
            Self::Asked(asked) => Entry::Asked(asked),
            Self::Spun(length) => Entry::Spun(length),
            Self::Mark(mark) => Entry::Mark(mark),
        }
    }
}

/// The mark type of a journal whose test makes no mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unmarked {}

/// What a chip's facts say of a block, for the memory that a journal makes of it.
#[derive(Debug)]
pub struct BlockFacts {
    /// The instance, for a message.
    pub name: &'static str,
    /// What keeps its registers from the CPU, a clock's gate or a power; none where nothing shows one.
    pub gates: &'static [Gate],
    /// The reset lines that put its registers at their reset values, all of them held together; none where
    /// nothing shows one.
    pub lines: &'static [Control],
    /// Its words, by their offset.
    pub words: &'static [WordFacts],
}

/// One bit of another block that this one depends on: its clock's gate, its memories' power, or its reset's line.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    /// Its field, for a message.
    pub name: &'static str,
    /// The block that has it.
    pub base: Address<Image>,
    /// Its word there.
    pub offset: Offset,
    /// Its bit.
    pub mask: u32,
}

/// What keeps registers from the CPU, which says how its bit stands as they are kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keeper {
    /// A clock's gate: shut as zero.
    Clock,
    /// The power of memories: off as one.
    Power,
}

/// The gate behind which a block's registers lie, or the power that they stand on.
#[derive(Clone, Copy, Debug)]
pub struct Gate {
    pub keeper: Keeper,
    pub control: Control,
    /// The registers from this offset on.
    pub from: Offset,
}

impl BlockFacts {
    /// The word at `offset`; none where the facts know no register there.
    fn word(&self, offset: Offset) -> Option<&'static WordFacts> {
        let at = self
            .words
            .binary_search_by_key(&offset, |word| word.offset)
            .ok()?;
        self.words.get(at)
    }

    /// What the word at `offset` holds as a run over a running chip begins: its reset, and the gates of other blocks'
    /// registers open.
    pub fn of_a_running_chip(&self, offset: Offset) -> u32 {
        self.word(offset).map_or(0, |word| word.reset | word.opens)
    }

    /// What the word at `offset` holds at the reset, zero in the bits whose value the facts do not give.
    pub fn at_reset(&self, offset: Offset) -> u32 {
        self.word(offset).map_or(0, |word| word.reset)
    }
}

/// What the facts say of one word.
#[derive(Clone, Copy, Debug)]
pub struct WordFacts {
    /// The byte offset of the word in its block.
    pub offset: Offset,
    /// Its register, for a message.
    pub name: &'static str,
    /// The bits that no write reaches: the hardware alone writes them, or they give one value whatever
    /// is written.
    pub hardware: u32,
    /// The bits that start something and hold nothing: they read zero.
    pub triggers: u32,
    /// The value at the reset in the bits of `known`.
    pub reset: u32,
    /// The bits whose value at the reset the facts give.
    pub known: u32,
    /// The word stands through its block's reset.
    pub stands: bool,
    /// The bits that are the gates of other blocks' registers.
    pub opens: u32,
    /// The blocks that a reset line in this word erases.
    pub erases: &'static [Address<Image>],
}

/// How the chip stands as a run begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChipIs {
    /// It runs: the gates of its blocks' registers are open.
    Running,
    /// Its reset is all that happened: every gate is as the reset leaves it.
    BehindItsReset,
}

/// The memory of one block: the words its device holds.
struct Memory {
    region: Region,
    /// What the facts say of the block, where they know it.
    facts: Option<&'static BlockFacts>,
    /// What the test said that every bit of it holds: then nothing of it is judged by the facts.
    said: Option<u32>,
    words: Box<[Word]>,
}

struct Word {
    value: Cell<u32>,
    /// The bits that nobody has said yet.
    unknown: Cell<u32>,
    /// A copy: a reference a word into the chip's table, thousands of them, is what Miri would look through at each read.
    facts: Option<WordFacts>,
}

impl Word {
    /// A word that begins at `fill`, or by its `facts` where the test says no fill, on a chip that stands as
    /// `chip` says.
    fn begins(fill: Option<u32>, facts: Option<WordFacts>, chip: ChipIs) -> Self {
        let (value, unknown) = match (fill, facts) {
            (Some(fill), _) => (fill, 0),
            (None, Some(facts)) => {
                let open = match chip {
                    ChipIs::Running => facts.opens,
                    ChipIs::BehindItsReset => 0,
                };
                (facts.reset | open, facts.hardware & !facts.known)
            }
            (None, None) => (0, 0),
        };
        Self {
            value: Cell::new(value),
            unknown: Cell::new(unknown),
            facts,
        }
    }

    /// Its block's reset: the word goes to where it begins, and what the hardware alone writes is unknown again.
    fn erase(&self) {
        let begins = Self::begins(None, self.facts, ChipIs::BehindItsReset);
        self.value.set(begins.value.get());
        self.unknown.set(begins.unknown.get());
    }

    /// The bits of `mask` are those of `bits`, and are known from here on.
    fn put(&self, mask: u32, bits: u32) {
        self.value.set((self.value.get() & !mask) | (bits & mask));
        self.unknown.set(self.unknown.get() & !mask);
    }

    /// The code's write of `word`: what no write reaches stays, and a trigger holds nothing.
    fn store(&self, word: u32) {
        let (hardware, triggers) = self
            .facts
            .map_or((0, 0), |facts| (facts.hardware, facts.triggers));
        self.value
            .set((self.value.get() & hardware) | (word & !(hardware | triggers)));
    }
}

/// One memory of a [`JournalLog`], as [`JournalLog::block`] made it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalBlock {
    index: usize,
}

/// The words of one block, lent to its model with an access of the block: what the device holds,
/// to read and to change. A word is named by the byte offset of any of its bytes; one outside the
/// block reads zero and holds nothing.
pub struct BlockWords<'a> {
    memory: Option<&'a Memory>,
}

impl BlockWords<'_> {
    /// The word at `offset`.
    pub fn word(&self, offset: Offset) -> u32 {
        self.memory
            .and_then(|memory| word_at(memory, offset))
            .map_or(0, |word| word.value.get())
    }

    /// The word at `offset` is `word` from now on, every bit of it known.
    pub fn set(&mut self, offset: Offset, word: u32) {
        self.put(offset, u32::MAX, word);
    }

    /// The bits of `mask` of the word at `offset` are those of `bits` from now on, and are known: a
    /// model says so what its hardware writes.
    pub fn put(&mut self, offset: Offset, mask: u32, bits: u32) {
        if let Some(held) = self.memory.and_then(|memory| word_at(memory, offset)) {
            held.put(mask, bits);
        }
    }

    /// Every word is `word` from now on.
    pub fn fill(&mut self, word: u32) {
        for held in self.memory.into_iter().flat_map(|memory| &memory.words) {
            held.put(u32::MAX, word);
        }
    }

    /// The words are `image`'s from now on, from the first. A bit that nobody has said is known where the
    /// image changed it, and stays unknown elsewhere.
    pub fn replace(&mut self, image: &[u32]) {
        let words = self.memory.into_iter().flat_map(|memory| &memory.words);
        for (held, word) in words.zip(image) {
            held.put(!held.unknown.get() | (held.value.get() ^ word), *word);
        }
    }

    /// A copy of the words, over which a view of the block reads its fields.
    pub fn image(&self) -> Vec<u32> {
        let words = self.memory.into_iter().flat_map(|memory| &memory.words);
        words.map(|word| word.value.get()).collect()
    }
}

/// A write the journal tells its [`Answers`] of, after the memory holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Write {
    /// The region of the memory written.
    pub region: Region,
    /// Its byte offset.
    pub offset: Offset,
    /// Word or byte.
    pub width: Width,
    /// The value written; a byte's is zero-extended.
    pub value: u32,
    /// The whole word at the offset with the write applied, as the memory holds it when the model
    /// is told.
    pub word: u32,
    /// The whole word at the offset as the write found it: what a word that takes no write holds on,
    /// and what an edge is seen against.
    pub before: u32,
    /// The run's time when it was made.
    pub now: RunInstant,
}

/// A read of a block, as its model sees it before it is made: what the word reads is what
/// stands in the block's [`BlockWords`] behind the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Read {
    /// The region of the memory read.
    pub region: Region,
    /// Its byte offset.
    pub offset: Offset,
    /// Word or byte.
    pub width: Width,
    /// The whole word at the offset as the memory holds it when the model is asked.
    pub word: u32,
    /// The run's time when it is made.
    pub now: RunInstant,
}

/// The device models of a test: what changes the words of a block beside the code's own writes.
///
/// Both methods take `&self`: every block placed over the journal reaches
/// it, and through it the models, by `&`, so a model is never lent
/// `&mut`. What its device holds in a word stands in `block`; what it holds beside its words (a run
/// that is under way, a count of reads left) a model keeps in cells of `Copy`
/// values. What happened is the journal's record, not the model's.
pub trait Answers {
    /// `read` comes: the device's words as it finds them are put into `block` first.
    fn read(&self, block: &mut BlockWords<'_>, read: &Read);
    /// Told of `write` as it is made, after `block` holds it. A device whose written bits
    /// hold nothing (a write-trigger word) puts there what it reads instead.
    fn written(&self, block: &mut BlockWords<'_>, write: &Write);
    /// What the facts say of the block at `region`: a memory begins from them where its test says no
    /// fill. None unless the models are of a chip.
    fn facts(&self, _region: Region) -> Option<&'static BlockFacts> {
        None
    }
    /// Whether the code reaches the word at `offset` of `region` with its clock shut by an order that a record
    /// allows: its load gives the word as it stood, and its store is lost. A model says it with its `SOURCE:`; else
    /// such an access is the test's failure.
    fn lost_with_the_clock_shut(&self, _region: Region, _offset: Offset) -> bool {
        false
    }
    /// The blocks that `write`, made and told, puts through their reset by a line of which the facts say nothing
    /// ([`BlockFacts::lines`]): the test that says so has its reason. None unless a model says so.
    fn resets(&self, _write: &Write) -> &'static [Region] {
        &[]
    }
    /// The registers of the block at `region` have gone to their reset: `block` holds what they are by the facts, and
    /// the model lets go of what it keeps beside them. By a line of [`Self::resets`] the model puts them there.
    fn reset(&self, _region: Region, _block: &mut BlockWords<'_>) {}
}

/// A function of the read is a model that keeps no state: the word read is what it gives.
impl<F: Fn(&Read) -> u32> Answers for F {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        block.set(read.offset, self(read));
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
}

/// The words of one block and no device behind them: a memory begins from these facts, whichever its region, and
/// holds what is written where they say that a write reaches. For the tests of a unit, which stands at no address
/// of a chip's.
#[derive(Clone, Copy, Debug)]
pub struct OneBlock(pub &'static BlockFacts);

impl Answers for OneBlock {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}

    fn facts(&self, _: Region) -> Option<&'static BlockFacts> {
        Some(self.0)
    }
}

/// No device: every read finds what was written.
#[derive(Clone, Copy, Debug, Default)]
pub struct AsWritten;

impl Answers for AsWritten {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
}

/// The journal: the memories, the answers and the record of accesses, the
/// test's marks of type `M` among them, and the labels of its steps.
pub struct JournalLog<A: Answers, M = Unmarked> {
    memories: Cell<Vec<Rc<Memory>>>,
    /// What every word of a memory holds that is made from now on, where the test said it.
    fill: Cell<Option<u32>>,
    answers: A,
    /// The run read a bit that nobody has said: its test fails once, and what a scope's end still
    /// reads is no second failure.
    failed: Cell<bool>,
    chip: Cell<ChipIs>,
    /// The run's time.
    time: RunTime,
    /// The last readings of its clock ([`Self::read_time`]).
    readings: Cell<Option<Readings>>,
    accesses: Cell<Vec<Access>>,
    /// Each mark with the number of accesses made before it.
    marks: Cell<Vec<(usize, Between<M>)>>,
    /// Each label with the number of entries made before it.
    labels: Cell<Vec<(usize, &'static str)>>,
}

impl<A: Answers> JournalLog<A> {
    /// A journal with no memory yet, answering its reads by `answers`, for
    /// a test that makes no mark.
    pub fn new(answers: A) -> Self {
        Self::marked(answers)
    }
}

/// The placement of the blocks of the instance `I` over a journal whose test marks it with `M`.
pub type InJournal<'a, A, M, I> = oer_portable_machine_mmio::hook::Hooked<'a, JournalLog<A, M>, I>;

/// The place of every block over one journal.
pub type JournalPlaces<'a, A, M> =
    oer_portable_machine_mmio::hook::HookedPlaces<'a, JournalLog<A, M>>;

impl<A: Answers, M: Copy> JournalLog<A, M> {
    /// A journal with no memory yet, answering its reads by `answers`,
    /// whose test marks it with values of `M`.
    pub fn marked(answers: A) -> Self {
        Self {
            memories: Cell::new(Vec::new()),
            fill: Cell::new(None),
            answers,
            failed: Cell::new(false),
            chip: Cell::new(ChipIs::Running),
            time: RunTime::default(),
            readings: Cell::new(None),
            accesses: Cell::new(Vec::new()),
            marks: Cell::new(Vec::new()),
            labels: Cell::new(Vec::new()),
        }
    }

    /// Fill the memories that are made from now on with `fill`, every word and every bit of it, whatever the facts
    /// say. Until it is said, a memory begins from the facts ([`Answers::facts`]) and at zero where there are none.
    pub fn fill(&self, fill: u32) {
        self.fill.set(Some(fill));
    }

    /// The run begins behind the chip's reset: the gates of its blocks' registers are as the reset leaves them, and
    /// the run opens what it reaches. Until it is said the chip runs, and each of these gates is open: an operation
    /// stands inside a level that somebody else set up. For a run that has a start, before its first block.
    pub fn begins_at_the_reset(&self) {
        self.chip.set(ChipIs::BehindItsReset);
    }

    /// Make the memory of `region`, every word `fill`: before a block of its instance stands over it, where it is
    /// filled otherwise than the rest, and for code that reaches it by address. None where a memory has one of its
    /// addresses already.
    pub fn block(&self, region: Region, fill: u32) -> Option<JournalBlock> {
        self.made(region, Some(fill))
    }

    /// The memory of `region`, which begins at `fill`, or from the facts.
    fn made(&self, region: Region, fill: Option<u32>) -> Option<JournalBlock> {
        let facts = self.answers.facts(region);
        let mut memories = self.memories.take();
        let index = memories.len();
        let is_free = !memories.iter().any(|held| held.region.overlaps(region));
        if is_free {
            // Both go by their offsets, so one walk finds each word's facts: with a search a word a test of the MAC takes
            // Miri an hour.
            let of_words = facts.map_or(&[][..], |block| block.words);
            let mut of_words = of_words.iter().copied().peekable();
            let words = region
                .words()
                .map(|at| {
                    while of_words.next_if(|word| word.offset < at).is_some() {}
                    let facts = of_words.next_if(|word| word.offset == at);
                    Word::begins(fill, facts, self.chip.get())
                })
                .collect();
            memories.push(Rc::new(Memory {
                region,
                facts,
                said: fill,
                words,
            }));
        }
        self.memories.set(memories);
        is_free.then_some(JournalBlock { index })
    }

    /// What an earlier stage left in the block of `instance`, said by `leave` over its words, or what stands there, read
    /// by a test: no entry of the record, and
    /// no access that a model is told of. The memory is made, at the journal's fill, where none stands yet.
    pub fn lend<I: Instance, R>(
        &self,
        _instance: I,
        leave: impl FnOnce(&mut BlockWords<'_>) -> R,
    ) -> R {
        let held = self.memory_of(self.memory::<I>());
        leave(&mut BlockWords {
            memory: held.as_deref(),
        })
    }

    /// The memories, as they are now.
    fn standing(&self) -> Vec<Rc<Memory>> {
        let memories = self.memories.take();
        let standing = memories.clone();
        self.memories.set(memories);
        standing
    }

    /// The answers the journal reads by: the test's device models, whose
    /// state the test reads after a run.
    pub fn answers(&self) -> &A {
        &self.answers
    }

    /// The run's time, for the test and its device models: at zero when the
    /// journal is made. The code under test takes the journal itself.
    pub const fn time(&self) -> &RunTime {
        &self.time
    }

    /// A hold of `length` by code that is executed and asks no counter of the
    /// journal's, a machine's own delay: it stands in the record as any other,
    /// and the time moves past it.
    pub fn held(&self, length: RunDuration) {
        self.stand(Between::Asked(Asked::Hold(length)));
        self.time.advance(length);
    }

    /// The run's time for code that reads its clock until an instant has come
    /// and waits by nothing else, as a boot does: each reading moves it a
    /// microsecond. Readings with no entry between them are one entry, the time
    /// from the first to the last ([`Entry::Spun`]); a reading alone is none,
    /// so a poll that looks at the clock between two of its tries stands in the
    /// record by its tries.
    pub const fn read_time(&self) -> ReadTime<'_, A, M> {
        ReadTime { log: self }
    }

    /// The time of a reading of [`ReadTime`], which moves the time on and
    /// stands in the record with those before it.
    fn reading(&self) -> RunInstant {
        let now = self.time.now();
        self.time.advance(A_READING);
        let entries = self.count_entries();
        let from = match self.readings.get() {
            Some(row) if row.entries == entries => row.from,
            _ => now,
        };
        if from != now {
            self.spun(now.saturating_duration_since(from));
        }
        self.readings.set(Some(Readings {
            from,
            entries: self.count_entries(),
        }));
        now
    }

    /// The readings in a row that end here have lasted `length`: their entry is
    /// the record's last one, or begins.
    fn spun(&self, length: RunDuration) {
        let at = self.count_accesses();
        let mut marks = self.marks.take();
        match marks.last_mut() {
            Some((stands, Between::Spun(spun))) if *stands == at => *spun = length,
            _ => marks.push((at, Between::Spun(length))),
        }
        self.marks.set(marks);
    }

    /// The record's [`Entry::Spun`], each with the number of accesses made before it: where the
    /// code waited by its clock, and how long.
    pub fn spun_at(&self) -> Vec<(usize, RunDuration)> {
        let marks = self.marks.take();
        let spun = marks
            .iter()
            .filter_map(|(at, between)| match between {
                Between::Spun(length) => Some((*at, *length)),
                _ => None,
            })
            .collect();
        self.marks.set(marks);
        spun
    }

    /// Mark the record here with `mark`.
    pub fn mark(&self, mark: M) {
        self.stand(Between::Mark(mark));
    }

    /// Put `between` after the accesses made so far.
    fn stand(&self, between: Between<M>) {
        let at = self.count_accesses();
        let mut marks = self.marks.take();
        marks.push((at, between));
        self.marks.set(marks);
    }

    /// Name the step of the run that begins at the next entry.
    pub fn label(&self, label: &'static str) {
        let at = self.count_entries();
        let mut labels = self.labels.take();
        labels.push((at, label));
        self.labels.set(labels);
    }

    /// The accesses made so far, in order, without the entries of any other
    /// kind.
    pub fn accesses(&self) -> Vec<Access> {
        let accesses = self.accesses.take();
        let copy = accesses.clone();
        self.accesses.set(accesses);
        copy
    }

    /// The record so far: the accesses, the fences, what was asked of time or
    /// spent by reading it, and the marks, in their order.
    pub fn entries(&self) -> Vec<Entry<M>> {
        let accesses = self.accesses.take();
        let marks = self.marks.take();
        let mut entries = Vec::with_capacity(accesses.len().saturating_add(marks.len()));
        let mut pending = marks.iter().peekable();
        for (index, access) in accesses.iter().enumerate() {
            while let Some((_, between)) = pending.next_if(|(at, _)| *at <= index) {
                entries.push(between.entry());
            }
            entries.push(Entry::Access(*access));
        }
        entries.extend(pending.map(|(_, between)| between.entry()));
        self.accesses.set(accesses);
        self.marks.set(marks);
        entries
    }

    /// The label in force at entry `index`: the last named at or before it.
    fn label_at(&self, index: usize) -> Option<&'static str> {
        let labels = self.labels.take();
        let label = labels
            .iter()
            .take_while(|(at, _)| *at <= index)
            .last()
            .map(|(_, label)| *label);
        self.labels.set(labels);
        label
    }

    /// Every memory with its words as they stand, by address: the state the run left.
    pub fn memories(&self) -> Vec<(Region, Vec<u32>)> {
        let mut memories: Vec<_> = self
            .standing()
            .iter()
            .map(|memory| {
                (
                    memory.region,
                    memory.words.iter().map(|word| word.value.get()).collect(),
                )
            })
            .collect();
        memories.sort_by_key(|(region, _): &(Region, _)| region.base);
        memories
    }

    /// The word at byte `offset` of the memory of `region`, as written so
    /// far.
    pub fn word(&self, region: Region, offset: Offset) -> Option<u32> {
        let held = self.standing();
        let memory = held.iter().find(|memory| memory.region == region)?;
        word_at(memory, offset).map(|word| word.value.get())
    }

    /// The memory that holds `address`, with the address's byte offset in
    /// it, for a reader that reaches the memories by address (a machine's
    /// bus); none where no memory of the journal stands.
    pub fn block_at(&self, address: Address<Image>) -> Option<(JournalBlock, Offset)> {
        self.standing()
            .iter()
            .enumerate()
            .find_map(|(index, memory)| {
                let offset = address.checked_sub(memory.region.base)?;
                (offset < memory.region.bytes).then_some((JournalBlock { index }, offset))
            })
    }

    /// A read of `width` at byte `offset` of `memory`, answered and
    /// recorded as a placement's is: for a reader that reaches the
    /// memories by address ([`Self::block_at`]).
    pub fn read_at(&self, memory: JournalBlock, offset: Offset, width: Width) -> u32 {
        self.read(memory, offset, width)
    }

    /// A write of `value` of `width` at byte `offset` of `memory`, kept and
    /// recorded as a placement's is: for a reader that reaches the memories
    /// by address ([`Self::block_at`]).
    pub fn write_at(&self, memory: JournalBlock, offset: Offset, width: Width, value: u32) {
        self.write(memory, offset, width, value);
    }

    fn count_accesses(&self) -> usize {
        let accesses = self.accesses.take();
        let count = accesses.len();
        self.accesses.set(accesses);
        count
    }

    fn count_entries(&self) -> usize {
        let marks = self.marks.take();
        let count = marks.len();
        self.marks.set(marks);
        self.count_accesses().saturating_add(count)
    }

    fn memory_of(&self, block: JournalBlock) -> Option<Rc<Memory>> {
        let memories = self.memories.take();
        let memory = memories.get(block.index).cloned();
        self.memories.set(memories);
        memory
    }

    fn region(&self, block: JournalBlock) -> Region {
        self.memory_of(block).map_or(UNHELD, |memory| memory.region)
    }

    /// What a read of `width` at `offset` of `memory` finds, the models asked first,
    /// at the run's time.
    fn answer(&self, memory: JournalBlock, offset: Offset, width: Width) -> u32 {
        let held = self.memory_of(memory);
        let mut block = BlockWords {
            memory: held.as_deref(),
        };
        let read = Read {
            region: self.region(memory),
            offset,
            width,
            word: block.word(offset),
            now: self.time.now(),
        };
        if held
            .as_deref()
            .is_none_or(|memory| self.answers_the_cpu(memory, offset))
        {
            self.answers.read(&mut block, &read);
        }
        if let Some(memory) = held.as_deref() {
            self.said(memory, offset, width);
        }
        let word = block.word(offset);
        match width {
            Width::Word => word,
            Width::Byte => (word >> byte_shift(offset)) & 0xff,
        }
    }

    /// The bit `control` as it stands: of the memory that has it, or where no block was placed over that yet as the
    /// chip has it, `running` where it runs. None where the test said every bit of that memory.
    fn stands(&self, control: &Control, running: bool) -> Option<bool> {
        let keeper = self
            .standing()
            .into_iter()
            .find(|memory| memory.region.base() == control.base);
        if let Some(keeper) = keeper {
            let word = word_at(&keeper, control.offset)?.value.get();
            return keeper.said.is_none().then_some(word & control.mask != 0);
        }
        if self.fill.get().is_some() {
            return None;
        }
        match self.chip.get() {
            ChipIs::Running => Some(running),
            ChipIs::BehindItsReset => {
                let keeper = Region::new("a keeper", control.base, Offset::WORD)?;
                let word = self.answers.facts(keeper)?.at_reset(control.offset);
                Some(word & control.mask != 0)
            }
        }
    }

    /// An access at `offset` of `memory` reaches registers that answer the CPU: their gate is open, their
    /// power is on, and their block is not held in its reset. What the facts do not say, and a memory that the test
    /// filled, is not judged. False where a model knows of the access and it is lost.
    fn answers_the_cpu(&self, memory: &Memory, offset: Offset) -> bool {
        let (Some(facts), None) = (memory.facts, memory.said) else {
            return true;
        };
        for Gate {
            keeper,
            control,
            from,
        } in facts.gates
        {
            // How its bit stands as the registers are reached, and what it says else.
            let (reached, is, bit) = match keeper {
                Keeper::Clock => (true, "its clock shut", 0),
                Keeper::Power => (false, "its power off", 1),
            };
            if offset < *from || self.stands(control, reached) != Some(!reached) {
                continue;
            }
            if *keeper == Keeper::Clock
                && self.answers.lost_with_the_clock_shut(memory.region, offset)
            {
                return false;
            }
            self.fails(format_args!(
                "{} is reached at {:#x} with {is}: {} is {bit}",
                facts.name,
                offset.get(),
                control.name
            ));
        }
        if let [first, ..] = facts.lines
            && facts
                .lines
                .iter()
                .all(|line| self.stands(line, false) == Some(true))
        {
            self.fails(format_args!(
                "{} is reached at {:#x} in its reset: {} is 1",
                facts.name,
                offset.get(),
                first.name
            ));
        }
        true
    }

    /// The blocks that `told` put into their reset, a write of `word` of `keeper`: their registers go to where they
    /// begin, but those that stand through it, and their models are told.
    fn erase_behind(&self, keeper: &Memory, word: &Word, told: &Write) {
        let (Some(facts), None) = (word.facts, keeper.said) else {
            return;
        };
        for base in facts.erases {
            let Some(erased) = self
                .standing()
                .into_iter()
                .find(|memory| memory.region.base() == *base)
            else {
                continue;
            };
            let lines = erased.facts.map_or(&[][..], |facts| facts.lines);
            let rose = lines.iter().any(|line| {
                line.base == keeper.region.base()
                    && line.offset.get() / 4 == told.offset.get() / 4
                    && line.mask & !told.before & word.value.get() != 0
            });
            let held = lines
                .iter()
                .all(|line| self.stands(line, false) == Some(true));
            if !rose || !held || erased.said.is_some() {
                continue;
            }
            for word in &erased.words {
                if !word.facts.is_some_and(|facts| facts.stands) {
                    word.erase();
                }
            }
            self.answers.reset(
                erased.region,
                &mut BlockWords {
                    memory: Some(&erased),
                },
            );
        }
    }

    /// The failure of the test whose journal it is, once: what a scope's end still does is no second one.
    #[expect(
        clippy::panic,
        reason = "the failure of the test whose journal it is: no value stands for the answer"
    )]
    fn fails(&self, what: core::fmt::Arguments<'_>) {
        if !self.failed.replace(true) {
            panic!("{what}{}", Step(self.label_at(self.count_entries())));
        }
    }

    /// The longer of two records that are compared has `entries`: with none of them nothing was compared.
    fn compares(&self, entries: usize) {
        if entries == 0 {
            self.fails(format_args!(
                "the two runs made nothing: nothing was compared"
            ));
        }
    }

    /// A read of `width` at `offset` of `memory` finds no bit that nobody has said: one that only the hardware
    /// writes, whose value at the reset the facts do not give. Its model says it ([`BlockWords::put`]), or asks its
    /// test for it.
    fn said(&self, memory: &Memory, offset: Offset, width: Width) {
        let Some(word) = word_at(memory, offset) else {
            return;
        };
        let read = match width {
            Width::Word => u32::MAX,
            Width::Byte => 0xff << byte_shift(offset),
        };
        let unknown = word.unknown.get() & read;
        if let (Some(facts), 1..) = (word.facts, unknown) {
            let block = memory.facts.map_or("a block", |facts| facts.name);
            self.fails(format_args!(
                "{block}.{} is read, and nobody has said its bits {unknown:#010x}, which only the hardware writes: \
                 the model of {block} in `{}` has to",
                facts.name,
                core::any::type_name::<A>(),
            ));
        }
    }

    /// A read of a wait's sample: answered by the models as every read is,
    /// and not recorded. Its reader counts it, and records the one that ended the wait
    /// ([`Self::record_sample`]).
    pub fn sample_at(&self, memory: JournalBlock, offset: Offset, width: Width) -> u32 {
        self.answer(memory, offset, width)
    }

    /// The read that [`Self::sample_at`] answered `value`, recorded: the last sample of a wait.
    pub fn record_sample(&self, memory: JournalBlock, offset: Offset, width: Width, value: u32) {
        self.record_read(memory, offset, width, value);
    }

    fn read(&self, memory: JournalBlock, offset: Offset, width: Width) -> u32 {
        let value = self.answer(memory, offset, width);
        self.record_read(memory, offset, width, value);
        value
    }

    fn record_read(&self, memory: JournalBlock, offset: Offset, width: Width, value: u32) {
        let region = self.region(memory);
        let mut accesses = self.accesses.take();
        accesses.push(Access {
            region,
            offset,
            width,
            direction: Direction::Read,
            value,
        });
        self.accesses.set(accesses);
    }

    fn write(&self, memory: JournalBlock, offset: Offset, width: Width, value: u32) {
        let value = match width {
            Width::Word => value,
            Width::Byte => value & 0xff,
        };
        let held = self.memory_of(memory);
        let word = held.as_deref().and_then(|memory| word_at(memory, offset));
        let region = self.region(memory);
        let reaches = held
            .as_deref()
            .is_none_or(|memory| self.answers_the_cpu(memory, offset));
        let mut told = Write {
            region,
            offset,
            width,
            value,
            word: 0,
            before: word.map_or(0, |word| word.value.get()),
            now: self.time.now(),
        };
        if let Some(word) = word {
            told.word = match width {
                Width::Word => value,
                Width::Byte => {
                    let shift = byte_shift(offset);
                    (told.before & !(0xff << shift)) | (value << shift)
                }
            };
            if reaches {
                word.store(told.word);
            }
        }
        let mut accesses = self.accesses.take();
        accesses.push(Access {
            region,
            offset,
            width,
            direction: Direction::Write,
            value,
        });
        self.accesses.set(accesses);
        if !reaches {
            return;
        }
        self.answers.written(
            &mut BlockWords {
                memory: held.as_deref(),
            },
            &told,
        );
        if let (Some(keeper), Some(word)) = (held.as_deref(), word) {
            self.erase_behind(keeper, word, &told);
        }
        for &region in self.answers.resets(&told) {
            let held = self
                .standing()
                .into_iter()
                .find(|held| held.region == region);
            self.answers.reset(
                region,
                &mut BlockWords {
                    memory: held.as_deref(),
                },
            );
        }
    }
}

/// The run's counter: one cycle a microsecond, each sample a microsecond on.
/// What a wait asks as it begins stands in the record; a conversion does not.
impl<A: Answers, M: Copy> SettleCounter for JournalLog<A, M> {
    type Counter = RunSteps;
    fn begin(&self, ask: Ask) -> oer_portable_values_counter::Ticks<Self::Counter> {
        let length = |limit: SettleLimit| of_the_run(limit.limit());
        self.stand(Between::Asked(match ask {
            Ask::Hold(limit) => Asked::Hold(length(limit)),
            Ask::Poll(limit) => Asked::Poll(length(limit)),
        }));
        self.cycles(ask.limit())
    }

    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }

    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        let [b0, b1, b2, b3, ..] = self.time.now().as_micros().to_le_bytes();
        self.time.advance(A_READING);
        // The counter has 32 bits, as a hart's: its steps are counted over its wrap.
        oer_portable_values_counter::Reading::new(u32::from_le_bytes([b0, b1, b2, b3]))
    }
}

/// The run's clock; a reading does not move it.
impl<A: Answers, M: Copy> Clock for JournalLog<A, M> {
    fn now(&self) -> Instant {
        read_as(self.time.now())
    }
}

/// The run's timer: a wait stands in the record as it begins, at its first
/// poll, with its length from there, and ends at once with the time at its
/// instant.
impl<A: Answers, M: Copy> Timer for JournalLog<A, M> {
    async fn wait_until(&self, deadline: Instant) {
        let length = deadline.saturating_duration_since(Clock::now(self));
        self.stand(Between::Asked(Asked::Wait(of_the_run(length))));
        self.time.advance(of_the_run(length));
    }
}

impl<A: Answers, M: Copy> Hook for JournalLog<A, M> {
    type Memory = JournalBlock;

    fn memory<I: Instance>(&self) -> JournalBlock {
        let region = Region::of::<I>();
        let held = self
            .standing()
            .iter()
            .position(|held| held.region == region);
        held.map(|index| JournalBlock { index })
            .or_else(|| self.made(region, self.fill.get()))
            // Another region has its addresses: no memory is it.
            .unwrap_or(JournalBlock { index: usize::MAX })
    }

    fn load(&self, memory: JournalBlock, offset: usize) -> u32 {
        self.read(memory, handed(offset), Width::Word)
    }

    fn store(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.write(memory, handed(offset), Width::Word, value);
    }

    fn load_byte(&self, memory: JournalBlock, offset: usize) -> u32 {
        self.read(memory, handed(offset), Width::Byte)
    }

    fn store_byte(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.write(memory, handed(offset), Width::Byte, value);
    }

    fn fence(&self, fence: Fence) {
        self.stand(Between::Fence(fence));
    }
}

/// The step of a run that a failure lies in, for its message.
struct Step(Option<&'static str>);

impl core::fmt::Display for Step {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(step) => write!(formatter, " (in the step: {step})"),
            None => Ok(()),
        }
    }
}

/// The word of `memory` that holds byte `offset`.
fn word_at(memory: &Memory, offset: Offset) -> Option<&Word> {
    let index = usize::try_from(offset.get() / 4).ok()?;
    memory.words.get(index)
}

/// The offset of the word that holds byte `offset`.
const fn word_offset(offset: Offset) -> Offset {
    Offset::new(offset.get() & !3)
}

/// The shift of byte `offset` within its word.
fn byte_shift(offset: Offset) -> u32 {
    (offset.get() % 4).wrapping_mul(8)
}

/// Where two records part: the index of the first entry that differs, the
/// entry of each there (none where one record ended), and the step of the
/// run that index lies in, as a label names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Difference<M> {
    /// The place of the first entry that differs.
    pub index: EntryIndex,
    /// The first record's entry there.
    pub first: Option<Entry<M>>,
    /// The second record's entry there.
    pub second: Option<Entry<M>>,
    /// The register of the first's access there and of the second's, by the facts of their models: none where the entry
    /// is no access or the facts do not know the word.
    pub registers: [Option<&'static str>; 2],
    /// The label in force there: the second run's, else the first's.
    pub label: Option<&'static str>,
}

impl<M> Difference<M> {
    /// The same with its registers named by the facts of `answers`.
    fn named(self, answers: &impl Answers) -> Self {
        let register = |entry: &Option<Entry<M>>| match entry {
            Some(Entry::Access(access)) => answers
                .facts(access.region)?
                .word(word_offset(access.offset))
                .map(|word| word.name),
            _ => None,
        };
        Self {
            registers: [register(&self.first), register(&self.second)],
            ..self
        }
    }
}

fn is_unheld<M>(entry: &Entry<M>) -> bool {
    matches!(entry, Entry::Access(access) if access.region == UNHELD)
}

/// The first entry at which `first` and `second` differ; none when they
/// are the same entries in the same order. An access of a memory that its journal does not hold is a difference
/// whatever stands beside it: its test placed two instances over one address.
pub fn first_difference<M: Copy + Eq>(
    first: &[Entry<M>],
    second: &[Entry<M>],
) -> Option<Difference<M>> {
    let index = first
        .iter()
        .zip(second)
        .position(|(a, b)| a != b || is_unheld(a))
        .unwrap_or(first.len().min(second.len()));
    let difference = Difference {
        index: EntryIndex(index),
        first: first.get(index).copied(),
        second: second.get(index).copied(),
        registers: [None; 2],
        label: None,
    };
    match difference {
        Difference {
            first: None,
            second: None,
            ..
        } => None,
        difference => Some(difference),
    }
}

/// Run `first` and `second` each over a journal of its own, whose answers
/// `make` makes fresh, and compare their records: the first entry at which
/// they part with the step it lies in, none where they made the same
/// entries in the same order. Each run adds its memories to the
/// journal it is given.
///
/// Two runs that made no entry are no agreement but the test's failure: nothing was compared. A test that means it asks
/// a record whether it is empty ([`JournalLog::entries`]).
pub fn compare_runs<A: Answers, M: Copy + Eq + Debug>(
    make: impl Fn() -> A,
    first: impl FnOnce(&mut JournalLog<A, M>),
    second: impl FnOnce(&mut JournalLog<A, M>),
) -> Option<Difference<M>> {
    let mut one = JournalLog::marked(make());
    first(&mut one);
    let mut other = JournalLog::marked(make());
    second(&mut other);
    let (first, second) = (one.entries(), other.entries());
    one.compares(first.len().max(second.len()));
    first_difference(&first, &second).map(|difference| {
        Difference {
            label: other
                .label_at(difference.index.0)
                .or_else(|| one.label_at(difference.index.0)),
            ..difference
        }
        .named(one.answers())
    })
}

/// Run `first` and `second` as [`compare_runs`] does and compare `view` of
/// each record: the first entry of the views at which they part, with the
/// step it lies in. `view` gives each entry it keeps with the index of the
/// record's entry it stands for, in order; the label is that entry's. Two views that kept nothing are the test's
/// failure, as two empty runs are there.
pub fn compare_runs_by<A: Answers, M: Copy + Eq + Debug, V: Copy + Eq>(
    make: impl Fn() -> A,
    view: impl Fn(&[Entry<M>]) -> Vec<(EntryIndex, Entry<V>)>,
    first: impl FnOnce(&mut JournalLog<A, M>),
    second: impl FnOnce(&mut JournalLog<A, M>),
) -> Option<Difference<V>> {
    let mut one = JournalLog::marked(make());
    first(&mut one);
    let mut other = JournalLog::marked(make());
    second(&mut other);
    let (one_view, other_view) = (view(&one.entries()), view(&other.entries()));
    one.compares(one_view.len().max(other_view.len()));
    let entries = |view: &[(EntryIndex, Entry<V>)]| -> Vec<Entry<V>> {
        view.iter().map(|(_, entry)| *entry).collect()
    };
    let difference = first_difference(&entries(&one_view), &entries(&other_view))?;
    let source = |view: &[(EntryIndex, Entry<V>)]| view.get(difference.index.0).map(|(at, _)| *at);
    let label = source(&other_view)
        .and_then(|at| other.label_at(at.0))
        .or_else(|| source(&one_view).and_then(|at| one.label_at(at.0)));
    Some(
        Difference {
            label,
            ..difference
        }
        .named(one.answers()),
    )
}

#[cfg(test)]
mod tests;
