//! What a word from the way does to a connection: which it is about, what it
//! ends, and how a segment that is too large becomes one that is not.

extern crate std;

use std::vec::Vec;

use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::tcp::Then;

use super::super::echo::icmp_frame;
use super::super::{OUR_IP, PEER_IP, interface};
use super::bench::{
    Bench, OPTIONS, PATIENCE, PEER_PORT, Permits, SIZE, Seen, bench, bench_over, text,
};
use crate::{
    Coalesce, ConnectionId, ConnectionOptions, Delivery, Ending, IcmpDrop, NetEvent, Progress,
};

pub(in crate::tests) const UNREACHABLE: u8 = 3;
pub(in crate::tests) const QUENCH: u8 = 4;
pub(in crate::tests) const EXCEEDED: u8 = 11;
pub(in crate::tests) const PROBLEM: u8 = 12;

/// A packet of ours as somebody on the way quotes it.
#[derive(Clone, Copy)]
pub(in crate::tests) struct Quote {
    pub(in crate::tests) source: [u8; 4],
    pub(in crate::tests) destination: [u8; 4],
    pub(in crate::tests) protocol: u8,
    pub(in crate::tests) ports: (u16, u16),
    pub(in crate::tests) sequence: u32,
}

/// An ICMP message about `quote`, with `rest` in its header.
pub(in crate::tests) fn message(kind: u8, code: u8, rest: u16, quote: Quote) -> Vec<u8> {
    let mut message = std::vec![kind, code, 0, 0, 0, 0];
    message.extend(rest.to_be_bytes());
    message.extend([0x45, 0, 0x05, 0xDC, 0, 9, 0x40, 0, 63, quote.protocol, 0, 0]);
    message.extend(quote.source);
    message.extend(quote.destination);
    message.extend(quote.ports.0.to_be_bytes());
    message.extend(quote.ports.1.to_be_bytes());
    message.extend(quote.sequence.to_be_bytes());
    let sum = Checksum::new().with(&message).finish().to_be_bytes();
    message[2..4].copy_from_slice(&sum);
    message
}

impl<B: core::fmt::Debug> Bench<'_, B> {
    /// Our segment that began at `sequence`.
    fn quote(&self, sequence: u32) -> Quote {
        Quote {
            source: OUR_IP,
            destination: PEER_IP,
            protocol: 6,
            ports: (self.port, PEER_PORT),
            sequence,
        }
    }

    /// Somebody says so of `quote`: what is reported of it.
    fn told(&mut self, (kind, code, rest): (u8, u8, u16), quote: Quote) -> Vec<NetEvent> {
        self.events.0.clear();
        let frame = icmp_frame(OUR_IP, &message(kind, code, rest, quote));
        self.net
            .input(super::super::at(self.now), &frame, &mut self.events);
        core::mem::take(&mut self.events.0)
    }
}

const STRAY: [NetEvent; 1] = [NetEvent::Icmp(IcmpDrop::Stray)];

/// Each word, and whether it is a hard one (RFC 9293, 3.9.2.2).
fn errors() -> impl Iterator<Item = ((u8, u8, u16), bool)> {
    (0..=13)
        .filter(|code| *code != 4)
        .map(|code| ((UNREACHABLE, code, 0), code == 2 || code == 3))
        .chain([
            ((EXCEEDED, 0, 0), false),
            ((EXCEEDED, 1, 0), false),
            ((PROBLEM, 0, 0), false),
        ])
}

/// RFC 9293, 3.9.2.2: a hard error ends an opening, and a soft one does not
/// (MUST-56): it says how the silence behind it is called.
#[test]
fn an_opening_ends_by_a_hard_error_alone() {
    for (error, hard) in errors() {
        bench(|b| {
            let id = b.connects();
            let syn = b.syn();
            for wrong in [1, u32::MAX] {
                let quote = b.quote(syn.sequence().wrapping_add(wrong));
                assert_eq!(b.told(error, quote), STRAY);
            }
            assert_eq!(b.told(error, b.quote(syn.sequence())), []);
            if hard {
                assert_eq!(b.ended(&id), Some(Ending::Refused), "{error:?}");
                b.quiet(PATIENCE * 3);
                return;
            }
            assert_eq!(b.ended(&id), None, "{error:?}");
            assert!(!b.pass(179_000).is_empty(), "it goes on");
            assert_eq!(b.ended(&id), None);
            b.pass(2000);
            assert_eq!(b.ended(&id), Some(Ending::Unreachable), "{error:?}");
        });
    }
}

