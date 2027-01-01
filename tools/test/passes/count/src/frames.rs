//! The frames of the other side: what a station, or an access point, puts on the air for the radio that is counted.

use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{Arp, Operation, PACKET_LEN};
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::dhcp::{CLIENT_PORT, SERVER_PORT};
use oer_protocols_network_wire::icmp::{Echo, IcmpCode, MessageType};
use oer_protocols_network_wire::ip::{DsField, IpProtocol, Ipv4Fields, Ipv4Header};
use oer_protocols_network_wire::transport::Ports;
use oer_protocols_network_wire::udp_frame::{UDP_FRAME_HEADERS, UdpFrameTemplate};

/// The port of the other side.
pub(crate) const ITS_PORT: u16 = 9;
/// The octets of an Ethernet header.
const ETHERNET: usize = 14;
/// Those of the headers of IPv4 and UDP.
pub(crate) const UDP_HEADERS: usize = UDP_FRAME_HEADERS - ETHERNET;
/// Those of the header of an echo.
const ECHO: usize = 8;

/// The two ends of a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Ends {
    /// Our addresses, of the radio and of the network, and those of the station.
    pub(crate) own: [u8; 6],
    pub(crate) own_ip: [u8; 4],
    pub(crate) station: [u8; 6],
    pub(crate) station_ip: [u8; 4],
    /// The port of our socket.
    pub(crate) port: u16,
    pub(crate) way: Way,
}

/// Which way the frame goes in its network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Way {
    /// A client's, to its access point.
    ToTheSystem,
    /// An access point's, to its client.
    FromTheSystem,
}

impl Ends {
    fn fields(&self, protocol: IpProtocol, total_length: u16) -> Ipv4Fields {
        Ipv4Fields {
            services: DsField::from_bytes([0]),
            total_length,
            identification: 0,
            time_to_live: 64,
            protocol,
            source: Ipv4Address::new(self.station_ip),
            destination: Ipv4Address::new(self.own_ip),
        }
    }

    /// A datagram for our socket of so many octets, as a packet of IPv4; none that is longer than one may be.
    pub(crate) fn datagram(&self, octets: usize) -> Option<Vec<u8>> {
        let ports = Ports {
            source: ITS_PORT,
            destination: self.port,
        };
        self.udp((self.station_ip, self.own_ip), ports, &vec![5; octets])
    }

    /// `text` between two addresses and `ports`, as a packet of IPv4; none that is longer than one may be.
    pub(crate) fn udp(
        &self,
        (from, to): ([u8; 4], [u8; 4]),
        ports: Ports,
        text: &[u8],
    ) -> Option<Vec<u8>> {
        let template = UdpFrameTemplate::new(
            &EthernetHeader {
                destination: Eui48::new(self.own),
                source: Eui48::new(self.station),
                ether_type: EtherType::IPV4,
            },
            &Ipv4Fields {
                source: Ipv4Address::new(from),
                destination: Ipv4Address::new(to),
                ..self.fields(IpProtocol::UDP, 0)
            },
            ports,
        );
        let mut frame = [&[0; UDP_FRAME_HEADERS][..], text].concat();
        let (head, text) = frame.split_first_chunk_mut::<UDP_FRAME_HEADERS>()?;
        let sum = template.write(head, text.len(), 1).ok()?;
        UdpFrameTemplate::close(head, sum.with(text));
        Some(frame.split_off(ETHERNET))
    }

    /// The answer to `packet` of ARP, if that asks for the station's address.
    pub(crate) fn resolves(&self, packet: &[u8]) -> Option<Vec<u8>> {
        let asked = Arp::parse(packet).ok()??;
        let its = Ipv4Address::new(self.station_ip);
        if asked.operation != Operation::Request || asked.target_protocol != its {
            return None;
        }
        let answer = Arp {
            operation: Operation::Reply,
            sender_hardware: Eui48::new(self.station),
            sender_protocol: its,
            target_hardware: asked.sender_hardware,
            target_protocol: asked.sender_protocol,
        };
        let mut packet = vec![0; PACKET_LEN];
        answer.write(&mut packet).ok()?;
        Some(packet)
    }

    /// The request of an echo of so many octets, the `sequence`th.
    pub(crate) fn echo(&self, octets: usize, sequence: u16) -> Option<Vec<u8>> {
        let data = vec![7; octets];
        let request = Echo {
            kind: MessageType::Echo,
            code: IcmpCode::ECHO,
            checksum: 0,
            identifier: 1,
            sequence,
            data: &data,
        };
        let header = request.header(MessageType::Echo);
        let total = octets.checked_add(ECHO)?.checked_add(20)?;
        let fields = self.fields(IpProtocol::ICMP, u16::try_from(total).ok()?);
        Some([&fields.to_bytes()[..], &header, &data].concat())
    }

    /// What the sum of a segment of TCP of so many octets begins with.
    pub(crate) fn pseudo_header(&self, octets: u16) -> Checksum {
        let fields = self.fields(IpProtocol::TCP, 0);
        ipv4_pseudo_header(fields.source, fields.destination, fields.protocol, octets)
    }

