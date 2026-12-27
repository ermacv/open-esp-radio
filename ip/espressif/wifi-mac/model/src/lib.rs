//! The devices of the MAC as the tests drive them: its receive walker, here over a list of its own and
//! in `walker` over the memory of a ring; its four transmit queues ([`transmit`]); its activity
//! ([`activity`]); its ready edge ([`edge`]); its first interrupt bank ([`interrupts`]); and `Mac`,
//! which is all of them.
//!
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
//! - It writes only where a link leads: a descriptor no link names is never
//!   written (`HW_RX_CLOSED_RING_LAPS_20261129`, where a link leads it over
//!   completed ones).
//!
//! What it does not model: timing, BASE on a running walker, the MAC's own
//! drops, a frame under the No Ack policy.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod activity;
pub mod edge;
pub mod interrupts;
pub mod transmit;
#[cfg(any(test, feature = "test-support"))]
pub mod walker;
#[cfg(any(test, feature = "test-support"))]
mod whole;
pub mod words;

#[cfg(any(test, feature = "test-support"))]
pub use whole::{Mac, Receiver};

use std::{cell::RefCell, collections::BTreeSet, vec::Vec};

use oer_ip_espressif_wifi_mac_receive_order::{
    BufferBytes, Completed, Cursor, Exchangeable, FrameBytes, Geometry, Left, Pointer, Port,
    Rearmable, Rung, UnitBytes, Word,
};
use oer_portable_values_bounded::Index;

/// A buffer's identity: the frame it last held, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buffer {
    /// Its number.
    pub id: u32,
    /// The frame it last held.
    pub frame: Option<Frame>,
}

/// A frame the walker stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Its number on the air, from one.
    pub serial: u32,
    /// Its bytes after the header.
    pub bytes: usize,
}

/// What a frame on the air needs of the receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Air {
    /// Addressed to the receiver, which acknowledges it.
    Addressed,
    /// A group or management frame: nobody acknowledges it.
    Unacknowledged,
}

/// What became of a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fate {
    /// Stored, and acknowledged when addressed.
    Stored,
    /// Not stored, not acknowledged.
    Lost,
}

#[derive(Clone, Copy, Debug)]
struct Descriptor<const N: usize> {
    buffer: Buffer,
    /// Armed for the walker.
    armed: bool,
    /// Completed as a unit's last descriptor, with its `LENGTH`.
    done: Option<BufferBytes>,
    link: Option<Index<N>>,
}

/// The bytes of a buffer, its floor included.
pub const SIZE: usize = 256;
/// The bytes the hardware writes before a frame.
pub const FLOOR: usize = 64;

/// How the modelled walker answers its doorbell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Doorbell {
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
#[derive(Clone)]
pub struct Model<const N: usize> {
    descriptors: [Descriptor<N>; N],
    last: Option<Index<N>>,
    /// What `LAST` reads as in place of where the walker stands: a cursor
    /// lost, what it must not do.
    pub reads_last: Option<Pointer<N>>,
    /// The same of `NEXT`.
    pub reads_next: Option<Pointer<N>>,
    /// What the two are from the cursor's second read on: a cursor lost in the
    /// middle of a service.
    pub then_reads: Option<(Option<Pointer<N>>, Option<Pointer<N>>)>,
    /// A frame that arrives between the next cursor's two reads.
    pub between: Option<(usize, Air)>,
    /// The descriptors whose control words the order read, since
    /// [`Self::take_asked`]: which units it asked about.
    asked: RefCell<BTreeSet<usize>>,
    /// `None`: `NEXT` zero.
    next: Option<Index<N>>,
    serial: u32,
    /// How it answers its doorbell.
    pub doorbell: Doorbell,
    /// How often the doorbell was rung.
    pub rings: usize,
    /// Every frame of the air, by its serial, and what became of it.
    pub fates: Vec<(u32, Fate)>,
}

