extern crate std;

use std::vec::Vec;

use oer_portable_time_values::Duration;
use oer_protocols_network_contracts_ethernet::Answer;
use oer_protocols_network_wire::tcp::{Header, SegmentSize, SynOptions, Then};

use super::super::at;
use super::bench::{Bench, GIVEN, OPTIONS, PATIENCE, POOL, bench, seen, text};
use crate::{
    ClosedWindow, Coalesce, ConnectionId, ConnectionOptions, Delivery, Ending, Progress, Unsent,
    WriteRefusal,
};

const AT_ONCE: ConnectionOptions = ConnectionOptions {
    coalesce: Coalesce::Never,
    ..OPTIONS
};

/// PSH says that nothing more is there (MUST-61).
#[test]
fn a_text_goes_in_segments_the_last_one_pushed() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 1500));
        b.gives(&id, &text(1500, 100));
        let sent = b.all();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            (&sent[0].text, sent[0].then()),
            (&text(0, 1460), Then::More)
        );
        assert_eq!(
            (&sent[1].text, sent[1].then()),
            (&text(1460, 140), Then::Push)
        );
        assert_eq!(sent[1].sequence(), sent[0].sequence().wrapping_add(1460));
        let taken = b.free();
        b.acknowledges(1500);
        assert_eq!((b.acknowledged(&id), b.free()), (1500, taken + 1));
        b.acknowledges(100);
        assert_eq!((b.acknowledged(&id), b.free()), (1600, POOL));
        b.quiet(PATIENCE * 2);
        assert_eq!(b.ended(&id), None);
    });
}

/// The port hears how many segments more could go: as many as the text, the peer's window and the
/// congestion window leave, the least of them.
#[test]
fn a_segment_says_how_many_more_may_go() {
    fn told<B: crate::Brand>(b: &mut Bench<'_, B>) -> Vec<u8> {
        let answers = core::mem::take(&mut b.net.port_mut().answers);
        let written = answers.iter().filter_map(|answer| match answer {
            Answer::Written { more, .. } => Some(more.frames()),
            Answer::Unused => None,
        });
        written.collect()
    }
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        for block in 0..GIVEN {
            b.gives(&id, &text(block * 1460, 1460));
        }
        told(b);
        assert_eq!(b.all().len(), GIVEN);
        assert_eq!(told(b), [3, 2, 1, 0]);
    });
    bench(|b| {
        let id = small(b, AT_ONCE);
        for block in 0..GIVEN {
            b.gives(&id, &text(block * 1460, 1460));
        }
        told(b);
        // Ten segments are a new connection's congestion window (RFC 6928, 2).
        assert_eq!(b.all().len(), 10);
        assert_eq!(told(b), [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    });
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 1500));
        told(b);
        assert_eq!(b.all().len(), 2);
        assert_eq!(told(b), [1, 0], "the text ends");
    });
}

/// RFC 9293, 3.7.4, and MUST-17.
#[test]
fn short_texts_wait_for_an_answer_unless_told_not_to() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"a");
        assert_eq!(b.one().text, b"a");
        b.gives(&id, b"b");
        b.gives(&id, b"c");
        b.none();
        b.acknowledges(1);
        assert_eq!(b.one().text, b"bc");
        // A whole segment waits for nothing.
        b.gives(&id, &text(0, 1536));
        assert_eq!(b.one().text.len(), 1460);
        b.none();
        b.acknowledges(1462);
        assert_eq!(b.one().text.len(), 76);
    });
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        for octet in [b"a", b"b", b"c"] {
            b.gives(&id, octet);
            assert_eq!(b.one().text, octet);
        }
    });
}

/// The last text of a stream does not wait: nothing comes to join it.
#[test]
fn a_finished_stream_waits_for_nothing() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"a");
        b.one();
        b.gives(&id, b"b");
        b.none();
        b.net.finish(at(b.now), &id);
        let last = b.one();
        assert_eq!((&last.text[..], last.then()), (&b"b"[..], Then::End));
    });
}

