//! ICMPv4 echoes, and the messages that tell of a packet that did not arrive.
//!
//! SOURCE: RFC 792; RFC 1191, 4 (the next hop's MTU). A parse does not check
//! the checksum.

use oer_portable_values_wire::Reader;

use crate::checksum::Checksum;
use crate::ip::Ipv4Quote;
use oer_portable_values_wire::octet_code;

/// RFC 792: Type, Code, Checksum, Identifier and Sequence Number.
pub const ECHO_HEADER_LEN: usize = 8;

oer_portable_values_wire::bitfield! {
    /// The Type of an ICMP message this codec names.
    /// SOURCE: RFC 792 (each message's Type).
    pub enum MessageType: u8 {
        EchoReply = 0,
        DestinationUnreachable = 3,
        SourceQuench = 4,
        Echo = 8,
        TimeExceeded = 11,
        ParameterProblem = 12,
    }
}

octet_code! { "oer_protocols_network_wire::icmp";
    /// The Code of an ICMP message: any octet. What it says is its Type's.
    ///
    /// SOURCE: RFC 792 (Echo or Echo Reply Message, Code; Destination
    /// Unreachable Message, Code).
    IcmpCode {
        /// An echo's and an echo reply's.
        ECHO = 0,
        /// Of a destination: its protocol is not there.
        PROTOCOL_UNREACHABLE = 2,
        /// Of a destination: nobody has its port.
        PORT_UNREACHABLE = 3,
        /// Of a destination: the packet is too large for the way, and may not be
        /// cut.
        FRAGMENTATION_NEEDED = 4,
    }
}

oer_portable_values_wire::bitfield! {
    /// The header of an echo or echo reply.
    /// SOURCE: RFC 792 (Echo or Echo Reply Message).
    struct EchoHeader[8] (big) {
        kind, with_kind: {u8} = 56..64;
        code, with_code: {u8} = 48..56;
        checksum, with_checksum: {u16} = 32..48;
        identifier, with_identifier: {u16} = 16..32;
        sequence, with_sequence: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// The header of a message about a packet.
    /// SOURCE: RFC 792 (Destination Unreachable Message); RFC 1191, 4 (Router
    /// specification), for the next hop's MTU, which others leave 0.
    struct NoticeHeader[8] (big) {
        kind, with_kind: {u8} = 56..64;
        code, with_code: {u8} = 48..56;
        checksum, with_checksum: {u16} = 32..48;
        next_hop_mtu, with_next_hop_mtu: {u16} = 0..16;
    }
}

/// A message that cannot be what its reader looks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IcmpError {
    /// Fewer octets than its header.
    Truncated,
    /// The packet it quotes is none, or is cut before its header's end.
    Quote,
}

/// A message about a packet that did not arrive, over the caller's octets: a
/// Destination Unreachable, a Time Exceeded or a Parameter Problem.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Notice<'a> {
    pub kind: MessageType,
    pub code: IcmpCode,
    /// The largest packet the next hop takes, with
    /// [`IcmpCode::FRAGMENTATION_NEEDED`]: 0 if its sender did not say.
    pub next_hop_mtu: u16,
    /// The packet it is about, as far as it is quoted: eight octets of its
    /// payload at least (RFC 792).
    pub quote: Ipv4Quote<'a>,
}

impl<'a> Notice<'a> {
    /// The header at the front of `message`, and the packet behind it.
    ///
    /// # Errors
    /// [`IcmpError`].
    pub fn parse(message: &'a [u8]) -> Result<Self, IcmpError> {
        let mut reader = Reader::new(message);
        let header = NoticeHeader::from_bytes(reader.read().map_err(|_| IcmpError::Truncated)?);
        Ok(Self {
            kind: MessageType::from_encoding(header.kind()),
            code: IcmpCode::new(header.code()),
            next_hop_mtu: header.next_hop_mtu(),
            quote: Ipv4Quote::parse(reader.remaining()).map_err(|_| IcmpError::Quote)?,
        })
    }
}

/// An echo or echo reply over the caller's octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Echo<'a> {
    pub kind: MessageType,
    /// RFC 792: 0 for an echo.
    pub code: IcmpCode,
    pub checksum: u16,
    pub identifier: u16,
    pub sequence: u16,
    /// RFC 792: what an echo reply returns.
    pub data: &'a [u8],
}

impl<'a> Echo<'a> {
    /// The echo header at the front of `message`, and the data after it.
    ///
    /// # Errors
    /// [`IcmpError::Truncated`] below [`ECHO_HEADER_LEN`] octets.
    pub fn parse(message: &'a [u8]) -> Result<Self, IcmpError> {
        let mut reader = Reader::new(message);
        let header = EchoHeader::from_bytes(reader.read().map_err(|_| IcmpError::Truncated)?);
        Ok(Self {
            kind: MessageType::from_encoding(header.kind()),
            code: IcmpCode::new(header.code()),
            checksum: header.checksum(),
            identifier: header.identifier(),
            sequence: header.sequence(),
            data: reader.remaining(),
        })
    }