impl<const N: usize> Model<N> {
    /// A list as its cold publication leaves it: every descriptor armed with
    /// buffer `i`; all but the last linked to the next, the one before the
    /// last the tail, its link zero; the last linked by none.
    pub fn published() -> Self {
        let last = Index::<N>::FIRST.retreat();
        let descriptors = Index::<N>::array().map(|at| Descriptor {
            buffer: Buffer {
                id: at.to_u32(),
                frame: None,
            },
            armed: true,
            done: None,
            link: at.next().filter(|next| *next != last),
        });
        Self {
            descriptors,
            last: None,
            reads_last: None,
            reads_next: None,
            then_reads: None,
            between: None,
            asked: RefCell::default(),
            next: Some(Index::FIRST),
            serial: 0,
            doorbell: Doorbell::Taken,
            rings: 0,
            fates: Vec::new(),
        }
    }

    /// A frame of `bytes` after the header arrives: its serial and fate.
    pub fn air(&mut self, bytes: usize, air: Air) -> (u32, Fate) {
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let fate = self.store(serial, bytes, air);
        self.fates.push((serial, fate));
        (serial, fate)
    }

    fn store(&mut self, serial: u32, bytes: usize, air: Air) -> Fate {
        let Some(first) = self.next else {
            return Fate::Lost;
        };
        let total = FLOOR.saturating_add(bytes);
        let count = total.div_ceil(SIZE).max(1);
        // The run the walker would write, by links; it ends at the tail.
        let mut run = Vec::new();
        let mut at = Some(first);
        while let Some(index) = at {
            let descriptor = index.entry(&self.descriptors);
            if run.len() == count || !descriptor.armed {
                break;
            }
            run.push(index);
            at = descriptor.link;
        }
        let Some((end, before)) = run.split_last().filter(|_| run.len() == count) else {
            return Fate::Lost;
        };
        let link = end.entry(&self.descriptors).link;
        if link.is_none() && air == Air::Addressed {
            return Fate::Lost;
        }
        for index in &run {
            let descriptor = index.slot(&mut self.descriptors);
            descriptor.armed = false;
            descriptor.buffer.frame = Some(Frame { serial, bytes });
        }
        let whole = before.len().saturating_mul(SIZE);
        end.slot(&mut self.descriptors).done = u16::try_from(total.saturating_sub(whole))
            .ok()
            .map(BufferBytes::new);
        self.last = Some(*end);
        self.next = link;
        Fate::Stored
    }

    /// The armed descriptors off the walker's way on: none, or the one the
    /// order holds.
    pub fn armed_off_the_way(&self) -> Vec<usize> {
        let mut reached = [false; N];
        let mut at = self.next.or_else(|| {
            self.last
                .and_then(|last| last.entry(&self.descriptors).link)
        });
        while let Some(index) = at.filter(|index| !index.read(&reached)) {
            *index.slot(&mut reached) = true;
            at = index.entry(&self.descriptors).link;
        }
        Index::<N>::every()
            .filter(|index| index.entry(&self.descriptors).armed && !index.read(&reached))
            .map(Index::get)
            .collect()
    }

    /// The walker can store a frame: `NEXT` names an armed descriptor.
    pub fn can_store(&self) -> bool {
        self.next
            .is_some_and(|next| next.entry(&self.descriptors).armed)
    }

    /// The unit completed at `from` extended to `to`, which is written and
    /// completed with `length` whether a link gave it or not: a walker that
    /// writes past its list, what it must not do.
    pub fn extend_past_its_list(&mut self, from: Index<N>, to: Index<N>, length: BufferBytes) {
        from.slot(&mut self.descriptors).done = None;
        let descriptor = to.slot(&mut self.descriptors);
        descriptor.armed = false;
        descriptor.done = Some(length);
        self.last = Some(to);
        self.next = None;
    }

    /// The completed descriptor `at`'s `LENGTH` replaced: what the walker must
    /// not write.
    pub fn corrupt_length(&mut self, at: Index<N>, length: BufferBytes) {
        at.slot(&mut self.descriptors).done = Some(length);
    }

    /// The descriptors asked about since the last taking, in their order.
    pub fn take_asked(&self) -> Vec<usize> {
        self.asked.take().into_iter().collect()
    }

    /// How many descriptors are armed.
    pub fn armed(&self) -> usize {
        self.descriptors.iter().filter(|d| d.armed).count()
    }
}

impl<const N: usize> Geometry for Model<N> {
    const BUFFER_BYTES: usize = SIZE;
}

