//! An ordered journal of register accesses: a placement over host memory
//! that records every read and write in the order they are made, and
//! answers each read by a function of the test.
//!
//! A test makes a [`JournalLog`] with its [`Answers`], adds one memory for
//! each block of the hardware it stands for ([`JournalLog::block`]), and
//! places register blocks over them ([`Block::journal`]). Several blocks or
//! parts may stand over one memory, as several parts of one device block
//! stand over its words. Each access is then an [`Access`]: the memory's
//! name, the byte offset, its width, its direction and its value. A write
//! stores its value in the memory; a read is answered by
//! [`Answers::answer`], which sees the read (its word, how many reads of
//! that word came before, and how many since its last write) and every memory as written so far: so a poll is
//! ready at its first read, never, or as what was written makes it.
//!
//! Two runs over the same answers are compared by [`compare_runs`] (or
//! their records by [`first_difference`]), which names the first access
//! where they part: its memory and its word.
//!
//! The record is safe code: the memories are cells, and the journal is
//! neither `Send` nor `Sync`.

#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use core::{cell::Cell, marker::PhantomData};

use crate::{Block, HostTooSmall, Placement, Registers, sealed};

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

/// One access, in the order it was made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    /// The name of the memory it reached: the hardware block it stands for.
    pub block: &'static str,
    /// Its byte offset from the block's base.
    pub offset: usize,
    /// Word or byte.
    pub width: Width,
    /// Read or write.
    pub direction: Direction,
    /// The value read or written; a byte's is zero-extended.
    pub value: u32,
}

/// The memory of one block: each word's value and how many times it was
/// read.
struct Memory {
    name: &'static str,
    words: Box<[Word]>,
}

#[derive(Default)]
struct Word {
    value: Cell<u32>,
    reads: Cell<u32>,
    since_write: Cell<Option<u32>>,
}

/// One memory of a [`JournalLog`], as [`JournalLog::block`] made it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalBlock {
    index: usize,
}

/// A read the journal asks its [`Answers`] for.
pub struct Read<'m> {
    /// The name of the memory read.
    pub block: &'static str,
    /// Its byte offset.
    pub offset: usize,
    /// Word or byte.
    pub width: Width,
    /// How many reads of the same word came before this one.
    pub earlier: u32,
    /// How many reads of the same word came between its last write and this
    /// one; none while the word was not written.
    pub since_write: Option<u32>,
    memories: &'m [Memory],
    index: usize,
    history: &'m [Access],
}

