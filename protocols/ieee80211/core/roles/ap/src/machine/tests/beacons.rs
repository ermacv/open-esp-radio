//! The beacons: when they go, what they say and what follows them.

use super::*;

const INTERVAL: u64 = 102_400;

fn beacon_ended(bench: &mut Bench<'_>, end: FrameEnd) -> String {
    bench.frame_ends(TxTag::Beacon, end);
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
        beacon_ended(&mut bench, FrameEnd::NotAcknowledged),
        "beacon"
    );
    beacon_ended(&mut bench, FrameEnd::NotAcknowledged);
    assert_eq!(bench.ap.poll_deadline(), Some(at(since + 2 * INTERVAL)));
    bench.now = since + 2 * INTERVAL - 1;
    assert_eq!(bench.steps(), "");
    bench.now += 1;
    assert_eq!(bench.steps(), "beacon");
    beacon_ended(&mut bench, NOT_SENT);
    bench.ap.tsf_stopped();
    assert_eq!(bench.ap.poll_deadline(), None);
    // A network that does not serve beacons nothing.
    bench.ap.tsf_started(at(bench.now));
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "bss stops");
}

/// Every beacon counts to the next DTIM one, for the engine, which writes its TIM.
#[test]
fn a_beacon_counts_to_the_next_dtim_one() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    bench.ap.tsf_started(at(0));
    for count in [1, 0, 1, 0] {
        assert_eq!(bench.steps(), "beacon");
        let FrameClass::Beacon(tim) = bench.order.unwrap().class else {
            panic!("it is a beacon");
        };
        assert_eq!(tim.count().get(), count);
        let next = bench.now + INTERVAL;
        assert_eq!(bench.order.unwrap().until, at(next));
        assert_eq!(beacon_ended(&mut bench, FrameEnd::Delivered), "");
        bench.now = next;
    }
}

/// A beacon on its way when the run ends is awaited by the next run's.
#[test]
fn a_beacon_across_a_finished_run_goes_before_the_next_ones() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    bench.ap.tsf_started(at(0));
    bench.now = INTERVAL;
    assert_eq!(bench.steps(), "beacon");
    bench.ap.finish();
    assert_eq!(bench.steps(), "stopped");
    bench.start();
    bench.ap.tsf_started(at(bench.now));
    assert_eq!(bench.steps(), "");
    assert_eq!(
        beacon_ended(&mut bench, FrameEnd::NotAcknowledged),
        "beacon"
    );
}
