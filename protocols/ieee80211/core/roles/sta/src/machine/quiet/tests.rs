extern crate std;

use super::*;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

const TU: u64 = 1_024;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn tsf(micros: u64) -> TsfInstant {
    TsfInstant::from_micros(micros)
}

/// Of a row of beacons, each read some while behind its time, the one that was read soonest says what the
/// network's clock is. One that the access point sent late says its own time and spoils nothing.
#[test]
fn the_beacon_that_was_read_soonest_is_believed() {
    let mut clock = None;
    for (beacon, late) in [(0, 900), (1, 3_000), (2, 40), (3, 700), (4, 90)] {
        // Sent up to 20 ms behind its time.
        let said = 1_000_000 + beacon * 102_400 + late * 5;
        let read = said + 7 + late;
        let heard = NetworkClock::heard(clock, tsf(said), Duration::ZERO, at(read));
        clock = Some(heard);
    }
    let clock = clock.unwrap();
    assert_eq!(clock.time(at(2_000_007)), tsf(1_999_960));
    assert_eq!(clock.truest.ours(tsf(1_999_960)), at(2_000_007));
    assert_eq!(clock.truest.ours(tsf(500)), at(547), "before it too");
}

/// The clocks part, so an old beacon is believed no longer than ten seconds, and a clock that the network
/// set anew at once.
#[test]
fn an_old_beacon_is_not_believed_any_more() {
    let heard = |clock, said, read| {
        Some(NetworkClock::heard(
            clock,
            tsf(said),
            Duration::ZERO,
            at(read),
        ))
    };
    // Ours runs ahead by a hundredth of a beacon's time each.
    let mut clock = None;
    for beacon in 0..200_u64 {
        clock = heard(clock, beacon * 100_000, beacon * 100_001);
        let error = at(beacon * 100_001)
            .saturating_duration_since(clock.unwrap().truest.ours(tsf(beacon * 100_000)));
        assert!(error.as_micros() <= 101, "{beacon}: {error:?}");
    }
    // Backwards, and ahead.
    for said in [5, 90_000_000] {
        clock = heard(clock, said, 20_100_000);
        assert_eq!(clock.unwrap().time(at(20_100_010)), tsf(said + 10));
    }
    // None for long.
    let clock = heard(clock, 190_050_000, 120_100_000);
    assert_eq!(clock.unwrap().time(at(120_100_000)), tsf(190_050_000));
}

/// The Timestamp is the first field behind the header, and the FCS the last.
#[test]
fn what_follows_the_timestamp_is_taken_off() {
    let of = |rate, octets| behind_the_timestamp(rate, octets).as_micros();
    let slow = Some(PhyRate::Legacy(LegacyRate::Dsss1M));
    assert_eq!(of(slow, 296), (296 + 4 - 24) * 8);
    let fast = of(Some(PhyRate::Legacy(LegacyRate::Ofdm6M)), 296);
    assert!((360..=372).contains(&fast), "{fast}");
    assert_eq!(of(None, 296), 0);
    assert_eq!(of(slow, 3), 0);
}

/// So many time units from the clock's zero, every so many beacon intervals of 100 TU, for so long.
fn intervals(first: u64, every: u8, lasts: u16) -> Intervals {
    Intervals {
        first: tsf(first * TU),
        every: NonZeroU8::new(every),
        lasts: TimeUnits::new(lasts),
    }
}

fn schedule(of: &[Intervals], said: Said) -> Schedule {
    Schedule {
        stands: None,
        intervals: heapless::Vec::from_slice(of).unwrap(),
        beacons: BeaconInterval::new(TimeUnits::new(100)),
        said,
    }
}

fn next(schedule: &Schedule, now: u64) -> Option<(u64, u64)> {
    let next = schedule.next(tsf(now))?;
    Some((next.0.as_micros(), next.1.as_micros()))
}

/// The same in time units.
fn next_units(schedule: &Schedule, now: u64) -> Option<(u64, u64)> {
    next(schedule, now * TU).map(|(from, until)| (from / TU, until / TU))
}

