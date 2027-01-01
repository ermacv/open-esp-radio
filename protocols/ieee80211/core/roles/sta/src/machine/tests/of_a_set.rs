//! A network that another one's beacon tells of (IEEE Std 802.11-2024, 11.1.3.8), over whole links.

use oer_protocols_ieee80211_contracts_lower_mac::{HeBssColor, PhyFormat, StationHe};
use oer_protocols_ieee80211_wire::multiple_bssid::{BssidSet, BssidSetSize, NamedBss};

use super::beacons::{OLD, message3, protected};
use super::he_join::{
    ELEMENTS, HE_CAPABILITY, HE_OPERATION, access_point_beacon, he_settings, join,
    request_elements, response,
};
use super::management::associated_by;
use super::*;
use crate::association::StaPhyRequest;
use crate::link_monitor::tests::POLICY as WATCH;

/// The network's place in its set of eight.
const INDEX: u8 = 3;

/// The one whose beacons tell of the station's network, which is [`BSSID`].
fn transmitting() -> [u8; 6] {
    let [a, b, c, d, e, last] = BSSID;
    [a, b, c, d, e, last & !7 | last.wrapping_sub(INDEX) & 7]
}

fn the_set() -> BssidSet {
    let address = IndividualAddress::new(Eui48::new(transmitting())).unwrap();
    let size = BssidSetSize::of_indicator(3).unwrap();
    let set = BssidSet::new(size, INDEX, Bssid::new(address).unwrap()).unwrap();
    assert_eq!(set.network(), the_bssid());
    set
}

fn element(id: u8, body: &[u8]) -> Vec<u8> {
    [&[id, body.len() as u8], body].concat()
}

/// The frame of the transmitting network, called "home", which tells of network `index` of 2^`n`, called `ssid`, what
/// `own` says of ours alone: its capability and its elements behind its name.
fn telling((n, index, ssid): (u8, u8, &[u8]), own: &[u8], shared: &[u8]) -> Vec<u8> {
    let rest = 38 + SSID.len();
    let profile = [
        element(83, &own[34..36]),
        element(0, ssid),
        element(85, &[index, 1, 0]),
        own[rest + 9..].to_vec(),
    ]
    .concat();
    let mut frame = [
        &own[..36],
        &element(0, b"home"),
        &own[rest..rest + 9],
        shared,
        &element(71, &[&[n], &element(0, &profile)[..]].concat()),
    ]
    .concat();
    frame[34..36].copy_from_slice(&[1, 0]);
    frame[10..16].copy_from_slice(&transmitting());
    frame[16..22].copy_from_slice(&transmitting());
    frame
}

/// `own`, a beacon of the network's, as the transmitting one tells it.
fn told(own: &[u8]) -> Vec<u8> {
    telling((3, INDEX, SSID), own, &[])
}

/// A station of the network by a request for `formats`, and the request. The transmitting network says `shared`, its
/// formats.
fn joined<'id>(
    mint: Mint<'id, TestPools>,
    phy: StaPhyRequest<Caps>,
    format: PhyFormat,
) -> (World<'id>, Vec<u8>) {
    let mut world = World::new(mint, 3);
    world.station.config.association = &ELEMENTS;
    world.station.config.policy = waits(WATCH);
    world.station.profile.as_mut().unwrap().phy = phy;
    let whole = match format {
        PhyFormat::NonHt => beacon().to_vec(),
        _ => access_point_beacon(format),
    };
    let heard = telling((3, INDEX, SSID), &beacon(), &whole[beacon().len()..]);
    let request = join(&mut world, 0, 1, &heard);
    let answer = match format {
        PhyFormat::He => response(&[&HE_CAPABILITY, &HE_OPERATION]),
        PhyFormat::NonHt => open_association_response().to_vec(),
        PhyFormat::Ht => response(&[]),
    };
    world.receive(at(31), &answer);
    assert!(world.station.is_connected(), "{format:?}");
    (world, request)
}

/// Whatever the format, the receive rule names the network and who tells of it, and the port is told of the set before the
/// Authentication; the request goes to the network itself. The leave ends what the port was told.
#[test]
fn a_station_joins_a_network_that_another_tells_of() {
    let he = PHY_NON_HT_AND_HT.union(PHY_HE);
    let set = the_set();
    let color = HeBssColor::of(
        &oer_protocols_ieee80211_wire::he::parse_he_operation(&HE_OPERATION).unwrap(),
    );
    for (formats, format, color) in [
        (he, PhyFormat::He, color),
        // By HT to a network with HE, and to one without.
        (PHY_NON_HT_AND_HT, PhyFormat::He, color),
        (he, PhyFormat::Ht, HeBssColor::UNUSED),
        (he, PhyFormat::NonHt, HeBssColor::UNUSED),
    ] {
        installed(|mint| {
            let (mut world, request) = joined(mint, request(formats, Width::Mhz20), format);
            assert_eq!(request[4..10], BSSID);
            assert_eq!(request[16..22], BSSID);
            assert_eq!(world.network, Some(NamedBss::OfSet(set)));
            let seen = world.take();
            let at = |is: &dyn Fn(&Seen) -> bool| seen.iter().position(is).unwrap();
            let bss = StationHe::Bss {
                color,
                set: Some(set),
            };
            let authentication = |seen: &Seen| {
                matches!(
                    seen,
                    Seen::Transmit {
                        subtype: 0x00b0,
                        ..
                    }
                )
            };
            assert!(at(&|seen| *seen == Seen::He(bss)) < at(&authentication));
            let settings = he_settings(&seen);
            let by_he = request_elements(&request).contains(&(255, Some(35)));
            match settings[1..] {
                [StationHe::He { set: told, .. }] if by_he => {
                    assert_eq!(told, Some(set));
                }
                [] if !by_he => {}
                _ => panic!("{settings:?}"),
            }
            world
                .command(super::at(40), 2, StaCommand::Disconnect)
                .unwrap();
            world.run(super::at(40));
            assert_eq!(he_settings(&world.take()), [StationHe::Off]);
        });
    }
}

