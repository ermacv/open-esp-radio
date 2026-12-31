//! The search of a link of 40 MHz for the networks that overlap it, and its report.

use super::he_join::{ELEMENTS, join};
use super::lost::ours;
use super::*;
use oer_protocols_ieee80211_core_upper_mac::protection::Widest;
use oer_protocols_ieee80211_wire::ht::{
    HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities, ht_capability_ie, ht_operation_ie,
};

/// Every channel that the station is given, its own among them.
const CHANNELS: core::ops::RangeInclusive<u8> = 1..=13;
const HOME: u8 = 6;
/// The bit that says that the access point takes reports, and its neighbour.
const TAKES: [u8; 3] = [127, 1, 0b101];
const TAKES_NONE: [u8; 3] = [127, 1, 0b100];
/// The standard's interval between two reports.
const INTERVAL: u32 = 300_000;
const PACE: Duration = Duration::from_millis(400);

/// The HT Capabilities of an access point that is able of 40 MHz, or not.
fn capability(able: bool) -> [u8; 28] {
    let info = HtCapabilityInfo::from_bytes([0; 2]).with_dsss_cck_40(true);
    let width = if able {
        ChannelWidth::Mhz40Above
    } else {
        ChannelWidth::Mhz20
    };
    ht_capability_ie(
        HtLocalCapabilities::new(info, HtAmpduParameters::from_bytes([0])),
        Channel::ghz2_4(HOME, width).unwrap(),
    )
}

/// The network's beacon, which runs at `width` now, with `elements` behind its own.
fn network(width: ChannelWidth, elements: &[&[u8]]) -> Vec<u8> {
    let on = Channel::ghz2_4(HOME, width).unwrap();
    let mut frame = with_element(&beacon(), &capability(true));
    frame = with_element(&frame, &ht_operation_ie(on, Default::default()));
    for element in elements {
        frame = with_element(&frame, element);
    }
    frame
}

fn wide(elements: &[&[u8]]) -> Vec<u8> {
    network(ChannelWidth::Mhz40Above, elements)
}

/// An Overlapping BSS Scan Parameters element, its fields in their order.
fn parameters(fields: [u16; 7]) -> Vec<u8> {
    let mut element = std::vec![74, 14];
    element.extend(fields.iter().flat_map(|field| field.to_le_bytes()));
    element
}

/// A beacon of another network, on the channel that it names, with `elements`.
fn neighbour(last: u8, number: u8, elements: &[u8]) -> Vec<u8> {
    with_element(&beacon_from([2, 0, 0, 0, 9, last], number), elements)
}

/// A station linked at `width` at the 31st millisecond, which has the channels 1 to 13.
fn linked_at<'id>(mint: Mint<'id, TestPools>, width: Width) -> World<'id> {
    linked_to(mint, width, &wide(&[]))
}

/// The same to the network of this beacon.
fn linked_to<'id>(mint: Mint<'id, TestPools>, width: Width, network: &[u8]) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.station.config.association = &ELEMENTS;
    let on = active(Channel::ghz2_4(HOME, ChannelWidth::Mhz40Above).unwrap());
    world.station.config.wide_channels = std::vec![on].leak();
    world.station.profile.as_mut().expect("the profile").phy = request(PHY_NON_HT_AND_HT, width);
    join(&mut world, 0, 1, network);
    let response = with_element(&open_association_response(), &capability(true));
    world.receive(at(31), &response);
    world.run(at(31));
    assert!(world.station.is_connected());
    let every: Vec<_> = CHANNELS.map(|number| scanned(channel(number))).collect();
    world.station.config.channels = ScanChannels::new(every.leak()).unwrap();
    world.take();
    world.frames.clear();
    world.completed.clear();
    world
}

fn linked<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    linked_at(mint, Width::Mhz40)
}

/// Where the port went at `now`, but home.
fn went(world: &mut World<'_>, now: Instant) -> Option<(Instant, u8)> {
    world.take().into_iter().find_map(|seen| match seen {
        Seen::Retune(number) if number != HOME => Some((now, number)),
        _ => None,
    })
}

