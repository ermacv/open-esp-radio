extern crate std;

use oer_protocols_network_wire::tcp::{Control, Header, SequenceNumber, Then};

use super::super::at;
use super::bench::{POOL, REST, bench, text};
use crate::{EndRefused, Ending, Read, WriteRefusal};

/// ESTABLISHED, FIN-WAIT-1, FIN-WAIT-2, TIME-WAIT.
#[test]
fn we_close_first_and_wait() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"last");
        b.net.finish(at(b.now), &id).unwrap();
        let fin = b.one();
        assert_eq!((&fin.text[..], fin.then()), (&b"last"[..], Then::End));
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"more").unwrap();
        let refused = b.net.write(at(b.now), &id, block).unwrap_err();
        assert_eq!(refused.reason, WriteRefusal::Over);
        b.net.pool().give(refused.block);
        b.acknowledges(5);
        b.none();
        assert_eq!((b.acknowledged(&id), b.ended(&id)), (4, None));
        // The peer still speaks (3.6.1).
        b.says(b"still here");
        assert_eq!(b.reads(&id), b"still here");
        assert_eq!(b.pass(40).len(), 1);
        b.closes();
        let last = b.one();
        assert_eq!((last.sequence(), last.acknowledges()), (b.got, b.next));
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
        let end = b.net.take_end(id).unwrap();
        assert_eq!((end.ending, end.acknowledged), (Ending::Finished, 4));
        assert_eq!(b.free(), POOL);
    });
}

/// CLOSE-WAIT, LAST-ACK.
#[test]
fn the_peer_closes_first_and_nobody_waits_here() {
    bench(|b| {
        let id = b.open();
        b.says(b"bye");
        b.closes();
        assert_eq!(b.one().acknowledges(), b.next);
        assert_eq!(b.reads(&id), b"bye");
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
        assert_eq!(b.ended(&id), None);
        b.gives(&id, b"answer");
        assert_eq!(b.one().text, b"answer");
        b.acknowledges(6);
        b.net.finish(at(b.now), &id).unwrap();
        let fin = b.one();
        assert_eq!((fin.then(), fin.acknowledges()), (Then::End, b.next));
        b.acknowledges(1);
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        b.none();
        // Nothing of the pair is left: a stranger's segment is reset.
        b.hears(&b.stream(Then::More), &[]);
        assert!(b.one().is_reset());
    });
}

/// FIN-WAIT-1, CLOSING, TIME-WAIT: both close at once.
#[test]
fn both_close_at_once_and_wait() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.closes();
        let answer = b.one();
        assert_eq!((answer.then(), answer.acknowledges()), (Then::More, b.next));
        assert_eq!(b.ended(&id), None);
        b.acknowledges(1);
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        b.none();
        // TIME-WAIT has the pair: their FIN again is answered, not reset.
        b.next = b.next.wrapping_sub(1);
        b.closes();
        assert_eq!(b.one().acknowledges(), b.next);
    });
}

/// FIN-WAIT-1 to TIME-WAIT in one segment.
#[test]
fn a_fin_that_acknowledges_ours_ends_both_halves() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.got = b.got.wrapping_add(1);
        b.closes();
        assert_eq!(b.one().acknowledges(), b.next);
        assert_eq!(b.ended(&id), Some(Ending::Finished));
    });
}

/// A FIN is a number: it goes again until it is acknowledged, and an
/// acknowledgement of the text before it is not one of it.
#[test]
fn a_fin_goes_again_until_it_is_acknowledged() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, b"xyz");
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.acknowledges(3);
        b.none();
        assert_eq!(b.acknowledged(&id), 3);
        let again = b.pass(1000);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].1.then(), Then::End);
        assert!(again[0].1.text.is_empty());
        assert_eq!(again[0].1.sequence(), b.got);
        b.acknowledges(1);
        b.quiet(10_000);
        assert_eq!(b.ended(&id), None, "their half is open");
    });
}

/// TIME-WAIT: 3.10.7.4 and 3.10.8, and departure 8 of the README.
#[test]
fn a_pair_at_rest_answers_what_takes_numbers_and_ends_in_time() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.acknowledges(1);
        b.closes();
        b.one();
        b.net.take_end(id).unwrap();
        // Its FIN again begins the wait again.
        b.quiet(REST - 1000);
        b.next = b.next.wrapping_sub(1);
        b.closes();
        let answer = b.one();
        assert_eq!((answer.sequence(), answer.acknowledges()), (b.got, b.next));
        assert_eq!(b.net.poll_deadline(), Some(at(b.now + REST)));
        // A RST ends nothing, an acknowledgement asks for nothing.
        b.hears(&b.peers(Control::Reset), &[]);
        b.hears(&b.stream(Then::More), &[]);
        b.none();
        b.quiet(REST - 1);
        b.hears(&b.stream(Then::Push), b"old");
        assert!(!b.one().is_reset());
        b.quiet(1);
        b.hears(&b.stream(Then::Push), b"old");
        assert!(b.one().is_reset(), "the pair is nobody's");
    });
}