impl Read<'_> {
    /// The accesses before this read, in order.
    pub fn history(&self) -> &[Access] {
        self.history
    }

    /// How many reads of this word came between the last write of the word
    /// at byte `offset` of the same memory and this read; none while that
    /// word was not written. A device whose command is one word and whose
    /// status is another answers by it.
    pub fn since_write_of(&self, offset: usize) -> Option<u32> {
        let mut reads: u32 = 0;
        for access in self.history.iter().rev() {
            if access.block != self.block {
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

    /// The value this read finds in memory: what was last written there,
    /// or the memory's fill. A byte's is its byte, zero-extended.
    pub fn written(&self) -> u32 {
        value_at(self.memories.get(self.index), self.offset, self.width)
    }

    /// The word at byte `offset` of the memory named `block`, as written so
    /// far; none for a memory or word the journal does not hold.
    pub fn word(&self, block: &str, offset: usize) -> Option<u32> {
        let memory = self.memories.iter().find(|memory| memory.name == block)?;
        memory.words.get(offset / 4).map(|word| word.value.get())
    }
}

/// How a journal answers its reads: a function of the read and of the
/// memories, so the same answers give two runs the same values.
pub trait Answers {
    /// The value `read` is answered.
    fn answer(&self, read: &Read<'_>) -> u32;
}

impl<F: Fn(&Read<'_>) -> u32> Answers for F {
    fn answer(&self, read: &Read<'_>) -> u32 {
        self(read)
    }
}

/// The answers of a memory: every read finds what was written.
#[derive(Clone, Copy, Debug, Default)]
pub struct AsWritten;

impl Answers for AsWritten {
    fn answer(&self, read: &Read<'_>) -> u32 {
        read.written()
    }
}

/// The journal: the memories, the answers and the record of accesses.
pub struct JournalLog<A: Answers> {
    memories: Vec<Memory>,
    answers: A,
    record: Cell<Vec<Access>>,
}

impl<A: Answers> JournalLog<A> {
    /// A journal with no memory yet, answering its reads by `answers`.
    pub fn new(answers: A) -> Self {
        Self {
            memories: Vec::new(),
            answers,
            record: Cell::new(Vec::new()),
        }
    }

    /// Add a memory of `bytes` bytes named `name`, every word `fill`.
    pub fn block(&mut self, name: &'static str, bytes: usize, fill: u32) -> JournalBlock {
        let words = (0..bytes.saturating_add(3) / 4)
            .map(|_| Word {
                value: Cell::new(fill),
                reads: Cell::new(0),
                since_write: Cell::new(None),
            })
            .collect();
        self.memories.push(Memory { name, words });
        JournalBlock {
            index: self.memories.len().wrapping_sub(1),
        }
    }

    /// The accesses made so far, in order.
    pub fn accesses(&self) -> Vec<Access> {
        let record = self.record.take();
        let copy = record.clone();
        self.record.set(record);
        copy
    }

    /// The word at byte `offset` of the memory named `block`, as written so
    /// far.
    pub fn word(&self, block: &str, offset: usize) -> Option<u32> {
        let memory = self.memories.iter().find(|memory| memory.name == block)?;
        memory.words.get(offset / 4).map(|word| word.value.get())
    }

    fn push(&self, access: Access) {
        let mut record = self.record.take();
        record.push(access);
        self.record.set(record);
    }

    fn name(&self, index: usize) -> &'static str {
        self.memories.get(index).map_or("", |memory| memory.name)
    }

    fn load(&self, index: usize, offset: usize, width: Width) -> u32 {
        let memory = self.memories.get(index);
        let (earlier, since_write) = memory
            .and_then(|memory| memory.words.get(offset / 4))
            .map_or((0, None), |word| {
                let earlier = word.reads.get();
                word.reads.set(earlier.saturating_add(1));
                let since_write = word.since_write.get();
                word.since_write
                    .set(since_write.map(|reads| reads.saturating_add(1)));
                (earlier, since_write)
            });
        let mut record = self.record.take();
        let read = Read {
            block: self.name(index),
            offset,
            width,
            earlier,
            since_write,
            memories: &self.memories,
            index,
            history: &record,
        };
        let value = match width {
            Width::Word => self.answers.answer(&read),
            Width::Byte => self.answers.answer(&read) & 0xff,
        };
        let block = read.block;
        record.push(Access {
            block,
            offset,
            width,
            direction: Direction::Read,
            value,
        });
        self.record.set(record);
        value
    }

    fn store(&self, index: usize, offset: usize, width: Width, value: u32) {
        let value = match width {
            Width::Word => value,
            Width::Byte => value & 0xff,
        };
        if let Some(word) = self
            .memories
            .get(index)
            .and_then(|memory| memory.words.get(offset / 4))
        {
            let stored = match width {
                Width::Word => value,
                Width::Byte => {
                    let shift = (offset % 4).wrapping_mul(8);
                    (word.value.get() & !(0xff << shift)) | (value << shift)
                }
            };
            word.value.set(stored);
            word.since_write.set(Some(0));
        }
        self.push(Access {
            block: self.name(index),
            offset,
            width,
            direction: Direction::Write,
            value,
        });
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

/// A register block's placement over one memory of a journal.
pub struct Journal<'a, A: Answers> {
    log: &'a JournalLog<A>,
    index: usize,
    _local: PhantomData<*const ()>,
}

impl<'a, A: Answers> sealed::Sealed for Journal<'a, A> {
    type Reading = JournalReading<'a, A>;

    fn load(&self, offset: usize) -> u32 {
        self.log.load(self.index, offset, Width::Word)
    }

    fn store(&self, offset: usize, value: u32) {
        self.log.store(self.index, offset, Width::Word, value);
    }

    fn load_byte(&self, offset: usize) -> u32 {
        self.log.load(self.index, offset, Width::Byte)
    }

    fn store_byte(&self, offset: usize, value: u32) {
        self.log.store(self.index, offset, Width::Byte, value);
    }

    fn duplicate(&self) -> Self {
        Self {
            log: self.log,
            index: self.index,
            _local: PhantomData,
        }
    }

    fn reading(self) -> JournalReading<'a, A> {
        JournalReading {
            log: self.log,
            index: self.index,
            _local: PhantomData,
        }
    }
}

impl<A: Answers> Placement for Journal<'_, A> {}

/// The read-only handle on a journal's memory a [`crate::Reader`] keeps.
pub struct JournalReading<'a, A: Answers> {
    log: &'a JournalLog<A>,
    index: usize,
    _local: PhantomData<*const ()>,
}

impl<A: Answers> Clone for JournalReading<'_, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A: Answers> Copy for JournalReading<'_, A> {}

impl<A: Answers> sealed::Reading for JournalReading<'_, A> {
    fn load(&self, offset: usize) -> u32 {
        self.log.load(self.index, offset, Width::Word)
    }

    fn load_byte(&self, offset: usize) -> u32 {
        self.log.load(self.index, offset, Width::Byte)
    }
}

