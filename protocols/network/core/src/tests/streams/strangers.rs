extern crate std;

use oer_protocols_network_wire::tcp::{Control, Header, SequenceNumber, SynOptions, Then};

use super::super::at;
use super::bench::{ANSWERS, GIVEN, OPTIONS, bench, frame, seen};
use crate::{Coalesce, ConnectionOptions, NetEvent, Read};

/// RFC 9293, 3.10.7.1: each question has its own answer, and a RST none.
#[test]
fn a_segment_of_no_connection_is_reset() {
    bench(|b| {
        b.port = 4000;
        b.got = 77;
        b.next = 1000;
        assert!(b.net.idle());
        b.hears(&b.stream(Then::End), b"abc");
        assert!(!b.net.idle());
        let reset = b.one();
        assert!(reset.is_reset());
        assert_eq!((reset.sequence(), reset.header.acknowledgement), (77, None));
        assert_eq!(
            (reset.header.ports.source, reset.header.ports.destination),
            (4000, 80)
        );
        for (control, text, numbers) in [
            (Control::Synchronize(SynOptions::default()), &b""[..], 1),
            (b.stream(Then::More).control, b"abc", 3),
        ] {
            let header = Header {
                acknowledgement: None,
                ..b.peers(control)
            };
            b.hears(&header, text);
            let reset = b.one();
            assert!(reset.is_reset());
            assert_eq!(
                (reset.sequence(), reset.acknowledges()),
                (0, 1000 + numbers)
            );
        }
        b.hears(&b.peers(Control::Reset), &[]);
        b.none();
    });
}

/// MUST-3 holds for a stranger too: nobody answers what may not have been
/// said.
#[test]
fn a_strangers_wrong_checksum_is_not_answered() {
    bench(|b| {
        b.port = 4000;
        let mut octets = frame(&b.stream(Then::More), b"abc");
        let last = octets.len() - 1;
        octets[last] ^= 1;
        b.net.input(at(b.now), &octets, &mut b.events);
        assert_eq!(b.events.0, [NetEvent::Checksum]);
        b.none();
    });
}

/// So many answers wait at once, and a question past them has none.
#[test]
fn answers_to_strangers_have_a_bound() {
    bench(|b| {
        b.port = 4000;
        for port in 0..ANSWERS as u16 + 2 {
            b.port = 4000 + port;
            b.hears(&b.stream(Then::More), &[]);
        }
        assert_eq!(b.all().len(), ANSWERS);
        let dropped = [NetEvent::ReplyDropped; 2];
        assert_eq!(b.events.0, dropped);
        b.hears(&b.stream(Then::More), &[]);
        assert_eq!(b.all().len(), 1);
    });
}

/// RFC 5961, 3.2, 4.2 and 7: a guess in the window is answered, twice a
/// second at most, and does nothing.
#[test]
fn a_guess_is_challenged_and_not_too_often() {
    bench(|b| {
        let id = b.open();
        let inside = |b: &super::bench::Bench<'_, _>, control| Header {
            sequence: SequenceNumber::new(b.next.wrapping_add(10)),
            ..b.peers(control)
        };
        let syn = Control::Synchronize(SynOptions::default());
        for control in [Control::Reset, syn] {
            b.quiet(500);
            b.hears(&inside(b, control), &[]);
            let answer = b.one();
            assert_eq!((answer.sequence(), answer.acknowledges()), (b.got, b.next));
            for _ in 0..5 {
                b.hears(&inside(b, control), &[]);
                b.none();
            }
            b.quiet(499);
            b.hears(&inside(b, control), &[]);
            b.none();
        }
        // A SYN is challenged wherever it lies, a RST only in the window.
        b.quiet(500);
        let before = Header {
            sequence: SequenceNumber::new(b.next.wrapping_sub(1)),
            ..b.peers(Control::Reset)
        };
        b.hears(&before, &[]);
        b.none();
        b.hears(
            &Header {
                sequence: SequenceNumber::new(b.next.wrapping_sub(1)),
                ..b.peers(syn)
            },
            &[],
        );
        b.one();
        assert_eq!(b.ended(&id), None);
    });
}

/// A segment that repeats text is always answered: its sender goes on only
/// so.
#[test]
fn a_repeat_is_answered_each_time() {
    bench(|b| {
        let _id = b.open();
        b.says(b"abc");
        b.pass(100);
        let again = Header {
            sequence: SequenceNumber::new(b.next.wrapping_sub(3)),
            ..b.stream(Then::Push)
        };
        for _ in 0..5 {
            b.hears(&again, b"abc");
            b.one();
        }
    });
}

