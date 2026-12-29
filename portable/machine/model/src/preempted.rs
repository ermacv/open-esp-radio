//! A run into which something comes between any two of its accesses.
//!
//! The journal is one context. What a handler does to a sequence that it interrupts, no record of the sequence alone
//! shows: that a word is forgotten before the calculation that raises it, that a latch is emptied before its line opens.
//! [`Preempted`] stands in front of a journal: it passes each access on, and behind each it lets the test's
//! [`Preempts`] come. The test runs its sequence once for each such moment ([`every_moment`]).

use core::cell::Cell;

use oer_portable_machine_mmio::{Fence, Instance, hook::Hook};

use crate::{Answers, JournalBlock, JournalLog};

/// Who comes between two steps of a run: the hardware, whose cause rises or whose time passes, and the handler that it
/// enters.
pub trait Preempts {
    /// The run stands behind its step of the number `moment`, the first of them zero. The handler's own accesses go
    /// to the journal and not through the [`Preempted`] before it: nothing comes into the handler.
    fn comes(&self, moment: usize);
}

/// A journal with somebody in front of it: a placement's hook as the journal is.
pub struct Preempted<'l, A: Answers, M, B> {
    log: &'l JournalLog<A, M>,
    by: &'l B,
    /// How many steps the run has made.
    made: Cell<usize>,
}

impl<'l, A: Answers, M: Copy, B: Preempts> Preempted<'l, A, M, B> {
    /// `log`, with `by` behind each access.
    pub const fn new(log: &'l JournalLog<A, M>, by: &'l B) -> Self {
        Self {
            log,
            by,
            made: Cell::new(0),
        }
    }

    /// A step that is no access of the journal's blocks and behind which somebody may come as well: a line that opens
    /// lies in the interrupt controller.
    pub fn step(&self) {
        let moment = self.made.get();
        self.made.set(moment.saturating_add(1));
        self.by.comes(moment);
    }

    /// How many steps the run has made: what [`every_moment`] asks of it.
    pub const fn made(&self) -> usize {
        self.made.get()
    }
}

impl<A: Answers, M: Copy, B: Preempts> Hook for Preempted<'_, A, M, B> {
    type Memory = JournalBlock;

    fn memory<I: Instance>(&self) -> JournalBlock {
        self.log.memory::<I>()
    }

    fn load(&self, memory: JournalBlock, offset: usize) -> u32 {
        let word = self.log.load(memory, offset);
        self.step();
        word
    }

    fn store(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.log.store(memory, offset, value);
        self.step();
    }

    fn load_byte(&self, memory: JournalBlock, offset: usize) -> u32 {
        let byte = self.log.load_byte(memory, offset);
        self.step();
        byte
    }

    fn store_byte(&self, memory: JournalBlock, offset: usize, value: u32) {
        self.log.store_byte(memory, offset, value);
        self.step();
    }

    fn fence(&self, fence: Fence) {
        self.log.fence(fence);
        self.step();
    }
}

/// The most moments that [`every_moment`] runs: a run that grows with the moment would else never end.
const MOST: usize = 1 << 14;

/// Why a run has no moments to be made for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoMoments {
    /// It made no step: nothing came between anything.
    NoStep,
    /// It makes more steps than a sequence has.
    NoEnd,
}

/// `run` for each of its moments, from the first on, until one lies behind its last step. It is given the moment and
/// answers how many steps it made ([`Preempted::made`]). How many moments there were.
///
/// # Errors
///
/// [`NoMoments`]: a test that comes there has shown nothing.
pub fn every_moment(mut run: impl FnMut(usize) -> usize) -> Result<usize, NoMoments> {
    match (0..MOST).find(|moment| *moment >= run(*moment)) {
        None => Err(NoMoments::NoEnd),
        Some(0) => Err(NoMoments::NoStep),
        Some(moments) => Ok(moments),
    }
}

#[cfg(test)]
mod tests;