/// RFC 6298, 5: the timer runs from the first segment, doubles, and an
/// acknowledgement of something new begins it again.
#[test]
fn what_is_not_acknowledged_goes_again() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 100));
        let first = b.one();
        b.quiet(500);
        b.gives(&id, &text(100, 100));
        b.one();
        let again = b.pass(6500);
        let times: Vec<_> = again.iter().map(|(at, _)| *at).collect();
        assert_eq!(times, [1000, 3000, 7000]);
        // Both blocks' octets, cut anew.
        for (_, seen) in &again {
            assert_eq!(
                (seen.sequence(), &seen.text),
                (first.sequence(), &text(0, 200))
            );
        }
        b.acknowledges(100);
        // No measure is taken of what went twice (Karn): still doubled.
        b.quiet(7999);
        assert_eq!(b.pass(1)[0].1.text, text(100, 100));
        b.acknowledges(100);
        b.quiet(20_000);
        assert_eq!(b.acknowledged(&id), 200);
    });
}

/// A connection whose peer takes segments of 500 octets: the blocks that one
/// may give are more of them than a first window.
fn small<B: crate::Brand>(b: &mut Bench<'_, B>, options: ConnectionOptions) -> ConnectionId<B> {
    let id = b.connects_with(options);
    b.syn();
    b.accepts(SynOptions {
        segment: SegmentSize::new(500),
        ..b.syn_options()
    });
    id
}

/// RFC 6928, 2: ten segments first; one after a loss (RFC 5681, 3.1), and then
/// what is acknowledged opens more.
#[test]
fn what_is_under_way_follows_the_acknowledgements() {
    bench(|b| {
        let id = small(b, OPTIONS);
        for block in 0..GIVEN {
            b.gives(&id, &text(block * 1500, 1500));
        }
        assert_eq!(b.all().len(), 10);
        b.acknowledges(500);
        assert_eq!(b.all().len(), 2, "one for it, and one that it grew by");
        // The timer runs out: one goes, then what is acknowledged opens more.
        assert_eq!(b.pass(1000).len(), 1);
        b.acknowledges(500);
        let sent = b.all();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].text, text(2 * 500, 500));
    });
}

/// An acknowledgement of all that went, after the timer ran out: nothing of
/// it goes again.
#[test]
fn a_late_acknowledgement_leaves_nothing_to_repeat() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 1460));
        b.gives(&id, &text(1460, 1460));
        assert_eq!(b.all().len(), 2);
        assert_eq!(b.pass(1000).len(), 1);
        b.acknowledges(2920);
        b.none();
        b.quiet(5000);
        b.gives(&id, b"next");
        assert_eq!(b.one().sequence(), b.got);
    });
}

/// RFC 9293, 3.8.6: a window that shrinks takes nothing back, and nothing
/// new goes past it.
#[test]
fn a_window_bounds_what_is_new() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.window = 2000;
        b.acknowledges(0);
        b.gives(&id, &text(0, 1500));
        b.gives(&id, &text(1500, 1500));
        // 540 octets are left, less than a segment and than half the largest
        // window: they wait.
        assert_eq!(b.one().text.len(), 1460);
        b.window = 1000;
        b.acknowledges(0);
        b.none();
        b.window = 4000;
        b.acknowledges(1460);
        let lengths: Vec<_> = b.all().iter().map(|seen| seen.text.len()).collect();
        assert_eq!(lengths, [1460, 80]);
    });
}

/// A segment sent before another may come after it: its window is the older
/// one (SND.WL1, SND.WL2).
#[test]
fn an_older_segments_window_does_not_count() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        let older = Header {
            window: oer_protocols_network_wire::tcp::WindowField::new(0),
            ..b.stream(Then::Push)
        };
        b.next = b.next.wrapping_add(1);
        b.says(b"y");
        b.hears(&older, b"x");
        assert_eq!(b.reads(&id), b"xy");
        b.all();
        b.gives(&id, b"goes");
        assert_eq!(b.one().text, b"goes");
    });
}

