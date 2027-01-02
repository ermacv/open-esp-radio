//! IPv4 and IPv6 header fields.
//!
//! SOURCE: RFC 791, 3.1 (Internet Header Format); RFC 8200, 3 (IPv6 Header
//! Format); RFC 2474, 3 (Differentiated Services Field). Options and
//! extension headers are not interpreted; checksums are not checked.

use oer_portable_values_wire::Reader;
use oer_portable_values_wire::octet_code;

use crate::address::{Ipv4Address, Ipv6Address};

const IPV4_MIN_LEN: usize = 20;
/// Length of an IPv4 header with no options.
pub const IPV4_HEADER_LEN: usize = IPV4_MIN_LEN;
/// Length of an IPv4 header whose one option has routers look at the packet.
pub const ALERTING_HEADER_LEN: usize = IPV4_HEADER_LEN + ROUTER_ALERT.len();
/// The option: its type, its length, and zero, by which every router looks. SOURCE: RFC 2113, 2.1.
const ROUTER_ALERT: [u8; 4] = [OPTION_ROUTER_ALERT, 4, 0, 0];
const OPTION_ROUTER_ALERT: u8 = 148;
/// Options of one octet. SOURCE: RFC 791, 3.1.
const OPTION_END: u8 = 0;
const OPTION_NONE: u8 = 1;
const IPV6_LEN: usize = 40;

/// A header that cannot be the version it claims.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IpError {
    /// Fewer octets than the fixed header.
    Truncated,
    /// The Version field names another version.
    Version,
    /// IPv4's Internet Header Length is below five words or past the total
    /// length.
    HeaderLength,
    /// The total (IPv4) or payload (IPv6) length runs past the octets given.
    Length,
    /// A later fragment: its first octets are no payload's front.
    Fragment,
}

octet_code! { "oer_protocols_network_wire::ip";
    /// What an IP packet carries: IPv4's Protocol and IPv6's Next Header, any
    /// octet, some of them named.
    ///
    /// SOURCE: IANA Assigned Internet Protocol Numbers.
    IpProtocol {
        /// Internet Control Message Protocol.
        ICMP = 1,
        /// Internet Group Management Protocol.
        IGMP = 2,
        /// Transmission Control Protocol.
        TCP = 6,
        /// User Datagram Protocol.
        UDP = 17,
    }
}

/// The fields of an IPv4 header with no options, Don't Fragment set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv4Fields {
    pub services: DsField,
    pub total_length: u16,
    pub identification: u16,
    pub time_to_live: u8,
    pub protocol: IpProtocol,
    pub source: Ipv4Address,
    pub destination: Ipv4Address,
}

impl Ipv4Fields {
    /// The header's octets, with its checksum.
    pub fn to_bytes(&self) -> [u8; IPV4_HEADER_LEN] {
        let checksum = crate::checksum::Checksum::new()
            .with(&self.with_checksum(0))
            .finish();
        self.with_checksum(checksum)
    }

    /// The header's octets, and behind them the option that has routers look at the packet: six words, which the total
    /// length has.
    ///
    /// SOURCE: RFC 2113, 2.1.
    pub fn to_bytes_alerting(&self) -> [u8; ALERTING_HEADER_LEN] {
        let whole = |checksum| {
            let mut header = [0; ALERTING_HEADER_LEN];
            if let Some(fixed) = header.first_chunk_mut() {
                *fixed = self.fixed([0x46], checksum);
            }
            if let Some(option) = header.last_chunk_mut() {
                *option = ROUTER_ALERT;
            }
            header
        };
        let sum = crate::checksum::Checksum::new().with(&whole(0)).finish();
        whole(sum)
    }

    /// The header's octets, with `checksum` in its field.
    pub(crate) fn with_checksum(&self, checksum: u16) -> [u8; IPV4_HEADER_LEN] {
        // Version 4, five words.
        self.fixed([0x45], checksum)
    }