/// One interval, and a row of them: each is the next until it is over.
#[test]
fn an_interval_is_next_until_it_is_over() {
    let once = schedule(&[intervals(1_000, 0, 50)], Said::Proven);
    for now in [0, 1_000, 1_049] {
        assert_eq!(next_units(&once, now), Some((1_000, 1_050)));
    }
    assert_eq!(next_units(&once, 1_050), None);
    let row = schedule(&[intervals(1_000, 3, 50)], Said::Proven);
    assert_eq!(next(&row, 1_350 * TU - 1), Some((1_300 * TU, 1_350 * TU)));
    assert_eq!(next_units(&row, 1_050), Some((1_300, 1_350)));
    assert_eq!(next_units(&row, 1_350), Some((1_600, 1_650)));
    assert_eq!(next_units(&row, 1_000 + 300 * 7 + 49), Some((3_100, 3_150)));
    assert_eq!(next(&Schedule::default(), 0), None);
    let mut last = intervals(0, 3, 50);
    last.first = tsf(u64::MAX - 5);
    let last = schedule(&[last], Said::Proven);
    assert_eq!(next(&last, 0), None, "past the end of time");
}

/// Of several elements the soonest is next, and those that touch are one silence. One that an open beacon
/// says is no longer than its bound whatever it is made of, and an endless one is told in parts.
#[test]
fn intervals_that_touch_are_one() {
    let of = [
        intervals(2_000, 0, 60),
        intervals(1_000, 0, 60),
        intervals(1_060, 0, 90),
        intervals(1_120, 50, 80),
    ];
    let whole = schedule(&of, Said::Proven);
    assert_eq!(next_units(&whole, 0), Some((1_000, 1_200)));
    assert_eq!(next_units(&whole, 1_200), Some((2_000, 2_060)));
    assert_eq!(next_units(&whole, 2_060), Some((6_120, 6_200)));
    let bound = schedule(&of, Said::Openly);
    assert_eq!(next_units(&bound, 0), Some((1_000, 1_100)));
    assert_eq!(
        next_units(&bound, 1_100),
        Some((1_060, 1_160)),
        "the next of it"
    );
    let endless = schedule(&[intervals(1_000, 1, 100)], Said::Proven);
    let (from, until) = next_units(&endless, 0).unwrap();
    assert_eq!(from, 1_000);
    assert!((1_100..=2_000).contains(&until));
    assert_eq!(next_units(&endless, until).unwrap().0, until);
}

fn beacon(quiets: &[[u8; 6]]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0; 36];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2; 6]);
    frame[10..16].copy_from_slice(&[2; 6]);
    frame[32] = 100;
    for quiet in quiets {
        frame.extend([40, 6]);
        frame.extend(quiet);
    }
    frame
}

/// What a beacon at `time` TU with these elements says, where this was said before.
fn said(time: u64, quiets: &[[u8; 6]], said: Said, before: &Schedule) -> Schedule {
    use oer_protocols_ieee80211_wire::{
        channel::Band, management::AidField, multiple_bssid::NamedBss,
        station_beacon::parse_sta_beacon,
    };
    let mut frame = beacon(quiets);
    frame[24..32].copy_from_slice(&(time * TU).to_le_bytes());
    let bssid = oer_protocols_ieee802_wire::Eui48::new([2; 6]);
    let bssid = oer_protocols_ieee802_wire::IndividualAddress::new(bssid).unwrap();
    let network = NamedBss::alone(bssid).unwrap();
    let aid = AidField::from_bytes([1, 0xc0]);
    let beacon = parse_sta_beacon(&frame, network, aid, Band::Ghz2_4).unwrap();
    Schedule::of(&beacon, said, before)
}

/// An open beacon has each of its intervals for 100 TU at the most, and a protected one as long as it says.
#[test]
fn an_open_beacon_is_believed_for_a_beacon_interval() {
    let begins = 100 * TU;
    for (how, lasts) in [(Said::Openly, 100), (Said::Proven, 65_535)] {
        let element = [1, 0, 0xff, 0xff, 0, 0];
        let schedule = said(0, &[element], how, &Schedule::default());
        assert_eq!(next(&schedule, 0), Some((begins, begins + lasts * TU)));
        assert_eq!(next(&schedule, begins + lasts * TU), None);
    }
}

