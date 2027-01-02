//! What may go next, before any frame of it exists: a demand, and the grant that chooses it.

use oer_protocols_ieee802_wire::Eui48;

use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_network_wire::ip::Dscp;

use crate::block::Tag;
use crate::neighbor::Holds;
use crate::serial::Serial;
use crate::tcp::connection::Cut;
use crate::tcp::table::Which;

use super::sockets::{Flow, FlowOf};

/// One piece of work. A serial never comes back, so a grant names this work
/// and no later work in its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Work {
    Reply {
        serial: Serial,
    },
    Request {
        neighbor: RowIndex,
        serial: Serial,
    },
    Datagram {
        socket: RowIndex,
        place: RowIndex,
        serial: Serial,
        /// While what its demand found of the next hop holds: none for a
        /// broadcast. The station address found goes with the grant.
        found: Option<Holds>,
    },
    /// The DHCP client's owed message.
    Dhcp {
        serial: Serial,
    },
    /// What the DHCP server owes: a reply, or a probe's request.
    Leasing {
        serial: Serial,
    },
    /// An echo reply owed.
    Echo {
        serial: Serial,
        /// As a datagram's.
        found: Holds,
    },
    /// What the routers are told of the groups that are heard here.
    Membership {
        serial: Serial,
    },
    /// A question for the addresses of a name.
    Question {
        serial: Serial,
        /// As a datagram's.
        found: Holds,
    },
    /// A segment of a connection, or an answer to one of no connection.
    Segment {
        which: Which,
        /// As a datagram's; an answer goes to the station it was asked from.
        found: Option<Holds>,
    },
}

/// Work that is ready, before any frame of it exists. Its grant sends to the
/// station address the core found, so what its reader sees cannot be
/// changed:
///
/// ```compile_fail,E0616
/// # use oer_protocols_network_core::Demand;
/// fn retarget<B>(demand: &mut Demand<B>) {
///     demand.peer = [0x02; 6];
/// }
/// ```
#[derive(Debug, Eq, PartialEq)]
pub struct Demand<B> {
    pub(super) work: Work,
    /// The station address it was found for: another is other work.
    pub(super) peer: Eui48,
    pub(super) dscp: Dscp,
    pub(super) brand: Tag<B>,
}

impl<B> Demand<B> {
    /// What is known of it.
    pub const fn ready(&self) -> Ready {
        let flow = self.flow();
        Ready {
            class: match flow {
                Some(_) => Class::Data,
                None => Class::Control,
            },
            peer: self.peer,
            flow,
            dscp: self.dscp,
        }
    }

    /// The station that its frame goes to, and the DSCP that its header has.
    pub(crate) const fn goes_to(&self) -> (Eui48, Dscp) {
        (self.peer, self.dscp)
    }

    /// Whose data it carries: a socket's or a connection's; none of control work.
    pub(crate) const fn flow(&self) -> Option<Flow> {
        match self.work {
            Work::Datagram { socket, .. } => Some(Flow::socket(socket)),
            Work::Segment {
                which:
                    Which::Of {
                        place,
                        cut: Cut::Piece(_),
                        ..
                    },
                ..
            } => Some(Flow(FlowOf::Connection(place))),
            Work::Segment { .. }
            | Work::Reply { .. }
            | Work::Request { .. }
            | Work::Dhcp { .. }
            | Work::Leasing { .. }
            | Work::Echo { .. }
            | Work::Membership { .. }
            | Work::Question { .. } => None,
        }
    }

    /// Choose this work.
    pub const fn grant(self) -> Grant<B> {
        Grant(self)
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
    /// The next hop's station address, whose budget this work spends.
    pub peer: Eui48,
    /// Whose it is; control work is the network's.
    pub flow: Option<Flow>,
    /// Its priority.
    pub dscp: Dscp,
}

/// The right to send one piece of work, and no other: the demand that was chosen.
#[derive(Debug, Eq, PartialEq)]
pub struct Grant<B>(pub(super) Demand<B>);

impl<B> Grant<B> {
    /// The work, as it was found.
    pub(crate) const fn demand(&self) -> &Demand<B> {
        &self.0
    }

    /// The station that its frame goes to, and the DSCP that its header has.
    pub(crate) const fn goes_to(&self) -> (Eui48, Dscp) {
        self.0.goes_to()
    }

    /// Whose data it carries.
    pub(crate) const fn flow(&self) -> Option<Flow> {
        self.0.flow()
    }

    /// The socket and the place of a datagram; none of other work.
    pub(crate) const fn datagram(&self) -> Option<(RowIndex, RowIndex)> {
        match self.0.work {
            Work::Datagram { socket, place, .. } => Some((socket, place)),
            _ => None,
        }
    }
}

/// One accepted work, unique for its brand's life: no two open works share
/// it, and a place's next work has another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkId {
    pub(super) serial: Serial,
    pub(super) place: RowIndex,
}

impl WorkId {
    /// The command place it runs in, among the `CREDITS` of its socket. Its serial tells it from the place's other
    /// works.
    pub fn place<const CREDITS: usize>(self) -> Index<CREDITS> {
        self.place.within()
    }
}

/// Why a producer did not fill a work's data. The work ends
/// [`Outcome::Declined`]: it did not go out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Declined {
    /// The data the work was declared for is gone or was overwritten: its
    /// source moved on.
    Stale,
    /// The producer cannot write its data into the region it was lent.
    Unwritable,
}
