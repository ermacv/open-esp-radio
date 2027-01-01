//! TCP: connections, and what they keep of the streams they send and
//! receive, in the pool's blocks.
//!
//! SOURCE: RFC 9293; what else each module follows, it names.
//!
//! DEPARTURE: RFC 9293, 3.9.2.1 (MUST-51 to MUST-53), has an application give a
//! connection a source route, and the route of a SYN that came with one turned
//! for the answers. Ours have none, and one that came is not read: RFC 7126,
//! 4.3 and 4.4, has such packets dropped on the way. The owner's word,
//! 2027-01-02.

use core::num::NonZeroU16;
use oer_portable_values_bounded::Length;

use oer_portable_time_values::Duration;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;
use oer_protocols_network_wire::tcp::{SequenceNumber, Span, Way};
use oer_protocols_network_wire::transport::Ports;

use crate::machine::Remote;

pub(crate) mod connection;
mod flight;
pub(crate) mod noted;
mod rack;
mod receive;
mod reno;
mod rto;
mod secret;
mod send;
mod sending;
pub(crate) mod table;

pub use connection::{Delivery, Trouble};
pub use receive::{BadChecksum, Dropped, Entered, NoBlock, ReceiveStore, ReceivedText};
pub use secret::Secret;
pub use send::{GiveRefusal, SendStore};
pub use table::{
    Accepted, ConnectRefused, ConnectionId, ConnectionStorage, Connections, Connects, End,
    FirstListener, Holds, ListenOptions, ListenRefused, ListenerId, NoConnections, NoTcp, NotEnded,
    Opened, Progress, Read, Stored, Streams, WriteRefusal, WriteRefused, claim_listening,
    claim_with_tcp,
};

/// The two ends of a connection: what names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pair {
    pub(crate) local: Ipv4Address,
    pub(crate) port: u16,
    pub(crate) remote: Remote,
}

impl Pair {
    /// The ports as our segments carry them.
    const fn ports(&self) -> Ports {
        Ports {
            source: self.port,
            destination: self.remote.port,
        }
    }
}

/// What an application chooses for one connection. None has a default here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionOptions {
    /// The priority of its packets (RFC 9293, 3.9.2.1, MUST-48).
    pub dscp: Dscp,
    pub coalesce: Coalesce,
    /// How long the peer may leave something of ours unacknowledged: R2 of
    /// RFC 9293, 3.8.3 (MUST-21), which recommends 100 seconds at least
    /// (SHLD-11).
    pub user_timeout: Duration,
    pub closed_window: ClosedWindow,
    pub keep_alive: KeepAlive,
}

/// Whether short texts wait to go together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coalesce {
    /// While something is unacknowledged, a text shorter than a segment
    /// waits (the Nagle algorithm: RFC 9293, 3.7.4, SHLD-7).
    WhileUnanswered,
    /// Never: each goes at once (MUST-17).
    Never,
}

/// How long a peer that answers may keep its window closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosedWindow {
    /// For ever, as RFC 9293, 3.8.6.1 (MUST-37) has it.
    Forever,
    /// For so long; then the connection ends [`Ending::Stalled`]. RFC 6429, 4
    /// calls an application's or a system's choice to do so compliant.
    For(Duration),
}

/// Whether a silent peer is asked if it lives while nothing of ours waits for it (RFC 9293, 3.8.4,
/// MAY-5). Off unless a connection asks for it (MUST-24, MUST-25).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum KeepAlive {
    #[default]
    Never,
    Asks(Asking),
}

/// When a silent peer is asked, and how often before it counts as gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Asking {
    after: Duration,
    every: Duration,
    times: u8,
}

impl Asking {
    /// Ask once nothing was heard for `after` (MUST-27; MUST-28 has two hours at least where the
    /// application says nothing), again each `every` without an answer, and end the connection
    /// [`Ending::TimedOut`] `every` after the last of `times`. `None` for a time that is none, or
    /// for fewer than two questions: one that has no answer says nothing (MUST-29).
    ///
    /// ```
    /// # use oer_portable_time_values::Duration;
    /// # use oer_protocols_network_core::{Asking, KeepAlive};
    /// const HOURLY: KeepAlive =
    ///     KeepAlive::Asks(Asking::new(Duration::from_secs(3600), Duration::from_secs(75), 9).unwrap());
    /// # let _ = HOURLY;
    /// ```
    #[must_use]
    pub const fn new(after: Duration, every: Duration, times: u8) -> Option<Self> {
        if after.is_zero() || every.is_zero() || times < 2 {
            None
        } else {
            Some(Self {
                after,
                every,
                times,
            })
        }
    }
}