/// An interval begins behind a beacon that has no word for it, and that beacon takes nothing from it, whether it
/// names the next one or none. What was said of later ones it does take back.
#[test]
fn a_beacon_takes_nothing_from_the_interval_that_begins_behind_it() {
    let (none, next_one) = (&[][..], &[[1, 0, 40, 0, 20, 0]][..]);
    let before = said(0, next_one, Said::Openly, &Schedule::default());
    for (elements, later) in [(none, None), (next_one, Some((220 * TU, 260 * TU)))] {
        // The beacon is some milliseconds late.
        let now = said(103, elements, Said::Openly, &before);
        assert_eq!(next(&now, 103 * TU), Some((120 * TU, 160 * TU)));
        assert_eq!(next(&now, 160 * TU), later);
    }
    for elements in [&[[2, 0, 40, 0, 20, 0]][..], &[[1, 1, 40, 0, 20, 0]]] {
        let before = said(0, elements, Said::Openly, &Schedule::default());
        let now = said(100, none, Said::Openly, &before);
        let of_it = (elements[0][0] == 1).then_some((120 * TU, 160 * TU));
        assert_eq!(next(&now, 100 * TU), of_it);
        assert_eq!(next(&now, 160 * TU), None);
    }
    // At the next beacon one that runs over it goes on, and is no more behind its end.
    let long = said(
        0,
        &[[1, 0, 90, 0, 20, 0]],
        Said::Openly,
        &Schedule::default(),
    );
    let now = said(
        200,
        none,
        Said::Openly,
        &said(100, none, Said::Openly, &long),
    );
    assert_eq!(next(&now, 200 * TU), Some((120 * TU, 210 * TU)));
    let now = said(300, none, Said::Openly, &now);
    assert_eq!(next(&now, 300 * TU), None);
}

/// The engine hears of a silence before it, with a time unit in hand at each side, and of no other until it is
/// over, whatever the beacons within it say. Then of the next.
#[test]
fn a_silence_that_runs_goes_on_to_its_end() {
    let clock = NetworkClock::heard(None, tsf(0), Duration::ZERO, at(1_000_000));
    let clock = Some(&clock);
    let mut quiets = Quiets::NONE;
    assert_eq!(quiets.owes(clock, at(1_000_000)), Owes::Nothing);
    quiets.schedule = schedule(&[intervals(50, 1, 9)], Said::Openly);
    let silence = Silence {
        from: at(1_000_000 + 49 * TU),
        until: at(1_000_000 + 60 * TU),
    };
    assert_eq!(quiets.owes(clock, at(1_000_000)), Owes::Next(silence));
    quiets.knows(Some(silence));
    assert_eq!(quiets.owes(clock, at(1_000_001)), Owes::Nothing);
    assert_eq!(quiets.deadline(), Some(silence.from));
    assert_eq!(quiets.passes(at(1_000_000 + 49 * TU - 1)), None);
    assert!(!quiets.runs());
    assert_eq!(quiets.passes(silence.from), None);
    assert!(quiets.runs());
    assert_eq!(quiets.deadline(), Some(silence.until));
    quiets.schedule = Schedule::default();
    assert_eq!(quiets.owes(clock, at(1_055_000)), Owes::Nothing);
    quiets.schedule = schedule(&[intervals(50, 1, 9)], Said::Openly);
    let lasted = Duration::from_micros(11 * TU);
    assert_eq!(quiets.passes(silence.until), Some(lasted));
    assert!(!quiets.runs());
    let Owes::Next(next) = quiets.owes(clock, silence.until) else {
        panic!("there is another");
    };
    assert_eq!(next.from, at(1_000_000 + 149 * TU));
    // A word that there is none any more, and a channel that is left.
    quiets.knows(Some(next));
    quiets.schedule = Schedule::default();
    assert_eq!(quiets.owes(clock, silence.until), Owes::NoneAhead);
    quiets.passes(next.from);
    quiets.left();
    assert!(!quiets.runs());
    assert_eq!(quiets.passes(next.until), None);
    assert_eq!(quiets.owes(clock, next.from), Owes::NoneAhead);
    quiets.knows(None);
    assert_eq!(quiets.owes(clock, next.from), Owes::Nothing);
}

/// The application hears of a silence that is longer than an open beacon may ask for, and of its end.
#[test]
fn a_long_silence_is_told() {
    for (units, told) in [(102, false), (103, true)] {
        let mut quiets = Quiets::NONE;
        let until = at(units * TU);
        quiets.knows(Some(Silence { from: at(0), until }));
        assert_eq!(quiets.news(), None);
        quiets.passes(at(0));
        assert_eq!(quiets.news(), told.then_some(AirStands::SilentUntil(until)));
        assert_eq!(quiets.news(), None);
        quiets.passes(until);
        assert_eq!(quiets.news(), told.then_some(AirStands::Open));
    }
}
