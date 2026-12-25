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

use oer_portable_values_counter::{Reading, Ticks};

use crate::{Console, Note, PanicTextError, PreviousPanic, record::EncodeError};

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

/// What the one writer of a FIFO keeps from record to record: the bytes it dropped and has not
/// reported yet, and the number of its next note.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Tally {
    lost: u32,
    next: u32,
}

impl Tally {
    /// Nothing lost, and the first note is number zero.
    pub const fn new() -> Self {
        Self { lost: 0, next: 0 }
    }

    /// The bytes dropped and not reported yet.
    pub const fn lost(&self) -> u32 {
        self.lost
    }

    /// The number of the note that is written now: one that does not go out has used it up,
    /// so that the host sees the gap.
    pub const fn number(&mut self) -> u32 {
        let number = self.next;
        self.next = number.wrapping_add(1);
        number
    }

    fn add(&mut self, bytes: usize) {
        self.lost = self
            .lost
            .saturating_add(u32::try_from(bytes).unwrap_or(u32::MAX));
    }

    fn settle(&mut self, reported: u32) {
        self.lost = self.lost.saturating_sub(reported);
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
    tally: &'a mut Tally,
    patience: Patience<F::Counter>,
    wait: Wait<F::Counter>,
}

impl<'a, F: Fifo> FifoWriter<'a, F> {
    pub const fn new(fifo: F, tally: &'a mut Tally, patience: Patience<F::Counter>) -> Self {
        Self {
            fifo,
            tally,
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
        self.tally.add(dropped);
        self.fifo.flush();
        dropped
    }

    /// Writes `note` as one `OER-DIAG:01` line, after the report of earlier
    /// losses if there are any, and flushes. A line the FIFO has no room for
    /// is dropped whole or in its tail, never waited for. Returns the bytes
    /// of `note` dropped; the loss report's own are counted, not returned.
    pub fn note(&mut self, note: &Note<'_>) -> usize {
        let pending = self.tally.lost();
        if pending != 0 && self.emit(&Note::diag_lost(pending)) == 0 {
            self.tally.settle(pending);
        }
        let dropped = self.emit(note);
        self.tally.add(dropped);
        self.fifo.flush();
        dropped
    }

    /// Writes the last boot's panic as [`Self::note`] writes a note. Returns the bytes dropped.
    ///
    /// # Errors
    ///
    /// `panic` has a text longer than a record's: nothing is written, and no number used.
    pub fn previous_panic(&mut self, panic: &PreviousPanic<'_>) -> Result<usize, PanicTextError> {
        crate::record::validate_previous_panic(panic)?;
        let number = self.tally.number();
        self.start_record();
        let mut dropped = 0_usize;
        let written = Console::starting_at(
            |bytes: &[u8]| {
                // One emission has at most MAX_NOTE_LINE bytes, so this sum fits.
                dropped = dropped.wrapping_add(self.push_all(bytes));
                Ok::<(), Infallible>(())
            },
            number,
        )
        .previous_panic(panic);
        self.tally.add(dropped);
        self.fifo.flush();
        match written {
            Ok(()) => Ok(dropped),
            Err(EncodeError::Input(refused)) => Err(refused),
            Err(EncodeError::Sink(never)) => match never {},
        }
    }

    /// Emits `note` and returns the bytes dropped.
    fn emit(&mut self, note: &Note<'_>) -> usize {
        let number = self.tally.number();
        self.start_record();
        let mut dropped = 0_usize;
        let Ok(()) = Console::starting_at(
            |bytes: &[u8]| {
                // One emission has at most MAX_NOTE_LINE bytes, so this sum fits.
                dropped = dropped.wrapping_add(self.push_all(bytes));
                Ok::<(), Infallible>(())
            },
            number,
        )
        .note(note);
        dropped
    }
}

#[cfg(test)]
mod tests;
