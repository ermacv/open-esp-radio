//! Where the radio stands, as the parts of the engine read it: the way of a move between the
//! gate's closing and its opening is the installation's machine's, and what goes on the channel it
//! came to is said here.
//!
//! There is one gate and two interfaces. While the station is away the gate is open, and nothing of
//! the access point's may go through it: its part rests as a whole ([`Air::Away`]). From the switch
//! that the access point announced on it rests too, though the radio has not moved yet
//! ([`Air::Rests`]). A part that rests keeps what it has: no frame of it is attempted, no lesson is
//! drawn and no buffer lent for it, and what has a time of its own ends by that.

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_wire::ap::profile::ApChannel;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::tsf::Tbtt;

/// One stay of the radio on a channel, from an opening of the gate behind a move to the closing for
/// the next. It is the engine's alone, for what it writes itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stay(u32);

impl Stay {
    /// The one that a run begins with.
    pub const FIRST: Self = Self(0);

    /// The next one: 2^32 moves lie between two of one name.
    pub(super) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// On which channel a controller's frame goes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FrameGoes {
    /// On its interface's: while that is away it waits, until its time.
    #[default]
    Home,
    /// While the radio stands on this channel, for whomever it came there: a probe, or what is said
    /// to an access point of another channel. Until then it waits, and ends by its time, so it goes on
    /// no other one, whatever became of the move that it was laid for.
    On(Channel),
}

/// What a frame that lies is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LiesFor {
    /// What its order says.
    Order(FrameGoes),
    /// This stay alone, of what the engine wrote by what was true in it. Behind it the frame is over.
    Stay(Stay),
}

/// Where the radio is for an interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Air {
    /// On its channel.
    Here,
    /// On its channel yet, which the access point's BSS has left by its word: it says nothing, and
    /// hears.
    Rests,
    /// On another's: nobody of its peers hears it, and what is heard is not of them.
    Away,
}

/// What a part knows of the radio. One place writes it, for all parts of it
/// ([`super::Parts::radio_is`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Radio {
    pub(super) air: Air,
    pub(super) stay: Stay,
}

impl Radio {
    /// At its first start.
    pub(super) const HOME: Self = Self {
        air: Air::Here,
        stay: Stay::FIRST,
    };

    /// Whether a frame that goes so is over: its stay is.
    pub(super) fn is_over(self, goes: LiesFor) -> bool {
        match goes {
            LiesFor::Order(_) => false,
            LiesFor::Stay(stay) => stay != self.stay,
        }
    }

    /// Whether one that is not over goes now, over a port that runs on the channel `on`.
    pub(super) fn lets(self, goes: LiesFor, on: Channel) -> bool {
        match goes {
            LiesFor::Order(FrameGoes::Home) => self.air == Air::Here,
            LiesFor::Order(FrameGoes::On(channel)) => on.carries(channel),
            LiesFor::Stay(_) => true,
        }
    }
}

/// A switch that a BSS announced ([`super::Switches::At`]): what lets the radio move with it. The
/// engine alone makes one, and a later order or the BSS's end leaves it stale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Announced {
    pub(super) target: ApChannel,
    pub(super) at: Tbtt,
    pub(super) begins: Instant,
    /// Which order of the interface's it was.
    pub(super) order: u32,
}

impl Announced {
    /// The channel that the BSS goes to.
    pub const fn target(&self) -> ApChannel {
        self.target
    }

    /// When the new channel begins: from then on the BSS says nothing on the old one.
    pub const fn begins(&self) -> Instant {
        self.begins
    }
}

/// For whom the radio leaves its channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Leaves {
    /// For the station alone, which comes back.
    Station,
    /// For good: all that runs has the new channel, and no BSS does.
    Home,
    /// For a channel of the same primary, where it stays: who runs on that primary goes on, and hears its peers as
    /// before.
    Widens,
    /// For good, with the BSS that announced it.
    Bss(Announced),
    /// For nowhere: RF is closed for a while, for the station alone, and it stays on its channel.
    Sleep,
}

/// Whether somebody waits for the air, for whom a sleep of the radio ends or does not begin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WhoWaits {
    Nobody,
    Somebody,
}

/// Why the radio does not leave: nothing changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stays {
    /// The BSS that runs did not announce this: a later order took its place, the BSS is another, or
    /// none was announced.
    Unannounced,
    /// The BSS would leave its band, and a link does not outlive that: it stops and starts there.
    AnotherBand,
    /// A BSS of ours runs, whose clients may send at any time.
    Listens,
}

/// What the opening of the gate behind a move told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Arrived {
    /// The next target time of a BSS that runs and is on its channel.
    pub next_beacon: Option<Instant>,
}

/// Where the radio is as the gate opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arrival {
    /// On the channel that it left for.
    There(Leaves),
    /// On its channel again, behind an absence of the station's.
    Home,
    /// It never left: the stay goes on.
    Stayed,
}
