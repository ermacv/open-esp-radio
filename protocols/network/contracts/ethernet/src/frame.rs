//! The contract of a port that lends the buffers its frames are written in, and shows those that
//! came where they lie.

use core::task::{Context, Poll};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee802_wire::{EtherType, Eui48, Eui48Kind};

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
        /// How many wait yet that the same buffer could have held.
        more: More,
    },
}

/// How many frames wait yet as one is written, by what the network counts at no cost: with none
/// nothing waits, and for any other number the port lends buffers without another raise.
///
/// It is a hint of how many to lend. One too many comes back unused, and what was not counted is told
/// by a later answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct More(u8);

impl More {
    /// Nothing waits.
    pub const NONE: Self = Self(0);

    /// So many wait, or more.
    #[must_use]
    pub const fn of(frames: u8) -> Self {
        Self(frames)
    }

    /// How many.
    #[must_use]
    pub const fn frames(self) -> u8 {
        self.0
    }
}

/// Whether a port had a buffer to lend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lent {
    /// None: every one is in use, no link may send now, or nothing was raised. What was raised
    /// waits, and a buffer for it wakes who registered ([`PortWakes::register`]).
    None,
    /// One, and it is answered.
    One,
}

/// How much a frame matters on its link, from 0 to 7: the priority of IEEE Std 802.1Q.
/// Which of them goes first is the port's to say, and need not be the highest number.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Priority(U8<3>);

impl Priority {
    pub const BEST_EFFORT: Self = Self::new(U8::constant::<0>());

    #[must_use]
    pub const fn new(number: U8<3>) -> Self {
        Self(number)
    }

    #[must_use]
    pub const fn number(self) -> U8<3> {
        self.0
    }
}

/// A set of [`Priority`]s.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Priorities(u8);

impl Priorities {
    pub const NONE: Self = Self(0);
    pub const EVERY: Self = Self(u8::MAX);

    /// This set with `priority`.
    #[must_use]
    #[optimize(speed)] pub const fn with(self, priority: Priority) -> Self {
        Self(self.0 | Self::bit(priority))
    }

    #[must_use]
    #[optimize(speed)] pub const fn has(self, priority: Priority) -> bool {
        self.0 & Self::bit(priority) != 0
    }

    /// Below eight by the priority's making.
    #[optimize(speed)] const fn bit(priority: Priority) -> u8 {
        1_u8.wrapping_shl(priority.0.get() as u32)
    }
}

/// Whom a link of a port reaches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reaches {
    /// Every station, whatever the frame's destination: a cable, or a station's access point.
    Everyone,
    /// This station alone: a client of an access point.
    Station(Eui48),
    /// Every frame to a group address: the clients of an access point together.
    Groups,
}

impl Reaches {
    /// Whether a frame to `destination` goes this way.
    #[must_use]
    #[optimize(speed)] pub fn has(self, destination: Eui48) -> bool {
        match self {
            Self::Everyone => true,
            Self::Station(station) => station == destination,
            Self::Groups => matches!(destination.kind(), Eui48Kind::Group(_)),
        }
    }
}

/// Whom a lent buffer is for: the oldest work that is [asked](Self::has) for goes in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Asked {
    pub reaches: Reaches,
    pub priorities: Priorities,
}

impl Asked {
    /// Of a port with one link and no order of its own: any work.
    pub const ANY: Self = Self {
        reaches: Reaches::Everyone,
        priorities: Priorities::EVERY,
    };

    /// Whether any frame may go in the buffer.
    #[must_use]
    pub fn is_any(self) -> bool {
        self == Self::ANY
    }

    /// Whether a frame to `destination` of `priority` may go in the buffer.
    #[must_use]
    #[optimize(speed)] pub fn has(self, destination: Eui48, priority: Priority) -> bool {
        self.priorities.has(priority) && self.reaches.has(destination)
    }
}

/// What a port says to a work that waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Way {
    /// It will lend a buffer for it: one that is for all of this, so whatever else waits and
    /// belongs there need not be raised.
    Raised(Asked),
    /// Its one link is down. The work waits; once the link is there the port wakes who registered
    /// ([`PortWakes::register`]), and the work is raised again.
    Later,
    /// No link of it reaches that station, and none is waited for: the work ends.
    Nowhere,
}

/// The transmit half of a port: whoever waits is told by it when to write.
///
/// A port keeps one bit of what waits for each of its links and each priority. [`Self::raise`] and
/// [`More`] of one and up set it, a buffer that is lent for it clears it, and so does the end of the link.
/// [`More::NONE`] clears nothing: a work raised right after it was said would be lost.
///
/// **So the network raises a work once**, as it comes, and all that waits where many change at once: a neighbor is
/// found, or [`LinkSnapshot::changes`] moved.
///
/// The links are the port's, and so is their table: the network names a station by its address and
/// hears whether there is a way.
pub trait FramePort {
    /// The stations that it reaches by a link of their own, at the most: the clients of an access point. Each may be a
    /// neighbor of the network at once, which has a place for it. None for a port whose one link leads to everybody.
    const STATIONS: usize;

    /// How much a frame matters whose IP header has `dscp`; one that is not IP is
    /// [`Priority::BEST_EFFORT`].
    fn priority(dscp: Dscp) -> Priority;

    /// A frame of `priority` waits for `destination`. It may be said as often as one likes.
    fn raise(&mut self, destination: Eui48, priority: Priority) -> Way;

