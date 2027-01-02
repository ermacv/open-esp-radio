//! What is lost goes again: found by what the peer keeps, by the time, by a
//! probe, or by copies of an acknowledgement for a peer that says no more.

extern crate std;

use std::vec::Vec;

use oer_protocols_network_wire::tcp::{Control, SegmentSize, SynOptions};

use super::super::{OUR_IP, interface};
use super::bench::{Bench, Here, Permits, SIZE, bench_over, text};
use crate::{ConnectionId, Delivery, Progress};

/// The peer's segments are small, so that many are under way.
const SEGMENT: usize = 100;
/// A round trip, in milliseconds.
const TRIP: u32 = 100;
/// How long a lone segment's acknowledgement may be delayed besides.
const LONE: u32 = 200;
/// Segments under way once a stream grew for two round trips: ten, and four more by each.
const WARM: usize = 18;

/// A connection of ours in ESTABLISHED, and where its stream stands.
struct Stream<'b, 't, 'n> {
    b: &'b mut Bench<'t, Here<'n>>,
    id: ConnectionId<Here<'n>>,
    /// Octets given.
    given: usize,
    /// Octets the peer acknowledged: segments are counted from here.
    una: usize,
}

fn stream(permits: Permits, test: impl FnOnce(&mut Stream<'_, '_, '_>)) {
    stream_over::<64>(permits, test);
}

/// The same with so many records of segments.
fn stream_over<const SEGMENTS: usize>(
    permits: Permits,
    test: impl FnOnce(&mut Stream<'_, '_, '_>),
) {
    bench_over::<SEGMENTS>(interface(OUR_IP, 24, None), |b| {
        b.meets();
        b.selective = permits;
        let id = b.connects();
        b.syn();
        b.now += TRIP;
        let options = SynOptions {
            segment: SegmentSize::new(SEGMENT as u16),
            ..b.syn_options()
        };
        b.hears(&b.peers(Control::Synchronize(options)), &[]);
        b.next = b.next.wrapping_add(1);
        b.one();
        test(&mut Stream {
            b,
            id,
            given: 0,
            una: 0,
        });
    });
}

impl Stream<'_, '_, '_> {
    /// Give so many octets more.
    fn gives(&mut self, octets: usize) {
        self.b.gives(&self.id, &text(self.given, octets));
        self.given += octets;
    }

    /// Give whole blocks, as many as the connection takes.
    fn fills(&mut self) {
        while self.b.net.stored(&self.id).given < 4 {
            self.gives(SIZE);
        }
    }

    /// The segments that go now, numbered from `una`, each whole.
    fn goes(&mut self) -> Vec<usize> {
        let una = self.una;
        self.b
            .goes()
            .into_iter()
            .map(|(from, to)| {
                assert_eq!((from - una) % SEGMENT, 0, "{from}..{to}");
                assert_eq!(to - from, SEGMENT, "{from}..{to}");
                (from - una) / SEGMENT
            })
            .collect()
    }

    /// The peer has all before segment `una`, and keeps those in `kept`.
    fn keeps(&mut self, una: usize, kept: &[(usize, usize)]) {
        let place = |number: usize| self.una + number * SEGMENT;
        let kept: Vec<_> = kept
            .iter()
            .map(|&(from, to)| (place(from), place(to)))
            .collect();
        self.b.keeps(place(una), &kept);
    }

    /// A round trip after round trip until [`WARM`] segments go at once, all
    /// before them acknowledged.
    fn warms(&mut self) {
        let mut passes = super::super::Passes::default();
        loop {
            passes.one();
            self.fills();
            let sent = self.goes();
            if sent.len() >= WARM {
                assert_eq!(sent, (0..WARM).collect::<Vec<_>>());
                return;
            }
            self.b.now += TRIP;
            self.keeps(sent.len(), &[]);
            self.una += sent.len() * SEGMENT;
        }
    }

    fn acknowledged(&self) -> usize {
        self.b.acknowledged(&self.id) as usize - self.una
    }

    /// What goes within `millis`, and when.
    fn within(&mut self, millis: u32) -> Vec<(u32, usize)> {
        let (began, una) = (self.b.now, self.una);
        let first = self.b.iss.wrapping_add(1);
        self.b
            .pass(millis)
            .into_iter()
            .filter(|(_, seen)| !seen.text.is_empty())
            .map(|(now, seen)| {
                let from = seen.sequence().wrapping_sub(first) as usize;
                (now - began, (from - una) / SEGMENT)
            })
            .collect()
    }
}

/// Three that arrived past a gap tell of it at once (RFC 8985, 6.2, step 4).
/// The gap goes again and what the peer keeps does not, new text goes for
/// each that left the network, and the window comes down by half.
#[test]
fn a_gap_goes_again_and_nothing_else() {
    stream(Permits::Sacks, |s| {
        s.warms();
        s.b.now += TRIP;
        // Each that arrives lets one more go: limited transmit.
        s.keeps(0, &[(1, 2)]);
        assert_eq!(s.goes(), [WARM]);
        s.keeps(0, &[(1, 3)]);
        assert_eq!(s.goes(), [WARM + 1]);
        s.keeps(0, &[(1, 4)]);
        assert_eq!(s.goes(), [0], "the gap, once");
        let mut sent = WARM + 2;
        let mut new = 0;
        for kept in 5..=WARM {
            s.b.now += 1;
            s.keeps(0, &[(1, kept)]);
            let went = s.goes();
            assert_eq!(went, (sent..sent + went.len()).collect::<Vec<_>>());
            sent += went.len();
            new += went.len();
        }
        assert!((6..=7).contains(&new), "half of what arrived: {new}");
        s.b.now += TRIP;
        s.keeps(sent, &[]);
        assert_eq!(s.acknowledged(), sent * SEGMENT);
        s.una += sent * SEGMENT;
        s.fills();
        assert_eq!(s.goes().len(), WARM / 2, "half the window of before");
    });
}

/// RFC 8985, 3.4: the end of a flight is lost, and nothing behind it tells. A
/// probe goes after two round trips, the last segment again; what it brings
/// tells of the rest; and of a repeat that is lost in its turn.
#[test]
fn a_probe_asks_for_a_lost_end() {
    stream(Permits::Sacks, |s| {
        s.gives(4 * SEGMENT);
        assert_eq!(s.goes(), [0, 1, 2, 3]);
        s.b.now += TRIP;
        s.keeps(1, &[]);
        // Before the timer of a second: twice the round trip.
        assert_eq!(s.within(2 * TRIP), [(2 * TRIP, 3)]);
        s.b.now += TRIP;
        // One arrived, so one goes (RFC 9937, 6.2).
        s.keeps(1, &[(3, 4)]);
        assert_eq!(s.goes(), [1]);
        s.b.now += TRIP;
        s.keeps(2, &[(3, 4)]);
        assert_eq!(s.goes(), [2]);
        assert_eq!(s.within(999), []);
        assert_eq!(s.within(1), [(1, 2)], "its repeat is lost too");
        s.b.now += TRIP;
        s.keeps(4, &[]);
        assert_eq!(s.within(10_000), []);
    });
}

/// The same with the first flight there is, all of it lost: the round trip of
/// the handshake is what makes the answer to a repeat count (6.2, step 1).
#[test]
fn a_first_flight_that_is_lost_is_found_by_its_probe() {
    stream(Permits::Sacks, |s| {
        s.gives(2 * SEGMENT);
        assert_eq!(s.goes(), [0, 1]);
        assert_eq!(s.within(2 * TRIP), [(2 * TRIP, 1)]);
        s.b.now += TRIP;
        s.keeps(0, &[(1, 2)]);
        assert_eq!(s.goes(), [0]);
    });
}

/// RFC 8985, 7.3: a probe carries what never went if there is some and the
/// peer has room for it, past the congestion window; and one is out at a time.
#[test]
fn a_probe_carries_what_is_new_and_goes_once() {
    stream(Permits::Sacks, |s| {
        s.gives(12 * SEGMENT);
        assert_eq!(s.goes(), (0..10).collect::<Vec<_>>());
        let first = s.within(2 * TRIP);
        assert_eq!(first, [(2 * TRIP, 10)]);
        // No answer: from here on the timer, a second after the probe.
        assert_eq!(s.within(999), []);
        assert_eq!(s.within(1), [(1, 0)]);
    });
}

/// The same with a window that has no room: the last goes again.
#[test]
fn a_probe_keeps_within_the_peers_window() {
    stream(Permits::Sacks, |s| {
        s.b.window = 4 * SEGMENT as u16;
        s.keeps(0, &[]);
        s.gives(6 * SEGMENT);
        assert_eq!(s.goes(), [0, 1, 2, 3]);
        assert_eq!(s.within(2 * TRIP), [(2 * TRIP, 3)]);
    });
}

/// RFC 8985, 7.2: the acknowledgement of a lone segment may be delayed, so its
/// probe waits for that too. The one loss it mends itself is a loss (7.4.2).
#[test]
fn a_lone_segment_is_probed_later_and_its_loss_counts() {
    for lost in [true, false] {
        stream(Permits::Sacks, |s| {
            s.warms();
            s.b.now += TRIP;
            s.keeps(WARM, &[]);
            s.una += WARM * SEGMENT;
            s.gives(SEGMENT - s.given % SEGMENT);
            // What is given already goes, and is acknowledged.
            let sent = s.goes().len();
            s.b.now += TRIP;
            s.keeps(sent, &[]);
            s.una += sent * SEGMENT;
            while s.una + SEGMENT <= s.given {
                let sent = s.goes().len();
                s.b.now += TRIP;
                s.keeps(sent, &[]);
                s.una += sent * SEGMENT;
            }
            s.gives(SEGMENT);
            assert_eq!(s.goes(), [0]);
            let probe = s.within(2 * TRIP + LONE);
            assert_eq!(probe, [(2 * TRIP + LONE, 0)]);
            s.b.now += TRIP;
            s.keeps(1, &[]);
            if !lost {
                // Both arrived: the second copy is acknowledged as well.
                s.keeps(1, &[]);
            }
            s.una += SEGMENT;
            s.gives(SEGMENT);
            assert_eq!(s.goes(), [0]);
            s.b.now += TRIP;
            s.keeps(1, &[]);
            s.una += SEGMENT;
            s.fills();
            let window = s.goes().len();
            if lost {
                assert_eq!(window, 2, "the least there is");
            } else {
                assert!(window > WARM, "{window}");
            }
        });
    }
}

/// RFC 8985, 3.5: the timer takes the first segment for lost and those that
/// went a round trip ago, not the ones that have just gone.
#[test]
fn the_timer_takes_the_young_for_lost_only_later() {
    stream(Permits::Sacks, |s| {
        s.gives(SEGMENT);
        assert_eq!(s.goes(), [0]);
        s.b.now += TRIP;
        s.keeps(1, &[]);
        s.una += SEGMENT;
        // A round trip is known, and no second probe may go: one is out.
        s.gives(SEGMENT);
        assert_eq!(s.goes(), [0]);
        assert_eq!(s.within(2 * TRIP + LONE), [(400, 0)]);
        // Just before the timer runs out two more go.
        assert_eq!(s.within(990), []);
        s.gives(2 * SEGMENT);
        assert_eq!(s.goes(), [1, 2]);
        assert_eq!(s.within(10), [(10, 0)]);
        // The first copy is acknowledged after all: the others are not
        // repeated, as nothing says that they are lost.
        s.b.now += 1;
        s.keeps(1, &[]);
        assert_eq!(s.goes(), []);
        s.b.now += TRIP;
        s.keeps(3, &[]);
        assert_eq!(s.within(10_000), []);
    });
}

/// What arrives a little late is not lost (RFC 8985, 6.2, steps 3 to 5): one
/// past a gap waits a quarter of the least round trip, and the gap that fills
/// is an order broken, after which three of them wait as well.
#[test]
fn a_late_segment_is_waited_for() {
    stream(Permits::Sacks, |s| {
        s.warms();
        s.b.now += TRIP;
        s.keeps(0, &[(1, 2)]);
        assert_eq!(s.goes(), [WARM]);
        // It came within the quarter.
        assert_eq!(s.within(TRIP / 4 - 1), []);
        s.keeps(2, &[]);
        assert!(!s.goes().contains(&0));
        // From here on three do not tell at once; the quarter does.
        s.keeps(2, &[(3, 6)]);
        assert!(!s.goes().contains(&2));
        let late = s.within(TRIP / 4 + 1);
        assert_eq!(late.iter().filter(|(_, number)| *number == 2).count(), 1);
    });
}

/// RFC 2018, 8: a peer may take back what it kept. The timer forgets what it
/// said, and every octet arrives.
#[test]
fn a_peer_that_takes_back_is_survived() {
    stream(Permits::Sacks, |s| {
        s.gives(4 * SEGMENT);
        assert_eq!(s.goes(), [0, 1, 2, 3]);
        s.b.now += TRIP;
        s.keeps(0, &[(1, 4)]);
        assert_eq!(s.goes(), [0]);
        s.b.now += TRIP;
        // It has the first, and nothing of the others any more.
        s.keeps(1, &[]);
        let mut una = 1;
        let mut trips = 0;
        while una < 4 {
            let sent = s.within(3000);
            trips += 1;
            assert!(trips < 6, "{una}: {sent:?}");
            if sent.iter().any(|(_, number)| *number == una) {
                una += 1;
                s.keeps(una, &[]);
            }
        }
        assert_eq!(s.acknowledged(), 4 * SEGMENT);
    });
}

/// Blocks of what was never sent, of what is acknowledged, turned about or of
/// a part of a segment say nothing, and nothing goes for them.
#[test]
fn a_block_of_nothing_says_nothing() {
    stream(Permits::Sacks, |s| {
        s.warms();
        s.b.now += TRIP;
        let base = s.una;
        for (from, to) in [(1800, 2100), (1700, 1801), (0, 0), (500, 400), (150, 190)] {
            for _ in 0..4 {
                s.b.keeps(base, &[(base + from, base + to)]);
                assert_eq!(s.goes(), [], "{from}..{to}");
            }
        }
    });
}

/// RFC 5681, 3.2, and RFC 6582, 3.2: the third copy tells of a loss, the first
/// two let new text go, and an acknowledgement of a part tells of the next
/// one lost, until all that was sent before is acknowledged.
#[test]
fn copies_tell_a_peer_without_blocks_of_a_loss() {
    stream(Permits::None, |s| {
        s.warms();
        s.b.now += TRIP;
        s.keeps(0, &[]);
        assert_eq!(s.goes(), [WARM]);
        s.keeps(0, &[]);
        assert_eq!(s.goes(), [WARM + 1]);
        s.keeps(0, &[]);
        assert_eq!(s.goes(), [0]);
        let mut sent = WARM + 2;
        for _ in 0..12 {
            s.keeps(0, &[]);
            let went = s.goes();
            assert_eq!(went, (sent..sent + went.len()).collect::<Vec<_>>());
            sent += went.len();
        }
        // Another was lost.
        s.b.now += TRIP;
        s.keeps(9, &[]);
        assert_eq!(s.goes()[0], 9);
        // And everything up to where the loss was told of.
        s.b.now += TRIP;
        s.keeps(WARM + 2, &[]);
        assert!(!s.goes().contains(&(WARM + 2)));
        s.b.now += TRIP;
        s.keeps(sent, &[]);
        assert_eq!(s.acknowledged(), sent * SEGMENT);
    });
}

/// RFC 5681, 2: a copy has no text, the last number and the last window. What
/// is not one neither counts nor begins the count anew.
#[test]
fn only_a_bare_copy_counts() {
    stream(Permits::None, |s| {
        s.warms();
        s.b.now += TRIP;
        for _ in 0..4 {
            s.b.says(b"text");
            s.b.window -= 100;
            s.keeps(0, &[]);
            let now = s.una;
            s.b.keeps(now - SEGMENT, &[]);
        }
        assert_eq!(s.goes(), [], "nothing was a copy");
        s.keeps(0, &[]);
        s.b.says(b"text");
        s.keeps(0, &[]);
        assert_eq!(s.goes(), [WARM, WARM + 1]);
        s.keeps(0, &[]);
        assert_eq!(s.goes(), [0]);
    });
}

/// RFC 6582, 3.2, steps 2 and 4, and 4: copies after the timer ran out are the
/// answers to what went for nothing, and tell of no loss.
#[test]
fn copies_after_the_timer_tell_nothing() {
    stream(Permits::None, |s| {
        s.gives(4 * SEGMENT);
        assert_eq!(s.goes(), [0, 1, 2, 3]);
        assert_eq!(s.within(1000), [(1000, 0)]);
        s.b.now += TRIP;
        s.keeps(4, &[]);
        s.una += 4 * SEGMENT;
        s.gives(6 * SEGMENT);
        let sent = s.goes().len();
        for _ in 0..3 {
            s.keeps(0, &[]);
        }
        assert!(!s.goes().contains(&0));
        // However many there are, they let two more go (RFC 3042, 2).
        let mut more = 0;
        for _ in 0..50 {
            s.keeps(0, &[]);
            more += s.goes().len();
        }
        assert_eq!(more, 0);
        // Past that point they do again.
        s.b.now += TRIP;
        s.keeps(1, &[]);
        s.goes();
        assert!(sent >= 2);
        for _ in 0..3 {
            s.keeps(1, &[]);
        }
        assert_eq!(s.goes()[0], 1);
    });
}

/// A peer that sends copies without end lets no more go than was under way
/// (RFC 9937, 6.2).
#[test]
fn copies_without_end_open_no_window() {
    stream(Permits::None, |s| {
        s.warms();
        s.b.now += TRIP;
        let mut went = 0;
        for _ in 0..500 {
            s.keeps(0, &[]);
            went += s.goes().len();
        }
        assert!(went <= 17, "{went}");
    });
}

/// RFC 9293, 3.8.3 (R1): a loss that repeats are mending is no trouble to tell
/// of; one that the timer repeats three times is.
#[test]
fn a_loss_that_is_mended_is_no_delay() {
    stream(Permits::Sacks, |s| {
        s.warms();
        s.b.now += TRIP;
        s.keeps(0, &[(1, 4)]);
        s.goes();
        let delivery = |s: &Stream<'_, '_, '_>| match s.b.net.progress(&s.id) {
            Progress::Open { delivery, .. } => delivery,
            other => panic!("{other:?}"),
        };
        assert_eq!(delivery(s), Delivery::Going);
        s.within(10_000);
        assert_eq!(delivery(s), Delivery::Delayed);
    });
}

