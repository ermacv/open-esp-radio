use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_wire::tcp::{SackBlock, SequenceNumber};

use super::{Answer, COPIES, Carried, Mended, Mood, PERSISTS, Rack};
use crate::tcp::flight::{Delivered, Flight, How, Times, Went};
use crate::tcp::rto::Rto;
use crate::tcp::tests::{number, span};

const fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1000)
}

const fn millis(millis: u32) -> Duration {
    Duration::from_millis(millis)
}

/// A path whose handshake took 100 ms.
fn path() -> (Rack, Rto) {
    let mut rto = Rto::new();
    rto.measured(millis(100));
    (Rack::new(at(0), number(0), rto.smoothed()), rto)
}

fn segment(end: usize, sent: u64, times: Times) -> Delivered {
    Delivered {
        end: number(end),
        octets: span(10),
        sent: at(sent),
        times,
        went: Went::Whole,
        how: How::Kept,
    }
}

fn answer(acknowledged: usize, blocks: &[SackBlock]) -> Answer<'_> {
    Answer {
        number: number(acknowledged),
        blocks,
        acknowledged: span(0),
    }
}

fn block(left: usize, right: usize) -> SackBlock {
    SackBlock {
        left: number(left),
        right: number(right),
    }
}

/// Tell `rack` of a copy in a round trip of its own.
fn duplicate(rack: &mut Rack, acknowledged: usize) {
    let blocks = [block(acknowledged - 1, acknowledged)];
    let mended = rack.answered(&answer(acknowledged, &blocks), number(acknowledged));
    assert_eq!(mended, Mended::Nothing);
}

/// 6.2, step 4: `RACK_update_reo_wnd`.
#[test]
fn the_reordering_window_is_a_quarter_until_told_otherwise() {
    let (mut rack, rto) = path();
    let window = |rack: &Rack, mood, kept| rack.window(mood, kept, &rto).as_micros() / 1000;
    assert_eq!(window(&rack, Mood::Open, COPIES - 1), 25);
    assert_eq!(window(&rack, Mood::Open, COPIES), 0);
    assert_eq!(window(&rack, Mood::Recovering, 0), 0);
    // One arrives below what is there already: the order is broken for good.
    rack.delivered(at(100), &segment(20, 0, Times::Once));
    rack.delivered(at(101), &segment(10, 0, Times::Once));
    for mood in [Mood::Open, Mood::Recovering] {
        assert_eq!(window(&rack, mood, COPIES), 25);
    }
    // A quarter more for each round trip with a copy, a round trip at most.
    for (nth, quarters) in (1..).zip([2, 3, 4, 4, 4]) {
        duplicate(&mut rack, nth * 100);
        assert_eq!(window(&rack, Mood::Open, 0), quarters * 25);
    }
    // Sixteen recoveries without one, and it is a quarter again.
    for _ in 1..PERSISTS {
        rack.recovered();
        assert_eq!(window(&rack, Mood::Open, 0), 100);
    }
    rack.recovered();
    assert_eq!(window(&rack, Mood::Open, 0), 25);
}

/// One round trip's copies widen the window once.
#[test]
fn a_round_trip_counts_once() {
    let (mut rack, _) = path();
    let blocks = [block(0, 10)];
    let twice = [block(20, 30), block(20, 60)];
    // Below the number, and within the second block (RFC 2883, 4).
    for (acknowledged, blocks, quarters) in [
        (10, &blocks[..], 2),
        (11, &blocks[..], 2),
        (15, &twice[..], 2),
        (61, &twice[..], 3),
        // A block that is not a copy.
        (200, &[block(210, 220), block(230, 240)][..], 3),
    ] {
        rack.answered(&answer(acknowledged, blocks), number(60));
        assert_eq!(rack.quarters, quarters, "{acknowledged}");
    }
}