    /// `segment` of TCP as a packet of IPv4; none that is longer than one may be.
    pub(crate) fn segment(&self, segment: &[u8]) -> Option<Vec<u8>> {
        let total = u16::try_from(segment.len().checked_add(20)?).ok()?;
        let fields = self.fields(IpProtocol::TCP, total);
        Some([&fields.to_bytes()[..], segment].concat())
    }

    /// The header of a frame of the station's for us, whose first octets are `control`.
    fn header(&self, control: [u8; 2], number: u16, to: Option<[u8; 6]>) -> Vec<u8> {
        let mut frame = vec![control[0], control[1], 0, 0];
        // Who goes on with it stands first, and the last is where it goes to, or comes from, behind the access point.
        let last = match self.way {
            Way::ToTheSystem => to.unwrap_or(self.own),
            Way::FromTheSystem => self.station,
        };
        for address in [self.own, self.station, last] {
            frame.extend(address);
        }
        frame.extend((number << 4).to_le_bytes());
        frame
    }

    /// A frame of QoS Data of TID 0 with `packet` of IPv4, by its `number`.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.2.4.1 and 9.3.2.1, and IEEE Std 802-2024, 9.2, for the LLC and SNAP header.
    pub(crate) fn data(&self, number: u16, packet: &[u8]) -> Vec<u8> {
        self.data_of(number, EtherType::IPV4, packet)
    }

    /// As [`Self::data`], with `packet` of `ether_type`. One of IPv4 for everyone is for everyone behind the access point too.
    pub(crate) fn data_of(&self, number: u16, ether_type: EtherType, packet: &[u8]) -> Vec<u8> {
        let is_for_all = ether_type == EtherType::IPV4 && packet.get(16..20) == Some(&[255; 4]);
        self.framed(number, ether_type, packet, is_for_all.then_some([255; 6]))
    }

    /// As [`Self::data`], for the station `to` behind the access point.
    pub(crate) fn data_to(&self, number: u16, packet: &[u8], to: [u8; 6]) -> Vec<u8> {
        self.framed(number, EtherType::IPV4, packet, Some(to))
    }

    fn framed(
        &self,
        number: u16,
        ether_type: EtherType,
        packet: &[u8],
        to: Option<[u8; 6]>,
    ) -> Vec<u8> {
        let control = match self.way {
            Way::ToTheSystem => [0x88, 0x01],
            Way::FromTheSystem => [0x88, 0x02],
        };
        let mut frame = self.header(control, number, to);
        frame.extend([0, 0]);
        frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend(ether_type.octets());
        frame.extend(packet);
        frame
    }

    /// A client's word that it sleeps, or does no more: a QoS Null by its `number`.
    pub(crate) fn power(&self, sleeps: bool, number: u16) -> Vec<u8> {
        let mut frame = self.header([0xc8, if sleeps { 0x11 } else { 0x01 }], number, None);
        frame.extend([0, 0]);
        frame
    }
}

/// The first octets of a frame: of a beacon, of data for the group, and of data with QoS.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1.
pub(crate) const BEACON: u8 = 0x80;
pub(crate) const DATA: u8 = 0x08;
pub(crate) const QOS_DATA: u8 = 0x88;

