//! The other side of a lease of DHCP: the server that a station asks, and the clients of an access point.
//!
//! The server offers and gives the one address that the station's network has in every scenario, for the time that the scenario
//! says, and says nothing of when to renew, so that is half of it. A client asks for an address, takes what is offered, and
//! renews what it has with the one that gave it. Neither repeats anything, for what they say always comes.
//!
//! SOURCE: RFC 2131, 3.1 and 4.3 (the messages and the server's answers), 4.4.1 and 4.4.5 (the client's), and Tables 3 and 5 (the
//! fields and options of each); RFC 2132 for the options.

use oer_portable_values_wire::Writer;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::{
    CLIENT_PORT, DhcpMessage, ElapsedSeconds, Fixed, Flags, HardwareType, MessageType, Op,
    OptionCode, SERVER_PORT, write_end, write_option,
};
use oer_protocols_network_wire::transport::Ports;

use crate::frames::{Ends, UDP_HEADERS};

const EVERYONE: [u8; 4] = [255; 4];
const NOBODY: [u8; 4] = [0; 4];
/// The mask of the scenarios' network.
const MASK: [u8; 4] = [255, 255, 255, 0];
/// Room for a message of either.
const MOST: usize = 548;

/// What the server answers the next request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Next {
    Gives,
    /// The address is not the station's any more.
    Refuses,
}

#[derive(Debug)]
pub(crate) struct Server {
    /// The seconds of a lease.
    lasts: u32,
    next: Next,
}

/// A client of ours.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Client {
    /// Its transaction.
    transaction: u32,
    address: Option<[u8; 4]>,
}

/// Who the other side is, by the role of the program.
#[derive(Debug)]
pub(crate) enum Leases {
    OfAServer(Server),
    OfClients(Vec<Client>),
}

/// What a message of ours has the other side do.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Heard {
    /// Its answer, as a packet.
    pub(crate) answer: Option<Vec<u8>>,
    /// Whether an address was given by it, by us or to us.
    pub(crate) is_given: bool,
}

/// A message, with the addresses that its packet has.
struct Message<'o> {
    from: [u8; 4],
    to: [u8; 4],
    fixed: Fixed,
    kind: MessageType,
    options: &'o [(OptionCode, &'o [u8])],
}

fn fixed(op: Op, transaction: u32, hardware: [u8; 6]) -> Fixed {
    let mut chaddr = [0; 16];
    if let Some(octets) = chaddr.first_chunk_mut() {
        *octets = hardware;
    }
    let nobody = Ipv4Address::new(NOBODY);
    Fixed {
        op,
        htype: HardwareType::ETHERNET,
        hlen: 6,
        hops: 0,
        xid: transaction,
        secs: ElapsedSeconds::ZERO,
        flags: Flags::from_bytes([0; 2]),
        ciaddr: nobody,
        yiaddr: nobody,
        siaddr: nobody,
        giaddr: nobody,
        chaddr,
    }
}

impl Message<'_> {
    /// As a packet of IPv4, to the port of whom it is for.
    fn packet(&self, ends: &Ends) -> Option<Vec<u8>> {
        let mut text = vec![0; MOST];
        let mut writer = Writer::new(&mut text);
        self.fixed.write(&mut writer).ok()?;
        let kind = [self.kind.encoding()];
        write_option(&mut writer, OptionCode::MESSAGE_TYPE, &kind).ok()?;
        for (code, data) in self.options {
            write_option(&mut writer, *code, data).ok()?;
        }
        write_end(&mut writer).ok()?;
        let left = writer.remaining();
        text.truncate(MOST.checked_sub(left)?);
        let (source, destination) = match self.fixed.op {
            Op::Reply => (SERVER_PORT, CLIENT_PORT),
            _ => (CLIENT_PORT, SERVER_PORT),
        };
        let ports = Ports {
            source,
            destination,
        };
        ends.udp((self.from, self.to), ports, &text)
    }
}