/// A soft error that mends leaves nothing: the peer answers after all.
#[test]
fn an_opening_goes_on_after_a_soft_error() {
    bench(|b| {
        let id = b.connects();
        let syn = b.syn();
        b.told((UNREACHABLE, 1, 0), b.quote(syn.sequence()));
        b.accepts(b.syn_options());
        b.gives(&id, b"text");
        b.pass(PATIENCE);
        assert_eq!(b.ended(&id), Some(Ending::TimedOut));
    });
}

/// RFC 5927, 5.2: no word ends an open connection. One that is silent from
/// then on ends by its own time, and is called what the word said; one that
/// was heard since is not.
#[test]
fn no_error_ends_an_open_connection() {
    for (error, _) in errors() {
        for heard_since in [false, true] {
            bench(|b| {
                let id = b.open();
                b.gives(&id, b"text");
                let sent = b.one();
                assert_eq!(b.told(error, b.quote(sent.sequence())), []);
                if heard_since {
                    b.says(b"here");
                    b.pass(100);
                }
                assert!(matches!(
                    b.net.progress(&id),
                    Progress::Open {
                        delivery: Delivery::Going,
                        ..
                    }
                ));
                b.pass(PATIENCE);
                let ending = if heard_since {
                    Ending::TimedOut
                } else {
                    Ending::Unreachable
                };
                assert_eq!(b.ended(&id), Some(ending), "{error:?}");
            });
        }
    }
}

/// RFC 5927, 4.1, and stricter: a word counts of a segment that waits for its
/// acknowledgement, by the number it began at.
#[test]
fn a_word_of_no_segment_under_way_is_stray() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, &text(0, 1460));
        let first = b.one().sequence();
        let right = b.quote(first);
        let wrong = [
            Quote {
                sequence: first.wrapping_sub(1),
                ..right
            },
            Quote {
                sequence: first.wrapping_add(1),
                ..right
            },
            Quote {
                sequence: first.wrapping_add(100_000),
                ..right
            },
            Quote {
                source: PEER_IP,
                destination: OUR_IP,
                ..right
            },
            Quote {
                ports: (right.ports.1, right.ports.0),
                ..right
            },
            Quote {
                protocol: 17,
                ..right
            },
        ];
        for quote in wrong {
            for error in [(UNREACHABLE, 3, 0), (UNREACHABLE, 4, 100)] {
                assert_eq!(b.told(error, quote), STRAY);
            }
        }
        b.none();
        // Acknowledged, it is no longer of a segment.
        b.acknowledges(100);
        b.all();
        assert_eq!(b.told((UNREACHABLE, 4, 100), right), STRAY);
        b.acknowledges(1360);
        b.none();
        // A Source Quench is dropped, whatever it quotes (MUST-55).
        assert_eq!(
            b.told((QUENCH, 0, 0), right),
            [NetEvent::Icmp(IcmpDrop::Other)]
        );
        b.gives(&id, &text(0, 1460));
        assert_eq!(b.one().text.len(), 1460, "no segment became smaller");
    });
}

/// A word that is cut or wrong is told of as that, and touches nothing.
#[test]
fn a_word_that_is_cut_or_wrong_is_none() {
    bench(|b| {
        let id = b.connects();
        let syn = b.syn();
        let whole = message(UNREACHABLE, 3, 0, b.quote(syn.sequence()));
        for length in 0..whole.len() {
            let mut cut = whole[..length].to_vec();
            if length >= 8 {
                cut[2..4].fill(0);
                let sum = Checksum::new().with(&cut).finish().to_be_bytes();
                cut[2..4].copy_from_slice(&sum);
            }
            let frame = icmp_frame(OUR_IP, &cut);
            let mut dropped = super::super::Dropped::default();
            b.net.input(super::super::at(b.now), &frame, &mut dropped);
            assert_eq!(dropped.0.len(), 1, "{length}");
            assert_eq!(b.ended(&id), None);
        }
        let mut wrong = whole;
        wrong[30] ^= 1;
        let mut dropped = super::super::Dropped::default();
        b.net.input(
            super::super::at(b.now),
            &icmp_frame(OUR_IP, &wrong),
            &mut dropped,
        );
        assert_eq!(dropped.0, [NetEvent::Icmp(IcmpDrop::Checksum)]);
        assert_eq!(b.ended(&id), None);
    });
}