/// How a connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ending {
    /// Both halves were closed, and each side has all of the other's.
    Finished,
    /// The peer reset it.
    Reset,
    /// The peer refused it, or a word from the way did for it: nobody listens
    /// there.
    Refused,
    /// The peer left something unanswered for longer than allowed.
    TimedOut,
    /// The peer answered and kept its window closed for longer than allowed.
    Stalled,
    /// No neighbor answered for its next hop while it opened; or the peer was
    /// silent for longer than allowed, and somebody on the way said since it was
    /// heard last that it is not reached.
    Unreachable,
    /// Its own application ended it.
    Aborted,
    /// The interface has another address now.
    AddressLost,
    /// The core's run ended.
    Retired,
}

/// How many blocks a connection's window may take: its holder keeps so many
/// for it. A table's own number is the most: one past it is that number.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct WindowBlocks(NonZeroU16);

impl WindowBlocks {
    pub const ONE: Self = Self(NonZeroU16::MIN);

    /// `blocks`, or `None` if that is none, or more than any window has.
    #[must_use]
    pub const fn new(blocks: usize) -> Option<Self> {
        match Length::<{ u16::MAX as usize }>::new(blocks) {
            Ok(blocks) => match NonZeroU16::new(blocks.to_u16()) {
                Some(blocks) => Some(Self(blocks)),
                None => None,
            },
            Err(_) => None,
        }
    }

    /// The blocks.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get() as usize
    }
}

/// What a composition chooses for all connections of one interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TcpTerms {
    delayed_ack: Duration,
    time_wait: Duration,
}

/// Terms that cannot be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TcpTermsRefused {
    /// An acknowledgement may not wait for half a second (RFC 9293, 3.8.6.3,
    /// MUST-40).
    DelayedAck,
}

impl TcpTerms {
    /// An acknowledgement of one segment waits `delayed_ack` for a second or
    /// for a text of ours; Linux 6.12 begins at 40 ms. A pair rests
    /// `time_wait` after an active close: two MSL, which RFC 9293, 3.4.2 and
    /// 3.6.1 make four minutes and Linux 60 seconds.
    ///
    /// # Errors
    /// [`TcpTermsRefused`].
    pub const fn new(delayed_ack: Duration, time_wait: Duration) -> Result<Self, TcpTermsRefused> {
        if !delayed_ack.is_shorter_than(Duration::from_millis(500)) {
            return Err(TcpTermsRefused::DelayedAck);
        }
        Ok(Self {
            delayed_ack,
            time_wait,
        })
    }

    const fn delayed_ack(&self) -> Duration {
        self.delayed_ack
    }

    const fn time_wait(&self) -> Duration {
        self.time_wait
    }
}

/// The octets of a store of `cells` blocks of `size` each: some, and less
/// than the largest window there is, so that any two numbers of one store
/// have an order. `None` otherwise.
/// SOURCE: RFC 7323, 2.3 (max window < 2^30).
const fn store_span(size: usize, cells: usize) -> Option<Span> {
    const MOST: usize = (1 << 30) - 1;
    match size.checked_mul(cells) {
        None | Some(0) => None,
        Some(octets) => match Length::<MOST>::new(octets) {
            Ok(octets) => Some(Span::of(octets)),
            Err(_) => None,
        },
    }
}

/// How many octets of a stream, since it opened: past any [`Span`], as a stream has no end to
/// its length. It stands for a number of the application's own.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StreamLength(u64);

impl StreamLength {
    /// None.
    pub const ZERO: Self = Self(0);

    /// This and `more` behind it. At 10 Gbit/s the integer is full after five centuries.
    #[must_use]
    pub(crate) fn saturating_and(self, more: Span) -> Self {
        Self(self.0.saturating_add(u64::from(more.get())))
    }

    /// The octets.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// How far `to` is past `from`, none if it is before it.
pub(crate) const fn span(from: SequenceNumber, to: SequenceNumber) -> Span {
    match from.to(to) {
        Way::Ahead(span) => span,
        Way::Behind => Span::ZERO,
    }
}

pub(crate) const fn earlier(one: SequenceNumber, other: SequenceNumber) -> SequenceNumber {
    match one.to(other) {
        Way::Ahead(_) => one,
        Way::Behind => other,
    }
}

pub(crate) const fn later(one: SequenceNumber, other: SequenceNumber) -> SequenceNumber {
    match one.to(other) {
        Way::Ahead(_) => other,
        Way::Behind => one,
    }
}

#[cfg(test)]
mod tests;