/// 6.2, step 1: the least round trip of the last minutes.
#[test]
fn a_least_round_trip_is_not_believed_for_ever() {
    let (mut rack, rto) = path();
    let quarter = |rack: &Rack| rack.window(Mood::Open, 0, &rto).as_micros() / 1000;
    rack.delivered(at(1040), &segment(10, 1000, Times::Once));
    assert_eq!(quarter(&rack), 10);
    rack.delivered(at(2080), &segment(20, 2000, Times::Once));
    assert_eq!(quarter(&rack), 10);
    let later = 1040 + 300_000;
    rack.delivered(at(later), &segment(30, later - 80, Times::Once));
    assert_eq!(quarter(&rack), 20);
}

/// 6.2, step 2, 2: which copy arrived is not told, so one that went less than
/// a round trip ago says nothing. What it would have said: all are lost.
#[test]
fn a_repeat_answered_too_soon_says_nothing() {
    for (trip, says) in [(99, false), (100, true)] {
        let (mut rack, rto) = path();
        let mut places = Flight::<4>::new();
        let flight = places.view_mut();
        flight.begin(number(0));
        flight.goes(number(0), number(10), at(500));
        rack.delivered(at(600 + trip), &segment(20, 600, Times::Again));
        let found = rack.detect(at(600 + trip), Mood::Recovering, &rto, flight);
        assert_eq!(found.latest.is_some(), says, "{trip}");
    }
    // With no round trip known none can be told.
    let mut rack = Rack::new(at(0), number(0), None);
    rack.delivered(at(5000), &segment(20, 600, Times::Again));
    assert_eq!(rack.newest, super::Newest::None);
}

/// `RACK_sent_after`: of one time the higher in number went later.
#[test]
fn of_one_time_the_higher_number_is_the_later() {
    let (mut rack, rto) = path();
    let mut places = Flight::<4>::new();
    let flight = places.view_mut();
    flight.begin(SequenceNumber::new(number(0).get()));
    for (from, to, sent) in [(0, 10, 6), (10, 20, 7), (20, 30, 7), (30, 40, 7)] {
        flight.goes(number(from), number(to), at(sent));
    }
    flight.acknowledge(number(0), &[block(20, 30)], |segment| {
        rack.delivered(at(107), segment);
    });
    let found = rack.detect(at(107), Mood::Recovering, &rto, flight);
    assert_eq!((found.latest, found.settles), (Some(at(7)), None));
    // The one that went before and the one of its time below it; not the one behind.
    assert_eq!((flight.lost(), flight.under_way()), (2, span(10)));
}

/// 7.2: when a probe goes.
#[test]
fn a_probe_waits_two_round_trips_and_for_a_delayed_answer() {
    let (mut rack, rto) = path();
    let mut places = Flight::<4>::new();
    let flight = places.view_mut();
    flight.begin(number(0));
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
    flight.goes(number(0), number(10), at(0));
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), Some(millis(400)));
    assert_eq!(
        rack.awaits(Mood::Open, &Rto::new(), flight),
        Some(millis(1000))
    );
    flight.goes(number(10), number(20), at(0));
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), Some(millis(200)));
    assert_eq!(rack.awaits(Mood::Recovering, &rto, flight), None);
    // One is out, then answered; and one more only after a round trip.
    rack.probed(number(20), Carried::Again);
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
    rack.answered(&answer(20, &[block(10, 20)]), number(20));
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
    rack.measured();
    assert!(rack.awaits(Mood::Open, &rto, flight).is_some());
    // The round trip may have been measured while it was out.
    rack.probed(number(20), Carried::Again);
    rack.measured();
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
    rack.answered(&answer(20, &[block(10, 20)]), number(20));
    assert!(rack.awaits(Mood::Open, &rto, flight).is_some());
    // With one kept the peer has spoken, and with one lost there is work.
    flight.acknowledge(number(0), &[block(10, 20)], |_| {});
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
    flight.forget_kept();
    flight.lose_first();
    assert_eq!(rack.awaits(Mood::Open, &rto, flight), None);
}