/// A segment that was chosen waits for the port's buffer, and the peer speaks meanwhile. What it says of the window it is
/// held to: a text that the window has no room for any more does not go. What changes nothing of the segment leaves it.
#[test]
fn a_chosen_segment_goes_as_long_as_it_would_be_chosen() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        for (window, goes) in [(0, false), (0x2000, true)] {
            b.gives(&id, b"chosen");
            let chosen = b.net.poll_demand(at(b.now)).expect("it may go").grant();
            b.window = window;
            b.next = b.next.wrapping_add(1);
            b.says(b"x");
            let sent = b
                .net
                .transmit(at(b.now), chosen, super::super::unproduced, |_| true, &());
            if goes {
                assert!(sent.is_ok(), "{sent:?}");
                let frame = b.net.port_mut().sent.pop().unwrap();
                assert_eq!(seen(&frame).unwrap().text, b"chosen");
            } else {
                assert!(matches!(sent, Err(Unsent::Stale)), "{sent:?}");
                b.all();
                b.window = 0x2000;
                b.acknowledges(0);
                assert_eq!(b.one().text, b"chosen");
                b.acknowledges(6);
            }
            b.reads(&id);
            b.all();
        }
    });
}

/// RFC 9293, 3.8.6.1: a closed window is probed after a timeout, then twice
/// as late each time, for as long as the peer answers (MUST-37).
#[test]
fn a_closed_window_is_probed_and_holds_for_ever() {
    bench(|b| {
        let id = b.open();
        b.window = 0;
        b.acknowledges(0);
        b.gives(&id, &text(0, 500));
        b.none();
        let mut times = Vec::new();
        for _ in 0..12 {
            let probe = b.next_sent();
            times.push(probe.0);
            assert_eq!(probe.1.text, text(0, 1));
            b.acknowledges(0);
            b.none();
        }
        assert_eq!(times[..6], [1000, 2000, 4000, 8000, 16_000, 32_000]);
        assert_eq!(times[11] - times[10], 60_000);
        assert_eq!(b.ended(&id), None);
        // It opens: everything goes at once, the probe's octet with it.
        b.window = 4000;
        b.acknowledges(0);
        assert_eq!(b.one().text, text(0, 500));
        // The probes' spacing says nothing of the path: a loss is met in a
        // second.
        b.quiet(999);
        assert_eq!(b.pass(1).len(), 1);
        b.acknowledges(500);
        b.quiet(5000);
    });
}

/// A probe the peer took counts as any octet.
#[test]
fn a_probe_that_was_taken_is_not_sent_again() {
    bench(|b| {
        let id = b.open();
        b.window = 0;
        b.acknowledges(0);
        b.gives(&id, &text(0, 500));
        assert_eq!(b.pass(1000).len(), 1);
        b.window = 4000;
        b.acknowledges(1);
        assert_eq!(b.one().text, text(1, 499));
        assert_eq!(b.acknowledged(&id), 1);
    });
}

/// A stream's end is a number too: it goes as a probe of a closed window.
#[test]
fn a_fin_waits_for_a_window_and_probes_it() {
    bench(|b| {
        let id = b.open();
        b.window = 0;
        b.acknowledges(0);
        b.net.finish(at(b.now), &id);
        b.none();
        let sent = b.pass(1000);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1.then(), Then::End);
        assert!(sent[0].1.text.is_empty());
    });
}

#[test]
fn a_window_closed_for_longer_than_allowed_ends_it() {
    bench(|b| {
        let id = b.open_with(ConnectionOptions {
            closed_window: ClosedWindow::For(Duration::from_millis(10_000)),
            ..OPTIONS
        });
        b.window = 0;
        b.acknowledges(0);
        // Nothing waits: the time does not run.
        b.quiet(50_000);
        b.gives(&id, b"x");
        for _ in 0..9 {
            b.pass(1000);
            b.acknowledges(0);
            assert_eq!(b.ended(&id), None);
        }
        b.pass(1000);
        assert_eq!(b.ended(&id), Some(Ending::Stalled));
        assert_eq!(b.free(), POOL);
    });
}

