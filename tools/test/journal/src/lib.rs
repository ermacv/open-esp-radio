//! The register journal for tests: an ordered record of register accesses
//! over host memory, the device models that answer its reads, and the
//! comparison of two runs.
//!
//! A test makes a [`JournalLog`] with its [`Answers`] (its device models),
//! adds one memory for each [`Region`] of the hardware it stands for
//! ([`JournalLog::block`]), and places register blocks over them through
//! `portable/mmio`'s hooked placement (`Block::hooked`). Several blocks or
//! parts may stand over one memory, as several parts of one device block
//! stand over its words. Each access is then an [`Access`]: the memory's
//! region, the byte offset, its width, its direction and its value.
//!
//! A region is a value made once, from the instance it stands for: its base
//! address and its bytes, and a name for a difference's message alone. It
//! names no kind of contents; a model knows a block by its region, never by
//! its name.
//!
//! - A write stores its value in the memory, then tells the answers of it
//!   ([`Answers::written`]) with the run's time, so a model keeps its
//!   device's state as the writes make it.
//! - A read is answered by [`Answers::answer`], which sees the read: its
//!   word, the run's time, and every memory as written so far.
//!
//! - A test's mark ([`JournalLog::mark`]), a value of the test's own type,
//!   takes its place among the accesses and takes part in equality: a
//!   settle with its microseconds is one.
//! - A label ([`JournalLog::label`]) names the step of the run that begins
//!   at the next entry, for the message of a difference only.
//!
//! **The run's time.** A run has one time, the journal's
//! ([`JournalLog::time`]): a counter of one cycle a microsecond that the
//! code under test is lent as its settle counter, its clock and its timer.
//! Three things advance it: a settle's or a timed poll's sample (one
//! microsecond each), and a timer's wait, which moves it to the wait's end.
//! A device model reads it with each access ([`Write::now`],
//! [`Read::now`]): a device ready after a time is ready after that many
//! microseconds of this counter. Between two waits the code takes no device
//! time: what depends on how long the code runs against the hardware is
//! outside the model and is the stand's.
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

use alloc::{boxed::Box, vec::Vec};
use core::{cell::Cell, fmt::Debug};

use oer_portable_mmio::hook::Hook;
use oer_portable_time_virtual::VirtualCounter;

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
/// Two regions are the same when all three are; a test makes each once,
/// from the instance it stands for, and compares regions, never names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    name: &'static str,
    base: usize,
    bytes: usize,
}

impl Region {
    /// The region of `bytes` bytes from `base`, named `name`.
    pub const fn new(name: &'static str, base: usize, bytes: usize) -> Self {
        Self { name, base, bytes }
    }

    /// Its name, for a message.
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// Its base address.
    pub const fn base(self) -> usize {
        self.base
    }

    /// Its bytes.
    pub const fn bytes(self) -> usize {
        self.bytes
    }

    /// Whether `address` lies in it.
    const fn holds(self, address: usize) -> bool {
        match address.checked_sub(self.base) {
            Some(offset) => offset < self.bytes,
            None => false,
        }
    }
}

/// The region of a memory a journal does not hold: a [`JournalBlock`] of
/// another journal.
const UNHELD: Region = Region::new("unheld", 0, 0);

/// One access, in the order it was made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    /// The region of the memory it reached.
    pub region: Region,
    /// Its byte offset from the block's base.
    pub offset: usize,
    /// Word or byte.
    pub width: Width,
    /// Read or write.
    pub direction: Direction,
    /// The value read or written; a byte's is zero-extended.
    pub value: u32,
}

/// One entry of a journal's record: an access, or a mark of the test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry<M> {
    /// A register access.
    Access(Access),
    /// A mark the test made between two accesses.
    Mark(M),
}

/// The mark type of a journal whose test makes no mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unmarked {}

/// The memory of one block: each word's value and how many times it was
/// read.
struct Memory {
    region: Region,
    words: Box<[Word]>,
}

#[derive(Default)]
struct Word {
    value: Cell<u32>,
    reads: Cell<u32>,
    since_write: Cell<Option<u32>>,
    /// The run's time of the word's last write; none before it.
    written_at: Cell<Option<u32>>,
}

/// One memory of a [`JournalLog`], as [`JournalLog::block`] made it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalBlock {
    index: usize,
}

/// A write the journal tells its [`Answers`] of, after the memory holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Write {
    /// The region of the memory written.
    pub region: Region,
    /// Its byte offset.
    pub offset: usize,
    /// Word or byte.
    pub width: Width,
    /// The value written; a byte's is zero-extended.
    pub value: u32,
    /// The whole word at the offset as it stands now.
    pub word: u32,
    /// The run's time, in microseconds, when it was made.
    pub now: u32,
}