/// The message in `packet`, one of UDP.
fn message(packet: &[u8]) -> Result<(DhcpMessage<'_>, MessageType), &'static str> {
    let text = packet.get(UDP_HEADERS..).unwrap_or_default();
    let message = DhcpMessage::parse(text).map_err(|_| "a message of a lease is none")?;
    let kind = message.message_type();
    Ok((message, kind.ok_or("a message of a lease has a type")?))
}

impl Server {
    fn hears(&mut self, ends: &Ends, packet: &[u8]) -> Result<Heard, &'static str> {
        let (message, kind) = message(packet)?;
        let (kind, is_given) = match kind {
            MessageType::Discover => (MessageType::Offer, false),
            MessageType::Request => match core::mem::replace(&mut self.next, Next::Gives) {
                Next::Gives => (MessageType::Ack, true),
                Next::Refuses => (MessageType::Nak, false),
            },
            _ => return Err("a station asks for an address"),
        };
        let asked = message.fixed;
        let mut fixed = fixed(Op::Reply, asked.xid, ends.own);
        fixed.flags = asked.flags;
        let lasts = self.lasts.to_be_bytes();
        let server = (OptionCode::SERVER_IDENTIFIER, &ends.station_ip[..]);
        let terms = [
            server,
            (OptionCode::LEASE_TIME, &lasts[..]),
            (OptionCode::SUBNET_MASK, &MASK[..]),
            (OptionCode::ROUTER, &ends.station_ip[..]),
            (OptionCode::DOMAIN_NAME_SERVER, &ends.station_ip[..]),
        ];
        let (to, options) = if kind == MessageType::Nak {
            (EVERYONE, &terms[..1])
        } else {
            fixed.ciaddr = asked.ciaddr;
            fixed.yiaddr = Ipv4Address::new(ends.own_ip);
            let to = if asked.flags.broadcast() {
                EVERYONE
            } else {
                ends.own_ip
            };
            (to, &terms[..])
        };
        let answer = Message {
            from: ends.station_ip,
            to,
            fixed,
            kind,
            options,
        };
        let answer = answer.packet(ends).ok_or("an answer fits its message")?;
        Ok(Heard {
            answer: Some(answer),
            is_given,
        })
    }
}

impl Client {
    /// Its first word, by which it asks for an address anew.
    fn asks(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        self.transaction = self.transaction.wrapping_add(1);
        let message = Message {
            from: NOBODY,
            to: EVERYONE,
            fixed: fixed(Op::Request, self.transaction, ends.station),
            kind: MessageType::Discover,
            options: &[],
        };
        message.packet(ends)
    }

    /// Its word that it keeps what it has; none where it has nothing.
    fn renews(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        let address = self.address?;
        self.transaction = self.transaction.wrapping_add(1);
        let mut fixed = fixed(Op::Request, self.transaction, ends.station);
        fixed.ciaddr = Ipv4Address::new(address);
        let message = Message {
            from: address,
            to: ends.own_ip,
            fixed,
            kind: MessageType::Request,
            options: &[],
        };
        message.packet(ends)
    }

    fn hears(&mut self, ends: &Ends, packet: &[u8]) -> Result<Heard, &'static str> {
        let (message, kind) = message(packet)?;
        if message.fixed.xid != self.transaction {
            return Err("an answer is to what was asked last");
        }
        let offered = *message.fixed.yiaddr.as_octets();
        match kind {
            MessageType::Offer => {
                let request = Message {
                    from: NOBODY,
                    to: EVERYONE,
                    fixed: fixed(Op::Request, self.transaction, ends.station),
                    kind: MessageType::Request,
                    options: &[
                        (OptionCode::REQUESTED_ADDRESS, &offered),
                        (OptionCode::SERVER_IDENTIFIER, &ends.own_ip),
                    ],
                };
                Ok(Heard {
                    answer: request.packet(ends),
                    is_given: false,
                })
            }
            MessageType::Ack => {
                self.address = Some(offered);
                Ok(Heard {
                    answer: None,
                    is_given: true,
                })
            }
            _ => Err("the server refused a client"),
        }
    }
}

impl Leases {
    /// A server whose leases last so many seconds.
    pub(crate) const fn of_a_server(lasts: u32) -> Self {
        Self::OfAServer(Server {
            lasts,
            next: Next::Gives,
        })
    }

    pub(crate) fn of_clients(linked: u8) -> Self {
        Self::OfClients(vec![Client::default(); usize::from(linked)])
    }

    /// The server refuses what it is asked next.
    pub(crate) const fn refuses(&mut self) {
        if let Self::OfAServer(server) = self {
            server.next = Next::Refuses;
        }
    }

