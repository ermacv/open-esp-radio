extern crate std;

use std::{vec, vec::Vec};

use super::*;
use crate::address::Ipv4Address;
use crate::checksum::ipv4_pseudo_header;
use crate::ip::IpProtocol;

/// A SYN with the options Linux gives, timestamps among them, laid out by
/// RFC 9293, 3.1, RFC 7323, 2.2 and 3.2, and RFC 2018, 2.
const SYN: [u8; 40] = [
    0xC0, 0x00, 0x01, 0xBB, // ports 49152 and 443
    0x12, 0x34, 0x56, 0x78, // sequence
    0x00, 0x00, 0x00, 0x00, // acknowledgement, not set
    0xA0, 0x02, 0xFA, 0xF0, // ten words, SYN, window 64240
    0x00, 0x00, 0x00, 0x00, // checksum, urgent pointer
    0x02, 0x04, 0x05, 0xB4, // 1460
    0x04, 0x02, // SACK permitted
    0x08, 0x0A, 1, 2, 3, 4, 0, 0, 0, 0,    // timestamps
    0x01, // no operation
    0x03, 0x03, 0x07, // scale 7
];

const PORTS: Ports = Ports {
    source: 49152,
    destination: 443,
};

const fn number(value: u32) -> SequenceNumber {
    SequenceNumber::new(value)
}

fn blocks(count: u32) -> SackBlocks {
    let mut sacks = SackBlocks::NONE;
    for at in 0..count {
        sacks
            .push(SackBlock {
                left: number(0xFFFF_FFF0 + at),
                right: number(at),
            })
            .unwrap();
    }
    sacks
}

/// A piece of the stream with the header's front as [`SYN`]'s, `options` as
/// they are, and `text`.
fn piece(options: &[u8], text: &[u8]) -> Vec<u8> {
    assert_eq!(options.len() % 4, 0);
    let mut octets = SYN[..HEADER_LEN].to_vec();
    octets[12] = u8::try_from((HEADER_LEN + options.len()) / 4).unwrap() << 4;
    octets[13] = 0x10;
    octets.extend_from_slice(options);
    octets.extend_from_slice(text);
    octets
}

fn written(header: &Header) -> Vec<u8> {
    let mut octets = vec![0xEE; MAX_HEADER_LEN + 4];
    let mut writer = Writer::new(&mut octets);
    header.write(&mut writer).unwrap();
    let length = writer.written();
    assert_eq!(length, header.length().get());
    assert!(octets[length..].iter().all(|octet| *octet == 0xEE));
    octets.truncate(length);
    octets
}

#[test]
fn a_syn_tells_its_options_and_passes_over_the_others() {
    let segment = Segment::parse(&SYN).unwrap();
    assert_eq!(
        segment.fields,
        Header {
            ports: PORTS,
            sequence: number(0x1234_5678),
            acknowledgement: None,
            window: WindowField::new(64240),
            control: Control::Synchronize(SynOptions {
                segment: SegmentSize::new(1460),
                scale: Some(WindowScale::of_option(7)),
                sack: true,
            }),
        }
    );
    assert_eq!((segment.header, segment.text), (&SYN[..], &[][..]));
    assert_eq!(segment.span(), Ok(Span::ONE));
}

#[test]
fn a_piece_of_the_stream_tells_its_text_and_its_bits() {
    for (bits, acknowledgement, then, numbers) in [
        (0x10, Some(number(0)), Then::More, 3),
        (0x18, Some(number(0)), Then::Push, 3),
        (0x11, Some(number(0)), Then::End, 4),
        (0x09, None, Then::End, 4),
        // The urgent pointer's bit and both of ECN's say nothing.
        (0xF0, Some(number(0)), Then::More, 3),
    ] {
        let mut octets = piece(&[], b"abc");
        octets[13] = bits;
        let segment = Segment::parse(&octets).unwrap();
        assert_eq!(segment.fields.acknowledgement, acknowledgement);
        assert_eq!(
            segment.fields.control,
            Control::Stream {
                then,
                sacks: SackBlocks::NONE
            }
        );
        assert_eq!(segment.text, b"abc");
        assert_eq!(segment.span().unwrap().get(), numbers);
    }
}