/// A way that takes packets of `limit` octets at most, and a peer behind it
/// that acknowledges each segment it gets.
struct Way {
    limit: usize,
    says: Says,
    /// What the peer has past our first octet, in pieces.
    has: Vec<(usize, usize)>,
    dropped: usize,
}

/// What the router does with a packet that is too large.
#[derive(Clone, Copy, PartialEq)]
enum Says {
    /// It says how much its next hop takes.
    Limit,
    /// It says that the packet was too large (RFC 1191, 5).
    Nothing,
    /// It is silent.
    Silent,
}

impl Way {
    fn new(limit: usize, says: Says) -> Self {
        Self {
            limit,
            says,
            has: Vec::new(),
            dropped: 0,
        }
    }

    fn carries<B: core::fmt::Debug>(&mut self, b: &mut Bench<'_, B>, sent: &[Seen]) {
        let first = b.iss.wrapping_add(1);
        for seen in sent.iter().filter(|seen| !seen.text.is_empty()) {
            let from = seen.sequence().wrapping_sub(first) as usize;
            assert_eq!(seen.text, text(from, seen.text.len()));
            if 20 + seen.header.length().get() + seen.text.len() > self.limit {
                self.dropped += 1;
                let rest = match self.says {
                    Says::Limit => self.limit as u16,
                    Says::Nothing => 0,
                    Says::Silent => continue,
                };
                b.told((UNREACHABLE, 4, rest), b.quote(seen.sequence()));
                continue;
            }
            self.has.push((from, from + seen.text.len()));
            self.has.sort_unstable();
            let mut una = 0;
            for (from, to) in &self.has {
                if *from <= una {
                    una = una.max(*to);
                }
            }
            let kept: Vec<_> = self
                .has
                .iter()
                .copied()
                .filter(|kept| kept.0 > una)
                .collect();
            let kept = match b.selective {
                Permits::Sacks => kept.into_iter().take(3).collect(),
                Permits::None => Vec::new(),
            };
            b.keeps(una, &kept);
        }
    }
}

/// `octets` of a stream over `way`, and how long it took.
fn over<B: core::fmt::Debug>(
    b: &mut Bench<'_, B>,
    id: &ConnectionId<B>,
    way: &mut Way,
    octets: usize,
) -> u32 {
    let began = b.now;
    let mut given = 0;
    for _ in 0..100_000 {
        while given < octets && b.net.stored(id).given < 4 {
            let more = SIZE.min(octets - given);
            b.gives(id, &text(given, more));
            given += more;
        }
        let sent = b.all();
        if b.acknowledged(id) == octets as u64 {
            return b.now - began;
        }
        if sent.is_empty() {
            let (_, seen) = b.next_sent();
            way.carries(b, &[seen]);
        } else {
            b.now += 10;
            way.carries(b, &sent);
        }
    }
    panic!("the stream never ends");
}

/// RFC 1191, 6.4: what was too large goes again at once and smaller, and
/// nobody waits for the timer; also with more pieces than there are records.
#[test]
fn a_segment_that_is_too_large_goes_again_smaller() {
    for permits in [Permits::Sacks, Permits::None] {
        for (limit, says) in [
            (1492, Says::Limit),
            (1420, Says::Limit),
            (600, Says::Limit),
            (100, Says::Limit),
            (1420, Says::Nothing),
            (576, Says::Nothing),
        ] {
            bench_over::<4>(interface(OUR_IP, 24, None), |b| {
                b.meets();
                b.selective = permits;
                let id = b.open();
                let mut way = Way::new(limit, says);
                let took = over(b, &id, &mut way, 40_000);
                assert!(way.dropped <= 4, "one flight: {}", way.dropped);
                let trips = 40_000 / limit as u32 + 20;
                assert!(took < 10 * trips, "{limit}: {took} ms");
            });
        }
    }
}

