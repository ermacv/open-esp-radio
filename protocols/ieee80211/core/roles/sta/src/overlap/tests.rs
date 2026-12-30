use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::StationChannel;
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_radio_regulatory::{
    Country, FrequencySpan, Kilohertz, Mbm, RegulatoryDomain, Rule, RuleFlag,
};
use std::vec::Vec;

type On = StationChannel<ModelCaps>;

/// The channels 1, 2, 8 and 9 of a domain that lets one only listen on the last two.
fn channels() -> [On; 4] {
    let rule = |from, to, flags| {
        let span = FrequencySpan::new(Kilohertz::new(from), Kilohertz::new(to)).unwrap();
        Rule::new(span, Kilohertz::new(20_000), Mbm::new(2_000), flags)
    };
    let rules = Vec::from([
        rule(2_400_000, 2_427_500, Set::EMPTY),
        rule(2_427_500, 2_483_500, RuleFlag::NoIr.set()),
    ]);
    let domain = RegulatoryDomain::new(Country::new(*b"XX").unwrap(), rules.leak()).unwrap();
    let numbered = |number| Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    StationChannel::all(&domain, [1, 2, 8, 9].map(numbered)).unwrap()
}

const LONGEST: NonZeroDuration = NonZeroDuration::constant::<12_600>();

fn plan() -> (Plan, Vec<u8>) {
    let of = |channel: On| channel.channel().number();
    let plan = Plan::new(
        OverlapScanParameters::DEFAULT,
        channels().into_iter(),
        LONGEST,
    );
    let visited = (0..plan.visits())
        .map(|made| of(plan.channel(made, channels().into_iter()).unwrap()))
        .collect();
    assert!(
        plan.channel(plan.visits(), channels().into_iter())
            .is_none()
    );
    (plan, visited)
}

/// Where one may ask, two stretches of 10 TU are the 20 TU of a channel. Where one may only listen, 200 TU are
/// 17 stretches as long as an absence holds, and they go on once the others are done.
#[test]
fn a_channel_to_listen_on_alone_is_visited_more_often() {
    let (plan, visited) = plan();
    let listens_on = channels().map(|channel| channel.active().is_none());
    assert_eq!(listens_on, [false, false, true, true]);
    assert_eq!(
        (plan.asks, plan.listens),
        (
            Share {
                channels: 2,
                times: 2
            },
            Share {
                channels: 2,
                times: 17
            }
        )
    );
    assert_eq!(visited[..8], [1, 2, 8, 9, 1, 2, 8, 9]);
    assert_eq!(visited[8..], [8, 9].repeat(15));
}

/// Without another channel, and with a time that no whole visit fills, there is a plan all the same.
#[test]
fn a_plan_has_its_bounds() {
    let parameters = OverlapScanParameters::DEFAULT;
    let none = Plan::new(parameters, core::iter::empty::<On>(), LONGEST);
    assert_eq!(none.visits(), 0);
    assert!(none.channel(0, core::iter::empty::<On>()).is_none());
    let moment = NonZeroDuration::constant::<1>();
    let short = Plan::new(parameters, channels().into_iter(), moment);
    assert_eq!((short.asks.times, short.listens.times), (20_480, 204_800));
}

/// A fourth class has no place of its own: its channel is reported, and its class is not.
#[test]
fn a_class_without_a_place_is_reported_as_unknown() {
    let mut heard = Heard::default();
    assert!(heard.is_empty());
    for (class, number) in [(81, 1), (83, 2), (84, 3), (12, 4), (81, 5), (0, 6), (12, 4)] {
        heard.without_ht(
            Ghz2_4Primary::new(number).unwrap(),
            OperatingClass::new(class),
        );
    }
    let mut out = [0; REPORT_CAPACITY];
    assert_eq!(
        heard.encode(&mut out),
        Some(
            &[
                4, 0, 72, 1, 0, 73, 3, 0, 4, 6, 73, 3, 81, 1, 5, 73, 2, 83, 2, 73, 2, 84, 3
            ][..]
        )
    );
}

/// A search that nobody came to for longer than its interval ends once, and the next one begins then.
#[test]
fn a_search_that_is_late_begins_anew() {
    let home = Channel::ghz2_4(6, ChannelWidth::Mhz40Above).unwrap();
    let says = BssCoexistence {
        ht: HtSaid::Has {
            able: HtWidth::Mhz40,
            around: FortyMhzAround::Allowed,
        },
        channel: None,
        class: OperatingClassSaid::Nothing,
        takes_reports: true,
        parameters: None,
    };
    let mut overlaps = Overlaps::None;
    let begins = Instant::from_micros(1_000);
    overlaps.beacon(begins, &says, (home, HtWidth::Mhz40));
    let interval = OverlapScanParameters::DEFAULT.interval();
    let late = begins.saturating_add(interval.saturating_mul(3));
    overlaps.managed(
        Coexistence::NOTHING.with_forty_mhz_intolerant(true),
        From::Another,
    );
    overlaps.turn(late);
    let mut out = [0; REPORT_CAPACITY];
    let report = overlaps.report().and_then(|heard| heard.encode(&mut out));
    assert_eq!(report, Some(&[4, 0, 72, 1, 0b100][..]));
    overlaps.reported();
    assert_eq!(overlaps.deadline(), Some(late));
    overlaps.turn(late);
    assert!(overlaps.report().is_none());
}