impl<'a, A: Answers, R: Registers> Block<Journal<'a, A>, R> {
    /// A block over the memory `block` of `log`, which holds every word `R`
    /// lists. Other blocks may stand over the same memory.
    pub fn journal(log: &'a JournalLog<A>, block: JournalBlock) -> Result<Self, HostTooSmall> {
        let required = const {
            if !(crate::ascending(R::WORDS)) {
                panic!("a block lists word-aligned words, strictly ascending");
            };
            if !(crate::bytes_apart(R::BYTES, R::WORDS)) {
                panic!("a block's bytes ascend and lie in no word it lists");
            };
            if !(crate::shared_bytes_apart::<R>()) {
                panic!("a block's observed shared bytes ascend and are none of its words or bytes");
            };
            match crate::block_end::<R>() {
                Some(end) => end,
                None => panic!("a block's words lie inside the address space"),
            }
        };
        let available = log
            .memories
            .get(block.index)
            .map_or(0, |memory| memory.words.len().saturating_mul(4));
        if available < required {
            return Err(HostTooSmall {
                required,
                available,
            });
        }
        Ok(Self {
            place: Journal {
                log,
                index: block.index,
                _local: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        })
    }
}

/// Where two journals part: the index of the first access that differs,
/// and the access of each there (none where one journal ended).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Difference {
    /// The index of the first access that differs.
    pub index: usize,
    /// The first journal's access there.
    pub first: Option<Access>,
    /// The second journal's access there.
    pub second: Option<Access>,
}

/// The first access at which `first` and `second` differ; none when they
/// are the same accesses in the same order.
pub fn first_difference(first: &[Access], second: &[Access]) -> Option<Difference> {
    let index = first
        .iter()
        .zip(second)
        .position(|(a, b)| a != b)
        .unwrap_or(first.len().min(second.len()));
    let difference = Difference {
        index,
        first: first.get(index).copied(),
        second: second.get(index).copied(),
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

/// Run `first` and `second` each over a journal of its own answering by
/// `answers`, and compare their journals: the first access at which they
/// part, none where they made the same accesses in the same order. Each run
/// adds its memories to the journal it is given.
pub fn compare_runs<A: Answers + Clone>(
    answers: A,
    first: impl FnOnce(&mut JournalLog<A>),
    second: impl FnOnce(&mut JournalLog<A>),
) -> Option<Difference> {
    let mut one = JournalLog::new(answers.clone());
    first(&mut one);
    let mut other = JournalLog::new(answers);
    second(&mut other);
    first_difference(&one.accesses(), &other.accesses())
}

#[cfg(test)]
mod tests;
