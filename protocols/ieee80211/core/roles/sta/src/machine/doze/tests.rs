use super::*;
use core::num::NonZeroU16;
use oer_protocols_ieee80211_wire::tsf::{TimeUnits, TsfInstant};

fn tim(count: u8, period: u8) -> Tim {
    let period = NonZeroU8::new(period).unwrap();
    Tim {
        at: Tbtt::FIRST.and(1_000),
        beacons: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
        next_dtim: NonZeroU8::new(count).unwrap_or(period),
        period,
    }
}

fn listens(beacons: u16) -> StationListenInterval {
    StationListenInterval::new(beacons).unwrap()
}

/// For every count and period, however many beacons went by since the TIM: each DTIM is the next one that has not been; a
/// listen interval ends no later than it says, at the last DTIM within it where one is.
#[test]
fn the_beacon_that_is_woken_for_is_by_the_last_tim() {
    for period in 1..=12_u8 {
        for count in 0..period {
            let tim = tim(count, period);
            let is_dtim = |at: u64| at % u64::from(period) == u64::from(count);
            for behind in 0..40_u64 {
                let next = (behind + 1..).find(|at| is_dtim(*at)).unwrap();
                let each = tim.wake(behind, Wakes::EachDtim, listens(1));
                assert_eq!(each, next, "{count} of {period}, {behind} behind");
                for interval in 1..=20_u16 {
                    let most = behind + u64::from(interval);
                    let last = (behind + 1..=most).rev().find(|at| is_dtim(*at));
                    let woken = tim.wake(behind, Wakes::EachListenInterval, listens(interval));
                    assert_eq!(
                        woken,
                        last.unwrap_or(most),
                        "{count} of {period}, {interval}"
                    );
                }
            }
        }
    }
}

fn sleeps(wakes: Wakes) -> Sleeps {
    Sleeps {
        wakes,
        ahead: Duration::from_micros(4_500),
        times: crate::request::SleepTimes::DEFAULT,
    }
}

/// The way back begins the lead before the beacon, and sooner by what the two clocks may part meanwhile. The network's time
/// is of 64 bits: where its lower 32 begin anew nothing changes.
#[test]
fn the_way_back_begins_the_lead_and_the_clocks_error_ahead() {
    let interval = 102_400_u64;
    for first in [1_000_u64, (1 << 32) / interval] {
        let mut sleeper = Sleeper::NEW;
        sleeper.tim = Some(Tim {
            at: Tbtt::FIRST.and(first),
            ..tim(0, 3)
        });
        let now = Instant::from_micros(5_000_000);
        let said = TsfInstant::from_micros(first * interval);
        let clock = NetworkClock::heard(None, said, Duration::ZERO, now);
        let each = sleeps(Wakes::EachDtim);
        let Next::Sleeps(until) = sleeper.next(now, Some(&clock), (&each, listens(1)), None) else {
            panic!("it may sleep");
        };
        let beacon = now.saturating_add(Duration::from_micros(3 * interval));
        assert_eq!(until.beacon, beacon);
        let lead = Duration::from_micros(4_500 + 3 * interval / 5_000);
        assert_eq!(until.back.saturating_add(lead), beacon);
    }
    let unread = Sleeper::NEW;
    let now = Instant::from_micros(0);
    let each = (&sleeps(Wakes::EachDtim), listens(1));
    assert_eq!(unread.next(now, None, each, None), Next::Unknown);
}

/// The access point hears of the station within half of the time for which it keeps a silent one, whatever that is beside the
/// interval of the DTIMs: no word goes behind another without a sleep between, and never one where a Null says nothing.
#[test]
fn a_word_goes_within_the_idle_period_and_never_twice_without_a_sleep() {
    const INTERVAL: u64 = 102_400;
    let begin = Instant::from_micros(1_000 * INTERVAL);
    let clock = NetworkClock::heard(
        None,
        TsfInstant::from_micros(1_000 * INTERVAL),
        Duration::ZERO,
        begin,
    );
    for (wakes, period, thousands) in [
        (Wakes::EachDtim, 10, 1),
        (Wakes::EachListenInterval, 10, 1),
        (Wakes::EachListenInterval, 1, 1),
        (Wakes::EachDtim, 30, 1),
        (Wakes::EachDtim, 3, 2),
    ] {
        for counts in [KeepAlive::Any, KeepAlive::Protected] {
            let most = MaxIdlePeriod::new(NonZeroU16::new(thousands).unwrap(), counts);
            let mut sleeper = Sleeper::NEW;
            sleeper.tim = Some(tim(0, period));
            let mut now = begin;
            let mode = PowerSave::Sleeps(sleeps(wakes));
            sleeper.said_away(NullOutcome::Delivered, now, &mode);
            let (mut words, mut slept) = (1, 0);
            let mut longest = Duration::ZERO;
            while slept < 100 {
                let how = (&sleeps(wakes), listens(10));
                match sleeper.next(now, Some(&clock), how, Some(most)) {
                    Next::Sleeps(until) => {
                        assert!(now < until.beacon);
                        longest = longest.max(until.beacon.saturating_duration_since(sleeper.told));
                        sleeper.sleeps(until, now);
                        (now, slept) = (until.beacon, slept + 1);
                    }
                    Next::Says => {
                        assert_eq!(sleeper.word, Word::SleptOn, "a sleep lies between");
                        sleeper.said_away(NullOutcome::Delivered, now, &mode);
                        words += 1;
                    }
                    Next::Unknown => panic!("the TIM was read"),
                }
            }
            match counts {
                KeepAlive::Any => assert!(longest <= most.span().divided::<2>()),
                KeepAlive::Protected => assert_eq!(words, 1),
            }
        }
    }
}

/// A period that is over before the next beacon: the station sleeps to that beacon behind each word, and no further.
#[test]
fn where_no_beacon_lies_within_the_idle_period_the_next_one_is_woken_for() {
    let begin = Instant::from_micros(0);
    let clock = NetworkClock::heard(None, TsfInstant::from_micros(0), Duration::ZERO, begin);
    let beacons = BeaconInterval::new(TimeUnits::new(1_000)).unwrap();
    let mut sleeper = Sleeper::NEW;
    sleeper.tim = Some(Tim {
        at: Tbtt::FIRST,
        beacons,
        ..tim(0, 10)
    });
    let most = Some(MaxIdlePeriod::new(NonZeroU16::MIN, KeepAlive::Any));
    let each = sleeps(Wakes::EachDtim);
    sleeper.said_away(NullOutcome::Delivered, begin, &PowerSave::Sleeps(each));
    let next = |sleeper: &Sleeper, now| sleeper.next(now, Some(&clock), (&each, listens(1)), most);
    let Next::Sleeps(until) = next(&sleeper, begin) else {
        panic!("the word was just said");
    };
    assert_eq!(until.beacon, Instant::from_micros(1_024_000));
    sleeper.sleeps(until, begin);
    assert_eq!(next(&sleeper, until.beacon), Next::Says);
}

/// Every cause that holds is named, and none that does not.
#[test]
fn all_that_keeps_a_station_awake_is_named() {
    assert_eq!(Awake::of([None]), None);
    let each = Awake::EACH.map(|what| (what != KeepsAwake::Keys).then_some(what));
    let held = Awake::of(each).unwrap();
    for what in Awake::EACH {
        assert_eq!(held.has(what), what != KeepsAwake::Keys);
    }
}