    /// Lend one free buffer to `write`, if there is one for something that was raised, and take it
    /// back with its answer.
    ///
    /// The buffer is lent for the call alone, so its answer is made here and nowhere else.
    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent;

    /// How long `station` may sleep before it takes a frame: a client of an access point that
    /// listens now and then (IEEE Std 802.11-2024, 11.2.3.10: a frame for it is not given up
    /// sooner). [`Duration::ZERO`] for one that never sleeps, for a group, and for a station that no
    /// link reaches.
    fn sleeps(&self, station: Eui48) -> Duration;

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

/// Who brings a port's frames, as the network's hart sees it ([`FrameSource::BRINGER`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bringer {
    /// It takes the network's hart for as long as it brings them: the network does not write meanwhile.
    TakesTheHart,
    /// It works beside the network, on another hart: frames come as fast while the network writes.
    WorksBeside,
}

/// Frames coming in.
pub trait FrameSource: PortWakes {
    /// Who brings them.
    const BRINGER: Bringer;

    /// A received frame's buffer the port lets its reader keep:
    /// [`NeverHeld`] for a port that lends none.
    type Held: EthernetFrame;

    /// Memory of the network's that this port copies a received frame into, where it cannot lend:
    /// [`NoPlace`] for a port that never copies so.
    type CopyPlace: CopyPlace;

    /// Take a place from `next` for each frame that this port may still copy: it asks as long as it
    /// has a cell for one, and a place that is given is never refused.
    ///
    /// The places come home by [`Self::take_frame`], written ([`Taken::Copied`]) or empty
    /// ([`Taken::Returned`]), or by [`Self::poll_home`].
    fn take_places(&mut self, next: impl FnMut() -> Option<Self::CopyPlace>);

    /// This port is taken down: it asks for no place any more, lets go of what came, and gives
    /// each of its places to `home`. Ready once none is out; `cx` hears of what comes.
    ///
    /// It may be asked again and again, and is ready at once from then on.
    fn poll_home(&mut self, cx: &mut Context<'_>, home: impl FnMut(Self::CopyPlace)) -> Poll<()>;

    /// Show the next received frame to `read`, with how the port holds it.
    /// A frame in a buffer the port may lend ([`Holding::Lendable`]) is
    /// handed over when `read` answers [`Keep::Keep`]; any other frame stays
    /// the port's whatever the answer.
    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held, Self::CopyPlace>;

    /// The link now: its state and its epoch, which a new association moves.
    /// A change of it wakes what [`PortWakes::register`] registered.
    fn link(&self) -> LinkSnapshot;
}

/// A port stays where it was made, and its network has the reference.
impl<P: FramePort> FramePort for &mut P {
    const STATIONS: usize = P::STATIONS;

    #[optimize(speed)] fn priority(dscp: Dscp) -> Priority {
        P::priority(dscp)
    }

    #[optimize(speed)] fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        P::raise(self, destination, priority)
    }

    #[optimize(speed)] fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        P::lend(self, write)
    }

    fn sleeps(&self, station: Eui48) -> Duration {
        P::sleeps(self, station)
    }

    #[optimize(speed)] fn flush(&mut self) {
        P::flush(self);
    }
}

impl<P: PortWakes> PortWakes for &mut P {
    #[optimize(speed)] fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        P::register(self, cx)
    }
}

impl<P: FrameSource> FrameSource for &mut P {
    const BRINGER: Bringer = P::BRINGER;
    type Held = P::Held;
    type CopyPlace = P::CopyPlace;

    #[optimize(speed)] fn take_places(&mut self, next: impl FnMut() -> Option<Self::CopyPlace>) {
        P::take_places(self, next);
    }

    fn poll_home(&mut self, cx: &mut Context<'_>, home: impl FnMut(Self::CopyPlace)) -> Poll<()> {
        P::poll_home(self, cx, home)
    }

    #[optimize(speed)] fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held, Self::CopyPlace> {
        P::take_frame(self, read)
    }

    #[optimize(speed)] fn link(&self) -> LinkSnapshot {
        P::link(self)
    }
}

/// Memory that a port copies a received frame's payload into.
pub trait CopyPlace {
    /// How many octets it has.
    const OCTETS: usize;

    /// They, all of them, for a payload that begins at the first.
    fn octets(&mut self) -> &mut [u8];
}

/// The place of a port that copies into none: it cannot be.
#[derive(Debug)]
pub enum NoPlace {}

impl CopyPlace for NoPlace {
    const OCTETS: usize = 0;

    fn octets(&mut self) -> &mut [u8] {
        match *self {}
    }
}

/// A received frame that its port copied into a place of the network's.
#[derive(Debug)]
pub struct CopiedFrame<C> {
    pub destination: Eui48,
    pub source: Eui48,
    pub ether_type: EtherType,
    /// Its payload's octets, from the first of the place's on.
    pub length: Filled,
    pub place: C,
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
pub enum Taken<H, C = NoPlace> {
    /// No frame waited.
    Empty,
    /// A frame was shown, and its buffer stayed the port's.
    Read,
    /// A frame was shown and its buffer kept: the reader's now.
    Kept(H),
    /// A frame that was not shown, for it lies in memory of the reader's own.
    Copied(CopiedFrame<C>),
    /// No frame, but a place that came home empty: the port has no use for it any more.
    Returned(C),
}

impl<H, C> Taken<H, C> {
    /// Whether something was there.
    pub const fn found(&self) -> bool {
        !matches!(self, Self::Empty)
    }
}