/// A read the journal asks its [`Answers`] for.
pub struct Read<'m> {
    /// The region of the memory read.
    pub region: Region,
    /// Its byte offset.
    pub offset: usize,
    /// Word or byte.
    pub width: Width,
    /// How many reads of the same word came before this one.
    pub earlier: u32,
    /// How many reads of the same word came between its last write and this
    /// one; none while the word was not written.
    pub since_write: Option<u32>,
    /// The run's time, in microseconds, when it is made.
    pub now: u32,
    /// The run's time of the word's last write; none while it was not
    /// written. Its readers are the answer types that are not yet device
    /// models.
    pub written_at: Option<u32>,
    memories: &'m [Memory],
    index: usize,
    history: &'m [Access],
}

impl Read<'_> {
    /// The accesses before this read, in order. Its readers are the answer
    /// types that are not yet device models.
    pub fn history(&self) -> &[Access] {
        self.history
    }

    /// How many reads of this word came between the last write of the word
    /// at byte `offset` of the same memory and this read; none while that
    /// word was not written. Its readers are the answer types that are not
    /// yet device models.
    pub fn since_write_of(&self, offset: usize) -> Option<u32> {
        let mut reads: u32 = 0;
        for access in self.history.iter().rev() {
            if access.region != self.region {
                continue;
            }
            match access.direction {
                Direction::Write if access.offset / 4 == offset / 4 => return Some(reads),
                Direction::Read if access.offset / 4 == self.offset / 4 => {
                    reads = reads.saturating_add(1);
                }
                Direction::Read | Direction::Write => {}
            }
        }
        None
    }

    /// The run's time of the last write of the word at byte `offset` of the
    /// same memory; none while that word was not written. Its readers are
    /// the answer types that are not yet device models.
    pub fn written_at_of(&self, offset: usize) -> Option<u32> {
        self.memories
            .get(self.index)
            .and_then(|memory| memory.words.get(offset / 4))
            .and_then(|word| word.written_at.get())
    }

    /// The value this read finds in memory: what was last written there,
    /// or the memory's fill. A byte's is its byte, zero-extended.
    pub fn written(&self) -> u32 {
        value_at(self.memories.get(self.index), self.offset, self.width)
    }

    /// The word at byte `offset` of the memory of `region`, as written so
    /// far; none for a memory or word the journal does not hold.
    pub fn word(&self, region: Region, offset: usize) -> Option<u32> {
        let memory = self
            .memories
            .iter()
            .find(|memory| memory.region == region)?;
        memory.words.get(offset / 4).map(|word| word.value.get())
    }
}

/// How a journal answers its reads: the device models of a test.
///
/// Both methods take `&self`: every block placed over the journal reaches
/// it, and through it the answers, by `&`, so a model is never lent
/// `&mut`. A model keeps what its device holds now in cells of `Copy`
/// values; what happened is the journal's record, not the model's.
pub trait Answers {
    /// Told of `write` as it is made, after the memory holds it.
    fn written(&self, write: &Write);
    /// The value `read` is answered.
    fn answer(&self, read: &Read<'_>) -> u32;
}

/// A function of the read is answers that keep no state.
impl<F: Fn(&Read<'_>) -> u32> Answers for F {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        self(read)
    }
}

/// The answers of a memory: every read finds what was written.
#[derive(Clone, Copy, Debug, Default)]
pub struct AsWritten;

impl Answers for AsWritten {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        read.written()
    }
}

/// The journal: the memories, the answers and the record of accesses, the
/// test's marks of type `M` among them, and the labels of its steps.
pub struct JournalLog<A: Answers, M = Unmarked> {
    memories: Vec<Memory>,
    answers: A,
    /// The run's time.
    time: VirtualCounter,
    accesses: Cell<Vec<Access>>,
    /// Each mark with the number of accesses made before it.
    marks: Cell<Vec<(usize, M)>>,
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

impl<A: Answers, M: Copy> JournalLog<A, M> {
    /// A journal with no memory yet, answering its reads by `answers`,
    /// whose test marks it with values of `M`.
    pub fn marked(answers: A) -> Self {
        Self {
            memories: Vec::new(),
            answers,
            time: VirtualCounter::new(0, 1),
            accesses: Cell::new(Vec::new()),
            marks: Cell::new(Vec::new()),
            labels: Cell::new(Vec::new()),
        }
    }

    /// Add a memory for `region`, every word `fill`.
    pub fn block(&mut self, region: Region, fill: u32) -> JournalBlock {
        let words = (0..region.bytes.saturating_add(3) / 4)
            .map(|_| Word {
                value: Cell::new(fill),
                reads: Cell::new(0),
                since_write: Cell::new(None),
                written_at: Cell::new(None),
            })
            .collect();
        self.memories.push(Memory { region, words });
        JournalBlock {
            index: self.memories.len().wrapping_sub(1),
        }
    }