impl<const N: usize> Port<N> for Model<N> {
    type Buffer = Buffer;
    type Control = (bool, Option<BufferBytes>);
    type Single = FrameBytes;
    type Last = BufferBytes;

    fn cursor(&mut self) -> Cursor<N> {
        let pointer = |at: Option<Index<N>>| at.map_or(Pointer::Zero, Pointer::At);
        let last = self.reads_last.unwrap_or(pointer(self.last));
        if let Some((bytes, air)) = self.between.take() {
            self.air(bytes, air);
        }
        let next = self.reads_next.unwrap_or(pointer(self.next));
        if let Some(then) = self.then_reads.take() {
            (self.reads_last, self.reads_next) = then;
        }
        Cursor { last, next }
    }

    fn word(&self, at: Index<N>) -> Word {
        self.asked.borrow_mut().insert(at.get());
        match at.read(&self.descriptors).done {
            Some(length) => Word::Done { length },
            None => Word::Armed,
        }
    }

    fn control(&self, at: Index<N>) -> Self::Control {
        let descriptor = at.entry(&self.descriptors);
        (descriptor.armed, descriptor.done)
    }

    fn single(&self, length: BufferBytes) -> Option<FrameBytes> {
        let length = length.get();
        (FLOOR..=SIZE)
            .contains(&length)
            .then(|| FrameBytes::new(length.saturating_sub(FLOOR)))
    }

    fn single_len(&self, frame: FrameBytes) -> FrameBytes {
        frame
    }

    fn chain_last(&self, length: BufferBytes) -> Option<BufferBytes> {
        (1..=SIZE).contains(&length.get()).then_some(length)
    }

    fn chain_len(&self, count: usize, last: BufferBytes) -> UnitBytes {
        UnitBytes::new(
            count
                .saturating_sub(1)
                .saturating_mul(SIZE)
                .saturating_add(last.get()),
        )
    }

    fn rebind(&mut self, unit: Exchangeable<N, FrameBytes>, spare: Buffer) -> Buffer {
        let descriptor = unit.unit().first().slot(&mut self.descriptors);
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

    fn copy_chain(&self, unit: &Completed<N>, last: BufferBytes, into: &mut [u8]) -> UnitBytes {
        let bytes = self.chain_len(unit.count(), last);
        let serial = unit
            .first()
            .read(&self.descriptors)
            .buffer
            .frame
            .map_or(0, |frame| frame.serial);
        // The serial's low octet: what a test's frames differ in.
        let [octet, ..] = serial.to_le_bytes();
        into.iter_mut()
            .take(bytes.get())
            .for_each(|place| *place = octet);
        bytes
    }

    fn rearm(&mut self, unit: Rearmable<N>) {
        let unit = unit.unit();
        for offset in 0..unit.count() {
            let descriptor = unit.first().advance(offset).slot(&mut self.descriptors);
            assert!(!descriptor.armed, "a re-arm of a completed unit");
            descriptor.armed = true;
            descriptor.done = None;
            descriptor.buffer.frame = None;
        }
        unit.last().slot(&mut self.descriptors).link = None;
        if unit.count() > 1 {
            unit.last().retreat().slot(&mut self.descriptors).link = None;
        }
    }

    fn link(&mut self, tail: Index<N>, first: Index<N>) {
        tail.slot(&mut self.descriptors).link = Some(first);
    }

    fn ring(&mut self) -> Rung {
        self.rings = self.rings.saturating_add(1);
        if self.doorbell == Doorbell::Stuck {
            return Rung::Pending;
        }
        if self.doorbell == Doorbell::InertOnce {
            self.doorbell = Doorbell::Taken;
            return Rung::Accepted;
        }
        if self.next.is_none() && self.doorbell == Doorbell::Taken {
            self.next = self
                .last
                .and_then(|last| last.entry(&self.descriptors).link);
        }
        Rung::Accepted
    }

    fn ring_until_left(&mut self) -> Left<N> {
        match self.ring() {
            Rung::Pending => Left::Pending,
            Rung::Accepted if self.next.is_some() => Left::Moved(self.cursor()),
            Rung::Accepted => Left::Stayed,
        }
    }
}