/// The link stands by the beacons of the transmitting network that tell of its set, whether they tell of it or not, but for
/// one that says all the set's networks (11.1.3.8.3); by
/// no other, and by no Probe Response of the transmitting network, which does not say that the others are there.
#[test]
fn a_link_stands_by_the_beacons_of_its_set_alone() {
    let own = beacon();
    let (silent, renamed) = (
        telling((3, INDEX + 1, b"other"), &own, &[]),
        telling((3, INDEX, b"other"), &own, &[]),
    );
    let gone = |octet| {
        let mut capabilities = std::vec![0; 11];
        capabilities[10] = octet;
        with_element(&silent, &element(127, &capabilities))
    };
    let mut answer = told(&own);
    answer[0] = 0x50;
    answer[4..10].copy_from_slice(&LOCAL);
    let mut hidden = told(&own);
    let name = hidden.windows(SSID.len()).position(|octets| octets == SSID);
    hidden[name.unwrap()..][..SSID.len()].fill(0);
    for (what, frame, holds) in [
        ("told", told(&own), true),
        ("not told of this time", silent.clone(), true),
        ("a part of the set, and not ours", gone(0xfe), true),
        ("all of the set, and not ours", gone(1), false),
        ("a hidden name", hidden, true),
        ("another in its place", renamed, false),
        ("another size", telling((4, INDEX, SSID), &own, &[]), false),
        ("from the network itself", own.to_vec(), false),
        ("an answer", answer, false),
    ] {
        installed(|mint| {
            let phy = request(PHY_NON_HT_AND_HT, Width::Mhz20);
            let (mut world, _) = joined(mint, phy, PhyFormat::Ht);
            world.receive(at(100), &told(&own));
            let until = world.station.poll_deadline();
            world.receive(at(1_000), &frame);
            assert!(world.station.is_connected());
            let moved = world.station.poll_deadline() != until;
            assert_eq!(moved, holds, "{what}");
        });
    }
}

/// What the network says by its own profile is followed, what the transmitting one says of itself alone is not, and a
/// beacon that leaves the network out changes nothing of it.
#[test]
fn a_link_goes_by_the_network_s_own_profile() {
    installed(|mint| {
        let phy = request(PHY_NON_HT_AND_HT, Width::Mhz20);
        let (mut world, _) = joined(mint, phy, PhyFormat::Ht);
        edca_seen(&mut world);
        let (ours, theirs) = (wmm_element(3, 6, 10), wmm_element(4, 7, 10));
        let own = with_element(&beacon(), &ours);
        let whole = telling((3, INDEX, SSID), &own, &theirs);
        world.receive(at(100), &whole);
        let set = parse_wmm_parameter_element(&ours).unwrap();
        assert_eq!(edca_seen(&mut world), [set]);
        world.receive(at(200), &telling((3, INDEX + 1, b"other"), &own, &theirs));
        assert_eq!(edca_seen(&mut world), []);
    });
}

/// All of a set share the key of its beacons, and the check is over the address that sends them.
#[test]
fn a_protected_beacon_of_the_set_is_proven_by_the_network_s_key() {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    let mut own = wpa2_beacon();
    own[55..].copy_from_slice(&rsn);
    installed(|mint| {
        let (mut world, ptk) = associated_by(mint, &told(&own));
        world.station.config.policy = waits(WATCH);
        world.receive(at(33), &message3(&ptk, 2, OLD, 9));
        assert!(world.station.is_connected());
        let beacon = told(&own);
        world.receive(at(1_000), &protected(&beacon, OLD, 10));
        assert_eq!(world.losses.refused, []);
        assert_eq!(world.station.poll_deadline(), Some(at(7_000)));
        world.receive(at(2_000), &beacon);
        world.receive(at(2_100), &protected(&beacon, OLD, 10));
        assert_eq!(
            world.losses.refused,
            [BeaconRefusal::Unprotected, BeaconRefusal::Replayed]
        );
        assert_eq!(world.station.poll_deadline(), Some(at(7_000)));
    });
}