    /// The fixed part of a header, whose version and length are `first`.
    fn fixed(&self, first: [u8; 1], checksum: u16) -> [u8; IPV4_HEADER_LEN] {
        let [version_ihl] = Ipv4VersionIhl::from_bytes(first).to_bytes();
        let [services] = self.services.to_bytes();
        let [
            length_high,
            length_low,
            identification_high,
            identification_low,
        ] = Ipv4Numbers::from_bytes([0; 4])
            .with_total_length(self.total_length)
            .with_identification(self.identification)
            .to_bytes();
        let [flags_high, flags_low] = Ipv4Fragment::from_bytes([0, 0])
            .with_dont_fragment(true)
            .to_bytes();
        let [time_to_live, protocol, checksum_high, checksum_low] =
            Ipv4Carriage::from_bytes([0; 4])
                .with_time_to_live(self.time_to_live)
                .with_protocol(self.protocol.value())
                .with_checksum(checksum)
                .to_bytes();
        let [source0, source1, source2, source3] = self.source.octets();
        let [destination0, destination1, destination2, destination3] = self.destination.octets();
        [
            version_ihl,
            services,
            length_high,
            length_low,
            identification_high,
            identification_low,
            flags_high,
            flags_low,
            time_to_live,
            protocol,
            checksum_high,
            checksum_low,
            source0,
            source1,
            source2,
            source3,
            destination0,
            destination1,
            destination2,
            destination3,
        ]
    }
}

/// Valid six-bit IPv4/IPv6 Differentiated Services Code Point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dscp(oer_portable_values_bounded::bits::U8<6>);

impl Dscp {
    pub const fn new(value: u8) -> Option<Self> {
        match oer_portable_values_bounded::bits::U8::new(value) {
            Ok(value) => Some(Self(value)),
            Err(_) => None,
        }
    }

    pub const fn value(self) -> u8 {
        self.0.get()
    }

    /// The codepoint a Differentiated Services field carries.
    pub const fn from_field(value: oer_portable_values_bounded::bits::U8<6>) -> Self {
        Self(value)
    }

    /// The field that carries this codepoint, with no ECN.
    pub const fn field(self) -> DsField {
        DsField::from_bytes([0]).with_dscp(self.0)
    }

    /// The three most significant bits: the Class Selector codepoint.
    ///
    /// SOURCE: RFC 2474, 4.2.2 (Class Selector Codepoints).
    pub const fn class_selector(self) -> u8 {
        DsField::from_bytes([0]).with_dscp(self.0).class_selector()
    }
}

oer_portable_values_wire::bitfield! {
    /// IPv4's first octet: version and Internet Header Length.
    /// SOURCE: RFC 791, 3.1 (Internet Header Format).
    pub struct Ipv4VersionIhl[1] (little) {
        pub ihl, with_ihl: u8 = 0..4;
        pub version, with_version: u8 = 4..8;
    }
}

oer_portable_values_wire::bitfield! {
    /// Differentiated Services field, also carried by IPv6 Traffic Class.
    /// SOURCE: RFC 2474, 3 (Differentiated Services Field).
    pub struct DsField[1] (little) {
        /// SOURCE: RFC 3168, 5 (Explicit Congestion Notification in IP).
        pub ecn, with_ecn: u8 = 0..2;
        pub dscp, with_dscp: (u8) = 2..8;
        /// Three DSCP MSBs used by the default priority mapping.
        /// SOURCE: RFC 2474, 4.2.2 (Class Selector Codepoints).
        pub class_selector, with_class_selector: u8 = 5..8, view;
    }
}

