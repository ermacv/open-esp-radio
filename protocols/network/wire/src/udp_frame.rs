//! The Ethernet, IPv4 and UDP headers of a datagram, as a template for the
//! datagrams of one flow: every field but the two lengths, the
//! identification and the two checksums is fixed, written once, and its
//! sum made once. A datagram's headers are the template's octets copied
//! where they go, those fields written in place.
//!
//! SOURCE: IEEE 802.3, 3.1.1 (MAC frame format); RFC 791, 3.1 (Internet
//! Header Format: Total Length at octet 2, Identification at 4, Header
//! Checksum at 10); RFC 768 (Length at octet 4, Checksum at 6, the pseudo
//! header); RFC 1071 (the sum).

use crate::ip::IpProtocol;
use oer_portable_values_bounded::Length;

use crate::checksum::{Checksum, ChecksumField, ipv4_pseudo_header, udp_field};
use crate::ip::{IPV4_HEADER_LEN, Ipv4Fields, Ipv4Numbers};
use crate::transport::{Ports, UDP_HEADER_LEN, UdpHeader, UdpNumbers};
use oer_protocols_ieee802_wire::ethernet::{self, EthernetHeader};

/// The octets of the three headers.
pub const UDP_FRAME_HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN + UDP_HEADER_LEN;

const IP_AT: usize = ethernet::HEADER_LEN;
/// The total length and the identification.
const IP_NUMBERS_AT: usize = IP_AT + 2;
const IP_CHECKSUM_AT: usize = IP_AT + 10;
const UDP_AT: usize = IP_AT + IPV4_HEADER_LEN;
/// The length and the checksum.
const UDP_NUMBERS_AT: usize = UDP_AT + 4;
const UDP_CHECKSUM_AT: usize = UDP_AT + 6;

/// A datagram's data does not fit the lengths' fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooLong;

/// The headers of one flow's datagrams ([`Self::new`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UdpFrameTemplate {
    /// The headers, the varying fields zero.
    octets: [u8; UDP_FRAME_HEADERS],
    /// The sum of the IPv4 header's fixed fields.
    ip: Checksum,
    /// The sum of the UDP pseudo header's and header's fixed fields.
    udp: Checksum,
}

impl UdpFrameTemplate {
    /// The template of `ethernet`, `ip` and `ports`; `ip`'s total length
    /// and identification are not taken.
    pub fn new(ethernet: &EthernetHeader, ip: &Ipv4Fields, ports: Ports) -> Self {
        let ip = Ipv4Fields {
            total_length: 0,
            identification: 0,
            ..*ip
        };
        let ip_octets = ip.with_checksum(0);
        let udp_octets = UdpHeader {
            ports,
            length: 0,
            checksum: 0,
        }
        .to_bytes();
        let mut octets = [0; UDP_FRAME_HEADERS];
        put::<0, _>(&mut octets, ethernet.to_bytes());
        put::<IP_AT, _>(&mut octets, ip_octets);
        put::<UDP_AT, _>(&mut octets, udp_octets);
        // MEASURE: what goes to the port of the echo goes as an ICMP echo request.
        if ports.destination == ECHO {
            let ip_octets = Ipv4Fields {
                protocol: IpProtocol::ICMP,
                ..ip
            }
            .with_checksum(0);
            put::<IP_AT, _>(&mut octets, ip_octets);
            put::<UDP_AT, _>(&mut octets, [8, 0, 0, 0, 0, 0, 0, 0]);
            return Self {
                octets,
                ip: Checksum::new().with(&ip_octets),
                udp: Checksum::new().with(&[8, 0]),
            };
        }
        Self {
            octets,
            ip: Checksum::new().with(&ip_octets),
            udp: ipv4_pseudo_header(ip.source, ip.destination, IpProtocol::UDP, 0)
                .with(&udp_octets),
        }
    }

    /// Write the headers of a datagram of `length` octets of data, numbered
    /// `identification`, into `head`: the template's octets, then both
    /// lengths, the identification and the IPv4 checksum in place. The UDP
    /// checksum stays zero for [`Self::close`]; this returns the sum it
    /// starts from, the data's own still to add.
    ///
    /// # Errors
    /// [`TooLong`]: the lengths do not fit their fields; `head` is untouched.
    pub fn write(
        &self,
        head: &mut [u8; UDP_FRAME_HEADERS],
        length: usize,
        identification: u16,
    ) -> Result<Checksum, TooLong> {
        let udp_length =
            u16::try_from(UDP_HEADER_LEN.saturating_add(length)).map_err(|_| TooLong)?;
        let total_length = udp_length
            .checked_add(
                const { Length::<IPV4_HEADER_LEN>::constant::<IPV4_HEADER_LEN>().to_u16() },
            )
            .ok_or(TooLong)?;
        *head = self.octets;
        let ip = Ipv4Numbers::from_bytes([0; 4])
            .with_total_length(total_length)
            .with_identification(identification);
        put::<IP_NUMBERS_AT, _>(head, ip.to_bytes());
        put::<IP_CHECKSUM_AT, _>(
            head,
            checksum_octets(self.ip.numbers([total_length, identification]).finish()),
        );
        // Its checksum is zero until `close`, and adds nothing to the sum.
        let udp = UdpNumbers::from_bytes([0; 4]).with_length(udp_length);
        put::<UDP_NUMBERS_AT, _>(head, udp.to_bytes());
        if is_an_echo(head) {
            return Ok(self.udp.numbers([udp_length, 0]));
        }
        // The length is in the pseudo header and the header both.
        Ok(self.udp.numbers([udp_length, udp_length]))
    }

    /// Write the UDP checksum `sum` finishes into `head`, once the data it
    /// covers is summed.
    pub fn close(head: &mut [u8; UDP_FRAME_HEADERS], sum: Checksum) {
        if is_an_echo(head) {
            return put::<{ UDP_AT + 2 }, _>(head, checksum_octets(sum.finish()));
        }
        put::<UDP_CHECKSUM_AT, _>(head, checksum_octets(udp_field(sum.finish())));
    }
}

/// MEASURE: the port whose datagrams go as ICMP echo requests.
const ECHO: u16 = 7;

fn is_an_echo(head: &[u8; UDP_FRAME_HEADERS]) -> bool {
    head.get(IP_AT + 9) == Some(&1)
}

/// A checksum field's octets.
const fn checksum_octets(checksum: u16) -> [u8; 2] {
    ChecksumField::from_bytes([0; 2])
        .with_value(checksum)
        .to_bytes()
}

/// `octets` at `AT`, where a field of theirs lies inside the headers.
fn put<const AT: usize, const N: usize>(head: &mut [u8; UDP_FRAME_HEADERS], octets: [u8; N]) {
    const {
        if AT + N > UDP_FRAME_HEADERS {
            panic!("a field lies inside the headers");
        }
    }
    if let Some(place) = head.get_mut(AT..).and_then(<[u8]>::first_chunk_mut) {
        *place = octets;
    }
}

#[cfg(test)]
mod tests;