/// The way becomes narrow in the middle, and once more.
#[test]
fn a_way_that_becomes_narrow_is_followed() {
    bench(|b| {
        b.selective = Permits::Sacks;
        let id = b.open();
        let mut way = Way::new(1500, Says::Limit);
        for limit in [1500, 1420, 1000, 1500] {
            way.limit = limit;
            let sent = way.has.iter().map(|has| has.1).max().unwrap_or(0);
            let mut given = sent;
            while given < sent + 6000 {
                b.gives(&id, &text(given, 1500));
                given += 1500;
            }
            for _ in 0..40 {
                let sent = b.all();
                b.now += 10;
                way.carries(b, &sent);
            }
            assert_eq!(b.acknowledged(&id) as usize, given, "{limit}");
        }
    });
}

/// Only a word that says less than is known counts, and only of a segment that
/// is larger: a burst of them makes one step, and a lie none.
#[test]
fn a_word_that_says_no_less_changes_nothing() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, &text(0, 1460));
        b.gives(&id, &text(1460, 100));
        let sent = b.all();
        assert_eq!(sent.len(), 1, "the rest waits for it");
        let first = sent[0].sequence();
        for limit in [u16::MAX, 1501, 1500] {
            assert_eq!(b.told((UNREACHABLE, 4, limit), b.quote(first)), []);
            b.none();
        }
        assert_eq!(b.told((UNREACHABLE, 4, 1499), b.quote(first)), []);
        let sent = b.all();
        assert_eq!(sent[0].text.len(), 1459);
        // The same again, of the copy that is on its way.
        for limit in [1499, 1500, 1499] {
            assert_eq!(b.told((UNREACHABLE, 4, limit), b.quote(first)), []);
            b.none();
        }
        // Two at once: the smaller is it, whichever comes last.
        for limit in [1400, 1450] {
            assert_eq!(b.told((UNREACHABLE, 4, limit), b.quote(first)), []);
        }
        assert_eq!(b.all()[0].text.len(), 1360);
        // Nobody makes a segment smaller than the least one.
        assert_eq!(b.told((UNREACHABLE, 4, 1), b.quote(first)), []);
        assert_eq!(b.all()[0].text.len(), 48);
    });
}

/// A small segment passes a way of that size, so a word of one that does not
/// is no router's.
#[test]
fn a_word_of_a_segment_that_was_small_enough_is_a_lie() {
    bench(|b| {
        let id = b.open_with(ConnectionOptions {
            coalesce: Coalesce::Never,
            ..OPTIONS
        });
        b.gives(&id, &text(0, 100));
        let first = b.one().sequence();
        assert_eq!(b.told((UNREACHABLE, 4, 140), b.quote(first)), []);
        b.none();
        b.gives(&id, &text(100, 1460));
        assert_eq!(b.one().text.len(), 1460);
    });
}

/// A round trip of 10 ms with all there is to send: the octets that went.
fn flight<B: core::fmt::Debug>(
    b: &mut Bench<'_, B>,
    id: &ConnectionId<B>,
    way: &mut Way,
    given: &mut usize,
) -> usize {
    while b.net.stored(id).given < 4 {
        b.gives(id, &text(*given, SIZE));
        *given += SIZE;
    }
    let sent = b.all();
    b.now += 10;
    way.carries(b, &sent);
    sent.iter().map(|seen| seen.text.len()).sum()
}

/// The window begins at one segment and comes back to where it was: nothing
/// was lost to a crowd (RFC 1191, 6.4).
#[test]
fn a_narrow_way_costs_no_rate() {
    bench_over::<64>(interface(OUR_IP, 24, None), |b| {
        b.meets();
        b.selective = Permits::Sacks;
        let id = b.open();
        let mut way = Way::new(1500, Says::Limit);
        // Slow start, until the memory is what ends it.
        let mut given = 0;
        for _ in 0..6 {
            flight(b, &id, &mut way, &mut given);
        }
        assert!(flight(b, &id, &mut way, &mut given) > 4000);
        way.limit = 1000;
        flight(b, &id, &mut way, &mut given);
        let sizes: Vec<_> = (0..4)
            .map(|_| flight(b, &id, &mut way, &mut given))
            .collect();
        assert_eq!(sizes[0], 960, "one segment");
        assert!(sizes[1] >= 2 * 960, "{sizes:?}");
        assert!(sizes[3] > 4000, "{sizes:?}");
    });
}

