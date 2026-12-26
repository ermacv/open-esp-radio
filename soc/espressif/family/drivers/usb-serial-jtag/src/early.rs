//! The early writer: the console's block before its driver has it, in the bootstrap and in a
//! program's start.
//!
//! It is one value with one owner. A record borrows it whole, so no other can be under way, and
//! the driver takes it whole ([`Early::retire`]), so no record comes after: neither can be
//! refused, and nothing asks who has the block.
//!
//! A record is written while the FIFO has room, waits for more within [`Waits::PATIENCE`],
//! since before an executor exists there is nothing to yield to, and drops the rest.
//!
//! In a program it speaks in [frames](oer_protocols_host_link_wire) by the lane 0
//! ([`Framed`]), in the bootstrap in text ([`Plain`]). A frame that found no room is lost
//! whole: what of it went out is ended by the zero that begins the next, whose number shows the
//! gap, and the next line tells how many lines were lost. A record is acknowledged by
//! [`Written::Whole`] alone.

use core::marker::PhantomData;

use oer_ip_espressif_usb_serial_jtag_block::{Fifo, Handler, Placement};
use oer_portable_values_counter::Reading;
use oer_protocols_host_link_line::{EARLY_VALUES, EarlyLine};
use oer_protocols_host_link_wire::{
    Before, Head, Lane, Log, Lost, Sent, Stage, Stamp, framed, write_sent,
};
use oer_soc_espressif_family_contracts_platform::{EarlyText, Written};

use crate::device::{ClocksAndReset, Device, Found};
pub use crate::fifo::Patience;
use crate::fifo::{Full, Record};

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

/// How the bootstrap speaks: in text.
pub struct Plain;

/// How a program speaks: in the frames of its start.
pub struct Framed {
    /// The lines that did not go out and that nobody told of yet.
    lost: u32,
    /// The number of the next frame.
    next: u16,
    /// The low octet of the start's number.
    start: u8,
}

/// The one early writer.
#[must_use = "the console's device is made of the early writer"]
pub struct Early<P: Placement, C, W, S> {
    parts: Parts<P, C>,
    speaks: S,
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

/// The task's words as a record is pushed into them.
struct Pushes<'a, P: Placement, W>(&'a mut Fifo<P>, PhantomData<fn() -> W>);

impl<P: Placement, W: Waits> crate::fifo::Fifo for Pushes<'_, P, W> {
    type Counter = W::Counter;

    fn push(&mut self, byte: u8) -> Result<(), Full> {
        if !self.0.has_room() {
            return Err(Full);
        }
        self.0.push(byte);
        Ok(())
    }

    fn flush(&mut self) {
        self.0.send();
    }

    fn cycles(&self) -> Reading<W::Counter> {
        W::cycles()
    }
}

impl<P: Placement, C: ClocksAndReset, W: Waits, S> Early<P, C, W, S> {
    fn record(&mut self) -> Record<Pushes<'_, P, W>> {
        Record::begin(Pushes(&mut self.parts.fifo, PhantomData), W::PATIENCE)
    }
}

impl<P: Placement, C: ClocksAndReset, W: Waits> Early<P, C, W, Plain> {
    /// The bootstrap's writer over a block that stands as wanted, or that nobody can set up.
    pub const fn plain(parts: Parts<P, C>) -> Self {
        Self {
            parts,
            speaks: Plain,
            waits: PhantomData,
        }
    }

    /// Write `bytes` as they are.
    pub fn text(&mut self, bytes: &[u8]) -> Written {
        if self.record().push(bytes) {
            Written::Whole
        } else {
            Written::Cut
        }
    }
}

impl<P: Placement, C: ClocksAndReset, W: Waits> EarlyText for Early<P, C, W, Plain> {
    fn text(&mut self, bytes: &[u8]) -> Written {
        self.text(bytes)
    }
}

/// The octets of the longest frame that is made here: before a line's values stand its lane, its
/// time and its text's number.
const PLACE: usize = framed(8 + EARLY_VALUES);

impl<P: Placement, C: ClocksAndReset, W: Waits> Early<P, C, W, Framed> {
    /// A program's writer, of the start whose number has the low octet `start`, over the block
    /// as its bootstrap left it.
    pub const fn framed(parts: Parts<P, C>, start: u8) -> Self {
        Self {
            parts,
            speaks: Framed {
                lost: 0,
                next: 0,
                start,
            },
            waits: PhantomData,
        }
    }

    /// Say the program's first line, behind `stage`, which names who speaks from here on: both
    /// within one line's wait.
    pub fn first(&mut self, stage: Stage, at: Stamp, line: &EarlyLine) -> Written {
        match self.push([Sent::Stage(stage), said(at, line)]) {
            2 => Written::Whole,
            _ => self.lose(),
        }
    }

    /// Say `line`, which was said `at`. Where lines were lost, the host is told of them before
    /// it, within the same wait.
    pub fn line(&mut self, at: Stamp, line: &EarlyLine) -> Written {
        let lines = self.speaks.lost;
        if lines == 0 {
            return match self.push([said(at, line)]) {
                1 => Written::Whole,
                _ => self.lose(),
            };
        }
        let lost = Lost {
            lane: Lane(0),
            lines,
        };
        let whole = self.push([Sent::Lost(lost), said(at, line)]);
        if whole > 0 {
            self.speaks.lost = 0;
        }
        match whole {
            2 => Written::Whole,
            _ => self.lose(),
        }
    }

    /// The line did not go out whole.
    const fn lose(&mut self) -> Written {
        self.speaks.lost = self.speaks.lost.saturating_add(1);
        Written::Cut
    }

    /// Push `frames` as one record, and answer how many of them went out whole: none does behind
    /// one that did not. Each has used its number up.
    fn push<const N: usize>(&mut self, frames: [Sent<'_>; N]) -> usize {
        let Framed { next, start, .. } = &mut self.speaks;
        let (first, start) = (*next, *start);
        *next = frames
            .iter()
            .fold(first, |number, _| number.wrapping_add(1));
        let mut record = self.record();
        (0..)
            .zip(&frames)
            .take_while(|(behind, sent)| {
                let number = first.wrapping_add(*behind);
                let mut place = [0; PLACE];
                // The place holds the longest line.
                write_sent(&mut place, Head { start, number }, sent)
                    .is_ok_and(|frame| record.push(frame))
            })
            .count()
    }

    /// The driver's block and its handler's words, with what the link goes on from.
    pub fn retire(self) -> (Block<P, C>, Handler<P>, Before) {
        let Self {
            parts:
                Parts {
                    fifo,
                    handler,
                    device,
                },
            speaks: Framed { lost, next, .. },
            waits: _,
        } = self;
        (
            Block {
                fifo,
                device,
                hart: PhantomData,
            },
            handler,
            Before { next, lost },
        )
    }
}

/// The frame of `line`, by the early writer's lane.
fn said(at: Stamp, line: &EarlyLine) -> Sent<'_> {
    Sent::Log(Log {
        lane: Lane(0),
        at,
        text: line.text(),
        values: line.values(),
    })
}