oer_portable_values_wire::bitfield! {
    /// IPv4 Flags and Fragment Offset.
    /// SOURCE: RFC 791, 3.1 (Internet Header Format).
    pub struct Ipv4Fragment[2] (big) {
        pub offset, with_offset: u16 = 0..13;
        pub more_fragments, with_more_fragments: bool = 13..14;
        pub dont_fragment, with_dont_fragment: bool = 14..15;
        pub reserved, with_reserved: bool = 15..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// First two IPv6 header octets, including the complete Traffic Class.
    /// SOURCE: RFC 8200, 3 (IPv6 Header Format).
    pub struct Ipv6HeaderPrefix[2] (big) {
        pub flow_label_high, with_flow_label_high: u8 = 0..4;
        pub traffic_class, with_traffic_class: {u8} = 4..12;
        pub version, with_version: u8 = 12..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// IPv4's Total Length and Identification.
    /// SOURCE: RFC 791, 3.1 (Internet Header Format).
    pub(crate) struct Ipv4Numbers[4] (big) {
        pub(crate) total_length, with_total_length: {u16} = 16..32;
        pub(crate) identification, with_identification: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// IPv4's Time to Live, Protocol and Header Checksum.
    /// SOURCE: RFC 791, 3.1 (Internet Header Format).
    struct Ipv4Carriage[4] (big) {
        time_to_live, with_time_to_live: {u8} = 24..32;
        protocol, with_protocol: {u8} = 16..24;
        checksum, with_checksum: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// IPv6's Payload Length, Next Header and Hop Limit.
    /// SOURCE: RFC 8200, 3 (IPv6 Header Format).
    struct Ipv6Carriage[4] (big) {
        payload_length, with_payload_length: {u16} = 16..32;
        next_header, with_next_header: {u8} = 8..16;
        hop_limit, with_hop_limit: {u8} = 0..8;
    }
}

/// The front of an IPv4 packet that somebody quotes: its end may be missing,
/// and its length says nothing of what is here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv4Quote<'a> {
    pub protocol: IpProtocol,
    pub source: Ipv4Address,
    pub destination: Ipv4Address,
    /// What is quoted of the payload, from its first octet.
    pub payload: &'a [u8],
}

impl<'a> Ipv4Quote<'a> {
    /// The packet at the front of `quoted`.
    ///
    /// # Errors
    /// [`IpError`]: no IPv4 header, or a cut one; or a later fragment, whose
    /// payload does not begin here.
    pub fn parse(quoted: &'a [u8]) -> Result<Self, IpError> {
        let mut reader = Reader::new(quoted);
        let truncated = |_| IpError::Truncated;
        let [version_ihl, _, _, _, _, _] = reader.read().map_err(truncated)?;
        let fragment = Ipv4Fragment::from_bytes(reader.read().map_err(truncated)?);
        let carriage = Ipv4Carriage::from_bytes(reader.read().map_err(truncated)?);
        let source = Ipv4Address::read(&mut reader).map_err(truncated)?;
        let destination = Ipv4Address::read(&mut reader).map_err(truncated)?;
        let version_ihl = Ipv4VersionIhl::from_bytes([version_ihl]);
        if version_ihl.version() != 4 {
            return Err(IpError::Version);
        }
        let options = usize::from(version_ihl.ihl())
            .checked_mul(4)
            .and_then(|header| header.checked_sub(IPV4_MIN_LEN))
            .ok_or(IpError::HeaderLength)?;
        if fragment.offset() != 0 {
            return Err(IpError::Fragment);
        }
        Ok(Self {
            protocol: IpProtocol::new(carriage.protocol()),
            source,
            destination,
            payload: reader
                .remaining()
                .get(options..)
                .ok_or(IpError::Truncated)?,
        })
    }
}

/// A checked IPv4 header over the caller's packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv4Header<'a> {
    services: DsField,
    fragment: Ipv4Fragment,
    protocol: IpProtocol,
    source: Ipv4Address,
    destination: Ipv4Address,
    payload: &'a [u8],
}

impl<'a> Ipv4Header<'a> {
    /// Length of the header without options.
    pub const MIN_LEN: usize = IPV4_MIN_LEN;

    /// Check the header at the front of `packet`: version 4, a header length
    /// of at least five words within a total length within `packet`.
    pub fn parse(packet: &'a [u8]) -> Result<Self, IpError> {
        let mut reader = Reader::new(packet);
        let fixed = reader
            .read::<{ IPV4_MIN_LEN - 2 * Ipv4Address::LEN }>()
            .map_err(|_| IpError::Truncated)?;
        let source = Ipv4Address::read(&mut reader).map_err(|_| IpError::Truncated)?;
        let destination = Ipv4Address::read(&mut reader).map_err(|_| IpError::Truncated)?;
        let [
            version_ihl,
            services,
            length_high,
            length_low,
            identification_high,
            identification_low,
            fragment_high,
            fragment_low,
            time_to_live,
            protocol,
            checksum_high,
            checksum_low,
        ] = fixed;
        let version_ihl = Ipv4VersionIhl::from_bytes([version_ihl]);
        if version_ihl.version() != 4 {
            return Err(IpError::Version);
        }
        let header_len = usize::from(version_ihl.ihl())
            .checked_mul(4)
            .ok_or(IpError::HeaderLength)?;
        let numbers = Ipv4Numbers::from_bytes([
            length_high,
            length_low,
            identification_high,
            identification_low,
        ]);
        let carriage =
            Ipv4Carriage::from_bytes([time_to_live, protocol, checksum_high, checksum_low]);
        let total_len = usize::from(numbers.total_length());
        if header_len < Self::MIN_LEN || header_len > total_len {
            return Err(IpError::HeaderLength);
        }
        let payload = packet
            .get(..total_len)
            .ok_or(IpError::Length)?
            .get(header_len..)
            .ok_or(IpError::HeaderLength)?;
        Ok(Self {
            services: DsField::from_bytes([services]),
            fragment: Ipv4Fragment::from_bytes([fragment_high, fragment_low]),
            protocol: IpProtocol::new(carriage.protocol()),
            source,
            destination,
            payload,
        })
    }

    /// Whether the header of `packet` has the option by which routers look at it. Apart from [`Self::parse`]: one protocol
    /// asks for it.
    ///
    /// SOURCE: RFC 791, 3.1 (Options); RFC 2113, 2.1.
    pub fn alerts_routers(packet: &[u8]) -> bool {
        let Some([first, ..]) = packet.first_chunk::<1>() else {
            return false;
        };
        let words = usize::from(Ipv4VersionIhl::from_bytes([*first]).ihl());
        let mut options = packet
            .get(IPV4_MIN_LEN..words.saturating_mul(4))
            .unwrap_or(&[]);
        // Each turn takes an octet at the least, or it is the last.
        while let [kind, rest @ ..] = options {
            options = match (*kind, rest) {
                (OPTION_ROUTER_ALERT, _) => return true,
                (OPTION_END, _) => return false,
                (OPTION_NONE, rest) => rest,
                (_, [length, ..]) if *length >= 2 => {
                    options.get(usize::from(*length)..).unwrap_or(&[])
                }
                _ => return false,
            };
        }
        false
    }

    pub const fn services(&self) -> DsField {
        self.services
    }

    pub const fn dscp(&self) -> Dscp {
        Dscp::from_field(self.services.dscp())
    }

    pub const fn protocol(&self) -> IpProtocol {
        self.protocol
    }

    /// The Source Address.
    pub const fn source(&self) -> Ipv4Address {
        self.source
    }

    /// The Destination Address.
    pub const fn destination(&self) -> Ipv4Address {
        self.destination
    }

    /// Whether this packet is a fragment: a later one, or the first of
    /// several.
    pub const fn is_fragment(&self) -> bool {
        self.fragment.more_fragments() || self.fragment.offset() != 0
    }

    /// The octets after the header, within the total length.
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

/// A checked IPv6 fixed header over the caller's packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv6Header<'a> {
    prefix: Ipv6HeaderPrefix,
    next_header: IpProtocol,
    source: Ipv6Address,
    destination: Ipv6Address,
    payload: &'a [u8],
}

impl<'a> Ipv6Header<'a> {
    /// Length of the fixed header.
    pub const LEN: usize = IPV6_LEN;

    /// Check the fixed header at the front of `packet`: version 6 and a
    /// payload length within `packet`.
    pub fn parse(packet: &'a [u8]) -> Result<Self, IpError> {
        let mut reader = Reader::new(packet);
        let fixed = reader
            .read::<{ IPV6_LEN - 2 * Ipv6Address::LEN }>()
            .map_err(|_| IpError::Truncated)?;
        let source = Ipv6Address::read(&mut reader).map_err(|_| IpError::Truncated)?;
        let destination = Ipv6Address::read(&mut reader).map_err(|_| IpError::Truncated)?;
        let [
            first,
            second,
            _,
            _,
            length_high,
            length_low,
            next_header,
            hop_limit,
        ] = fixed;
        let prefix = Ipv6HeaderPrefix::from_bytes([first, second]);
        if prefix.version() != 6 {
            return Err(IpError::Version);
        }
        let carriage = Ipv6Carriage::from_bytes([length_high, length_low, next_header, hop_limit]);
        let payload_len = usize::from(carriage.payload_length());
        let payload = reader.take(payload_len).map_err(|_| IpError::Length)?;
        Ok(Self {
            prefix,
            next_header: IpProtocol::new(carriage.next_header()),
            source,
            destination,
            payload,
        })
    }

    pub const fn traffic_class(&self) -> DsField {
        DsField::from_bytes([self.prefix.traffic_class()])
    }

    pub const fn dscp(&self) -> Dscp {
        Dscp::from_field(self.traffic_class().dscp())
    }

    /// The Next Header field; extension headers are not followed.
    pub const fn next_header(&self) -> IpProtocol {
        self.next_header
    }

    /// The Source Address.
    pub const fn source(&self) -> Ipv6Address {
        self.source
    }

    /// The Destination Address.
    pub const fn destination(&self) -> Ipv6Address {
        self.destination
    }

    /// The octets after the fixed header, within the payload length.
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

#[cfg(test)]
mod tests;
