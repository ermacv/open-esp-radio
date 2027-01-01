//! Each Connect is given its network: what was learnt of it holds for the next one to the same, and goes with another.
use super::*;

fn open_profile(ssid: &[u8]) -> StaProfile<Caps> {
    StaProfile {
        ssid: heapless::Vec::from_slice(ssid).unwrap(),
        security: StaSecurity::Open,
        phy: request(PHY_NON_HT, Width::Mhz20),
    }
}

fn wpa2_profile(ssid: &[u8], pmk: [u8; 32]) -> StaProfile<Caps> {
    StaProfile {
        ssid: heapless::Vec::from_slice(ssid).unwrap(),
        security: StaSecurity::Wpa2 {
            pmk: Pmk::from_bytes(pmk),
        },
        phy: request(PHY_NON_HT, Width::Mhz20),
    }
}

fn bssid(last: u8) -> oer_protocols_ieee80211_wire::address::Bssid {
    let address = Eui48::new([2, 0, 0, 0, 0, last]);
    let address = oer_protocols_ieee802_wire::IndividualAddress::new(address).unwrap();
    oer_protocols_ieee80211_wire::address::Bssid::new(address).unwrap()
}

fn pmkid(last: u8) -> oer_protocols_ieee80211_wire::security::Pmkid {
    oer_protocols_ieee80211_wire::security::Pmkid::from_octets([last; 16])
}

/// A PMKSA with the access point `last` of the network `ssid`.
fn caches(world: &mut World<'_, 2>, last: u8, ssid: &[u8]) {
    world.station.pmksa.insert(Pmksa::new(
        bssid(last),
        heapless::Vec::from_slice(ssid).unwrap(),
        Pmk::from_bytes([last; 32]),
        pmkid(last),
    ));
}

fn is_cached(world: &World<'_, 2>, last: u8) -> bool {
    world.station.pmksa.find(bssid(last), pmkid(last)).is_some()
}

/// Connect to `network`, and back to idle.
fn visits(
    world: &mut World<'_, 2>,
    now: u32,
    correlation: u64,
    network: StaProfile<Caps>,
) -> GivenNetwork {
    let credit = world.command_credits.connect.take().unwrap();
    let given = world
        .station
        .connect(at(now), correlation, credit, &network)
        .expect("it is idle");
    world.run(at(now));
    world
        .command(at(now + 1), correlation + 1, StaCommand::Disconnect)
        .unwrap();
    world.run(at(now + 1));
    while !matches!(world.station.state, State::Idle) {
        world.advance();
    }
    world.run(at(now + 1));
    given
}

/// A Connect over one that goes on or over a link changes nothing: the station keeps its network, and the credit comes back.
#[test]
fn another_network_replaces_none_that_is_being_joined_or_linked() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        let another = |world: &mut World<'_, 2>, now| {
            let credit = world.command_credits.scan.take().unwrap();
            world.command_credits.scan = Some(credit);
            let connect = StaCommandCredit::of_a_test();
            let network = wpa2_profile(b"other", [7; 32]);
            let refused = world.station.connect(at(now), 9, connect, &network);
            refused.unwrap_err().reason
        };
        assert_eq!(another(&mut world, 1), CommandRefusal::Transitioning);
        world.advance();
        world.receive(at(13), &beacon());
        world.advance();
        world.answer_authentication(at(30), 0);
        world.receive(at(31), &open_association_response());
        assert!(world.station.is_connected());
        assert_eq!(another(&mut world, 32), CommandRefusal::AlreadyConnected);
        // The station still has the network that it joined.
        assert_eq!(world.station.policy(), Some(StaSecurityPolicy::Open));
    });
}

/// Each Connect joins the network that it was given: the beacon of another is no candidate.
#[test]
fn behind_a_disconnect_a_connect_joins_another_network_and_then_the_first_again() {
    installed(|mint| {
        let mut world = connect_open_world(World::new(mint, 3));
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        assert!(matches!(world.station.state, State::Idle));
        world.joins = wpa2_profile(b"protected", [3; 32]);
        let scans = |world: &mut World<'_, 2>, now: u32| {
            world.command(at(now), 9, StaCommand::Connect).unwrap();
            world.run(at(now));
            world.advance();
            world.receive(at(now + 13), &beacon());
            world.advance();
            world.take()
        };
        let seen = scans(&mut world, 100);
        assert_eq!(world.station.policy(), Some(StaSecurityPolicy::Wpa2));
        let gave_up = |event: &Seen| {
            let Seen::Notify(StaNotice::Disconnected(why)) = event else {
                return false;
            };
            matches!(why, StaDisconnectReason::NotFound { .. })
        };
        assert!(seen.iter().any(gave_up), "{seen:?}");
        world.joins = open_profile(SSID);
        let seen = scans(&mut world, 400);
        assert!(!seen.iter().any(gave_up), "{seen:?}");
        assert!(matches!(world.station.state, State::Join(_)));
    });
}

/// The same network keeps its PMKSAs; another password or another request under its name is another network, and only the
/// network that it takes the place of is forgotten.
#[test]
fn the_same_network_keeps_what_was_learnt_of_it_and_another_password_does_not() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        let first = || wpa2_profile(b"first", [1; 32]);
        assert_eq!(visits(&mut world, 0, 1, first()), GivenNetwork::Another);
        caches(&mut world, 1, b"first");
        caches(&mut world, 2, b"other");
        assert_eq!(visits(&mut world, 100, 3, first()), GivenNetwork::TheSame);
        assert!(is_cached(&world, 1));
        let wider = StaProfile {
            phy: request(PHY_NON_HT_AND_HT, Width::Mhz20),
            ..wpa2_profile(b"first", [2; 32])
        };
        for (at, another) in [(200, wpa2_profile(b"first", [2; 32])), (300, wider)] {
            caches(&mut world, 1, b"first");
            let given = visits(&mut world, at, u64::from(at), another);
            assert_eq!(given, GivenNetwork::Another);
            assert!(!is_cached(&world, 1) && is_cached(&world, 2));
        }
    });
}

/// What holds a key or a password prints what it is, and no octet of the secret.
#[test]
fn a_printed_secret_names_itself_alone() {
    installed(|mint| {
        let world = World::new(mint, 3);
        let network = StaProfile {
            security: StaSecurity::Wpa2 {
                pmk: Pmk::from_bytes([0xa7; 32]),
            },
            ..open_profile(b"secret")
        };
        let printed = std::format!("{network:?}");
        for word in ["StaProfile", "policy: Wpa2,"] {
            assert!(printed.contains(word), "{printed}");
        }
        assert!(
            !printed.contains("167") && !printed.contains("a7, a7"),
            "{printed}"
        );
        let credit = &world.command_credits.scan;
        assert!(std::format!("{credit:?}").contains("StaCommandCredit"));
    });
    let keys = crate::join::sae::StaSaePmk {
        pmk: Pmk::from_bytes([0xa7; 32]),
        pmkid: oer_protocols_ieee80211_wire::security::Pmkid::from_octets([0xa7; 16]),
    };
    assert_eq!(std::format!("{keys:?}"), "StaSaePmk(<redacted>)");
}
