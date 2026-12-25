//! The early writer: the console's block before its driver has it, in the bootstrap and in a
//! program's start.
//!
//! It is one value with one owner. A record borrows it whole, so no other can be under way, and
//! the driver takes it whole ([`Early::retire`]), so no record comes after: neither can be
//! refused, and nothing asks who has the block.
//!
//! A record is written while the FIFO has room, waits for more within [`Waits::PATIENCE`],
//! since before an executor exists there is nothing to yield to, and drops and counts the rest
//! ([`FifoWriter`]).

use core::marker::PhantomData;

use oer_ip_espressif_usb_serial_jtag_block::{Fifo, Handler, Placement};
use oer_portable_records_diagnostics::{
    FifoWriter, Line, Note, PanicTextError, Patience, PreviousPanic, Tally, Written,
};
use oer_portable_values_counter::Reading;
use oer_soc_espressif_family_contracts_platform::EarlyText;

use crate::device::{ClocksAndReset, Device, Found};

#[cfg(test)]
mod tests;

/// Keeps the block on the hart that made it: not `Send`.
type ThisHart = PhantomData<*const ()>;

/// The counter that a record's wait for room is counted on, and how long it may be.
pub trait Waits {
    type Counter;
    /// What a record may wait in all, in cycles of [`cycles`](Self::cycles): the chip's
    /// duration at its fastest CPU rate.
    const PATIENCE: Patience<Self::Counter>;
    /// Where the CPU's free-running cycle counter stands.
    fn cycles() -> Reading<Self::Counter>;
}

/// The console's block as the chip's root gives it.
#[must_use = "dropping the block permanently loses its register authority"]
pub struct Parts<P: Placement, C> {
    pub fifo: Fifo<P>,
    pub handler: Handler<P>,
    pub device: Device<P, C>,
}

/// The one early writer.
#[must_use = "the console's device is made of the early writer"]
pub struct Early<P: Placement, C, W> {
    parts: Parts<P, C>,
    tally: Tally,
    waits: PhantomData<(fn() -> W, ThisHart)>,
}

/// The block once the early writer gave it up, for the driver's two halves.
pub struct Block<P: Placement, C> {
    fifo: Fifo<P>,
    device: Device<P, C>,
    hart: ThisHart,
}

impl<P: Placement, C: ClocksAndReset> Block<P, C> {
    /// How the block stands. Writes nothing.
    pub fn compare(&self) -> Found {
        self.device.compare()
    }

    /// What the driver's two halves work on: the task's words, which have a use while the
    /// device is on, and the device.
    pub fn halves(&mut self) -> (&mut Fifo<P>, &mut Device<P, C>) {
        (&mut self.fifo, &mut self.device)
    }
}

/// The task's words as the diagnostic writer pushes into them.
struct Pushes<'a, P: Placement, W>(&'a mut Fifo<P>, PhantomData<fn() -> W>);

impl<P: Placement, W: Waits> oer_portable_records_diagnostics::Fifo for Pushes<'_, P, W> {
    type Counter = W::Counter;

    fn has_room(&self) -> bool {
        self.0.has_room()
    }

    fn push(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn flush(&mut self) {
        self.0.send();
    }

    fn cycles(&self) -> Reading<W::Counter> {
        W::cycles()
    }
}

impl<P: Placement, C: ClocksAndReset, W: Waits> Early<P, C, W> {
    /// The writer over a block that stands as wanted, or that nobody can set up.
    pub const fn new(parts: Parts<P, C>) -> Self {
        Self {
            parts,
            tally: Tally::new(),
            waits: PhantomData,
        }
    }

    fn writer(&mut self) -> FifoWriter<'_, Pushes<'_, P, W>> {
        FifoWriter::new(
            Pushes(&mut self.parts.fifo, PhantomData),
            &mut self.tally,
            W::PATIENCE,
        )
    }

    /// Write `bytes` as they are.
    pub fn text(&mut self, bytes: &[u8]) -> Written {
        Written::of_dropped(self.writer().text(bytes))
    }

    /// Write `note` as one `OER-DIAG:01` line, a loss before it told first.
    pub fn note(&mut self, note: &Note<'_>) -> Written {
        Written::of_dropped(self.writer().note(note))
    }

    /// Write an application's line, as [`Self::note`].
    pub fn line(&mut self, line: Line) -> Written {
        self.note(&line.note())
    }

    /// Write the last boot's panic as one line.
    ///
    /// # Errors
    /// `panic` has a text longer than a record's: nothing is written.
    pub fn previous_panic(&mut self, panic: &PreviousPanic<'_>) -> Result<Written, PanicTextError> {
        self.writer().previous_panic(panic).map(Written::of_dropped)
    }

    /// The driver's block and its handler's words, with what the writer lost and the number of
    /// the next note.
    pub fn retire(self) -> (Block<P, C>, Handler<P>, Tally) {
        let Self {
            parts:
                Parts {
                    fifo,
                    handler,
                    device,
                },
            tally,
            waits: _,
        } = self;
        (
            Block {
                fifo,
                device,
                hart: PhantomData,
            },
            handler,
            tally,
        )
    }
}

impl<P: Placement, C: ClocksAndReset, W: Waits> EarlyText for Early<P, C, W> {
    fn text(&mut self, bytes: &[u8]) -> Written {
        self.text(bytes)
    }

    fn note(&mut self, note: &Note<'_>) -> Written {
        self.note(note)
    }

    fn previous_panic(&mut self, panic: &PreviousPanic<'_>) -> Result<Written, PanicTextError> {
        self.previous_panic(panic)
    }
}
