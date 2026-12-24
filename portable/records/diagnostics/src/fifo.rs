//! A synchronous byte writer for a small hardware FIFO: it writes while the
//! FIFO has room, drops the rest and counts what it dropped. A writer with a
//! [`Patience`] waits for room first, up to a number of the CPU's cycles per
//! record, for the time before an executor exists and there is nothing to
//! yield to; a writer without it never waits. The chip supplies the [`Fifo`]
//! and its cycle counter, and turns a duration into the patience's cycles;
//! the logic is host-testable.
//!
//! A loss is never silent: the next note is preceded by a
//! [`Note::diag_lost`] carrying the dropped bytes, and the count is cleared
//! only after that note went out whole.

use core::convert::Infallible;
use core::sync::atomic::{AtomicU32, Ordering};

use oer_portable_values_counter::{Reading, Ticks};

use crate::{Note, emit_note};

/// The transmit side of a hardware FIFO.
pub trait Fifo {
    /// The counter a wait for room is counted on: the CPU's cycles.
    type Counter;
    /// Whether [`Fifo::push`] would be accepted now.
    fn has_room(&self) -> bool;
    /// Appends one byte; called only after `has_room` said yes.
    fn push(&mut self, byte: u8);
    /// Hands the bytes pushed so far to the receiver; never waits.
    fn flush(&mut self);
    /// Where the CPU's free-running cycle counter stands: the writer's
    /// [`Patience`] is a span of it.
    fn cycles(&self) -> Reading<Self::Counter>;
}

/// Bytes dropped by the writers of one chip, shared by every writer that
/// owns the FIFO in turn.
pub struct Lost(AtomicU32);

impl Lost {
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// Bytes dropped and not yet reported.
    pub fn pending(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    /// Takes the count for a reporter that has a way out of its own.
    pub fn take(&self) -> u32 {
        self.0.swap(0, Ordering::Relaxed)
    }

    fn add(&self, bytes: usize) {
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        let _ = self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(bytes))
            });
    }

    fn settle(&self, reported: u32) {
        let _ = self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_sub(reported))
            });
    }
}

impl Default for Lost {
    fn default() -> Self {
        Self::new()
    }
}

/// How long a writer may wait for room in a full FIFO: cycles of the CPU's
/// counter ([`Fifo::cycles`]) per record, counted from the record's start
/// and shared by all its bytes. A cycle count is a time only at a CPU rate:
/// the chip makes the count of a duration at its fastest rate, so at a
/// slower one the same count lasts longer.
pub struct Patience<C>(Ticks<C>);

impl<C> Patience<C> {
    /// Never waits: a byte without room is dropped at once.
    pub const NONE: Self = Self(Ticks::ZERO);

    /// A wait of `cycles` of the CPU per record.
    pub const fn cycles(cycles: Ticks<C>) -> Self {
        Self(cycles)
    }

    /// The cycles of the wait.
    pub const fn get(self) -> Ticks<C> {
        self.0
    }
}

impl<C> Clone for Patience<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for Patience<C> {}

/// What became of one record of an early writer. Only [`Written::Whole`]
/// acknowledges the record: the FIFO took every byte and its sending was
/// started (the host's receipt is not observed). Every other outcome keeps
/// whatever the record reports, such as a retained diagnostic, for a later
/// attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "only a whole record acknowledges what it reports"]
pub enum Written {
    /// Every byte is in the FIFO and on its way.
    Whole,
    /// The FIFO took a prefix; the rest was dropped and counted.
    Partial {
        /// The bytes of this record dropped.
        dropped: u32,
    },
    /// No console exists yet: the record was dropped and counted.
    NoConsole,
    /// Another record held the FIFO: this one was dropped and counted.
    Busy,
    /// The console's driver (or the fatal path) owns the FIFO for good:
    /// nothing was written or counted, and the record belongs to the driver.
    Retired,
}

impl Written {
    /// Whether the record went out whole.
    pub const fn is_whole(self) -> bool {
        matches!(self, Self::Whole)
    }

