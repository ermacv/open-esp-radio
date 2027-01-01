//! The frames of the other side: what a station, or an access point, puts on the air for the radio that is counted.

use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::{Checksum, ipv4_pseudo_header};
use oer_protocols_network_wire::icmp::{Echo, IcmpCode, MessageType};
use oer_protocols_network_wire::ip::{DsField, IpProtocol, Ipv4Fields, Ipv4Header};
use oer_protocols_network_wire::transport::Ports;
use oer_protocols_network_wire::udp_frame::{UDP_FRAME_HEADERS, UdpFrameTemplate};

/// The port of the other side.
pub(crate) const ITS_PORT: u16 = 9;
/// The octets of an Ethernet header.
const ETHERNET: usize = 14;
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
        let template = UdpFrameTemplate::new(
            &EthernetHeader {
                destination: Eui48::new(self.own),
                source: Eui48::new(self.station),
                ether_type: EtherType::IPV4,
            },
            &self.fields(IpProtocol::UDP, 0),
            Ports {
                source: ITS_PORT,
                destination: self.port,
            },
        );
        let mut frame = vec![5; UDP_FRAME_HEADERS.checked_add(octets)?];
        let (head, text) = frame.split_first_chunk_mut::<UDP_FRAME_HEADERS>()?;
        let sum = template.write(head, octets, 1).ok()?;
        UdpFrameTemplate::close(head, sum.with(text));
        Some(frame.split_off(ETHERNET))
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
    fn header(&self, control: [u8; 2], number: u16) -> Vec<u8> {
        let mut frame = vec![control[0], control[1], 0, 0];
        // Who goes on with it stands first, and the last is where it goes to, or comes from, behind the access point.
        let last = match self.way {
            Way::ToTheSystem => self.own,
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
        let control = match self.way {
            Way::ToTheSystem => [0x88, 0x01],
            Way::FromTheSystem => [0x88, 0x02],
        };
        let mut frame = self.header(control, number);
        frame.extend([0, 0]);
        frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend(EtherType::IPV4.octets());
        frame.extend(packet);
        frame
    }

    /// A client's word that it sleeps, or does no more: a QoS Null by its `number`.
    pub(crate) fn power(&self, sleeps: bool, number: u16) -> Vec<u8> {
        let mut frame = self.header([0xc8, if sleeps { 0x11 } else { 0x01 }], number);
        frame.extend([0, 0]);
        frame
    }
}

/// What a frame of ours carries, as far as a scenario asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Carries<'f> {
    /// A datagram of UDP or a message of ICMP.
    Datagram,
    /// A packet with a segment of TCP.
    Segment(&'f [u8]),
    /// What no step is about: a request for an address.
    Other,
}

/// What `frame`, one of QoS Data that we put on the air, carries: none where it is not of one packet in the open.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.1 (Protected Frame), 9.2.4.5 (A-MSDU Present, bit 7) and 9.3.2.1.
pub(crate) fn carries(frame: &[u8]) -> Option<Carries<'_>> {
    const QOS_DATA: usize = 26;
    const SNAP: usize = 8;
    let is_plain = frame.get(1)? & 0x40 == 0 && frame.get(24)? & 0x80 == 0;
    let (snap, packet) = frame.get(QOS_DATA..)?.split_at_checked(SNAP)?;
    if !is_plain || snap.get(..6)? != [0xaa, 0xaa, 3, 0, 0, 0] {
        return None;
    }
    if snap.get(6..)? != EtherType::IPV4.octets() {
        return Some(Carries::Other);
    }
    // A buffer is longer than what goes, whose length the packet says.
    let total = usize::from(u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]));
    let packet = packet.get(..total)?;
    Some(match Ipv4Header::parse(packet).ok()?.protocol() {
        IpProtocol::TCP => Carries::Segment(packet),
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

    #[test]
    fn a_datagram_that_no_packet_holds_is_none() {
        assert_eq!(ENDS.datagram(1_472).unwrap().len(), 1_500);
        assert!(ENDS.datagram(70_000).is_none());
    }
}
