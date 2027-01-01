//! The one interface of this core and its IPv4 addressing.

use crate::dhcp::server::{NoServer, Server};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;

/// An interface's identity, and how it gets its address. `S` is its DHCP
/// server, if it may have one: [`NoServer`] by default, which has no value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interface<S = NoServer> {
    pub(crate) station: Station,
    pub(crate) addressing: Addressing<S>,
}

/// An interface's own station on its link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Station {
    pub(crate) hardware: Eui48,
    pub(crate) mtu: Mtu,
    pub(crate) age: Age,
}

/// How long a datagram or an echo reply may wait for a buffer of the port, since it was accepted: a
/// policy of the composition's, one an interface.
///
/// One for a neighbor that sleeps waits as long as that besides ([`FramePort::sleeps`]), for its
/// buffer can come once the neighbor has woken. Behind it
/// it ends [`Outcome::Expired`], whatever it waited for: a link that is down, a priority that the
/// port never lends for, a queue ahead of it. An access point's is longer than the time between two
/// of its DTIM beacons, which a frame to a group waits for.
///
/// A connection's bytes have no age: their bound is the connection's own.
///
/// [`FramePort::sleeps`]: oer_protocols_network_contracts_ethernet::FramePort::sleeps
/// [`Outcome::Expired`]: crate::Outcome::Expired
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Age(Duration);

impl Age {
    /// `longest`, or `None` if it is no time at all.
    #[must_use]
    pub const fn new(longest: Duration) -> Option<Self> {
        if longest.as_micros() == 0 {
            None
        } else {
            Some(Self(longest))
        }
    }

    pub(crate) const fn get(self) -> Duration {
        self.0
    }
}

/// How an interface gets its address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Addressing<S> {
    /// Its owner gave it.
    Static(Ipv4),
    /// Its owner gave it, and a DHCP server leases others of its network.
    Serving(S),
    /// The core's DHCP client leases it; `seed` starts the client's
    /// transaction identifiers and retransmission jitter.
    Dhcp { seed: u64 },
}

/// One IPv4 address on the interface's network, its prefix and its gateway.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv4 {
    address: Ipv4Address,
    prefix: PrefixLength,
    gateway: Option<Ipv4Address>,
}

/// How many leading bits of an IPv4 address name its network.
pub type PrefixLength = Length<32>;

/// The longest datagram an interface sends: its link's MTU. A constant of the
/// composition's, made where it is a constant.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Mtu(u16);

impl Mtu {
    /// Of an Ethernet, 1 500 octets: the longest there is, for every port of a network takes the
    /// frames of one.
    pub const ETHERNET: Self = Self(1500);

    /// The datagram that every host takes whole, 576 octets (RFC 791, 3.1; RFC 2131, 2).
    pub(crate) const EVERY_HOSTS: Self = Self(576);

    /// `octets`, or `None` if they do not carry the least datagram every module
    /// forwards whole, 68 octets (RFC 791, 3.2), or are more than [`Self::ETHERNET`].
    #[must_use]
    pub const fn new(octets: u16) -> Option<Self> {
        if octets < 68 || octets > Self::ETHERNET.0 {
            None
        } else {
            Some(Self(octets))
        }
    }

    pub(crate) const fn octets(self) -> u16 {
        self.0
    }
}

/// An MTU over which a DHCP server's every reply is sent whole: the 576 octets that
/// each client takes (RFC 2131, 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServingMtu(Mtu);

impl ServingMtu {
    /// Over an Ethernet.
    pub const ETHERNET: Self = Self(Mtu::ETHERNET);

    /// `mtu`, or `None` if it is shorter than that.
    #[must_use]
    pub const fn new(mtu: Mtu) -> Option<Self> {
        if mtu.octets() < Mtu::EVERY_HOSTS.octets() {
            None
        } else {
            Some(Self(mtu))
        }
    }
}

/// An address that no interface has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ipv4Refused {
    /// The gateway does not lie on the interface's network.
    Gateway,
}

impl Ipv4 {
    /// # Errors
    /// [`Ipv4Refused`].
    pub const fn new(
        address: Ipv4Address,
        prefix: PrefixLength,
        gateway: Option<Ipv4Address>,
    ) -> Result<Self, Ipv4Refused> {
        let ipv4 = Self {
            address,
            prefix,
            gateway,
        };
        if let Some(gateway) = gateway
            && !ipv4.on_link(gateway)
        {
            return Err(Ipv4Refused::Gateway);
        }
        Ok(ipv4)
    }

    pub const fn address(&self) -> Ipv4Address {
        self.address
    }

    pub const fn prefix(&self) -> PrefixLength {
        self.prefix
    }

