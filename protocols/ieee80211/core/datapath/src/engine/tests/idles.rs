//! When the air of the station's link came to rest, as its controller asks before the radio sleeps.

use super::commanded::{Beside, End, Station, UP0, answers, ends, tickets};
use super::receive::{
    beacon, ciphered, data, meta, on_open, on_protected, refusals, to_all, verified,
};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceProtection, ManagementTxPlan, RxMeta};

const QUIET: Duration = Duration::from_millis(50);
const IPV4: u16 = 0x0800;
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

fn ask<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, of: Idles) {
    let command = StationCommand::Idles(tickets().idles, of);
    let _ = engine.command(command, &mut around.turn());
}

/// Whether it ended by `millis`.
fn over<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, millis: u64) -> bool {
    around.micros = millis * 1_000;
    let _ = engine.due(&mut around.turn());
    match &ends(engine, around).0[..] {
        [] => false,
        [End::Idle] => true,
        other => panic!("nothing else was asked: {other:?}"),
    }
}

/// The station's rule names its network, as behind a join.
fn joined<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    protection: InterfaceProtection,
) {
    let rule = StationCommand::Receive(tickets().receive, rules::joins(), protection);
    let _ = engine.command(rule, &mut around.turn());
    assert_eq!(ends(engine, around).0, [End::Receives(Done::Done)]);
}

/// `frame` comes at `millis`.
fn comes<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    (millis, frame, meta): (u64, &[u8], RxMeta),
) {
    around.micros = millis * 1_000;
    around.port.land(frame, meta);
    let _ = engine.received(&mut around.turn());
}

/// A frame to the group at `millis`, `more` behind it.
fn group(mut frame: Vec<u8>, more: bool) -> Vec<u8> {
    frame[4..10].fill(0xff);
    frame[1] |= if more { 0x20 } else { 0 };
    frame
}

/// Beacons, our own Null with its acknowledgement and a frame to the group are no work: under them alone the link comes to
/// rest, and stays so for each later question. Data is, either way, and what waits for the air.
#[test]
fn a_link_rests_behind_its_last_data_whatever_the_sleep_itself_makes() {
    on_open(|engine, mut around| {
        joined(engine, &mut around, InterfaceProtection::Open);
        ask(engine, &mut around, Idles::Link(QUIET));
        for at in [10, 20, 30, 40] {
            comes(engine, &mut around, (at, &beacon(1), meta()));
            assert!(!over(engine, &mut around, at));
        }
        let to_group = group(data(3, IPV4, 3), false);
        comes(engine, &mut around, (45, &to_group, meta()));
        let how = SaysHow {
            plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, core::num::NonZeroU8::MIN),
            until: Instant::from_micros(1_000_000),
        };
        around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        let away = StationCommand::Is(tickets().is, StationIs::Away, how);
        let _ = engine.command(away, &mut around.turn());
        let _ = engine.transmitted(&mut around.turn());
        let (said, _) = ends(engine, &mut around);
        assert_eq!(said, [End::Is(FrameEnd::Delivered)]);
        let home = StationCommand::Is(tickets().is, StationIs::Home, how);
        let _ = engine.command(home, &mut around.turn());
        let _ = engine.transmitted(&mut around.turn());
        let _back = ends(engine, &mut around);
        assert!(over(engine, &mut around, 51), "none of it was work");
        ask(engine, &mut around, Idles::Link(QUIET));
        assert!(over(engine, &mut around, 51), "it rests yet");

        comes(engine, &mut around, (60, &data(4, IPV4, 4), meta()));
        ask(engine, &mut around, Idles::Link(QUIET));
        assert!(!over(engine, &mut around, 109));
        around.port.set_air(BEST_EFFORT, Air::Hold);
        around.net.offer(1, UP0, ACCESS_POINT_ADDRESS);
        let _ = engine.offered(&mut around.turn());
        around.micros = 130_000;
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert!(!over(engine, &mut around, 179));
        assert!(over(engine, &mut around, 180), "behind what we sent");
    });
}

