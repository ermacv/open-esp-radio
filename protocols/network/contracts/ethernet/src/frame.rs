//! The contract of a port that lends the buffers its frames are written in, and shows those that
//! came where they lie.

use core::task::{Context, Poll};
use oer_protocols_ieee802_wire::Eui48;

use oer_protocols_network_wire::ip::Dscp;

use crate::device::{EthernetFrame, EthernetFrameView, LinkSnapshot};
use crate::slot::{Filled, Slot};

/// What became of a buffer that a port lent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "it is the lent buffer's one answer"]
pub enum Answer {
    /// Nothing was written that is to be sent: the buffer is free.
    Unused,
    /// A frame was written, from the first octet of the [`Slot`] on: it is the port's now.
    Written {
        /// Its octets, which the slot has counted.
        frame: Filled,
        /// Whether another waits.
        more: More,
    },
}

/// Whether another work waits as a frame is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum More {
    /// One does, and the port lends a buffer for it without another raise.
    Yes,
    /// None did.
    No,
}

/// Whether a port had a buffer to lend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lent {
    /// None: every one is in use, the link is down, or nothing was raised. What was raised
    /// waits, and a buffer for it wakes who registered ([`PortWakes::register`]).
    None,
    /// One, and it is answered.
    One,
}

/// The transmit half of a port: whoever waits is told by it when to write.
///
/// A port keeps one bit of what waits. [`Self::raise`] and [`More::Yes`] set it, a buffer that
/// is lent clears it. [`More::No`] clears nothing: a work raised right after it was said would be
/// lost.
pub trait FramePort {
    /// Something waits to be sent. It may be said as often as one likes.
    fn raise(&mut self);

    /// Lend one free buffer to `write`, if something was raised and there is one, and take it
    /// back with its answer.
    ///
    /// The buffer is lent for the call alone, so its answer is made here and nowhere else.
    fn lend(&mut self, write: impl FnOnce(&mut Slot<'_>) -> Answer) -> Lent;

    /// End a burst of frames: one that was written may wait for this before the port acts on it.
    fn flush(&mut self) {}
}

/// The wakes of a port.
pub trait PortWakes {
    /// Make `cx` the one that the next received frame, change of link or buffer for what was
    /// raised wakes. Ready if one is here already: a frame not yet taken, a link changed since
    /// the last registration, or a buffer that [`FramePort::lend`] would lend now. This
    /// is the caller's readiness, checked after registering, so nothing that
    /// comes between the two is missed. Ready is not also a wake: `cx` is
    /// woken for what comes after this call.
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()>;
}

/// Frames coming in.
pub trait FrameSource: PortWakes {
    /// A received frame's buffer the port lets its reader keep:
    /// [`NeverHeld`] for a port that lends none.
    type Held: EthernetFrame;

    /// Show the next received frame to `read`, with how the port holds it.
    /// A frame in a buffer the port may lend ([`Holding::Lendable`]) is
    /// handed over when `read` answers [`Keep::Keep`]; any other frame stays
    /// the port's whatever the answer.
    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held>;

    /// The link now: its state and its epoch, which a new association moves.
    /// A change of it wakes what [`PortWakes::register`] registered.
    fn link(&self) -> LinkSnapshot;
}

/// The buffer of a port that lends none: it cannot be.
#[derive(Debug)]
pub enum NeverHeld {}

impl EthernetFrame for NeverHeld {
    fn view(&mut self) -> Result<EthernetFrameView<'_>, crate::FrameLengthError> {
        match *self {}
    }
}

/// How a port holds a received frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holding {
    /// In a buffer the port may lend to its reader.
    Lendable,
    /// In the device's own copy, for this reason.
    Copied(crate::CopyReason),
}

/// What a reader of a received frame does with its buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keep {
    /// Done with it: the buffer stays the port's.
    Drop,
    /// Keep a lendable frame's buffer.
    Keep,
}

/// What a look for a received frame found.
#[derive(Debug)]
pub enum Taken<H> {
    /// No frame waited.
    Empty,
    /// A frame was shown, and its buffer stayed the port's.
    Read,
    /// A frame was shown and its buffer kept: the reader's now.
    Kept(H),
}

impl<H> Taken<H> {
    /// Whether a frame was there.
    pub const fn found(&self) -> bool {
        !matches!(self, Self::Empty)
    }
}

/// What kind of work a frame is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// The network's own, which keeps it working.
    Control,
    /// An application's.
    Data,
}

/// What is known of work that is ready, before any frame of it exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ready {
    pub class: Class,
    /// The frame's length: what a slot must hold.
    pub length: usize,
    /// The next hop's station address, whose budget this work spends.
    pub peer: Eui48,
    /// The socket that wants it; control work has none.
    pub flow: Option<u8>,
    /// Its priority.
    pub dscp: Dscp,
}