/// RFC 9293, 3.10.7: the RST bit is looked at before the SYN bit, and that
/// before the FIN bit.
#[test]
fn a_reset_is_a_reset_whatever_else_it_says_and_a_syn_before_a_fin() {
    let syn = Control::Synchronize(SynOptions::default());
    for (bits, control, numbers) in [
        (0x04, Control::Reset, 0),
        (0x1F, Control::Reset, 0),
        (0x13, syn, 1),
    ] {
        let mut octets = piece(&[], &[]);
        octets[13] = bits;
        let segment = Segment::parse(&octets).unwrap();
        assert_eq!(segment.fields.control, control, "{bits:#x}");
        assert_eq!(segment.span().unwrap().get(), numbers);
    }
}

/// Each option is told whatever comes before it, and one said twice as it
/// was said last.
#[test]
fn a_syn_tells_its_options_in_any_order() {
    let segment: &[u8] = &[2, 4, 5, 0xB4];
    let (scale, sack): (&[u8], &[u8]) = (&[3, 3, 7], &[4, 2]);
    for order in [
        [segment, scale, sack],
        [segment, sack, scale],
        [scale, segment, sack],
        [scale, sack, segment],
        [sack, segment, scale],
        [sack, scale, segment],
    ] {
        let mut options = [&[2, 4, 0, 1][..], &order.concat()].concat();
        options.resize(16, 0);
        let mut octets = piece(&options, &[]);
        octets[13] = 0x02;
        let said = SynOptions {
            segment: SegmentSize::new(1460),
            scale: Some(WindowScale::of_option(7)),
            sack: true,
        };
        let read = Segment::parse(&octets).unwrap().fields.control;
        assert_eq!(read, Control::Synchronize(said));
    }
}

/// The option of no octets is as none at all (RFC 9293, 3.7.1, MUST-15), after a good one too.
#[test]
fn a_segment_size_of_zero_says_nothing() {
    for options in [&[2, 4, 0, 0][..], &[2, 4, 5, 0xB4, 2, 4, 0, 0]] {
        let mut octets = piece(options, &[]);
        octets[13] = 0x02;
        let read = Segment::parse(&octets).unwrap().fields.control;
        assert_eq!(read, Control::Synchronize(SynOptions::default()));
    }
}

/// What options leave of a segment is an octet at least, and a text of any length has a size.
#[test]
fn a_segment_has_an_octet_of_text_at_least() {
    let most = OptionsLength::constant::<40>();
    let left = |size| SegmentSize::new(size).unwrap().beside(most).get();
    assert_eq!([1460, 41, 40, 1].map(left), [1420, 1, 1, 1]);
    assert_eq!(SegmentSize::nearest(Span::ZERO).get(), 1);
    assert_eq!(SegmentSize::nearest(Span::MAX).get(), u16::MAX);
    assert_eq!(SegmentSize::new(0), None);
}

#[test]
fn every_header_that_is_written_reads_back() {
    let segment = SegmentSize::new(1460);
    let scale = Some(WindowScale::of_option(2));
    let mut controls = vec![Control::Reset];
    for (segment, scale) in [
        (None, None),
        (segment, None),
        (None, scale),
        (segment, scale),
    ] {
        for sack in [false, true] {
            controls.push(Control::Synchronize(SynOptions {
                segment,
                scale,
                sack,
            }));
        }
    }
    for count in 0..=4 {
        for then in [Then::More, Then::Push, Then::End] {
            controls.push(Control::Stream {
                then,
                sacks: blocks(count),
            });
        }
    }
    for control in controls {
        for acknowledgement in [None, Some(number(0xFFFF_FFFF))] {
            let header = Header {
                ports: PORTS,
                sequence: number(0x89AB_CDEF),
                acknowledgement,
                window: WindowField::new(0xFFFF),
                control,
            };
            let mut octets = written(&header);
            octets.extend_from_slice(b"text");
            let read = Segment::parse(&octets).unwrap();
            assert_eq!(read.fields, header);
            assert_eq!(read.text, b"text");
        }
    }
}

