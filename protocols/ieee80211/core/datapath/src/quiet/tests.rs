use super::*;
use oer_protocols_ieee80211_wire::channel::ChannelWidth;

const TU: u64 = 1_024;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn on(number: u8, width: ChannelWidth) -> Channel {
    Channel::ghz2_4(number, width).unwrap()
}

/// The exchange and the wait before it end by the beginning: what is left for the wait is whole time
/// units, one at the least. An exchange whose length is not known does not begin.
#[test]
fn a_chain_waits_no_longer_than_lets_its_exchange_end() {
    let by = Ends::By(at(10_000));
    let waits = |now, exchange| {
        by.waits(at(now), || Some(Duration::from_micros(exchange)))
            .map(|waits| waits.time_units().get())
    };
    assert_eq!(waits(10_000 - 300 - TU, 300), Some(1));
    assert_eq!(waits(10_000 - 300 - TU + 1, 300), None);
    assert_eq!(waits(10_000 - 300 - 3 * TU, 300), Some(3));
    assert_eq!(waits(10_000 - 300 - 3 * TU + 1, 300), Some(2));
    for past in [10_000, 10_001, 90_000] {
        assert_eq!(waits(past, 0), None);
    }
    assert_eq!(by.waits(at(0), || None), None);
    let any = Ends::AtAnyTime.waits(at(0), || None);
    assert_eq!(any, Some(RemainingLifetime::ANY));
}

/// What [`Ends::longest`] lets begin has its one time unit to wait.
#[test]
fn the_longest_exchange_may_begin() {
    let by = Ends::By(at(10_000));
    for now in [0, 5_000, 10_000 - TU - 1] {
        let longest = by.longest(at(now)).unwrap();
        assert_eq!(longest.as_micros(), 10_000 - TU - now);
        assert!(by.waits(at(now), || Some(longest)).is_some());
        let longer = longest.saturating_add(Duration::from_micros(1));
        assert!(by.waits(at(now), || Some(longer)).is_none());
    }
    assert_eq!(by.longest(at(20_000)), Some(Duration::ZERO));
    assert_eq!(Ends::AtAnyTime.longest(at(0)), None);
    assert_eq!(Ends::BeforeItBegins.longest(at(0)), Some(Duration::ZERO));
    assert_eq!(
        Ends::BeforeItBegins.waits(at(0), || Some(Duration::ZERO)),
        None
    );
}

/// An interval has a length, and holds on its network's primary channel, however wide the port is.
#[test]
fn an_interval_binds_its_networks_channel_alone() {
    let wide = on(1, ChannelWidth::Mhz40Above);
    assert_eq!(QuietInterval::new(at(5), at(5), wide), None);
    assert_eq!(QuietInterval::new(at(5), at(4), wide), None);
    let mut quiet = NetworkQuiet::of(QuietInterval::new(at(5), at(7), wide));
    for (now, ends) in [
        (4, Ends::By(at(5))),
        (5, Ends::BeforeItBegins),
        (6, Ends::BeforeItBegins),
        (7, Ends::AtAnyTime),
    ] {
        quiet.passes(at(now));
        assert_eq!(quiet.ends(), ends);
        assert_eq!(quiet.runs(), ends == Ends::BeforeItBegins);
        assert_eq!(quiet.until(), (now < 7).then_some(at(7)));
        assert_eq!(quiet.ends_on(wide), ends);
        assert_eq!(quiet.ends_on(on(1, ChannelWidth::Mhz20)), ends);
        assert_eq!(quiet.ends_on(on(6, ChannelWidth::Mhz20)), Ends::AtAnyTime);
    }
    // A pass that is late finds it over.
    let mut late = NetworkQuiet::of(QuietInterval::new(at(5), at(7), wide));
    late.passes(at(9));
    assert_eq!(late, NetworkQuiet::No);
}