/// MUST-20 and MUST-21: nobody answers. With a closed window, a probe's
/// answer is what is awaited.
#[test]
fn a_silent_peer_ends_it_after_the_applications_time() {
    for window in [0xFFFF, 0] {
        bench(|b| {
            let id = b.open_with(ConnectionOptions {
                user_timeout: Duration::from_millis(20_000),
                ..OPTIONS
            });
            b.window = window;
            b.acknowledges(0);
            b.quiet(50_000);
            b.gives(&id, b"x");
            let probe = if window == 0 { 1000 } else { 0 };
            b.pass(19_999 + probe);
            assert_eq!(b.ended(&id), None);
            assert!(matches!(
                b.net.progress(&id),
                Progress::Open {
                    delivery,
                    ..
                } if (delivery == Delivery::Delayed) == (window != 0)
            ));
            b.pass(1);
            assert_eq!(b.ended(&id), Some(Ending::TimedOut));
            assert_eq!(b.free(), POOL);
            b.quiet(100_000);
        });
    }
}

/// Every octet acknowledged begins the patience again.
#[test]
fn a_slow_peer_is_no_silent_one() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, &text(0, 10));
        for _ in 0..10 {
            b.pass(PATIENCE - 1000);
            assert_eq!(b.ended(&id), None);
            b.acknowledges(1);
        }
        b.quiet(PATIENCE * 2);
        assert_eq!(b.ended(&id), None);
    });
}

/// RFC 5961, 5.2, and 3.10.7.4: an acknowledgement of what was never sent is
/// answered; one older than any window is a stranger's; an old one leaves
/// its text.
#[test]
fn an_acknowledgement_counts_only_where_it_can_be() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 1000));
        b.one();
        b.acknowledges(500);
        let good = b.got;
        for (number, answered, taken) in [
            (good.wrapping_add(501), true, false),
            (good.wrapping_sub(100), false, true),
            (good.wrapping_sub(0x1_0000), true, false),
        ] {
            b.got = number;
            let header = b.stream(Then::Push);
            b.hears(&header, b"t");
            assert_eq!(b.acknowledged(&id), 500);
            assert_eq!(b.reads(&id), if taken { &b"t"[..] } else { b"" });
            if taken {
                b.next = b.next.wrapping_add(1);
                b.pass(40);
            }
            assert_eq!(b.all().len(), usize::from(answered), "{number}");
        }
        assert_eq!(b.ended(&id), None);
    });
}

/// A window too small for a segment and too small to be half of the largest
/// is used after half a second (RFC 9293, 3.8.6.2.1, rule 4).
#[test]
fn a_small_window_is_used_in_the_end() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.window = 100;
        b.acknowledges(0);
        b.gives(&id, &text(0, 1000));
        b.quiet(499);
        let sent = b.pass(1);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1.text, text(0, 100));
    });
}

#[test]
fn a_connection_has_so_many_blocks_and_no_more() {
    bench(|b| {
        let id = b.open();
        for block in 0..GIVEN {
            b.gives(&id, &text(block * 100, 100));
        }
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"more").unwrap();
        let refused = b.net.write(at(b.now), &id, block).unwrap_err();
        assert_eq!(refused.reason, WriteRefusal::Full);
        assert_eq!(b.one().text.len(), 400, "one after another, in one segment");
        b.acknowledges(100);
        b.net.write(at(b.now), &id, refused.block).unwrap();
        let empty = b.net.pool().take().unwrap();
        let refused = b.net.write(at(b.now), &id, empty).unwrap_err();
        assert_eq!(refused.reason, WriteRefusal::Empty);
    });
}

/// RFC 5681, 4.1: what was learned of the path is old after a rest.
#[test]
fn after_a_rest_the_window_is_the_first_one() {
    bench(|b| {
        let id = small(b, OPTIONS);
        let mut at_once = Vec::new();
        for round in 0..3 {
            if round == 2 {
                b.quiet(5000);
            }
            for block in 0..GIVEN {
                b.gives(&id, &text(block * 1500, 1500));
            }
            at_once.push(b.all().len());
            b.acknowledges(u32::try_from(at_once[round]).unwrap() * 500);
            let rest = u32::try_from(b.all().len()).unwrap();
            b.acknowledges(rest * 500);
        }
        assert_eq!(at_once, [10, 12, 10]);
    });
}

