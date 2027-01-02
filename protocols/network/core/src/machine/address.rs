//! The interface's address, who holds it, and the link below it.

use oer_protocols_network_wire::address::Ipv4Address;

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_protocols_network_contracts_ethernet::{LinkSnapshot, LinkState};

use crate::block::Pool;
use crate::dhcp::server::Serves;
use crate::dhcp::{Client, Destination, DhcpState, Lease};
use crate::dns::Looks;
use crate::echo::IcmpDrop;
use crate::groups::Hears;
use crate::interface::Ipv4;
use crate::tcp::table::Streams;

use super::sockets::Outcome;
use super::{Core, NetEvent};

/// Whether a link of the port came or went since it was looked at last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkNews {
    AsBefore,
    Changed,
}

/// The interface's address, and who holds it.
#[derive(Debug)]
pub(super) enum Address<S> {
    /// Its owner's.
    Given(Ipv4),
    /// Its owner's, beside the server that leases others of its network.
    Serving(S),
    /// The DHCP client's, once it has a lease.
    Dhcp(Client),
}

impl<S: Serves> Address<S> {
    /// The limited broadcast address, or the network's own.
    pub(super) fn is_broadcast(&self, address: Ipv4Address) -> bool {
        address == Ipv4Address::BROADCAST
            || self
                .ipv4()
                .is_some_and(|ipv4| ipv4.is_directed_broadcast(address))
    }

    /// The address in use.
    pub(super) fn ipv4(&self) -> Option<Ipv4> {
        match self {
            Self::Given(ipv4) => Some(*ipv4),
            Self::Serving(server) => Some(*server.ipv4()),
            Self::Dhcp(client) => client.lease().map(|lease| lease.ipv4),
        }
    }

    pub(super) const fn client(&self) -> Option<&Client> {
        match self {
            Self::Given(_) | Self::Serving(_) => None,
            Self::Dhcp(client) => Some(client),
        }
    }

    pub(super) const fn client_mut(&mut self) -> Option<&mut Client> {
        match self {
            Self::Given(_) | Self::Serving(_) => None,
            Self::Dhcp(client) => Some(client),
        }
    }

    pub(super) const fn server(&self) -> Option<&S> {
        match self {
            Self::Given(_) | Self::Dhcp(_) => None,
            Self::Serving(server) => Some(server),
        }
    }

    pub(super) const fn server_mut(&mut self) -> Option<&mut S> {
        match self {
            Self::Given(_) | Self::Dhcp(_) => None,
            Self::Serving(server) => Some(server),
        }
    }

    /// The neighbor the DHCP client's owed unicast goes through.
    pub(super) fn dhcp_hop(&self) -> Option<Ipv4Address> {
        let client = self.client()?;
        client.owed()?;
        match client.destination() {
            Destination::Broadcast => None,
            Destination::Server(server) => self.ipv4()?.next_hop(server),
        }
    }
}

/// How an interface's address is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressState {
    /// Given by its owner.
    Given(Ipv4),
    /// Leased by the DHCP client, which stands here.
    Dhcp(DhcpState),
}

/// What a socket's sends meet: the interface's address and how it is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Configuration {
    pub address: AddressState,
    /// Moves at every change of the address in use.
    pub version: u32,
    /// The port's link as the core last observed it: an application that
    /// waits for an address over an up link, or for that link's loss, reads
    /// both from one publication.
    pub link: LinkSnapshot,
}

impl Configuration {
    /// The address in use, if any.
    pub fn ipv4(&self) -> Option<Ipv4> {
        match self.address {
            AddressState::Given(ipv4) => Some(ipv4),
            AddressState::Dhcp(state) => state.lease().map(|lease| lease.ipv4),
        }
    }