/// RFC 8985, 3.4 and 9.1, 2: the repeat of one of two is lost, that of the
/// other tells of it, and the window comes down a second time.
#[test]
fn a_repeat_that_is_lost_is_found_by_the_next() {
    stream(Permits::Sacks, |s| {
        s.warms();
        s.b.now += TRIP;
        let mut sent = Vec::new();
        for kept in 4..=10 {
            s.keeps(0, &[(3, kept)]);
            sent.extend(s.goes());
            s.b.now += 1;
        }
        let old: Vec<_> = sent.iter().copied().filter(|number| *number < 16).collect();
        assert_eq!(old, [0, 1, 2]);
        s.b.now += TRIP;
        // The first comes, the second does not, the third does.
        s.keeps(1, &[(3, 16)]);
        let went = s.goes();
        assert!(!went.contains(&1));
        sent.extend(went);
        s.keeps(1, &[(2, 16)]);
        let went = s.goes();
        assert_eq!(went[0], 1);
        sent.extend(went);
        s.b.now += TRIP;
        let high = sent.iter().max().unwrap() + 1;
        s.keeps(high, &[]);
        s.una += high * SEGMENT;
        s.fills();
        let window = s.goes().len();
        assert!((4..=5).contains(&window), "a quarter of sixteen: {window}");
    });
}