/// The octets are the documents', not only this codec's own both ways.
#[test]
fn what_is_written_lies_as_the_documents_lay_it() {
    let syn = Header {
        ports: PORTS,
        sequence: number(0x0102_0304),
        acknowledgement: Some(number(0x0506_0708)),
        window: WindowField::new(0x1234),
        control: Control::Synchronize(SynOptions {
            segment: SegmentSize::new(1460),
            scale: Some(WindowScale::of_option(2)),
            sack: true,
        }),
    };
    assert_eq!(
        written(&syn),
        [
            0xC0, 0, 1, 0xBB, 1, 2, 3, 4, 5, 6, 7, 8, 0x80, 0x12, 0x12, 0x34, 0, 0, 0, 0, 2, 4, 5,
            0xB4, 1, 1, 4, 2, 1, 3, 3, 2
        ]
    );
    let mut sacks = SackBlocks::NONE;
    sacks
        .push(SackBlock {
            left: number(0x0A0B_0C0D),
            right: number(0x0E0F_1011),
        })
        .unwrap();
    let last = Header {
        control: Control::Stream {
            then: Then::End,
            sacks,
        },
        ..syn
    };
    assert_eq!(
        written(&last)[12..],
        [
            0x80, 0x19, 0x12, 0x34, 0, 0, 0, 0, 1, 1, 5, 10, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
            0x10, 0x11
        ]
    );
    let reset = Header {
        control: Control::Reset,
        acknowledgement: None,
        ..syn
    };
    assert_eq!(written(&reset)[8..14], [0, 0, 0, 0, 0x50, 0x04]);
}

/// Eight octets are what RFC 792 has quoted of a segment.
#[test]
fn the_front_of_a_segment_says_which_it_is() {
    let fields = Segment::parse(&SYN).unwrap().fields;
    let quoted = QuotedSegment {
        ports: fields.ports,
        sequence: fields.sequence,
    };
    for length in 0..SYN.len() {
        let read = QuotedSegment::parse(&SYN[..length]);
        assert_eq!(read, (length >= 8).then_some(quoted));
    }
}

#[test]
fn a_header_without_its_room_writes_nothing() {
    let header = Segment::parse(&SYN).unwrap().fields;
    let length = header.length().get();
    for room in 0..length {
        let mut octets = vec![0xEE; room];
        let refused = header.write(&mut Writer::new(&mut octets));
        assert_eq!(
            refused,
            Err(Error::Truncated {
                required: length,
                remaining: room
            })
        );
        assert!(octets.iter().all(|octet| *octet == 0xEE));
    }
}

#[test]
fn a_header_is_refused_outside_its_octets() {
    for length in 0..HEADER_LEN {
        assert_eq!(Segment::parse(&SYN[..length]), Err(TcpError::Truncated));
    }
    for length in HEADER_LEN..SYN.len() {
        assert_eq!(Segment::parse(&SYN[..length]), Err(TcpError::Offset));
    }
    for words in 0..5 {
        let mut octets = SYN;
        octets[12] = words << 4;
        assert_eq!(Segment::parse(&octets), Err(TcpError::Offset));
    }
}

/// Each option this codec names, at each length it cannot have, and every
/// kind with a length that lies: none, below its own two octets, or past the
/// header.
#[test]
fn an_option_of_an_impossible_length_refuses_the_segment() {
    for (kind, lengths) in [(2, vec![4]), (3, vec![3]), (4, vec![2]), (5, vec![2, 10])] {
        for length in 2..=12_u8 {
            let mut options = [1; 12];
            options[0] = kind;
            options[1] = length;
            let octets = piece(&options, &[]);
            let expected = lengths.contains(&length);
            assert_eq!(Segment::parse(&octets).is_ok(), expected, "{kind} {length}");
        }
    }
    for kind in 2..=255 {
        for (length, room) in [(0, 4), (1, 4), (5, 4), (255, 40)] {
            let mut options = vec![0; room];
            options[0] = kind;
            options[1] = length;
            let octets = piece(&options, &[]);
            assert_eq!(Segment::parse(&octets), Err(TcpError::Option));
        }
        let octets = piece(&[1, 1, 1, kind], &[]);
        assert_eq!(Segment::parse(&octets), Err(TcpError::Option));
    }
}

/// MUST-64: an option begins at any octet. The end of the list ends it, and
/// what lies behind is padding.
#[test]
fn options_begin_anywhere_and_end_with_their_list() {
    for before in 0..4 {
        let mut options = [1; 16];
        options[before..before + 10].copy_from_slice(&[5, 10, 0, 0, 0, 1, 0, 0, 0, 9]);
        let octets = piece(&options, &[]);
        let Control::Stream { sacks, .. } = Segment::parse(&octets).unwrap().fields.control else {
            panic!("a piece of the stream");
        };
        let block = SackBlock {
            left: number(1),
            right: number(9),
        };
        assert_eq!(sacks.as_slice(), [block]);
    }
    let octets = piece(&[1, 0, 2, 9], &[]);
    assert!(Segment::parse(&octets).is_ok());
}