    /// The outcome of a record written over an owned FIFO that dropped
    /// `dropped` of its bytes.
    pub fn of_dropped(dropped: usize) -> Self {
        match dropped {
            0 => Self::Whole,
            dropped => Self::Partial {
                dropped: u32::try_from(dropped).unwrap_or(u32::MAX),
            },
        }
    }
}

/// Where the record being written stands with its patience.
enum Wait<C> {
    /// The writer has no patience, or the record's patience is spent: a
    /// byte without room is dropped at once.
    Over,
    /// The record may wait until its patience is spent, counted from where
    /// the cycle counter stood at its start.
    Since(Reading<C>),
}

/// The one writer of a FIFO at a time.
pub struct FifoWriter<'a, F: Fifo> {
    fifo: F,
    lost: &'a Lost,
    patience: Patience<F::Counter>,
    wait: Wait<F::Counter>,
}

impl<'a, F: Fifo> FifoWriter<'a, F> {
    pub const fn new(fifo: F, lost: &'a Lost, patience: Patience<F::Counter>) -> Self {
        Self {
            fifo,
            lost,
            patience,
            wait: Wait::Over,
        }
    }

    /// Starts a record: its patience counts from here.
    fn start_record(&mut self) {
        self.wait = if self.patience.0.is_zero() {
            Wait::Over
        } else {
            Wait::Since(self.fifo.cycles())
        };
    }

    /// Waits for room until the record's patience is spent; `false` when
    /// none came. The cycles are sampled before room is asked, so the last
    /// answer comes after the patience was spent: a FIFO that frees room
    /// just in time is not missed.
    fn wait_for_room(&mut self) -> bool {
        let Wait::Since(started) = self.wait else {
            return false;
        };
        // What is in the FIFO must be on its way to the host before room can
        // appear.
        self.fifo.flush();
        loop {
            // Exact while the record waits less than the counter's wrap.
            let spent = self.fifo.cycles().since(started) >= self.patience.0;
            if self.fifo.has_room() {
                return true;
            }
            if spent {
                // The rest of the record is dropped without waiting.
                self.wait = Wait::Over;
                return false;
            }
        }
    }

    /// Writes `bytes` as far as the FIFO has room and returns how many it
    /// dropped. Does not flush and does not count.
    fn push_all(&mut self, bytes: &[u8]) -> usize {
        // count cannot overflow: the iterator visits at most bytes.len() items.
        bytes
            .iter()
            .filter(|&&byte| {
                if self.fifo.has_room() || self.wait_for_room() {
                    self.fifo.push(byte);
                    false
                } else {
                    true
                }
            })
            .count()
    }

    /// Writes `bytes` and flushes, counting what did not fit: for text that
    /// is not a note. Returns the bytes dropped.
    pub fn text(&mut self, bytes: &[u8]) -> usize {
        self.start_record();
        let dropped = self.push_all(bytes);
        self.lost.add(dropped);
        self.fifo.flush();
        dropped
    }

    /// Writes `note` as one `OER-DIAG:01` line, after the report of earlier
    /// losses if there are any, and flushes. A line the FIFO has no room for
    /// is dropped whole or in its tail, never waited for. Returns the bytes
    /// of `note` dropped; the loss report's own are counted, not returned.
    pub fn note(&mut self, note: &Note<'_>) -> usize {
        let pending = self.lost.pending();
        if pending != 0 && self.emit(&Note::diag_lost(pending)) == 0 {
            self.lost.settle(pending);
        }
        let dropped = self.emit(note);
        self.lost.add(dropped);
        self.fifo.flush();
        dropped
    }

    /// Emits `note` and returns the bytes dropped.
    fn emit(&mut self, note: &Note<'_>) -> usize {
        self.start_record();
        let mut dropped = 0_usize;
        let Ok(()) = emit_note(note, |bytes: &[u8]| {
            // One emission has at most MAX_NOTE_LINE bytes, so this sum fits.
            dropped = dropped.wrapping_add(self.push_all(bytes));
            Ok::<(), Infallible>(())
        });
        dropped
    }
}

#[cfg(test)]
mod tests;