/// 3.8.4: a peer that asks whether we live is told so.
#[test]
fn a_keep_alive_is_answered() {
    bench(|b| {
        let _id = b.open();
        for text in [&b""[..], b"x"] {
            b.quiet(10_000);
            let probe = Header {
                sequence: SequenceNumber::new(b.next.wrapping_sub(1)),
                ..b.stream(Then::More)
            };
            b.hears(&probe, text);
            assert_eq!(b.one().acknowledges(), b.next);
        }
    });
}

/// A piece of the stream without an acknowledgement is dropped
/// (3.10.7.4, fifth).
#[test]
fn a_segment_without_an_acknowledgement_says_nothing() {
    bench(|b| {
        let id = b.open();
        let header = Header {
            acknowledgement: None,
            ..b.stream(Then::Push)
        };
        b.hears(&header, b"abc");
        b.none();
        assert!(matches!(b.net.read(&id), Ok(Read::Nothing)));
    });
}

#[test]
fn a_segment_that_is_none_is_counted() {
    bench(|b| {
        let _id = b.open();
        b.events.0.clear();
        // Its Data Offset past its octets.
        let mut octets = frame(&b.stream(Then::More), &[]);
        octets[14 + 20 + 12] = 0xF0;
        b.net.input(at(b.now), &octets, &mut b.events);
        assert_eq!(b.events.0, [NetEvent::Malformed]);
        b.none();
    });
}

/// MUST-57 and MUST-63: neither a broadcast nor from one.
#[test]
fn a_segment_is_between_two_hosts() {
    bench(|b| {
        b.port = 4000;
        let syn = b.peers(Control::Synchronize(SynOptions::default()));
        for (at_octet, address) in [(16, [192, 0, 2, 255]), (12, [224, 0, 0, 1])] {
            let mut octets = frame(&syn, &[]);
            octets[14 + at_octet..14 + at_octet + 4].copy_from_slice(&address);
            // Its header's checksum anew.
            octets[24..26].fill(0);
            let sum = oer_protocols_network_wire::checksum::Checksum::new()
                .with(&octets[14..34])
                .finish();
            octets[24..26].copy_from_slice(&sum.to_be_bytes());
            b.net.input(at(b.now), &octets, &mut b.events);
            b.none();
        }
        assert_eq!(b.events.0, [NetEvent::BadSource; 2]);
    });
}

/// A connection whose text is a batch of whole segments, which all may go.
fn batch<B: core::fmt::Debug>(b: &mut super::bench::Bench<'_, B>) -> crate::ConnectionId<B> {
    let id = b.open_with(ConnectionOptions {
        coalesce: Coalesce::Never,
        ..OPTIONS
    });
    let text: std::vec::Vec<u8> = b"batch".iter().copied().cycle().take(1460).collect();
    for _ in 0..GIVEN {
        b.gives(&id, &text);
    }
    id
}

/// What is owed to a stranger goes before the rest of a connection's text.
#[test]
fn a_strangers_reset_goes_before_the_rest_of_a_batch() {
    bench(|b| {
        let _id = batch(b);
        b.port = 4000;
        let stranger = frame(&b.stream(Then::More), b"abc");
        let now = at(b.now);
        let sent = urgent_goes_first!(b.net, now, b.net.input(now, &stranger, &mut ()), now);
        assert!(seen(&sent).unwrap().is_reset());
    });
}

/// So does the acknowledgement of another connection, which has no text to carry it.
#[test]
fn a_bare_acknowledgement_goes_before_the_rest_of_anothers_batch() {
    bench(|b| {
        let first = b.open_with(ConnectionOptions {
            coalesce: Coalesce::Never,
            ..OPTIONS
        });
        let _second = b.open();
        let text: std::vec::Vec<u8> = b"batch".iter().copied().cycle().take(1460).collect();
        for _ in 0..GIVEN {
            b.gives(&first, &text);
        }
        let now = at(b.now);
        let whole = super::bench::text(0, 1460);
        let sent = urgent_goes_first!(
            b.net,
            now,
            for _ in 0..2 {
                b.says(&whole);
            },
            now
        );
        let sent = seen(&sent).unwrap();
        assert_eq!((sent.text.len(), sent.acknowledges()), (0, b.next));
    });
}