/// Run to `until`: when the port went to which other channel.
fn visits(world: &mut World<'_>, until: Instant) -> Vec<(Instant, u8)> {
    let mut visits = Vec::new();
    while world.next() <= until {
        let now = world.advance();
        visits.extend(went(world, now));
    }
    visits
}

/// The Action fields of the reports that went, each open and to the access point.
fn reports(world: &World<'_>) -> Vec<Vec<u8>> {
    let is = |frame: &&Vec<u8>| frame[0] & 0xfc == 0xd0 && frame[24..26] == [4, 0];
    let reports = world.frames.iter().filter(is);
    reports
        .map(|frame| {
            assert_eq!(frame[1] & 0x40, 0, "a Public Action frame goes open");
            assert_eq!(frame[4..10], BSSID);
            frame[24..].to_vec()
        })
        .collect()
}

#[track_caller]
fn keeps_its_pace(visits: &[(Instant, u8)]) {
    for pair in visits.windows(2) {
        let apart = pair[1].0.saturating_duration_since(pair[0].0);
        assert!(!apart.is_shorter_than(PACE), "{pair:?}");
    }
}

/// Each other channel is visited twice within the interval, at even times, and asked for whatever network
/// is there. Nobody was heard, so nothing is said.
#[test]
fn a_link_of_40_mhz_looks_at_every_other_channel_within_the_interval() {
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES]));
        let made = visits(&mut world, at(100 + INTERVAL - 1));
        let mut numbers: Vec<u8> = made.iter().map(|(_, number)| *number).collect();
        let others: Vec<u8> = CHANNELS.filter(|number| *number != HOME).collect();
        assert_eq!(numbers[..12], others, "each once before any again");
        numbers.sort_unstable();
        let twice: Vec<u8> = others.iter().flat_map(|number| [*number; 2]).collect();
        assert_eq!(numbers, twice);
        for pair in made.windows(2).skip(1) {
            let apart = pair[1].0.saturating_duration_since(pair[0].0);
            assert_eq!(apart, Duration::from_micros(300_000_000 / 24));
        }
        let probes: Vec<_> = world
            .frames
            .iter()
            .filter(|frame| frame[0] & 0xfc == 0x40)
            .collect();
        assert_eq!(probes.len(), 24);
        assert!(probes.iter().all(|probe| probe[24..26] == [0, 0]));
        // The next search begins, and still nothing is said.
        let again = visits(&mut world, at(100 + 2 * INTERVAL - 1));
        assert_eq!(again.len(), 24);
        assert_eq!(reports(&world), [[0; 0]; 0]);
    });
}

/// The search is there for as long as the access point takes reports and is able of 40 MHz, at whatever width it
/// runs, and for a station that said so of itself.
#[test]
fn the_search_goes_by_what_the_last_beacon_says() {
    let far = |minutes: u32| at(minutes * 60_000);
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES_NONE]));
        assert_eq!(visits(&mut world, far(10)), []);
        let narrow = network(ChannelWidth::Mhz20, &[&TAKES]);
        world.receive(far(10), &narrow);
        assert!(visits(&mut world, far(12)).len() > 5, "it narrowed");
        // It says nothing of reports any more.
        world.receive(far(12), &wide(&[]));
        assert_eq!(visits(&mut world, far(20)), []);
        // It is able of 20 MHz alone.
        let twenty = with_element(&with_element(&beacon(), &capability(false)), &TAKES);
        world.receive(far(20), &twenty);
        assert_eq!(visits(&mut world, far(30)), []);
        assert_eq!(world.deadline(), None);
    });
    installed(|mint| {
        let mut world = linked_at(mint, Width::Mhz20);
        world.receive(at(100), &wide(&[&TAKES]));
        assert_eq!(visits(&mut world, far(10)), []);
    });
}