/// The frames to the group are over with the one that says so, data or management, also where that one is dropped for its
/// key is yet to come, and also where it came before the question. A beacon says nothing of it, and one of another network
/// neither. Without any it is the question's own time.
#[test]
fn the_groups_frames_are_over_as_one_says_or_by_their_time() {
    on_protected(|engine, mut around| {
        joined(engine, &mut around, CCMP);
        let asks = |since: u64| Idles::Group {
            since: Instant::from_micros(since * 1_000),
            until: Instant::from_micros((since + 15) * 1_000),
        };
        let no_key = |more| {
            let mut frame = to_all(&data(1, IPV4, 1), 9, 2);
            frame[1] |= if more { 0x20 } else { 0 };
            frame
        };
        ask(engine, &mut around, asks(100));
        comes(engine, &mut around, (101, &beacon(1), meta()));
        comes(engine, &mut around, (102, &no_key(true), verified()));
        let mut strangers = group(data(5, IPV4, 5), false);
        strangers[10..16].copy_from_slice(&CLIENT_A);
        comes(engine, &mut around, (103, &strangers, meta()));
        assert!(!over(engine, &mut around, 103));
        comes(engine, &mut around, (104, &no_key(false), verified()));
        assert!(over(engine, &mut around, 104), "its header was heard");
        assert_eq!(
            refusals(&mut *engine).no_key,
            2,
            "told as lost, and no more"
        );

        let mut action = beacon(2);
        action[0] = 0xd0;
        comes(engine, &mut around, (201, &action, meta()));
        ask(engine, &mut around, asks(200));
        assert!(over(engine, &mut around, 201), "it was before the question");

        ask(engine, &mut around, asks(300));
        assert!(
            !over(engine, &mut around, 314),
            "an earlier beacon's count for nothing"
        );
        assert!(over(engine, &mut around, 315));
        let to_us = ciphered(&data(7, IPV4, 7), 1);
        ask(engine, &mut around, asks(400));
        comes(engine, &mut around, (401, &to_us, verified()));
        assert!(!over(engine, &mut around, 401), "one to us is none");
    });
}

/// It ends with the link, and without one at once.
#[test]
fn the_question_ends_with_the_link() {
    on_open(|engine, mut around| {
        ask(engine, &mut around, Idles::Link(QUIET));
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        let (mut came, _) = ends(engine, &mut around);
        came.retain(|end| *end == End::Idle);
        assert_eq!(came, [End::Idle]);
        ask(engine, &mut around, Idles::Link(QUIET));
        assert_eq!(ends(engine, &mut around).0, [End::Idle]);
    });
}

/// The word where the station is goes, and is acknowledged.
fn says<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, is: StationIs) {
    let how = SaysHow {
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, core::num::NonZeroU8::MIN),
        until: Instant::from_micros(1_000_000),
    };
    around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
    let _ = engine.command(
        StationCommand::Is(tickets().is, is, how),
        &mut around.turn(),
    );
    let _ = engine.transmitted(&mut around.turn());
    assert_eq!(ends(engine, around).0, [End::Is(FrameEnd::Delivered)]);
}

/// Data to our own address behind a sleep, while the access point was told that we sleep: it did not read the word, so the
/// next sleep is not to begin, until the station said that it is home. What came before the first sleep was on its way, and a
/// frame to the group says nothing.
#[test]
fn data_for_a_sleeper_says_that_its_word_was_not_read() {
    on_open(|engine, mut around| {
        joined(engine, &mut around, InterfaceProtection::Open);
        says(engine, &mut around, StationIs::Away);
        comes(engine, &mut around, (1, &data(1, IPV4, 1), meta()));
        assert_eq!(
            engine.waits(&around.port),
            WhoWaits::Nobody,
            "it was on its way"
        );
        engine.parts.stayed();
        let to_group = group(data(2, IPV4, 2), false);
        comes(engine, &mut around, (2, &to_group, meta()));
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
        comes(engine, &mut around, (3, &data(3, IPV4, 3), meta()));
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        says(engine, &mut around, StationIs::Home);
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
    });
}
