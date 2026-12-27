//! Whether the peer lives, asked by a connection that wants it (RFC 9293, 3.8.4).

extern crate std;

use std::vec::Vec;

use oer_portable_time_values::Duration;
use oer_protocols_network_wire::tcp::{Control, Header, Then};

use super::super::at;
use super::bench::{Bench, Neighbor, OPTIONS, POOL, Seen, bench};
use crate::{Asking, ConnectionOptions, Ending, KeepAlive};

const AFTER: u32 = 20_000;
const EVERY: u32 = 5_000;
const TIMES: u8 = 3;
const ASKS: ConnectionOptions = ConnectionOptions {
    keep_alive: KeepAlive::Asks(
        Asking::new(
            Duration::from_millis(AFTER),
            Duration::from_millis(EVERY),
            TIMES,
        )
        .unwrap(),
    ),
    ..OPTIONS
};

/// The question's numbers: one that the peer has, no text, and what we have of it (SHLD-12).
fn asks<B>(b: &Bench<'_, B>, seen: &Seen, octets: u32) {
    let next = b.iss.wrapping_add(1).wrapping_add(octets);
    assert_eq!(seen.sequence(), next.wrapping_sub(1));
    assert!(seen.text.is_empty() && seen.then() == Then::More);
    assert_eq!(seen.acknowledges(), b.next);
}

/// MUST-25: a connection that does not ask for it sends nothing, however long its peer is silent.
#[test]
fn nobody_is_asked_unless_the_connection_wants_it() {
    bench(|b| {
        let id = b.open();
        b.quiet(1_000_000);
        assert_eq!(b.ended(&id), None);
    });
    assert_eq!(KeepAlive::default(), KeepAlive::Never);
}

/// MUST-26: the time runs from what was heard last, a text or an answer to a question alike, and
/// a peer that answers keeps its connection.
#[test]
fn a_peer_that_answers_is_asked_again_and_again() {
    bench(|b| {
        let id = b.open_with(ASKS);
        for _ in 0..5 {
            b.quiet(AFTER - 1);
            let sent = b.pass(1);
            assert_eq!(sent.len(), 1);
            asks(b, &sent[0].1, 0);
            b.quiet(100);
            b.acknowledges(0);
            b.none();
        }
        b.quiet(AFTER / 2);
        b.hears(&b.stream(Then::Push), b"text");
        b.next = b.next.wrapping_add(4);
        assert_eq!(b.pass(AFTER - 1).len(), 1, "its acknowledgement alone");
        let sent = b.pass(1);
        assert_eq!(sent.len(), 1);
        asks(b, &sent[0].1, 0);
        assert_eq!(b.ended(&id), None);
    });
}

/// MUST-29: a question without an answer says nothing. After the last of them the connection
/// ends, its blocks home.
#[test]
fn a_peer_that_is_gone_is_found_out() {
    bench(|b| {
        let id = b.open_with(ASKS);
        let sent = b.pass(AFTER + 2 * EVERY);
        let times: Vec<u32> = sent.iter().map(|(at, _)| at - sent[0].0).collect();
        assert_eq!(times, [0, EVERY, 2 * EVERY]);
        for (_, seen) in &sent {
            asks(b, seen, 0);
        }
        b.quiet(EVERY - 1);
        assert_eq!(b.ended(&id), None);
        b.quiet(1);
        assert_eq!(b.ended(&id), Some(Ending::TimedOut));
        assert_eq!(b.free(), POOL);
    });
}

/// An answer to the last question is as one to the first.
#[test]
fn a_late_answer_begins_the_time_anew() {
    bench(|b| {
        let id = b.open_with(ASKS);
        assert_eq!(b.pass(AFTER + 3 * EVERY - 1).len(), 3);
        b.acknowledges(0);
        b.quiet(AFTER - 1);
        assert_eq!(b.pass(1).len(), 1);
        assert_eq!(b.ended(&id), None);
    });
}

/// A peer that began anew knows of no connection and says so.
#[test]
fn a_peer_that_forgot_resets_it() {
    bench(|b| {
        let id = b.open_with(ASKS);
        assert_eq!(b.pass(AFTER).len(), 1);
        // RFC 9293, 3.5.2, group 1: a RST with the question's acknowledgement for its number.
        let reset = Header {
            acknowledgement: None,
            ..b.peers(Control::Reset)
        };
        b.hears(&reset, &[]);
        b.none();
        assert_eq!(b.ended(&id), Some(Ending::Reset));
    });
}

/// MUST-26: nothing is asked while something of ours waits: it asks by itself, and the
/// connection's own time bounds that. Once it is taken the questions begin again.
#[test]
fn nothing_is_asked_while_a_text_waits_for_its_answer() {
    bench(|b| {
        let id = b.open_with(ASKS);
        assert_eq!(b.pass(AFTER).len(), 1);
        b.gives(&id, b"x");
        let sent = b.pass(AFTER + 4 * EVERY);
        assert!(
            sent.iter().all(|(_, seen)| seen.text == b"x"),
            "it is repeated, and nothing else goes: {sent:?}"
        );
        assert_eq!(b.ended(&id), None);
        b.acknowledges(1);
        b.quiet(AFTER - 1);
        let sent = b.pass(1);
        assert_eq!(sent.len(), 1);
        asks(b, &sent[0].1, 1);
    });
}

/// Ours is closed and the peer's half stays open for ever: that is asked too, by the number of
/// our FIN.
#[test]
fn a_peer_that_never_closes_its_half_is_asked() {
    bench(|b| {
        let id = b.open_with(ASKS);
        b.net.finish(at(b.now), &id);
        assert_eq!(b.one().then(), Then::End);
        b.acknowledges(1);
        b.quiet(AFTER - 1);
        let sent = b.pass(1 + 2 * EVERY);
        assert_eq!(sent.len(), 3);
        asks(b, &sent[0].1, 1);
        b.pass(EVERY);
        assert_eq!(b.ended(&id), Some(Ending::TimedOut));
    });
}

/// A question that finds no way counts as one that has no answer: here nobody answers for the
/// peer's address any more.
#[test]
fn a_question_that_cannot_go_counts() {
    // Past the neighbor's life.
    const LATER: u32 = 70_000;
    bench(|b| {
        let every = Duration::from_millis(EVERY);
        let asking = Asking::new(Duration::from_millis(LATER), every, TIMES).unwrap();
        let id = b.open_with(ConnectionOptions {
            keep_alive: KeepAlive::Asks(asking),
            ..OPTIONS
        });
        b.neighbor = Neighbor::Silent;
        b.quiet(LATER + 3 * EVERY - 1);
        assert_eq!(b.ended(&id), None);
        b.quiet(1);
        assert_eq!(b.ended(&id), Some(Ending::TimedOut));
    });
}

/// MUST-29 and MUST-27: a question alone, or a time that is none, is no way to ask.
#[test]
fn one_question_is_too_few() {
    let second = Duration::from_secs(1);
    let none = Duration::from_secs(0);
    assert!(Asking::new(second, second, 2).is_some());
    for (after, every, times) in [(second, second, 1), (none, second, 2), (second, none, 2)] {
        assert_eq!(Asking::new(after, every, times), None);
    }
}