    /// The answers the journal reads by: the test's device models, whose
    /// state the test reads after a run.
    pub fn answers(&self) -> &A {
        &self.answers
    }

    /// The run's time: the counter the code under test is lent, one cycle a
    /// microsecond, each sample one microsecond on, at zero when the
    /// journal is made.
    pub fn time(&self) -> &VirtualCounter {
        &self.time
    }

    /// Mark the record here with `mark`.
    pub fn mark(&self, mark: M) {
        let at = self.count_accesses();
        let mut marks = self.marks.take();
        marks.push((at, mark));
        self.marks.set(marks);
    }

    /// Name the step of the run that begins at the next entry.
    pub fn label(&self, label: &'static str) {
        let at = self.count_entries();
        let mut labels = self.labels.take();
        labels.push((at, label));
        self.labels.set(labels);
    }

    /// The accesses made so far, in order, without the marks.
    pub fn accesses(&self) -> Vec<Access> {
        let accesses = self.accesses.take();
        let copy = accesses.clone();
        self.accesses.set(accesses);
        copy
    }

    /// The record so far: the accesses and the marks, in their order.
    pub fn entries(&self) -> Vec<Entry<M>> {
        let accesses = self.accesses.take();
        let marks = self.marks.take();
        let mut entries = Vec::with_capacity(accesses.len().saturating_add(marks.len()));
        let mut pending = marks.iter().peekable();
        for (index, access) in accesses.iter().enumerate() {
            while let Some((_, mark)) = pending.next_if(|(at, _)| *at <= index) {
                entries.push(Entry::Mark(*mark));
            }
            entries.push(Entry::Access(*access));
        }
        entries.extend(pending.map(|(_, mark)| Entry::Mark(*mark)));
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

    /// The word at byte `offset` of the memory of `region`, as written so
    /// far.
    pub fn word(&self, region: Region, offset: usize) -> Option<u32> {
        let memory = self
            .memories
            .iter()
            .find(|memory| memory.region == region)?;
        memory.words.get(offset / 4).map(|word| word.value.get())
    }

    /// The placed region that holds `address`; none where no memory of the
    /// journal stands.
    pub fn region_at(&self, address: usize) -> Option<Region> {
        self.memories
            .iter()
            .map(|memory| memory.region)
            .find(|region| region.holds(address))
    }

    /// The memory that holds `address`, with the address's byte offset in
    /// it, for a reader that reaches the memories by address (a machine's
    /// bus); none where no memory of the journal stands.
    pub fn block_at(&self, address: usize) -> Option<(JournalBlock, usize)> {
        self.memories
            .iter()
            .enumerate()
            .find_map(|(index, memory)| {
                let offset = address.checked_sub(memory.region.base)?;
                (offset < memory.region.bytes).then_some((JournalBlock { index }, offset))
            })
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

    fn region(&self, index: usize) -> Region {
        self.memories
            .get(index)
            .map_or(UNHELD, |memory| memory.region)
    }

    fn read(&self, index: usize, offset: usize, width: Width) -> u32 {
        let memory = self.memories.get(index);
        let (earlier, since_write, written_at) = memory
            .and_then(|memory| memory.words.get(offset / 4))
            .map_or((0, None, None), |word| {
                let earlier = word.reads.get();
                word.reads.set(earlier.saturating_add(1));
                let since_write = word.since_write.get();
                word.since_write
                    .set(since_write.map(|reads| reads.saturating_add(1)));
                (earlier, since_write, word.written_at.get())
            });
        let mut accesses = self.accesses.take();
        let read = Read {
            region: self.region(index),
            offset,
            width,
            earlier,
            since_write,
            now: self.time.now(),
            written_at,
            memories: &self.memories,
            index,
            history: &accesses,
        };
        let value = match width {
            Width::Word => self.answers.answer(&read),
            Width::Byte => self.answers.answer(&read) & 0xff,
        };
        let region = read.region;
        accesses.push(Access {
            region,
            offset,
            width,
            direction: Direction::Read,
            value,
        });
        self.accesses.set(accesses);
        value
    }

    fn write(&self, index: usize, offset: usize, width: Width, value: u32) {
        let value = match width {
            Width::Word => value,
            Width::Byte => value & 0xff,
        };
        let word = self
            .memories
            .get(index)
            .and_then(|memory| memory.words.get(offset / 4));
        if let Some(word) = word {
            let stored = match width {
                Width::Word => value,
                Width::Byte => {
                    let shift = (offset % 4).wrapping_mul(8);
                    (word.value.get() & !(0xff << shift)) | (value << shift)
                }
            };
            word.value.set(stored);
            word.since_write.set(Some(0));
            word.written_at.set(Some(self.time.now()));
        }
        let region = self.region(index);
        let mut accesses = self.accesses.take();
        accesses.push(Access {
            region,
            offset,
            width,
            direction: Direction::Write,
            value,
        });
        self.accesses.set(accesses);
        self.answers.written(&Write {
            region,
            offset,
            width,
            value,
            word: word.map_or(0, |word| word.value.get()),
            now: self.time.now(),
        });
    }
}

impl<A: Answers, M: Copy> Hook for JournalLog<A, M> {
    type Memory = JournalBlock;

    fn bytes(&self, memory: JournalBlock) -> usize {
        self.memories
            .get(memory.index)
            .map_or(0, |memory| memory.words.len().saturating_mul(4))
    }

    fn load(&self, memory: JournalBlock, offset: usize) -> u32 {
        self.read(memory.index, offset, Width::Word)
    }

    fn store(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.write(memory.index, offset, Width::Word, value);
    }

    fn load_byte(&self, memory: JournalBlock, offset: usize) -> u32 {
        self.read(memory.index, offset, Width::Byte)
    }

    fn store_byte(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.write(memory.index, offset, Width::Byte, value);
    }
}

/// The value at `offset` of `memory`, of `width`.
fn value_at(memory: Option<&Memory>, offset: usize, width: Width) -> u32 {
    let word = memory
        .and_then(|memory| memory.words.get(offset / 4))
        .map_or(0, |word| word.value.get());
    match width {
        Width::Word => word,
        Width::Byte => (word >> (offset % 4).wrapping_mul(8)) & 0xff,
    }
}

/// Where two records part: the index of the first entry that differs, the
/// entry of each there (none where one record ended), and the step of the
/// run that index lies in, as a label names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Difference<M> {
    /// The index of the first entry that differs.
    pub index: usize,
    /// The first record's entry there.
    pub first: Option<Entry<M>>,
    /// The second record's entry there.
    pub second: Option<Entry<M>>,
    /// The label in force there: the second run's, else the first's.
    pub label: Option<&'static str>,
}

/// The first entry at which `first` and `second` differ; none when they
/// are the same entries in the same order.
pub fn first_difference<M: Copy + Eq>(
    first: &[Entry<M>],
    second: &[Entry<M>],
) -> Option<Difference<M>> {
    let index = first
        .iter()
        .zip(second)
        .position(|(a, b)| a != b)
        .unwrap_or(first.len().min(second.len()));
    let difference = Difference {
        index,
        first: first.get(index).copied(),
        second: second.get(index).copied(),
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
/// accesses and marks in the same order. Each run adds its memories to the
/// journal it is given.
pub fn compare_runs<A: Answers, M: Copy + Eq + Debug>(
    make: impl Fn() -> A,
    first: impl FnOnce(&mut JournalLog<A, M>),
    second: impl FnOnce(&mut JournalLog<A, M>),
) -> Option<Difference<M>> {
    let mut one = JournalLog::marked(make());
    first(&mut one);
    let mut other = JournalLog::marked(make());
    second(&mut other);
    first_difference(&one.entries(), &other.entries()).map(|difference| Difference {
        label: other
            .label_at(difference.index)
            .or_else(|| one.label_at(difference.index)),
        ..difference
    })
}

/// Run `first` and `second` as [`compare_runs`] does and compare `view` of
/// each record: the first entry of the views at which they part, with the
/// step it lies in. `view` gives each entry it keeps with the index of the
/// record's entry it stands for, in order; the label is that entry's.
pub fn compare_runs_by<A: Answers, M: Copy + Eq + Debug, V: Copy + Eq>(
    make: impl Fn() -> A,
    view: impl Fn(&[Entry<M>]) -> Vec<(usize, Entry<V>)>,
    first: impl FnOnce(&mut JournalLog<A, M>),
    second: impl FnOnce(&mut JournalLog<A, M>),
) -> Option<Difference<V>> {
    let mut one = JournalLog::marked(make());
    first(&mut one);
    let mut other = JournalLog::marked(make());
    second(&mut other);
    let (one_view, other_view) = (view(&one.entries()), view(&other.entries()));
    let entries = |view: &[(usize, Entry<V>)]| -> Vec<Entry<V>> {
        view.iter().map(|(_, entry)| *entry).collect()
    };
    let difference = first_difference(&entries(&one_view), &entries(&other_view))?;
    let source = |view: &[(usize, Entry<V>)]| view.get(difference.index).map(|(at, _)| *at);
    let label = source(&other_view)
        .and_then(|at| other.label_at(at))
        .or_else(|| source(&one_view).and_then(|at| one.label_at(at)));
    Some(Difference {
        label,
        ..difference
    })
}

#[cfg(test)]
mod tests;