    /// The lease that holds the address, with a DHCP client.
    pub fn lease(&self) -> Option<Lease> {
        match self.address {
            AddressState::Given(_) => None,
            AddressState::Dhcp(state) => state.lease().copied(),
        }
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// The interface's address now, how it is held, and its version.
    pub fn configuration(&self) -> Configuration {
        Configuration {
            address: match &self.address {
                Address::Given(ipv4) => AddressState::Given(*ipv4),
                Address::Serving(server) => AddressState::Given(*server.ipv4()),
                Address::Dhcp(client) => AddressState::Dhcp(client.state()),
            },
            version: self.version,
            link: self.link,
        }
    }

    /// A wrapping count that moves whenever [`Self::configuration`] may have
    /// changed: an address, a lease's times, the client's state, the link.
    pub const fn configuration_changes(&self) -> u32 {
        self.configuration_changes
    }

    /// A wrapping count that moves whenever the interface's address, prefix
    /// or gateway changes, or the address goes: work accepted under an
    /// earlier one ends [`Outcome::Readdressed`].
    pub const fn address_version(&self) -> u32 {
        self.version
    }

    pub(super) fn configured(&mut self) {
        self.configuration_changes = self.configuration_changes.wrapping_add(1);
    }

    /// The address in use was `before`. Another now moves the version: every
    /// running datagram and echo reply ends [`Outcome::Readdressed`] with its
    /// block home, every neighbor and owed ARP reply is forgotten, as they
    /// were for the old network, and sockets stay open: they hold a port on
    /// the interface, not an address.
    pub(super) fn readdressed(
        &mut self,
        before: Option<Ipv4>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        if self.address.ipv4() == before {
            return;
        }
        self.version = self.version.wrapping_add(1);
        for socket in &mut self.sockets {
            socket.places.end_all(Outcome::Readdressed, pool);
        }
        self.echoes.take_all(|owed| {
            pool.give(owed.block);
            report(events, || NetEvent::Icmp(IcmpDrop::Readdressed));
        });
        self.neighbors.forget();
        if let Some(ipv4) = self.address.ipv4() {
            self.tcp.readdressed(&ipv4, pool);
        }
        self.names.readdressed();
        self.replies.clear();
        self.neighbors_moved();
    }

    /// The port's link at `now`. A link that comes up anew, at another
    /// epoch, may be another network's: it starts the DHCP client's next
    /// exchange, and nobody is known to be where they were, the router
    /// neither, though its address may be the same there. What waits for a
    /// neighbor asks for it once more, and ends as ever if nobody answers.
    /// One that goes down stops the client's messages until it is up.
    ///
    /// It says whether a link of the port came or went, this one or a client's of an access point.
    pub fn link(&mut self, now: Instant, link: LinkSnapshot) -> LinkNews {
        let news = self.link_news(link);
        let was = core::mem::replace(&mut self.link, link);
        if (link.state, link.epoch) == (was.state, was.epoch) {
            return news;
        }
        if link.state == LinkState::Up {
            self.neighbors.on_another_link(now);
            self.groups.on_another_link(&mut self.serial);
            self.replies.clear();
            self.neighbors_moved();
        }
        if let Some(client) = self.address.client_mut() {
            match link.state {
                LinkState::Up => client.link_up(now, link.epoch, &mut self.serial),
                LinkState::Down => client.link_down(),
            }
            // The message that it owed is gone with the link, and its server's neighbor is
            // asked for it no more.
            self.forget_unneeded();
        }
        self.configured();
        news
    }

    /// Whether `link` says of a link that came or went since [`Self::link`].
    pub(crate) fn link_news(&self, link: LinkSnapshot) -> LinkNews {
        if link == self.link {
            LinkNews::AsBefore
        } else {
            LinkNews::Changed
        }
    }

    /// The address a send may use at `now`: none past its lease's end, even
    /// before a tick has taken it away, RFC 2131, 4.4.5.
    pub(super) fn usable(&self, now: Instant) -> Option<Ipv4> {
        self.address.ipv4().filter(|_| {
            !self
                .address
                .client()
                .is_some_and(|client| client.expired(now))
        })
    }

    /// The address a frame goes out from: 0 before the interface has one.
    pub(super) fn source(&self) -> Ipv4Address {
        self.address
            .ipv4()
            .map_or(Ipv4Address::UNSPECIFIED, |ipv4| ipv4.address())
    }

    /// The limited broadcast address, or the network's own.
    pub(super) fn is_broadcast(&self, address: Ipv4Address) -> bool {
        self.address.is_broadcast(address)
    }
}
