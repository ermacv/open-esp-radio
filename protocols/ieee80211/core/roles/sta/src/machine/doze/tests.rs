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
        let until = sleeper.until(now, Some(&clock), &each, listens(1)).unwrap();
        let beacon = now.saturating_add(Duration::from_micros(3 * interval));
        assert_eq!(until.beacon, beacon);
        let lead = Duration::from_micros(4_500 + 3 * interval / 5_000);
        assert_eq!(until.back.saturating_add(lead), beacon);
    }
    let unread = Sleeper::NEW;
    let now = Instant::from_micros(0);
    assert_eq!(
        unread.until(now, None, &sleeps(Wakes::EachDtim), listens(1)),
        None
    );
}

/// The access point hears of the station within half of what it waits, and never where a Null would say nothing to it.
#[test]
fn a_word_goes_within_the_idle_period_where_it_counts() {
    let mut sleeper = Sleeper::NEW;
    sleeper.told = Instant::from_micros(1_000);
    let most = |counts| Some(MaxIdlePeriod::new(NonZeroU16::MIN, counts));
    let half = Instant::from_micros(1_000 + 512_000);
    let before = Instant::from_micros(1_000 + 511_999);
    assert!(sleeper.is_idle_by(half, most(KeepAlive::Any)));
    assert!(!sleeper.is_idle_by(before, most(KeepAlive::Any)));
    assert!(!sleeper.is_idle_by(half, most(KeepAlive::Protected)));
    assert!(!sleeper.is_idle_by(half, None));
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