/// RFC 8985, 9.1, 1: the first and the last of three are lost. The second
/// tells of the first, whose repeat went after the third and tells of that.
#[test]
fn the_ends_of_a_short_flight_go_again_without_the_timer() {
    stream(Permits::Sacks, |s| {
        s.gives(3 * SEGMENT);
        assert_eq!(s.goes(), [0, 1, 2]);
        s.b.now += TRIP;
        s.keeps(0, &[(1, 2)]);
        assert_eq!(s.within(TRIP), [(TRIP / 4, 0)]);
        s.b.now += TRIP / 4;
        s.keeps(2, &[]);
        assert_eq!(s.goes(), [2]);
        s.b.now += TRIP;
        s.keeps(3, &[]);
        assert_eq!(s.within(10_000), []);
    });
}

/// RFC 2883, 4 (RFC 8985, 6.2, step 4): a peer says that a segment came twice,
/// so the repeat was for nothing, and later segments are waited for longer.
#[test]
fn a_copy_that_was_told_of_makes_it_wait_longer() {
    for told in [true, false] {
        stream(Permits::Sacks, |s| {
            s.warms();
            s.b.now += TRIP;
            s.keeps(0, &[(1, 4)]);
            assert_eq!(s.goes()[0], 0);
            s.b.now += 1;
            // The first copy was late.
            s.keeps(16, &[]);
            let high = s.goes().last().unwrap() + 1;
            s.b.now += TRIP;
            s.keeps(high, &[]);
            s.una += high * SEGMENT;
            s.b.now += TRIP;
            if told {
                let first = s.una - high * SEGMENT;
                s.b.keeps(s.una, &[(first, first + SEGMENT)]);
            }
            s.fills();
            s.goes();
            s.b.now += TRIP;
            // One past a gap, and the order was broken: it waits.
            s.keeps(0, &[(1, 2)]);
            let waited = s
                .within(TRIP)
                .into_iter()
                .find(|(_, number)| *number == 0)
                .map(|(waited, _)| waited);
            let quarters = if told { 2 } else { 1 };
            assert_eq!(waited, Some(quarters * TRIP / 4), "told: {told}");
        });
    }
}