/// RFC 5961, 5.2 speaks of the largest window the peer ever gave, not of the
/// last one.
#[test]
fn an_old_acknowledgement_is_measured_by_the_largest_window() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 1460));
        b.one();
        b.window = 100;
        b.acknowledges(1460);
        let old = Header {
            acknowledgement: Some(oer_protocols_network_wire::tcp::SequenceNumber::new(
                b.got.wrapping_sub(1000),
            )),
            ..b.stream(Then::Push)
        };
        b.hears(&old, b"t");
        assert_eq!(b.reads(&id), b"t", "its text counts");
    });
}

/// The window closes with much under way: what goes when the timer runs out
/// asks for the window, whatever the congestion window says.
#[test]
fn a_window_that_closes_under_a_flight_is_probed() {
    bench(|b| {
        let id = b.open();
        for block in 0..3 {
            b.gives(&id, &text(block * 1460, 1460));
        }
        assert_eq!(b.all().len(), 3);
        b.window = 0;
        b.acknowledges(1460);
        b.none();
        for seconds in [1000, 2000] {
            b.quiet(seconds - 1);
            let probe = b.pass(1);
            assert_eq!(probe.len(), 1);
            assert_eq!(probe[0].1.text, text(1460, 1));
            b.acknowledges(0);
        }
        b.window = 0xFFFF;
        b.acknowledges(0);
        assert_eq!(b.all().len(), 2, "both go again at once");
    });
}

#[test]
fn a_probe_carries_what_is_owed() {
    bench(|b| {
        let id = b.open();
        b.window = 0;
        b.acknowledges(0);
        b.gives(&id, b"waits");
        b.quiet(980);
        b.says(b"late");
        let sent = b.pass(100);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            (&sent[0].1.text[..], sent[0].1.acknowledges()),
            (&b"w"[..], b.next)
        );
    });
}

/// A FIN is waited for as any octet, whoever closed first.
#[test]
fn a_fin_nobody_acknowledges_ends_by_the_applications_time() {
    for theirs_first in [false, true] {
        bench(|b| {
            let id = b.open();
            if theirs_first {
                b.closes();
                b.one();
            }
            b.net.finish(at(b.now), &id);
            b.pass(PATIENCE - 1);
            assert_eq!(b.ended(&id), None);
            b.pass(1);
            assert_eq!(b.ended(&id), Some(Ending::TimedOut));
        });
    }
}

/// RFC 6298, 5.3: what is acknowledged gives the rest its whole time.
#[test]
fn an_acknowledgement_begins_the_timer_again() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, b"a");
        b.gives(&id, b"b");
        b.all();
        b.quiet(900);
        b.acknowledges(1);
        b.quiet(999);
        assert_eq!(b.pass(1).len(), 1);
    });
}

/// SHLD-9: told at the third repeat, and taken back with the first octet
/// acknowledged.
#[test]
fn a_delivery_is_delayed_until_something_arrives() {
    bench(|b| {
        let id = b.open();
        let delivery = |b: &super::bench::Bench<'_, _>, id| match b.net.progress(id) {
            Progress::Open { delivery, .. } => delivery,
            other => panic!("it is open: {other:?}"),
        };
        b.gives(&id, b"ab");
        b.one();
        for _ in 0..2 {
            b.next_sent();
            assert_eq!(delivery(b, &id), Delivery::Going);
        }
        b.next_sent();
        assert_eq!(delivery(b, &id), Delivery::Delayed);
        b.acknowledges(1);
        assert_eq!(delivery(b, &id), Delivery::Going);
    });
}

/// The window of an acknowledgement older than the last one does not count,
/// though its segment is a newer one (3.10.7.4: SND.UNA =< SEG.ACK).
#[test]
fn an_older_acknowledgements_window_does_not_count() {
    bench(|b| {
        let id = b.open_with(AT_ONCE);
        b.gives(&id, &text(0, 10));
        b.one();
        b.acknowledges(10);
        b.says(b"w");
        let older = Header {
            acknowledgement: Some(oer_protocols_network_wire::tcp::SequenceNumber::new(
                b.got.wrapping_sub(5),
            )),
            window: oer_protocols_network_wire::tcp::WindowField::new(0),
            ..b.stream(Then::Push)
        };
        b.hears(&older, b"x");
        assert_eq!(b.reads(&id), b"wx");
        b.gives(&id, b"goes");
        assert_eq!(b.one().text, b"goes");
    });
}