/// An active open never has a pair that rests: whatever number the peer
/// remembers, it is another connection's. More pairs than there is memory
/// for: the oldest goes.
#[test]
fn an_open_takes_no_pair_that_rests() {
    bench(|b| {
        let mut ports = std::vec::Vec::new();
        for _ in 0..3 {
            let id = b.open();
            ports.push(b.port);
            b.net.finish(at(b.now), &id).unwrap();
            b.one();
            b.got = b.got.wrapping_add(1);
            b.closes();
            b.one();
            b.net.take_end(id).unwrap();
            b.next = b.next.wrapping_add(1000);
        }
        ports.dedup();
        assert_eq!(ports.len(), 3);
        // The first was given away, the others rest.
        for (port, reset) in [(ports[0], true), (ports[1], false), (ports[2], false)] {
            b.port = port;
            b.hears(&b.stream(Then::Push), b"old");
            assert_eq!(b.one().is_reset(), reset);
        }
    });
}

/// 3.10.5: the peer is told, and everything comes home at once.
#[test]
fn an_abort_resets_the_peer() {
    bench(|b| {
        let id = b.open();
        b.gives(&id, &text(0, 1460));
        b.gives(&id, &text(0, 1460));
        b.says(b"unread");
        assert_eq!(b.all().len(), 2);
        b.acknowledges(1460);
        let end = b.net.abort(at(b.now), id, &mut ()).unwrap();
        assert_eq!((end.ending, end.acknowledged), (Ending::Aborted, 1460));
        assert_eq!(b.free(), POOL);
        let reset = b.one();
        assert!(reset.is_reset());
        assert_eq!(reset.sequence(), b.got.wrapping_add(1460));
        b.quiet(10_000);
    });
}

/// 3.10.7.4, with RFC 5961, 3.2: at RCV.NXT exactly. What was not read goes.
#[test]
fn a_reset_ends_every_open_state() {
    for state in 0..4 {
        bench(|b| {
            let id = b.open();
            b.says(b"unread");
            if state & 1 != 0 {
                b.closes();
            }
            if state & 2 != 0 {
                b.net.finish(at(b.now), &id).unwrap();
            }
            b.all();
            for other in [b.next.wrapping_add(1), b.next.wrapping_sub(1)] {
                let false_one = Header {
                    sequence: SequenceNumber::new(other),
                    ..b.peers(Control::Reset)
                };
                b.hears(&false_one, &[]);
                assert_eq!(b.ended(&id), None);
            }
            let neighbors = b.net.neighbors_changed();
            b.hears(&b.peers(Control::Reset), &[]);
            assert_eq!(b.ended(&id), Some(Ending::Reset));
            assert_ne!(b.net.neighbors_changed(), neighbors, "its neighbor is free");
            assert!(matches!(b.net.read(&id), Ok(Read::Ended(Ending::Reset))));
            assert_eq!(b.free(), POOL);
        });
    }
}

/// What came in order before a normal end is still there after it.
#[test]
fn what_was_received_outlives_the_connection() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.got = b.got.wrapping_add(1);
        b.says(b"read me later");
        b.closes();
        b.one();
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        b.quiet(REST * 2);
        assert_eq!(b.reads(&id), b"read me later");
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
        // Or it goes home with the end.
        assert_eq!(b.free(), POOL);
    });
}

#[test]
fn an_end_is_taken_once_and_not_before() {
    bench(|b| {
        let id = b.open();
        let Err(EndRefused::Running(id)) = b.net.take_end(id) else {
            panic!("it runs");
        };
        b.gives(&id, b"counted");
        b.one();
        b.acknowledges(7);
        b.says(b"never read");
        b.closes();
        b.net.finish(at(b.now), &id).unwrap();
        b.all();
        b.acknowledges(1);
        assert!(b.net.take_end(id).is_ok());
        assert_eq!(b.free(), POOL);
        // Its place serves another, which begins at none.
        let id = b.open();
        assert_eq!(b.acknowledged(&id), 0);
    });
}

/// Whatever state it is in: the FIN stays the one that was asked for first,
/// and so does who waits in TIME-WAIT.
#[test]
fn a_second_finish_is_the_first() {
    bench(|b| {
        let id = b.open();
        b.net.finish(at(b.now), &id).unwrap();
        b.one();
        b.net.finish(at(b.now), &id).unwrap();
        b.closes();
        b.one();
        // Theirs came in between: we still closed first.
        b.net.finish(at(b.now), &id).unwrap();
        b.none();
        b.acknowledges(1);
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        b.net.finish(at(b.now), &id).unwrap();
        b.none();
        b.hears(&b.stream(Then::Push), b"old");
        assert!(!b.one().is_reset(), "the pair rests");
    });
}