    fn client(&mut self, station: u8) -> Option<&mut Client> {
        match self {
            Self::OfClients(clients) => clients.get_mut(usize::from(station)),
            Self::OfAServer(_) => None,
        }
    }

    pub(crate) fn asks(&mut self, station: u8, ends: &Ends) -> Option<Vec<u8>> {
        self.client(station)?.asks(ends)
    }

    pub(crate) fn renews(&mut self, station: u8, ends: &Ends) -> Option<Vec<u8>> {
        self.client(station)?.renews(ends)
    }

    /// A packet of ours with a message comes to `station`, whose `ends` these are.
    ///
    /// # Errors
    ///
    /// It is none that a lease that goes well has.
    pub(crate) fn hears(
        &mut self,
        station: u8,
        ends: &Ends,
        packet: &[u8],
    ) -> Result<Heard, &'static str> {
        match self {
            Self::OfAServer(server) => server.hears(ends, packet),
            Self::OfClients(clients) => clients
                .get_mut(usize::from(station))
                .ok_or("a message is to no client")?
                .hears(ends, packet),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Way;

    const ENDS: Ends = Ends {
        own: [2, 0, 0, 0, 0, 1],
        own_ip: [192, 0, 2, 1],
        station: [2, 0, 0, 0, 1, 3],
        station_ip: [192, 0, 2, 5],
        port: 7,
        way: Way::ToTheSystem,
    };
    /// As the other side has them, whose own ends are the station's.
    const OF_THE_OTHER: Ends = Ends {
        own: ENDS.station,
        own_ip: ENDS.station_ip,
        station: ENDS.own,
        station_ip: ENDS.own_ip,
        ..ENDS
    };

    /// A client and a server come to a lease in four messages, and to its renewal in two: the one is the other's measure.
    #[test]
    fn a_client_and_a_server_come_to_a_lease_and_renew_it() {
        let mut clients = Leases::of_clients(1);
        let mut server = Leases::of_a_server(120);
        assert_eq!(clients.renews(0, &ENDS), None);
        let discover = clients.asks(0, &ENDS).unwrap();
        let offer = server.hears(0, &OF_THE_OTHER, &discover).unwrap();
        assert!(!offer.is_given);
        let request = clients.hears(0, &ENDS, &offer.answer.unwrap()).unwrap();
        assert!(!request.is_given);
        let ack = server
            .hears(0, &OF_THE_OTHER, &request.answer.unwrap())
            .unwrap();
        assert!(ack.is_given);
        let packet = ack.answer.unwrap();
        let (given, _) = message(&packet).unwrap();
        assert_eq!(
            given.option(OptionCode::LEASE_TIME),
            Some(&[0, 0, 0, 120][..])
        );
        let done = clients.hears(0, &ENDS, &packet).unwrap();
        assert_eq!((done.answer, done.is_given), (None, true));
        let renews = clients.renews(0, &ENDS).unwrap();
        assert_eq!(renews[12..20], [192, 0, 2, 5, 192, 0, 2, 1]);
        let again = server.hears(0, &OF_THE_OTHER, &renews).unwrap();
        assert!(again.is_given);
    }

    /// An address that is taken back is refused once; a client that is refused, or answered for another asking, fails.
    #[test]
    fn what_goes_wrong_in_a_lease_is_said() {
        let mut clients = Leases::of_clients(1);
        let mut server = Leases::of_a_server(120);
        let discover = clients.asks(0, &ENDS).unwrap();
        let offer = server.hears(0, &OF_THE_OTHER, &discover).unwrap();
        let offer = offer.answer.unwrap();
        let request = clients.hears(0, &ENDS, &offer).unwrap().answer.unwrap();
        server.refuses();
        let refused = server.hears(0, &OF_THE_OTHER, &request).unwrap();
        assert!(!refused.is_given);
        let nak = refused.answer.unwrap();
        let why = clients.hears(0, &ENDS, &nak).unwrap_err();
        assert_eq!(why, "the server refused a client");
        assert!(server.hears(0, &OF_THE_OTHER, &request).unwrap().is_given);
        clients.asks(0, &ENDS).unwrap();
        let why = clients.hears(0, &ENDS, &offer).unwrap_err();
        assert_eq!(why, "an answer is to what was asked last");
    }
}
