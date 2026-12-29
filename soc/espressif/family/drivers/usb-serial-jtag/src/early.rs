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
//! It speaks in [frames](oer_protocols_host_link_wire) by the lane 0, in the bootstrap and in a
//! program's start, and the two go on in one sequence. A frame that found no room is lost
//! whole: what of it went out is ended by the zero that begins the next, whose number shows the
//! gap. The next line tells how many lines were lost, and names its image again, since the frame
//! that did may be among them. A record is acknowledged by [`Written::Whole`] alone.

use core::marker::PhantomData;

use oer_ip_espressif_usb_serial_jtag_block::{
    Fifo, Handler, Placement, ShutEndpoint, registers::clocks,
};
use oer_portable_machine_mmio::{On, StandsOn};
use oer_portable_values_counter::Reading;
use oer_protocols_host_link_line::{EARLY_VALUES, EarlyLine};
use oer_protocols_host_link_wire::{
    Before, CrashStack, Head, Lane, Log, Lost, Sent, Stage, Stamp, Turn, framed, write_sent,
};
use oer_soc_espressif_family_contracts_platform::{EarlyFrames, Written};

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
    pub fifo: ShutEndpoint<P>,
    pub handler: Handler<P>,
    pub device: Device<P, C>,
}

/// Where the writer stands in the sequence of its start.
pub struct Speaks {
    /// The lines that did not go out and that nobody told of yet, a stack counted as one.
    lost: u32,
    /// The number of the next frame.
    next: u16,
    /// The low octet of the start's number.
    start: u8,
    /// Whether its image spoke before.
    turn: Turn,
}

impl Speaks {
    /// The image that nobody spoke before in the start whose number has the low octet `start`.
    pub const fn alone(start: u8) -> Self {
        Self::behind(start, Before::NONE)
    }

    /// The image that goes on from what the one before it in this start left.
    pub const fn behind(start: u8, Before { next, lost }: Before) -> Self {
        Self {
            lost,
            next,
            start,
            turn: Turn::First,
        }
    }
}

/// The one early writer.
#[must_use = "the console's device is made of the early writer"]
pub struct Early<P: Placement, C, W> {
    parts: Parts<P, C>,
    speaks: Speaks,
    waits: PhantomData<(fn() -> W, ThisHart)>,
}

/// The block once the early writer gave it up, for the driver's two halves.
pub struct Block<P: Placement, C> {
    fifo: ShutEndpoint<P>,
    device: Device<P, C>,
    hart: ThisHart,
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> Block<P, C> {
    /// How the block stands. Writes nothing.
    pub fn compare(&mut self) -> Found {
        self.device.compare()
    }

    /// What the driver's two halves work on: the task's words, which have a use while the
    /// device is on, and the device.
    pub fn halves(&mut self) -> (&mut ShutEndpoint<P>, &mut Device<P, C>) {
        (&mut self.fifo, &mut self.device)
    }
}

/// The task's words as a record is pushed into them.
struct Pushes<'a, P: Placement, W>(Fifo<On<'a, P>>, PhantomData<fn() -> W>);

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

/// The octets of the longest frame of a line: before a line's values stand its lane, its
/// time and its text's number.
const LINE_PLACE: usize = framed(8 + EARLY_VALUES);
/// The octets of the longest frame of what an exception left on its stack.
const CRASH_PLACE: usize = framed(CrashStack::MOST);

/// How often a line is said.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Comes {
    /// Its image is named before it where the host may not know it, and its loss is told.
    Once,
    /// It ends the start: its image is named each time, and its loss is mended by the next.
    AgainAndAgain,
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset, W: Waits> Early<P, C, W> {
    /// The writer over a block that stands as wanted, or that nobody can set up.
    pub const fn new(parts: Parts<P, C>, speaks: Speaks) -> Self {
        Self {
            parts,
            speaks,
            waits: PhantomData,
        }
    }

    /// Say what an exception left on its stack, within one wait for room: as a line is said.
    pub fn crash_stack(&mut self, stage: Stage, stack: &CrashStack<'_>) -> Written {
        self.say::<CRASH_PLACE>(stage, Sent::CrashStack(*stack), Comes::Once)
    }

    fn say_line(&mut self, stage: Stage, at: Stamp, line: &EarlyLine, comes: Comes) -> Written {
        let log = Log {
            lane: Lane(0),
            at,
            text: line.text(),
            values: line.values(),
        };
        self.say::<LINE_PLACE>(stage, Sent::Log(log), comes)
    }

    /// Say `sent`, whose frame is no longer than `PLACE`, behind what goes before it.
    fn say<const PLACE: usize>(&mut self, stage: Stage, sent: Sent<'_>, comes: Comes) -> Written {
        let Speaks { lost, turn, .. } = self.speaks;
        let named = comes == Comes::AgainAndAgain || turn == Turn::First || lost > 0;
        let named = named.then_some(Sent::Stage(stage.in_turn(turn)));
        let told = (lost > 0).then_some(Sent::Lost(Lost {
            lane: Lane(0),
            lines: lost,
        }));
        let before = named.iter().chain(&told);
        let ahead = before.clone().count();
        let whole = self.push::<PLACE>(before.chain([&sent]));
        self.speaks.turn = Turn::Again;
        if whole >= ahead {
            self.speaks.lost = 0;
        }
        if whole > ahead {
            Written::Whole
        } else {
            if comes == Comes::Once {
                self.speaks.lost = self.speaks.lost.saturating_add(1);
            }
            Written::Cut
        }
    }

    /// Push `frames` as one record, and answer how many of them went out whole: none does behind
    /// one that did not, and none at all behind a shut bus clock, whose word is read for each record: nobody
    /// lent the writer a proof, for the block may be handed over as it stands. Each has used its number up.
    fn push<'f, const PLACE: usize>(
        &mut self,
        frames: impl Iterator<Item = &'f Sent<'f>> + Clone,
    ) -> usize {
        let Speaks { next, start, .. } = &mut self.speaks;
        let (first, start) = (*next, *start);
        *next = frames
            .clone()
            .fold(first, |number, _| number.wrapping_add(1));
        let Some(open) = self.parts.device.found_open() else {
            return 0;
        };
        let fifo = Fifo::new(self.parts.fifo.opened(&open));
        let mut record = Record::begin(Pushes::<P, W>(fifo, PhantomData), W::PATIENCE);
        (0..)
            .zip(frames)
            .take_while(|(behind, sent)| {
                let number = first.wrapping_add(*behind);
                let mut place = [0; PLACE];
                // The place holds the longest that its caller says.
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
            speaks: Speaks { lost, next, .. },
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

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset, W: Waits> EarlyFrames
    for Early<P, C, W>
{
    fn line(&mut self, stage: Stage, at: Stamp, line: &EarlyLine) -> Written {
        self.say_line(stage, at, line, Comes::Once)
    }

    fn last(&mut self, stage: Stage, at: Stamp, line: &EarlyLine) -> Written {
        self.say_line(stage, at, line, Comes::AgainAndAgain)
    }

    fn before(&self) -> Before {
        let Speaks { lost, next, .. } = self.speaks;
        Before { next, lost }
    }
}