    pub const fn gateway(&self) -> Option<Ipv4Address> {
        self.gateway
    }

    /// The network's mask: the prefix's leading ones. A prefix of zero has
    /// none, as a shift by the whole width gives no bits.
    pub(crate) const fn mask(&self) -> Ipv4Address {
        let hosts = 32_u32.wrapping_sub(self.prefix.to_u32());
        Ipv4Address::from_bits(match u32::MAX.checked_shl(hosts) {
            Some(mask) => mask,
            None => 0,
        })
    }

    /// The bits of `address` that name a host of the network.
    const fn host_of(&self, address: Ipv4Address) -> u32 {
        address.bits() & self.most_host()
    }

    /// The host's bits, each one: the last of the network's numbers.
    const fn most_host(&self) -> u32 {
        !self.mask().bits()
    }

    pub(crate) const fn on_link(&self, address: Ipv4Address) -> bool {
        (address.bits() ^ self.address.bits()) & self.mask().bits() == 0
    }

    /// The network's own broadcast address. Prefixes of 31 and 32 bits have
    /// none, RFC 3021.
    pub(crate) const fn is_directed_broadcast(&self, address: Ipv4Address) -> bool {
        self.most_host() > 1 && self.on_link(address) && self.host_of(address) == self.most_host()
    }

    /// The network's own number, all host bits zero, RFC 1122, 3.2.1.3 (b),
    /// for prefixes with host bits to spare, RFC 3021.
    pub(crate) const fn is_network(&self, address: Ipv4Address) -> bool {
        self.most_host() > 1 && self.on_link(address) && self.host_of(address) == 0
    }

    /// The neighbor a datagram to the host `address` goes through; `None` when no
    /// route leads there, and for what is no host's address: a router would be
    /// given what RFC 1122, 3.2.1.3 keeps off the wire.
    pub(crate) fn next_hop(&self, address: Ipv4Address) -> Option<Ipv4Address> {
        if !is_unicast(address) || self.is_network(address) {
            None
        } else if self.on_link(address) {
            Some(address)
        } else {
            self.gateway
        }
    }
}

impl<S> Interface<S> {
    /// An interface whose address its owner gives.
    pub const fn new(hardware: Eui48, address: Ipv4, mtu: Mtu, age: Age) -> Self {
        Self {
            addressing: Addressing::Static(address),
            station: Station { hardware, mtu, age },
        }
    }

    /// An interface whose address the core's DHCP client leases, RFC 2131.
    /// `seed` is drawn by the image, from its entropy: it starts the client's
    /// transaction identifiers and retransmission jitter.
    pub const fn dhcp(hardware: Eui48, mtu: Mtu, age: Age, seed: u64) -> Self {
        Self {
            station: Station { hardware, mtu, age },
            addressing: Addressing::Dhcp { seed },
        }
    }
}

impl<'m> Interface<Server<'m>> {
    /// An interface with the address `server`'s terms give it, whose clients
    /// lease theirs from `server`, RFC 2131.
    pub const fn serving(hardware: Eui48, mtu: ServingMtu, age: Age, server: Server<'m>) -> Self {
        let ServingMtu(mtu) = mtu;
        Self {
            station: Station { hardware, mtu, age },
            addressing: Addressing::Serving(server),
        }
    }
}

/// Whether `address` may be a host's own: not this network's zero address,
/// not a broadcast, loopback, multicast or reserved one, RFC 1122, 3.2.1.3,
/// and RFC 5771 for multicast.
pub(crate) const fn is_unicast(address: Ipv4Address) -> bool {
    let [first, ..] = address.octets();
    first != 0 && first != 127 && first < 224
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ipv4(prefix: usize) -> Ipv4 {
        let prefix = PrefixLength::new(prefix).unwrap();
        Ipv4::new(Ipv4Address::new([192, 0, 2, 5]), prefix, None).unwrap()
    }

    #[test]
    fn a_network_has_its_own_number_and_broadcast_only_with_host_bits_to_spare() {
        for (prefix, host, network, broadcast) in [
            (24, 0, true, false),
            (24, 255, false, true),
            (24, 4, false, false),
            (30, 4, true, false),
            (30, 7, false, true),
            (30, 6, false, false),
            // Another network's number and broadcast.
            (30, 0, false, false),
            (30, 3, false, false),
            (31, 4, false, false),
            (31, 5, false, false),
            (32, 5, false, false),
        ] {
            let address = Ipv4Address::new([192, 0, 2, host]);
            let ipv4 = ipv4(prefix);
            assert_eq!(ipv4.is_network(address), network, "{host}/{prefix}");
            assert_eq!(
                ipv4.is_directed_broadcast(address),
                broadcast,
                "{host}/{prefix}"
            );
        }
    }
}