/// A network that is able of 40 MHz and runs at 20 as it is joined: the station says that it is able too, and has the
/// duty that goes with that. Whoever is silent there lets the network widen over a neighbour that the station alone hears.
#[test]
fn a_station_that_joins_a_narrowed_network_looks_too() {
    installed(|mint| {
        let narrowed = network(ChannelWidth::Mhz20, &[&TAKES]);
        let mut world = linked_to(mint, Width::Mhz40, &narrowed);
        world.receive(at(100), &narrowed);
        assert_eq!(visits(&mut world, at(100 + INTERVAL - 1)).len(), 24);
    });
}

/// The port's channel, and how wide the link's frames go.
fn runs_on(world: &World<'_>) -> (ChannelWidth, Widest) {
    let link = world.link.as_ref().expect("the link is there");
    (world.port.on.channel().width(), link.data.bss.widest)
}

/// The network widens: the port goes to its second channel once, and the link's frames go as wide from there on, by the
/// last beacon's word. A network that swings moves nothing more, and one of 20 MHz moves nothing at all.
#[test]
fn a_link_follows_its_network_as_it_widens() {
    const NAMES: [u8; 4] = [59, 2, 83, 81];
    let (narrow, above) = (ChannelWidth::Mhz20, ChannelWidth::Mhz40Above);
    installed(|mint| {
        let narrowed = network(narrow, &[&NAMES]);
        let mut world = linked_to(mint, Width::Mhz40, &narrowed);
        world.receive(at(100), &narrowed);
        world.run(at(100));
        assert_eq!(runs_on(&world).0, narrow);
        world.take();
        for (turn, (says, widest, moved)) in [
            (above, Widest::Channel, 1),
            (narrow, Widest::Mhz20, 0),
            (above, Widest::Channel, 0),
            // Its second channel is on a side that the station has not.
            (ChannelWidth::Mhz40Below, Widest::Mhz20, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let now = at(200 + 100 * turn as u32);
            world.receive(now, &network(says, &[&NAMES]));
            world.run(now);
            assert_eq!(runs_on(&world), (above, widest), "{turn}");
            let retuned = world.take();
            let retuned = retuned
                .iter()
                .filter(|seen| matches!(seen, Seen::Retune(_)));
            assert_eq!(retuned.count(), moved, "{turn}");
        }
        assert!(world.station.is_connected());
    });
    installed(|mint| {
        let mut world = linked_to(mint, Width::Mhz20, &network(narrow, &[]));
        world.receive(at(100), &network(above, &[&NAMES]));
        world.run(at(100));
        assert_eq!(runs_on(&world).0, narrow);
    });
}

/// A way there that did not begin is asked for again by the next beacon that says the width, and by none that does not.
#[test]
fn a_way_that_did_not_begin_is_asked_for_by_the_next_beacon() {
    let (narrow, above) = (ChannelWidth::Mhz20, ChannelWidth::Mhz40Above);
    installed(|mint| {
        let mut world = linked_to(mint, Width::Mhz40, &network(narrow, &[]));
        for (now, refused, says, stands) in [
            (at(100), true, above, narrow),
            (at(200), false, narrow, narrow),
            (at(300), false, above, above),
        ] {
            if refused {
                world.switches.on(Switch::RefuseMove);
            }
            world.receive(now, &network(says, &[]));
            world.run(now);
            assert!(!world.switches.has(Switch::RefuseMove), "it was ordered");
            assert_eq!(runs_on(&world).0, stands);
        }
        assert!(world.station.is_connected());
    });
}

/// A beacon that says that the group's frames follow is heard out: the port goes half an interval later.
#[test]
fn the_group_s_frames_come_before_the_port_goes() {
    let (narrow, above) = (ChannelWidth::Mhz20, ChannelWidth::Mhz40Above);
    installed(|mint| {
        let mut world = linked_to(mint, Width::Mhz40, &network(narrow, &[]));
        // The TIM of a DTIM beacon with frames of the group.
        world.receive(at(100), &network(above, &[&[5, 4, 0, 1, 1, 0]]));
        world.run(at(100));
        assert_eq!(runs_on(&world).0, narrow);
        let half = Duration::from_micros(51_200);
        let mut now = at(100);
        while runs_on(&world).0 == narrow {
            now = world.advance();
        }
        assert_eq!(now, at(100).saturating_add(half));
    });
}

/// A BSS without HT is reported by its channel and class at the end of the interval, once. A channel that the
/// station is not given is not named, nor is a network with HT, and the own network is none of them.
#[test]
fn who_stands_against_40_mhz_is_reported_as_the_interval_ends() {
    installed(|mint| {
        let mut world = linked(mint);
        let ht = capability(false);
        let intolerant = {
            let mut element = ht;
            element[3] |= 0x40;
            element
        };
        // Before the link has the duty nothing is kept.
        world.receive(at(50), &neighbour(0, 2, &[]));
        world.receive(at(100), &wide(&[&TAKES]));
        for frame in [
            neighbour(1, 11, &[]),
            neighbour(1, 11, &[]),
            neighbour(2, 3, &[59, 2, 81, 81]),
            neighbour(3, 9, &ht),
            neighbour(4, 14, &[]),
            // Its list is cut: it may have HT.
            neighbour(5, 8, &[45, 26, 0]),
        ] {
            world.receive(at(200), &frame);
        }
        visits(&mut world, at(100 + INTERVAL - 1));
        assert_eq!(reports(&world), [[0; 0]; 0], "not before the end");
        visits(&mut world, at(101 + INTERVAL));
        let first = std::vec![4, 0, 72, 1, 0, 73, 2, 0, 11, 73, 2, 81, 3];
        assert_eq!(reports(&world), core::slice::from_ref(&first));
        // In the next one somebody wants no 40 MHz, and a Probe Response counts as a beacon.
        let mut answer = neighbour(6, 1, &[]);
        answer[0] = 0x50;
        world.receive(at(200 + INTERVAL), &answer);
        world.receive(at(200 + INTERVAL), &neighbour(7, 9, &intolerant));
        visits(&mut world, at(101 + 2 * INTERVAL));
        let second = std::vec![4, 0, 72, 1, 0b100, 73, 2, 0, 1];
        assert_eq!(reports(&world), [first, second]);
        visits(&mut world, at(101 + 3 * INTERVAL));
        assert_eq!(reports(&world).len(), 2, "each is said once");
    });
}

/// The network's access point asks: it is answered at once, with what is known or with nothing. Nobody else is.
#[test]
fn an_access_point_that_asks_is_answered_at_once() {
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES]));
        let ask = |from: [u8; 6], to: [u8; 6]| {
            let mut frame = std::vec![0; 24];
            frame[0] = 0xd0;
            frame[4..10].copy_from_slice(&to);
            frame[10..16].copy_from_slice(&from);
            frame[16..22].copy_from_slice(&from);
            frame.extend_from_slice(&[4, 0, 72, 1, 1]);
            frame
        };
        world.receive(at(110), &ask([2, 0, 0, 0, 9, 9], LOCAL));
        world.receive(at(111), &ask(BSSID, [2, 0, 0, 0, 9, 9]));
        assert_eq!(reports(&world), [[0; 0]; 0]);
        world.receive(at(112), &ask(BSSID, LOCAL));
        world.receive(at(120), &neighbour(1, 11, &[]));
        world.receive(at(121), &ask(BSSID, [0xff; 6]));
        let nothing = std::vec![4, 0, 72, 1, 0];
        let one = std::vec![4, 0, 72, 1, 0, 73, 2, 0, 11];
        assert_eq!(reports(&world), [nothing, one]);
    });
}