/// What a frame of ours carries, as far as a scenario asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Carries<'f> {
    /// A datagram of UDP or a message of ICMP.
    Datagram,
    /// A packet with a segment of TCP.
    Segment(&'f [u8]),
    /// A packet with a message of a lease.
    Lease(&'f [u8]),
    /// One of ARP.
    Resolution(&'f [u8]),
    /// What no step is about.
    Other,
}

/// Whether `packet` of UDP is to a server of leases or to a client of one.
fn is_of_a_lease(packet: &[u8]) -> bool {
    let to = packet.get(UDP_HEADERS.saturating_sub(6)..UDP_HEADERS.saturating_sub(4));
    [SERVER_PORT, CLIENT_PORT]
        .iter()
        .any(|port| to == Some(&port.to_be_bytes()))
}

/// What `frame`, one of data that we put on the air, carries: none where it is not of one packet in the open. One for the group
/// is none of QoS.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.1 (Protected Frame), 9.2.4.5 (A-MSDU Present, bit 7) and 9.3.2.1.
pub(crate) fn carries(frame: &[u8]) -> Option<Carries<'_>> {
    const SNAP: usize = 8;
    let (header, is_one) = match *frame.first()? {
        QOS_DATA => (26, frame.get(24)? & 0x80 == 0),
        _ => (24, true),
    };
    let is_plain = frame.get(1)? & 0x40 == 0 && is_one;
    let (snap, packet) = frame.get(header..)?.split_at_checked(SNAP)?;
    if !is_plain || snap.get(..6)? != [0xaa, 0xaa, 3, 0, 0, 0] {
        return None;
    }
    if snap.get(6..)? == EtherType::ARP.octets() {
        return Some(Carries::Resolution(packet.get(..PACKET_LEN)?));
    }
    if snap.get(6..)? != EtherType::IPV4.octets() {
        return Some(Carries::Other);
    }
    // A buffer is longer than what goes, whose length the packet says.
    let total = usize::from(u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]));
    let packet = packet.get(..total)?;
    Some(match Ipv4Header::parse(packet).ok()?.protocol() {
        IpProtocol::TCP => Carries::Segment(packet),
        IpProtocol::UDP if is_of_a_lease(packet) => Carries::Lease(packet),
        _ => Carries::Datagram,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_network_wire::checksum::Checksum;

    const ENDS: Ends = Ends {
        own: [2, 0, 0, 0, 0, 1],
        own_ip: [192, 0, 2, 1],
        station: [2, 0, 0, 0, 1, 3],
        station_ip: [192, 0, 2, 5],
        port: 7,
        way: Way::ToTheSystem,
    };

    /// An echo is one that its reader takes: both checksums hold, and its data are as many as were asked for.
    #[test]
    fn an_echo_is_a_packet_that_is_read() {
        let packet = ENDS.echo(56, 3).unwrap();
        assert!(Checksum::new().with(&packet[..20]).verifies());
        assert!(Checksum::new().with(&packet[20..]).verifies());
        let echo = Echo::parse(&packet[20..]).unwrap();
        assert_eq!(
            (echo.kind, echo.sequence, echo.data.len()),
            (MessageType::Echo, 3, 56)
        );
        assert_eq!(packet[12..20], [192, 0, 2, 5, 192, 0, 2, 1]);
    }

    /// The addresses of a frame by its way: a client's goes to its access point for it, an access point's comes of it.
    #[test]
    fn a_frame_has_its_addresses_by_its_way() {
        let of = |way| Ends { way, ..ENDS }.data(5, &[9]);
        let up = of(Way::ToTheSystem);
        assert_eq!(up[..2], [0x88, 0x01]);
        assert_eq!(
            (&up[4..10], &up[10..16], &up[16..22]),
            (&ENDS.own[..], &ENDS.station[..], &ENDS.own[..])
        );
        assert_eq!(up[22..24], [0x50, 0]);
        let down = of(Way::FromTheSystem);
        assert_eq!((down[1], &down[16..22]), (0x02, &ENDS.station[..]));
        assert_eq!(*down.last().unwrap(), 9);
    }

    /// By the packet alone, whatever lies behind it in its buffer; one that is protected is not read.
    #[test]
    fn a_frame_of_ours_is_told_by_its_packet() {
        let datagram = [ENDS.data(5, &ENDS.datagram(8).unwrap()), vec![9; 40]].concat();
        assert_eq!(carries(&datagram), Some(Carries::Datagram));
        let packet = ENDS.segment(&[1, 2, 3]).unwrap();
        let segment = [ENDS.data(6, &packet), vec![9; 40]].concat();
        assert_eq!(carries(&segment), Some(Carries::Segment(&packet)));
        let mut protected = datagram;
        protected[1] |= 0x40;
        assert_eq!(carries(&protected), None);
        assert_eq!(carries(&segment[..40]), None);
    }

    /// Who asks for the station's address is told it, and who asks for another is not.
    #[test]
    fn the_station_tells_its_own_address_alone() {
        let asks = |of: [u8; 4]| {
            let arp = Arp {
                operation: Operation::Request,
                sender_hardware: Eui48::new(ENDS.own),
                sender_protocol: Ipv4Address::new(ENDS.own_ip),
                target_hardware: Eui48::ZERO,
                target_protocol: Ipv4Address::new(of),
            };
            let mut packet = vec![0; PACKET_LEN];
            arp.write(&mut packet).unwrap();
            packet
        };
        let answer = ENDS.resolves(&asks(ENDS.station_ip)).unwrap();
        let answer = Arp::parse(&answer).unwrap().unwrap();
        assert_eq!(answer.sender_hardware, Eui48::new(ENDS.station));
        assert_eq!(answer.target_protocol, Ipv4Address::new(ENDS.own_ip));
        assert_eq!(ENDS.resolves(&asks([192, 0, 2, 77])), None);
        let frame = ENDS.data_of(1, EtherType::ARP, &asks(ENDS.station_ip));
        assert!(matches!(carries(&frame), Some(Carries::Resolution(_))));
    }

    /// What is for everyone is so behind the access point too, and it is told of a lease by its port.
    #[test]
    fn a_word_for_everyone_goes_to_everyone() {
        let ports = Ports {
            source: CLIENT_PORT,
            destination: SERVER_PORT,
        };
        let packet = ENDS.udp(([0; 4], [255; 4]), ports, &[1, 2]).unwrap();
        let frame = ENDS.data(1, &packet);
        assert_eq!(
            (&frame[4..10], &frame[16..22]),
            (&ENDS.own[..], &[255; 6][..])
        );
        assert_eq!(carries(&frame), Some(Carries::Lease(&packet)));
    }

    #[test]
    fn a_datagram_that_no_packet_holds_is_none() {
        assert_eq!(ENDS.datagram(1_472).unwrap().len(), 1_500);
        assert!(ENDS.datagram(70_000).is_none());
    }
}
