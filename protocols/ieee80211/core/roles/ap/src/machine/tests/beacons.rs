//! The beacons: when they go, what they say and what follows them.

use super::*;

const INTERVAL: u64 = 102_400;

/// The beacon handed out last: the TIM's bitmap control and first octet.
fn tim(bench: &Bench<'_>) -> (u8, u8) {
    let mut element = 36;
    while bench.frame[element] != 5 {
        element += 2 + usize::from(bench.frame[element + 1]);
    }
    (bench.frame[element + 4], bench.frame[element + 5])
}

fn beacon_ended(bench: &mut Bench<'_>, end: ApFrameEnd) -> String {
    bench.ap.frame_ended(ApTxTag::Beacon, end, at(bench.now));
    bench.steps()
}

#[test]
fn beacons_follow_the_tsf_and_a_late_one_moves_no_other() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    assert_eq!(bench.ap.poll_deadline(), None);
    let since = 5_000;
    bench.ap.tsf_started(at(since));
    bench.now = since;
    assert_eq!(bench.steps(), "beacon");
    // One is out at a time, however late its end.
    bench.now = since + INTERVAL + 700;
    assert_eq!(bench.ap.poll_deadline(), None);
    assert_eq!(bench.steps(), "");
    assert_eq!(
        beacon_ended(&mut bench, ApFrameEnd::Unacknowledged),
        "beacon"
    );
    beacon_ended(&mut bench, ApFrameEnd::Unacknowledged);
    assert_eq!(bench.ap.poll_deadline(), Some(at(since + 2 * INTERVAL)));
    bench.now = since + 2 * INTERVAL - 1;
    assert_eq!(bench.steps(), "");
    bench.now += 1;
    assert_eq!(bench.steps(), "beacon");
    beacon_ended(&mut bench, ApFrameEnd::NotSent);
    bench.ap.tsf_stopped();
    assert_eq!(bench.ap.poll_deadline(), None);
    // A network that does not serve beacons nothing.
    bench.ap.tsf_started(at(bench.now));
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "remove group key");
}

#[test]
fn the_tim_names_the_sleeping_clients_that_an_msdu_waits_for() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    for index in 0..CLIENTS {
        bench.admit(&mut Client::new(place(index).to_u8() + 1), index);
    }
    bench.waiting = vec![0, 2];
    bench.ap.tsf_started(at(0));
    // (who sleeps, the bitmap's first octet).
    for (asleep, octet) in [(vec![], 0), (vec![0, 1], 0b0010), (vec![2], 0b1000)] {
        bench.asleep = asleep;
        assert!(bench.steps().contains("beacon"));
        assert_eq!(tim(&bench), (0, octet));
        beacon_ended(&mut bench, ApFrameEnd::Unacknowledged);
        bench.now += INTERVAL;
    }
}

#[test]
fn the_group_goes_after_a_dtim_beacon_that_announced_it_and_went() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    bench.group = GroupTraffic::Waits;
    bench.ap.tsf_started(at(0));
    // Every second beacon is a DTIM one, the period's last.
    for (end, group, after) in [
        (ApFrameEnd::Unacknowledged, 0, ""),
        (ApFrameEnd::Unacknowledged, 1, "group after beacon"),
        (ApFrameEnd::Unacknowledged, 0, ""),
        (ApFrameEnd::NotSent, 1, ""),
    ] {
        assert_eq!(bench.steps(), "beacon");
        assert_eq!(tim(&bench).0, group);
        assert_eq!(beacon_ended(&mut bench, end), after);
        bench.now += INTERVAL;
    }
}

/// What a DTIM beacon announced has not all gone as the next beacon is due: that one, which is
/// no DTIM, says so and opens no window, since the first goes on. The next DTIM beacon opens it
/// anew.
#[test]
fn a_beacon_inside_the_groups_window_says_that_it_goes_on() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    bench.ap.tsf_started(at(0));
    for (group, bit, after) in [
        (GroupTraffic::Nothing, 0, ""),
        (GroupTraffic::Waits, 1, "group after beacon"),
        (GroupTraffic::Going, 1, ""),
        (GroupTraffic::Going, 1, "group after beacon"),
        (GroupTraffic::Waits, 0, ""),
    ] {
        bench.group = group;
        assert_eq!(bench.steps(), "beacon");
        assert_eq!(tim(&bench).0, bit, "{group:?}");
        assert_eq!(beacon_ended(&mut bench, ApFrameEnd::Unacknowledged), after);
        bench.now += INTERVAL;
    }
}

/// A beacon on its way when the run ends says nothing to the next run.
#[test]
fn a_beacon_across_a_finished_run_opens_no_group_window() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    bench.group = GroupTraffic::Waits;
    bench.ap.tsf_started(at(0));
    bench.now = INTERVAL;
    assert_eq!(bench.steps(), "beacon");
    assert_eq!(tim(&bench).0, 1);
    bench.ap.finish();
    assert_eq!(bench.steps(), "stopped");
    bench.ap.start(&mut bench.random).unwrap();
    assert_eq!(bench.steps(), "started");
    bench.ap.tsf_started(at(bench.now));
    assert_eq!(bench.steps(), "");
    assert_eq!(
        beacon_ended(&mut bench, ApFrameEnd::Unacknowledged),
        "beacon"
    );
}