/// The least and the most that the element may say, and one beacon after another that says something else: the
/// absences keep their pace, and what was heard is reported all the same.
#[test]
fn an_access_point_cannot_send_the_station_away_for_good() {
    let most = parameters([1_000, 1_000, 10, 10_000, 10_000, 5, 0]);
    let least = parameters([5, 10, 10, 200, 20, 5, 0]);
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES, &most]));
        world.receive(at(101), &neighbour(1, 11, &[]));
        let made = visits(&mut world, at(60_000));
        keeps_its_pace(&made);
        assert!(made.len() > 120, "{}", made.len());
        assert_eq!(reports(&world).len(), 1);
    });
    installed(|mint| {
        let mut world = linked(mint);
        let mut made = Vec::new();
        for turn in 0..600 {
            let now = 100 + 100 * turn;
            let said = if turn % 2 == 0 { &most } else { &least };
            // A beacon that comes while the radio is away is not heard.
            if world.port.on.channel().number() == HOME {
                world.receive(at(now), &wide(&[&TAKES, said]));
                made.extend(went(&mut world, at(now)));
            }
            made.extend(visits(&mut world, at(now + 99)));
        }
        keeps_its_pace(&made);
        assert!(made.len() > 100);
    });
}

/// The Null that announces a visit is not delivered: the radio stays, and the channel is visited at the next time.
#[test]
fn a_cancelled_visit_is_made_at_the_next_time() {
    installed(|mint| {
        let mut world = linked(mint);
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world.receive(at(100), &wide(&[&TAKES]));
        let made = visits(&mut world, at(100 + INTERVAL - 1));
        assert!(made[0].0 >= at(12_000), "{:?}", made[0]);
        assert_eq!((made[0].1, made[1].1), (1, 2));
        assert_eq!(made.len(), 23 + 1);
        assert!(world.station.is_connected());
    });
}