/// 7.4.2: what the answers to a probe say of a loss it mended itself.
#[test]
fn a_probe_that_mended_a_loss_is_told_by_what_follows() {
    /// What was carried, the answers as (number, moved by, a copy told), and
    /// whether a loss was mended.
    type Row = (Carried, &'static [(usize, usize, bool)], Mended);
    let rows: [Row; 7] = [
        // New octets are no repeat.
        (Carried::New, &[(100, 10, false)], Mended::Nothing),
        // One answer for the whole: which copy it is of is not told yet.
        (Carried::Again, &[(100, 10, false)], Mended::Nothing),
        // A second for the other copy, or one that names the copy.
        (
            Carried::Again,
            &[(100, 10, false), (100, 0, false)],
            Mended::Nothing,
        ),
        (Carried::Again, &[(100, 10, true)], Mended::Nothing),
        // The next number, and no copy was told of: there was one alone.
        (
            Carried::Again,
            &[(100, 10, false), (110, 10, false)],
            Mended::ByProbe,
        ),
        // Before its end nothing is said.
        (Carried::Again, &[(90, 10, false)], Mended::Nothing),
        // It is told once.
        (
            Carried::Again,
            &[(110, 10, false), (120, 10, false)],
            Mended::Nothing,
        ),
    ];
    for (nth, (carried, answers, mended)) in rows.into_iter().enumerate() {
        let (mut rack, _) = path();
        rack.probed(number(100), carried);
        let mut last = Mended::Nothing;
        for &(to, moved, copy) in answers {
            let blocks = [block(90, 100)];
            last = rack.answered(
                &Answer {
                    number: number(to),
                    blocks: if copy { &blocks } else { &[] },
                    acknowledged: span(moved),
                },
                number(200),
            );
        }
        assert_eq!(last, mended, "row {nth}");
    }
}

/// 6.2, step 2: "in ascending order of Segment.xmit_ts". Of what one
/// acknowledgement tells of, the segment that went last gives the round trip,
/// wherever it lies in the stream.
#[test]
fn the_round_trip_is_of_the_segment_that_went_last() {
    let (mut rack, rto) = path();
    let mut places = Flight::<4>::new();
    let flight = places.view_mut();
    flight.begin(number(0));
    for (from, to, sent) in [(0, 10, 0), (10, 20, 0), (20, 30, 0), (30, 40, 150)] {
        flight.goes(number(from), number(to), at(sent));
    }
    flight.lose_first();
    flight.goes(number(0), number(10), at(200));
    // The repeat, which took 100 ms, and the third, which went at 0.
    flight.acknowledge(number(10), &[block(20, 30)], |segment| {
        rack.delivered(at(300), segment);
    });
    let found = rack.detect(at(300), Mood::Recovering, &rto, flight);
    // The last went before the repeat, and more than 100 ms ago.
    assert_eq!((found.latest, found.settles), (Some(at(150)), None));
}

/// 6.2, step 3: every segment that arrived moves RACK.fack, also a repeat
/// that says nothing of the time.
#[test]
fn a_repeat_answered_too_soon_still_moves_what_is_there() {
    let (mut rack, rto) = path();
    rack.delivered(at(150), &segment(20, 100, Times::Again));
    // One that went once arrives below it: the order is broken.
    rack.delivered(at(151), &segment(10, 0, Times::Once));
    let window = rack.window(Mood::Recovering, 0, &rto);
    assert_eq!(window.as_micros() / 1000, 25);
}

/// Each acknowledgement gives a round trip of its own, also one that tells of
/// older segments alone.
#[test]
fn a_later_acknowledgement_of_older_segments_has_its_own_round_trip() {
    let (mut rack, rto) = path();
    let mut places = Flight::<4>::new();
    let flight = places.view_mut();
    flight.begin(number(0));
    flight.goes(number(0), number(10), at(35));
    rack.delivered(at(150), &segment(30, 50, Times::Once));
    rack.delivered(at(180), &segment(20, 40, Times::Once));
    // The first went before both. By the second's trip of 140 ms, a quarter
    // of 100 and its own time it is late at 200; by the first's at 160.
    let found = rack.detect(at(180), Mood::Open, &rto, flight);
    assert_eq!((found.latest, found.settles), (None, Some(at(200))));
}
