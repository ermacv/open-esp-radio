//! A walker that follows links, built from the recorded facts, behind the
//! [`Port`] the order is written against. Nothing here is a script of cursor
//! values: the cursor is where the modelled walker stands.
//!
//! - It begins at the list's first descriptor after a publication and goes on
//!   at `LAST`'s link (`HW_RX_BASE_HEAD_20261122`).
//! - A frame longer than a buffer is a chain over the next descriptors; a
//!   continuation reads as an armed word, the last one completed with its
//!   `LENGTH` (`HW_RX_CHAIN_LAPS_20261117`,
//!   `HW_RX_CHAIN_CONTINUATION_WORD_20261120`).
//! - The descriptor whose link is zero takes a frame nobody acknowledges, and
//!   no frame addressed to the receiver (`HW_RX_UNACKNOWLEDGED_TAIL_WRITTEN_20261127`,
//!   `HW_RX_ADDRESSED_TAIL_REFUSED_20261127`); the MAC acknowledges only what
//!   it stored (`HW_RX_RING_EXHAUSTED_NO_ACK_20261118`).
//! - Standing at `LAST` with `NEXT` zero, it goes on when the doorbell is rung
//!   with something linked behind `LAST` (`HW_RX_WHOLE_SERVICE_STANDS_20261127`,
//!   `HW_RX_EXHAUSTED_TAIL_APPEND_EXIT_20261119`).
//!
//! - A frame longer than the descriptors armed ahead of it is not stored and
//!   leaves the list as it was: no `RX_DONE`, the cursor unmoved, an addressed
//!   one not acknowledged (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`).
//! - Standing at a zero link, the walker takes BASE at a doorbell
//!   (`HW_RX_BASE_HEAD_20261122`): the republication sends it to the head.
//!
//! What it does not model: timing, BASE on a running walker, the MAC's own
//! drops, a frame under the No Ack policy.

use std::vec::Vec;

use crate::{
    Completed, Exchangeable, Geometry, Index, LeftRaw, Port, Raw, RawNext, Rearmable, Rung,
    WholeList, Word,
};

/// A buffer's identity: the frame it last held, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Buffer {
    pub(crate) id: u32,
    pub(crate) frame: Option<Frame>,
}

/// A frame the walker stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    pub(crate) serial: u32,
    pub(crate) bytes: usize,
}

/// What a frame on the air needs of the receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Air {
    /// Addressed to the receiver, which acknowledges it.
    Addressed,
    /// A group or management frame: nobody acknowledges it.
    Unacknowledged,
}

/// What became of a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fate {
    /// Stored, and acknowledged when addressed.
    Stored,
    /// Not stored, not acknowledged.
    Lost,
}

#[derive(Clone, Copy, Debug)]
struct Descriptor {
    buffer: Buffer,
    /// Armed for the walker.
    armed: bool,
    /// Completed as a unit's last descriptor, with its `LENGTH`.
    done: Option<u16>,
    link: Option<usize>,
}

pub(crate) const SIZE: usize = 256;
pub(crate) const FLOOR: usize = 64;

/// How the modelled walker answers its doorbell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Doorbell {
    /// Taken; standing at `LAST` with something linked behind, it goes on.
    Taken,
    /// Never taken.
    Stuck,
    /// Taken, and the walker does not move.
    Inert,
    /// Taken once without moving the walker, then as [`Doorbell::Taken`].
    InertOnce,
}

/// The modelled walker and its list.
pub(crate) struct Model<const N: usize> {
    descriptors: [Descriptor; N],
    last: Option<usize>,
    /// `None`: `NEXT` zero.
    next: Option<usize>,
    serial: u32,
    pub(crate) doorbell: Doorbell,
    pub(crate) rings: usize,
    pub(crate) fates: Vec<(u32, Fate)>,
}

impl<const N: usize> Model<N> {
    /// A list as its cold publication leaves it: every descriptor armed with
    /// buffer `i`, linked to the next, the last one's link zero.
    pub(crate) fn published() -> Self {
        let descriptors = core::array::from_fn(|index| Descriptor {
            buffer: Buffer {
                id: index as u32,
                frame: None,
            },
            armed: true,
            done: None,
            link: (index + 1 < N).then_some(index + 1),
        });
        Self {
            descriptors,
            last: None,
            next: Some(0),
            serial: 0,
            doorbell: Doorbell::Taken,
            rings: 0,
            fates: Vec::new(),
        }
    }

    /// A frame of `bytes` after the header arrives: its serial and fate.
    pub(crate) fn air(&mut self, bytes: usize, air: Air) -> (u32, Fate) {
        self.serial += 1;
        let serial = self.serial;
        let fate = self.store(serial, bytes, air);
        self.fates.push((serial, fate));
        (serial, fate)
    }

    fn store(&mut self, serial: u32, bytes: usize, air: Air) -> Fate {
        let Some(first) = self.next else {
            return Fate::Lost;
        };
        let total = FLOOR + bytes;
        let count = total.div_ceil(SIZE).max(1);
        // The run the walker would write, by links; it ends at the tail.
        let mut run = Vec::new();
        let mut at = Some(first);
        while let Some(index) = at {
            if run.len() == count || !self.descriptors[index].armed {
                break;
            }
            run.push(index);
            at = self.descriptors[index].link;
        }
        if run.len() < count {
            return Fate::Lost;
        }
        let end = run[count - 1];
        if self.descriptors[end].link.is_none() && air == Air::Addressed {
            return Fate::Lost;
        }
        for (offset, &index) in run.iter().enumerate() {
            let descriptor = &mut self.descriptors[index];
            descriptor.armed = false;
            descriptor.buffer.frame = Some(Frame { serial, bytes });
            if offset + 1 == count {
                let length = total - (count - 1) * SIZE;
                descriptor.done = Some(length as u16);
            }
        }
        self.last = Some(end);
        self.next = self.descriptors[end].link;
        Fate::Stored
    }