/// The application's scan that is asked for in a visit goes behind it, and has its own end. The search goes on.
#[test]
fn a_background_scan_goes_behind_a_visit() {
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES]));
        while world.port.on.channel().number() == HOME {
            world.advance();
        }
        let now = world.next();
        // What the visit hears is no result of a scan.
        world.receive(at(520), &neighbour(1, 1, &[]));
        assert_eq!(world.station.scan.records().count(), 1);
        let before = Instant::from_micros(now.as_micros() - 1);
        world
            .command(before, 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(before);
        assert!(world.completed.is_empty());
        while world.completed.is_empty() {
            world.advance();
        }
        let interrupted = None;
        assert_eq!(
            world.completed[0].outcome,
            StaCommandOutcome::BackgroundScan { interrupted }
        );
        world.take();
        let made = visits(&mut world, at(100 + INTERVAL - 1));
        assert_eq!(made.len(), 23);
        assert_eq!(made[0].1, 2);
    });
}

/// The link is given up in the middle of a visit: the station comes home, leaves, and looks for nobody.
#[test]
fn a_link_that_ends_in_a_visit_ends_the_search() {
    installed(|mint| {
        let mut world = linked(mint);
        world.receive(at(100), &wide(&[&TAKES]));
        while world.port.on.channel().number() == HOME {
            world.advance();
        }
        let now = Instant::from_micros(world.next().as_micros() - 1);
        world.command(now, 3, StaCommand::Disconnect).unwrap();
        world.run(now);
        while world.completed.is_empty() {
            world.advance();
        }
        assert!(!world.station.is_connected());
        assert_eq!(world.deauthentications, [ReasonCode::DEAUTH_LEAVING]);
        assert_eq!(world.station.poll_deadline(), None);
    });
}

/// Beside an access point of ours the visits lie between its beacons, and keep their pace.
#[test]
fn beside_an_access_point_of_ours_the_visits_lie_between_its_beacons() {
    installed(|mint| {
        let mut world = linked(mint);
        world.arbiter.want_access_point(at(40), channel(HOME));
        world.arbiter.access_point(ours(100));
        world.run(at(90));
        let said = parameters([20, 10, 10, 200, 20, 5, 25]);
        world.receive(at(95), &wide(&[&TAKES, &said]));
        let made = visits(&mut world, at(60_000));
        keeps_its_pace(&made);
        assert!(made.len() > 100, "{}", made.len());
        for (at_time, _) in made {
            let behind = (at_time.as_micros() - 100_000) % 102_400;
            assert!((2_000..=102_400 - 20_000 - 2_000).contains(&behind));
        }
    });
}