/// A way that drops large packets and says nothing: after the third timeout
/// the segment is one that every way takes (RFC 2923, 2.1).
#[test]
fn a_silent_narrow_way_is_found_by_the_timer() {
    for permits in [Permits::Sacks, Permits::None] {
        bench(|b| {
            b.selective = permits;
            let id = b.open();
            let mut way = Way::new(1420, Says::Silent);
            let took = over(b, &id, &mut way, 20_000);
            assert!((7000..9000).contains(&took), "{took}");
        });
    }
}

/// The same when a large one had arrived before, or none was ever sent: the way
/// is down and not narrow, and its segments stay as they were.
#[test]
fn a_way_that_is_down_for_a_while_is_no_narrow_one() {
    for (before, waiting) in [(1460, 4380), (0, 100)] {
        bench(|b| {
            let id = b.open();
            if before != 0 {
                b.gives(&id, &text(0, before));
                b.one();
                b.acknowledges(before as u32);
            }
            let mut given = before;
            while given < before + waiting {
                let more = SIZE.min(before + waiting - given);
                b.gives(&id, &text(given, more));
                given += more;
            }
            b.all();
            b.pass(16_000);
            // It is up again.
            b.acknowledges(waiting as u32);
            b.all();
            b.gives(&id, &text(given, 1460));
            assert_eq!(b.one().text.len(), 1460, "{before}");
        });
    }
}

/// Three segments were taken for lost by a word, and arrive after all: they are
/// one record then, and nobody sent a segment as large as that. So a way that
/// turns silent and narrow is still found by the timer.
#[test]
fn what_arrives_in_pieces_proves_no_large_segment() {
    for permits in [Permits::Sacks, Permits::None] {
        bench(|b| {
            b.selective = permits;
            let id = b.open();
            for at in 0..3 {
                b.gives(&id, &text(at * 1460, 1460));
            }
            let sent = b.all();
            assert_eq!(sent.len(), 3);
            b.told((UNREACHABLE, 4, 1000), b.quote(sent[0].sequence()));
            b.acknowledges(3 * 1460);
            let mut way = Way::new(800, Says::Silent);
            way.has.push((0, 3 * 1460));
            b.gives(&id, &text(3 * 1460, 960));
            for _ in 0..900 {
                for (_, seen) in b.pass(10) {
                    way.carries(b, &[seen]);
                }
            }
            assert_eq!(b.acknowledged(&id), 3 * 1460 + 960);
        });
    }
}

/// One of a middle size arrives on a silent narrow way, by itself: the next are
/// as large as that one, and not as large as those that never did.
#[test]
fn a_silent_way_takes_what_it_took_before() {
    bench(|b| {
        b.selective = Permits::Sacks;
        let id = b.open();
        let mut way = Way::new(1420, Says::Silent);
        b.gives(&id, &text(0, 1000));
        let sent = b.all();
        way.carries(b, &sent);
        b.gives(&id, &text(1000, 1536));
        b.gives(&id, &text(2536, 1536));
        let mut sizes = Vec::new();
        for _ in 0..900 {
            for (_, seen) in b.pass(10) {
                sizes.push(seen.text.len());
                way.carries(b, &[seen]);
            }
        }
        assert_eq!(b.acknowledged(&id), 4072, "{sizes:?}");
        assert!(sizes.contains(&999), "{sizes:?}");
    });
}

/// A FIN that goes with the text of a segment that is too large.
#[test]
fn a_fin_goes_again_with_the_last_piece() {
    bench(|b| {
        let id = b.open_with(OPTIONS);
        b.gives(&id, &text(0, 1460));
        b.net.finish(super::super::at(b.now), &id);
        let sent = b.all();
        let first = sent[0].sequence();
        assert_eq!(sent.last().unwrap().then(), Then::End);
        b.told((UNREACHABLE, 4, 1000), b.quote(first));
        let one = b.one();
        assert_eq!((one.text.len(), one.then()), (960, Then::More));
        b.acknowledges(960);
        let last = b.one();
        assert_eq!((last.text.len(), last.then()), (500, Then::End));
        b.acknowledges(501);
        b.none();
    });
}