    /// Every armed descriptor is on the walker's way on.
    pub(crate) fn way_on_reaches_every_armed(&self) -> bool {
        let mut reached = [false; N];
        let mut at = self
            .next
            .or_else(|| self.last.and_then(|last| self.descriptors[last].link));
        let mut steps = 0;
        while let Some(index) = at {
            if steps > N || reached[index] {
                break;
            }
            reached[index] = true;
            steps += 1;
            at = self.descriptors[index].link;
        }
        self.descriptors
            .iter()
            .enumerate()
            .all(|(index, descriptor)| !descriptor.armed || reached[index])
    }

    /// The completed descriptor `at`'s `LENGTH` replaced: what the walker must
    /// not write.
    pub(crate) fn corrupt_length(&mut self, at: usize, length: u16) {
        self.descriptors[at].done = Some(length);
    }

    pub(crate) fn armed(&self) -> usize {
        self.descriptors.iter().filter(|d| d.armed).count()
    }
}

impl<const N: usize> Geometry for Model<N> {
    const BYTES_ABOVE_FLOOR: usize = SIZE - FLOOR;
}

impl<const N: usize> Port<N> for Model<N> {
    type Buffer = Buffer;
    type Control = (bool, Option<u16>);
    type Single = usize;
    type Last = usize;

    fn cursor(&mut self) -> Raw {
        Raw {
            last: self.last,
            next: match self.next {
                None => RawNext::Zero,
                Some(at) => RawNext::At(at),
            },
        }
    }

    fn word(&self, at: Index<N>) -> Word {
        match self.descriptors[at.get()].done {
            Some(length) => Word::Done { length },
            None => Word::Armed,
        }
    }

    fn control(&self, at: Index<N>) -> Self::Control {
        let descriptor = &self.descriptors[at.get()];
        (descriptor.armed, descriptor.done)
    }

    fn single(&self, length: u16) -> Option<usize> {
        let length = usize::from(length);
        (FLOOR..=SIZE).contains(&length).then(|| length - FLOOR)
    }

    fn single_len(&self, frame: usize) -> usize {
        frame
    }

    fn chain_last(&self, length: u16) -> Option<usize> {
        let length = usize::from(length);
        (1..=SIZE).contains(&length).then_some(length)
    }

    fn chain_len(&self, count: usize, last: usize) -> usize {
        (SIZE - FLOOR) + (count - 2) * SIZE + last
    }

    fn rebind(&mut self, unit: Exchangeable<N, usize>, spare: Buffer) -> Buffer {
        let descriptor = &mut self.descriptors[unit.unit().first().get()];
        assert!(descriptor.done.is_some(), "a rebind of a completed unit");
        let out = descriptor.buffer;
        descriptor.buffer = Buffer {
            frame: None,
            ..spare
        };
        descriptor.armed = true;
        descriptor.done = None;
        descriptor.link = None;
        out
    }

    fn copy_chain(&self, unit: &Completed<N>, last: usize, into: &mut [u8]) -> usize {
        let bytes = self.chain_len(unit.count(), last);
        let serial = self.descriptors[unit.first().get()]
            .buffer
            .frame
            .map_or(0, |frame| frame.serial);
        into[..bytes].fill(serial as u8);
        bytes
    }

    fn rearm(&mut self, unit: Rearmable<N>) {
        let unit = unit.unit();
        for offset in 0..unit.count() {
            let descriptor = &mut self.descriptors[unit.first().advance(offset).get()];
            assert!(!descriptor.armed, "a re-arm of a completed unit");
            descriptor.armed = true;
            descriptor.done = None;
            descriptor.buffer.frame = None;
        }
        self.descriptors[unit.last().get()].link = None;
    }

    fn link(&mut self, tail: Index<N>, first: Index<N>) {
        self.descriptors[tail.get()].link = Some(first.get());
    }

    fn ring(&mut self) -> Rung {
        self.rings += 1;
        if self.doorbell == Doorbell::Stuck {
            return Rung::Pending;
        }
        if self.doorbell == Doorbell::InertOnce {
            self.doorbell = Doorbell::Taken;
            return Rung::Accepted;
        }
        if self.next.is_none() && self.doorbell == Doorbell::Taken {
            self.next = self.last.and_then(|last| self.descriptors[last].link);
        }
        Rung::Accepted
    }

    fn republish(&mut self, list: WholeList<N>) -> Rung {
        assert_eq!(list.unit().count(), N, "a republication spans the list");
        for (index, descriptor) in self.descriptors.iter_mut().enumerate() {
            descriptor.armed = true;
            descriptor.done = None;
            descriptor.buffer.frame = None;
            descriptor.link = (index + 1 < N).then_some(index + 1);
        }
        self.rings += 1;
        match self.doorbell {
            Doorbell::Stuck => Rung::Pending,
            Doorbell::Inert => Rung::Accepted,
            Doorbell::InertOnce => {
                self.doorbell = Doorbell::Taken;
                Rung::Accepted
            }
            Doorbell::Taken => {
                // BASE is taken at a doorbell while the walker stands at a
                // zero link (`HW_RX_BASE_HEAD_20261122`).
                if self.next.is_none() {
                    self.last = None;
                    self.next = Some(0);
                }
                Rung::Accepted
            }
        }
    }

    fn ring_until_left(&mut self) -> LeftRaw {
        match self.ring() {
            Rung::Pending => LeftRaw::Pending,
            Rung::Accepted if self.next.is_some() => LeftRaw::Moved(self.cursor()),
            Rung::Accepted => LeftRaw::Stayed,
        }
    }
}