/// The blocks of two SACK options are there in their order, whatever lies between, and a bad option behind them refuses the
/// segment with them.
#[test]
fn blocks_come_from_every_sack_option_and_not_from_a_refused_segment() {
    let mut options = [1; 24];
    options[0..10].copy_from_slice(&[5, 10, 0, 0, 0, 1, 0, 0, 0, 9]);
    options[12..22].copy_from_slice(&[5, 10, 0, 0, 0, 20, 0, 0, 0, 30]);
    let segment = piece(&options, &[7]);
    let Control::Stream { sacks, .. } = Segment::parse(&segment).unwrap().fields.control else {
        panic!("a piece of the stream");
    };
    let block = |left, right| SackBlock {
        left: number(left),
        right: number(right),
    };
    assert_eq!(sacks.as_slice(), [block(1, 9), block(20, 30)]);
    // A scale of four octets.
    options[22..24].copy_from_slice(&[3, 4]);
    let octets = piece(&options, &[7]);
    assert_eq!(Segment::parse(&octets), Err(TcpError::Option));
}

/// Blocks that are no whole ones refuse a SYN and a reset too, where no block is read.
#[test]
fn a_torn_block_refuses_a_segment_that_has_no_use_for_blocks() {
    for (bits, control) in [(0x02, "a SYN"), (0x04, "a reset")] {
        for (length, taken) in [(10, true), (9, false)] {
            let mut options = [1; 12];
            options[0..2].copy_from_slice(&[5, length]);
            let mut octets = piece(&options, &[]);
            octets[13] = bits;
            assert_eq!(Segment::parse(&octets).is_ok(), taken, "{control}");
        }
    }
}

#[test]
fn an_option_out_of_its_segment_says_nothing() {
    // A segment size, a scale and SACK permitted without a SYN.
    let octets = piece(&[2, 4, 5, 0xB4, 3, 3, 7, 4, 2, 0, 0, 0], &[]);
    assert_eq!(
        Segment::parse(&octets).unwrap().fields.control,
        Control::Stream {
            then: Then::More,
            sacks: SackBlocks::NONE
        }
    );
}

#[test]
fn a_header_holds_four_blocks() {
    let mut full = blocks(4);
    let fifth = full.as_slice()[0];
    assert_eq!(full.push(fifth), Err(SackBlocksFull));
    assert_eq!(full, blocks(4));
}

/// The sum is over the pseudo header, the header and the text (RFC 9293,
/// 3.1), an odd octet at its end, whatever the header's options.
#[test]
fn a_filled_checksum_verifies_and_only_with_its_own_octets() {
    for (count, text) in [(0, &b""[..]), (1, b"odd"), (4, b"even")] {
        let header = Header {
            ports: PORTS,
            sequence: number(7),
            acknowledgement: Some(number(9)),
            window: WindowField::new(1),
            control: Control::Stream {
                then: Then::Push,
                sacks: blocks(count),
            },
        };
        let mut octets = written(&header);
        octets.extend_from_slice(text);
        let pseudo = ipv4_pseudo_header(
            Ipv4Address::new([192, 0, 2, 1]),
            Ipv4Address::new([192, 0, 2, 2]),
            IpProtocol::TCP,
            u16::try_from(octets.len()).unwrap(),
        );
        let sum = |octets: &[u8]| pseudo.with(octets);
        let whole = sum(&octets);
        fill_checksum(&mut octets, whole).unwrap();
        let segment = Segment::parse(&octets).unwrap();
        assert_eq!(segment.fields, header);
        assert!(sum(segment.header).with(segment.text).verifies());
        for at in 0..octets.len() {
            let mut other = octets.clone();
            other[at] ^= 0x10;
            assert!(!sum(&other).verifies(), "{at}");
        }
    }
    let mut short = [0xEE; HEADER_LEN - 1];
    let refused = fill_checksum(&mut short, Checksum::new());
    assert_eq!((refused, short), (Err(TcpError::Truncated), [0xEE; 19]));
}