    /// The header of this message with `kind` and its checksum over the
    /// header and the same data, RFC 792 (Checksum).
    pub fn header(&self, kind: MessageType) -> [u8; ECHO_HEADER_LEN] {
        let header = EchoHeader::from_bytes([0; ECHO_HEADER_LEN])
            .with_kind(kind.encoding())
            .with_code(self.code.value())
            .with_identifier(self.identifier)
            .with_sequence(self.sequence);
        let checksum = Checksum::new()
            .with(&header.to_bytes())
            .with(self.data)
            .finish();
        header.with_checksum(checksum).to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An echo with identifier 17, sequence 7 and data "echo", checksummed.
    fn echo() -> [u8; 12] {
        let request = Echo {
            kind: MessageType::Echo,
            code: IcmpCode::ECHO,
            checksum: 0,
            identifier: 17,
            sequence: 7,
            data: b"echo",
        };
        let mut message = [0; 12];
        message[..8].copy_from_slice(&request.header(MessageType::Echo));
        message[8..].copy_from_slice(b"echo");
        message
    }

    #[test]
    fn an_echo_reads_its_fields_and_its_checksum_verifies() {
        let message = echo();
        assert_eq!(&message[..2], &[8, 0]);
        assert!(Checksum::new().with(&message).verifies());
        let parsed = Echo::parse(&message).unwrap();
        assert_eq!(parsed.kind, MessageType::Echo);
        assert_eq!((parsed.identifier, parsed.sequence), (17, 7));
        assert_eq!(parsed.data, b"echo");
    }

    #[test]
    fn a_reply_header_keeps_identity_and_data_under_a_new_checksum() {
        let message = echo();
        let parsed = Echo::parse(&message).unwrap();
        let header = parsed.header(MessageType::EchoReply);
        assert_eq!(header[0], 0);
        assert_eq!(&header[4..], &message[4..8]);
        assert!(Checksum::new().with(&header).with(parsed.data).verifies());
    }

    #[test]
    fn every_short_message_is_truncated() {
        let message = echo();
        for length in 0..ECHO_HEADER_LEN {
            assert_eq!(Echo::parse(&message[..length]), Err(IcmpError::Truncated));
        }
        assert_eq!(Echo::parse(&message[..8]).unwrap().data, b"");
    }

    /// A router's word of a packet from 192.0.2.1 to 198.51.100.7, with four
    /// octets of options, cut after the eight of its payload.
    fn notice() -> [u8; 40] {
        let mut message = [0; 40];
        message[..8].copy_from_slice(&[3, 4, 0, 0, 0, 0, 0x05, 0x8C]);
        message[8..32].copy_from_slice(&[
            0x46, 0, 0x05, 0xDC, 0, 9, 0x40, 0, 63, 6, 0, 0, 192, 0, 2, 1, 198, 51, 100, 7, 1, 1,
            1, 0,
        ]);
        message[32..].copy_from_slice(&[0xC0, 0, 0, 80, 1, 2, 3, 4]);
        message
    }

    #[test]
    fn a_notice_says_which_packet_and_how_large_it_may_be() {
        let message = notice();
        let read = Notice::parse(&message).unwrap();
        assert_eq!(read.kind, MessageType::DestinationUnreachable);
        assert_eq!(read.code, IcmpCode::FRAGMENTATION_NEEDED);
        assert_eq!(read.next_hop_mtu, 1420);
        assert_eq!(read.quote.protocol, crate::ip::IpProtocol::TCP);
        assert_eq!(read.quote.source.octets(), [192, 0, 2, 1]);
        assert_eq!(read.quote.destination.octets(), [198, 51, 100, 7]);
        assert_eq!(read.quote.payload, [0xC0, 0, 0, 80, 1, 2, 3, 4]);
    }

    #[test]
    fn a_notice_cut_anywhere_is_none() {
        let message = notice();
        for length in 0..message.len() {
            let cut = Notice::parse(&message[..length]);
            if length < 8 {
                assert_eq!(cut, Err(IcmpError::Truncated));
            } else if length < 32 {
                assert_eq!(cut, Err(IcmpError::Quote), "{length}");
            } else {
                assert_eq!(cut.unwrap().quote.payload.len(), length - 32);
            }
        }
        // Another version, a header of four words, and a later fragment, whose
        // first octets are no transport's header.
        for (at, octet) in [(8, 0x66), (8, 0x44), (15, 1)] {
            let mut wrong = message;
            wrong[at] = octet;
            assert_eq!(Notice::parse(&wrong), Err(IcmpError::Quote));
        }
    }
}