/// With every record in use nothing new goes, however wide the windows are,
/// and each acknowledgement of a segment lets one go.
#[test]
fn as_many_segments_are_under_way_as_there_are_records() {
    stream_over::<4>(Permits::Sacks, |s| {
        for _ in 0..5 {
            s.fills();
            assert_eq!(s.goes(), [0, 1, 2, 3]);
            s.b.now += TRIP;
            s.keeps(1, &[]);
            assert_eq!(s.goes(), [4]);
            // One that is kept has its record, until the number passes it.
            s.keeps(1, &[(2, 3)]);
            assert_eq!(s.goes(), []);
            s.keeps(3, &[]);
            assert_eq!(s.goes(), [5, 6]);
            s.b.now += TRIP;
            s.keeps(7, &[]);
            s.una += 7 * SEGMENT;
        }
    });
}

/// A closed window is asked, not repaired: nothing is taken for lost by the
/// copies its probes bring, and all goes on where it stood.
#[test]
fn a_window_that_closes_is_no_loss() {
    for permits in [Permits::Sacks, Permits::None] {
        stream(permits, |s| {
            s.warms();
            s.b.now += TRIP;
            s.b.window = 0;
            s.keeps(WARM, &[]);
            s.una += WARM * SEGMENT;
            assert_eq!(s.goes(), []);
            for _ in 0..4 {
                let (_, probe) = s.b.next_sent();
                assert_eq!(probe.text.len(), 1);
                s.keeps(0, &[]);
                assert_eq!(s.goes(), []);
            }
            s.b.window = 0xFFFF;
            s.keeps(0, &[]);
            let sent = s.goes();
            // Nothing went for longer than the timer: RFC 5681, 4.1.
            assert_eq!(sent, (0..10).collect::<Vec<_>>());
        });
    }
}

/// A repeat the port does not take is not sent, and goes when it does.
#[test]
fn a_repeat_the_port_refuses_goes_later() {
    for permits in [Permits::Sacks, Permits::None] {
        stream(permits, |s| {
            s.warms();
            s.b.now += TRIP;
            s.b.net
                .port_mut()
                .faults
                .inject(crate::tests::PortFault::Full);
            for kept in 2..=4 {
                match permits {
                    Permits::Sacks => s.keeps(0, &[(1, kept)]),
                    Permits::None => s.keeps(0, &[]),
                }
            }
            assert_eq!(s.goes(), []);
            s.b.net
                .port_mut()
                .faults
                .clear(crate::tests::PortFault::Full);
            assert_eq!(s.goes()[0], 0);
        });
    }
}
