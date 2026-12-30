//! A channel on which the domain lets one only listen.

use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::StationChannel;
use oer_protocols_radio_regulatory::{
    Country, FrequencySpan, Kilohertz, Mbm, RegulatoryDomain, Rule, RuleFlag,
};

/// One may begin to transmit on channel 1, and only listen on channel 6.
fn channels() -> [StationChannel<Caps>; 2] {
    const RULES: &[Rule] = &[
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_424_000)).unwrap(),
            Kilohertz::new(20_000),
            Mbm::new(2_000),
            Set::EMPTY,
        ),
        Rule::new(
            FrequencySpan::new(Kilohertz::new(2_424_000), Kilohertz::new(2_483_500)).unwrap(),
            Kilohertz::new(20_000),
            Mbm::new(2_000),
            RuleFlag::NoIr.set(),
        ),
    ];
    let domain = RegulatoryDomain::new(Country::new(*b"XX").unwrap(), RULES).unwrap();
    let numbered = |number| Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    StationChannel::all(&domain, [numbered(1), numbered(6)]).unwrap()
}

fn world<'id>(mint: Mint<'id, TestPools>) -> World<'id, 2, StationChannel<Caps>> {
    World::over(
        mint,
        3,
        POLICY.alone().unwrap(),
        channels(),
        |config, resources| {
            let (mut station, credits) = build_station::<2, _>(config, resources);
            station
                .set_profile(test_profile(StaSecurity::Open))
                .unwrap();
            (station, credits)
        },
    )
}

/// The channels that a broadcast Probe Request went on.
fn asked(seen: &[Seen]) -> Vec<u8> {
    let on = |seen: &Seen| match seen {
        Seen::Transmit {
            subtype: 0x0040,
            on,
        } => Some(*on),
        _ => None,
    };
    seen.iter().filter_map(on).collect()
}

/// The scan asks on channel 1 alone. It listens on channel 6 as long, and joins the network that it
/// hears there.
#[test]
fn a_listen_only_channel_is_scanned_without_a_probe() {
    installed(|mint| {
        let mut world = world(mint);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert_eq!(world.advance(), at(10));
        assert_eq!(world.port.on.channel().number(), 6);
        assert_eq!(world.next(), at(20));
        world.receive(at(13), &beacon());
        assert_eq!(asked(&world.take()), [1]);
    });
    installed(|mint| {
        let world = connect_open_world(world(mint));
        assert_eq!(world.port.on.channel().number(), 6);
    });
}

/// So does the scan of a connected station, at home on channel 6 too; it ends as any other.
#[test]
fn a_background_scan_asks_on_no_listen_only_channel() {
    installed(|mint| {
        let mut world = connect_open_world(world(mint));
        world.completed.clear();
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        while world.completed.is_empty() {
            world.advance();
        }
        assert_eq!(asked(&world.take()), [1]);
        assert_eq!(
            world.completed[0].outcome,
            StaCommandOutcome::BackgroundScan { interrupted: None }
        );
    });
}

/// A silent access point there is asked for by its own address alone, and is lost no later.
#[test]
fn a_silent_access_point_on_a_listen_only_channel_is_asked_for_by_name() {
    installed(|mint| {
        let mut world = world(mint);
        world.station.config.policy = waits(crate::link_monitor::tests::POLICY);
        let mut world = connect_open_world(world);
        let before = world.frames.len();
        world.receive(at(1_000), &beacon());
        let mut now = at(1_000);
        while world.station.is_connected() {
            now = world.advance();
        }
        assert_eq!(super::lost::probes(&world.frames[before..]), [BSSID; 3]);
        assert_eq!(now, at(1_000 + 6_000 + 5 * 500));
    });
}
