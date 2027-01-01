//! A station asked for HE20: what it requests from an access point with and
//! without HE, and what it makes of the Association Response.

use super::*;
use crate::association::{HeDemand, NotNegotiated, StaHePower, StaPhyRequest};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
use oer_protocols_ieee80211_core_upper_mac::protection::{TxopRtsThreshold, Widest};
use oer_protocols_ieee80211_wire::he::TxopRtsSaid;
use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};

/// An HT Capabilities element of an HT20 access point on channel 6.
fn ht_capability() -> [u8; 28] {
    use oer_protocols_ieee80211_wire::ht::{HtLocalCapabilities, ht_capability_ie};
    ht_capability_ie(
        HtLocalCapabilities::new(
            oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x00, 0x00]),
            oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0x14]),
        ),
        Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(),
    )
}

/// An HE Capabilities element with HE-MCS 0..9 both ways on one stream.
pub(super) const HE_CAPABILITY: [u8; 24] = [
    255, 22, 35, 0x01, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, 0x10, 0x8a, 0x1b, 0x00, 0x00, 0x00,
    0x00, 0x02, 0x80, 0x01, 0xfd, 0xff, 0xfd, 0xff,
];
/// An HE Operation element: BSS color 27, default PE 4, ER-SU disabled.
pub(super) const HE_OPERATION: [u8; 9] = [255, 7, 36, 0x04, 0x00, 0x01, 0x1b, 0xfc, 0xff];

/// The station's own elements.
pub(super) static ELEMENTS: AssociationCapabilities = AssociationCapabilities {
    ht: oer_protocols_ieee80211_wire::ht::HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0x03]),
    ),
    he: HE_CAPABILITY,
    wmm: [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0],
};

/// The station's HT Capabilities element at 20 MHz to the access point of [`ht_capability`], which takes
/// A-MPDUs of 8 191 octets with 4 us between two MPDUs, or to nobody known.
fn own_ht(peer: bool) -> Vec<u8> {
    let mut element = std::vec![45, 26, 0x2c, 0x10, if peer { 0x14 } else { 0x03 }, 0xff];
    element.resize(28, 0);
    element[17] = 1;
    element
}

fn power() -> StaHePower {
    StaHePower {
        power_capability: StaPowerCapability::new(
            oer_portable_values_power::Dbm::new(-11),
            oer_portable_values_power::Dbm::new(20),
        )
        .unwrap(),
        ul_mu_power: HeUlMuPowerCapability::new(
            [20, 20, 20, 20, 19, 19, 18, 18, 16, 15].map(oer_portable_values_power::Dbm::new),
        )
        .unwrap(),
    }
}

/// The beacon of channel 6 with HT, and with HE when `he`.
pub(super) fn access_point_beacon(
    format: oer_protocols_ieee80211_contracts_lower_mac::PhyFormat,
) -> Vec<u8> {
    use oer_protocols_ieee80211_wire::ht::ht_operation_ie;
    let mut frame = with_element(&beacon(), &ht_capability());
    frame = with_element(
        &frame,
        &ht_operation_ie(
            Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(),
            Default::default(),
        ),
    );
    if format == oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He {
        frame = with_element(&frame, &HE_CAPABILITY);
        frame = with_element(&frame, &HE_OPERATION);
    }
    frame
}

/// The open network's successful Association Response, with HT
/// Capabilities, and with `he`'s HE elements.
pub(super) fn response(he: &[&[u8]]) -> Vec<u8> {
    let mut frame = with_element(&open_association_response(), &ht_capability());
    for element in he {
        frame = with_element(&frame, element);
    }
    frame
}

/// Each element of an Association Request: its ID, and for an extension
/// element its Element ID Extension.
pub(super) fn request_elements(frame: &[u8]) -> Vec<(u8, Option<u8>)> {
    let mut elements = Vec::new();
    let mut rest = &frame[28..];
    while let [id, length, tail @ ..] = rest {
        let (value, next) = tail.split_at(usize::from(*length));
        elements.push((*id, (*id == 255).then(|| value[0])));
        rest = next;
    }
    elements
}

/// The elements of an HT request: its rates, its operating classes, its HT Capabilities, its Extended
/// Capabilities and WMM.
const HT_REQUEST: [(u8, Option<u8>); 6] = [
    (0, None),
    (1, None),
    (59, None),
    (45, None),
    (127, None),
    (221, None),
];

/// The world asking for `request`, scanned, authenticated and its
/// Association Request sent to the access point of `beacon`.
fn associating<'id>(
    mint: Mint<'id, TestPools>,
    request: StaPhyRequest<Caps>,
    beacon: &[u8],
) -> (World<'id>, Vec<u8>) {
    let mut world = World::new(mint, 3);
    world.station.config.association = &ELEMENTS;
    world
        .station
        .profile
        .as_mut()
        .expect("the world's profile")
        .phy = request;
    let request = join(&mut world, 0, 1, beacon);
    (world, request)
}

/// Connect from idle at `start` ms with command tag `tag`, hear `beacon`
/// and authenticate: the Association Request sent.
pub(super) fn join(world: &mut World<'_>, start: u32, tag: u64, beacon: &[u8]) -> Vec<u8> {
    let sent = world.frames.len();
    world.command(at(start), tag, StaCommand::Connect).unwrap();
    world.run(at(start));
    world.advance();
    world.receive(at(start + 13), beacon);
    world.advance();
    world.answer_authentication(at(start + 30), 0);
    let requests = world.frames[sent..]
        .iter()
        .filter(|frame| frame[0] & 0xfc == 0x00)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 1);
    requests.into_iter().next().unwrap()
}

fn connected_phy(
    world: &World<'_>,
) -> Option<oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode> {
    world
        .completed
        .iter()
        .find_map(|terminal| match terminal.outcome {
            StaCommandOutcome::Connected { phy, .. } => Some(phy),
            _ => None,
        })
}

#[test]
fn an_he_access_point_gets_the_he_request_and_an_he_link() {
    installed(|mint| {
        let (mut world, request) = associating(
            mint,
            request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz40),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        // Power Capability after the rates, HT and HE Capabilities, the UL-MU power, Extended
        // Capabilities, and WMM as the last.
        assert_eq!(
            request_elements(&request),
            [
                (0, None),
                (1, None),
                (33, None),
                (59, None),
                (45, None),
                (255, Some(35)),
                (255, Some(60)),
                (127, None),
                (221, None),
            ]
        );
        let body = &request[28..];
        let find = |needle: &[u8]| body.windows(needle.len()).any(|window| window == needle);
        assert!(find(&[33, 2, 0xf5, 20]), "Power Capability -11 / 20 dBm");
        assert!(find(&[255, 12, 60, 0, 0, 0, 1, 1, 2, 2, 4, 5, 0, 0]));
        assert!(find(&own_ht(true)), "its HT Capabilities");
        assert!(find(&HE_CAPABILITY));

        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        assert!(world.station.is_connected());
        let peer = world.station.peer().unwrap();
        assert_eq!(
            peer.associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE
        );
        assert_eq!(
            peer.associated.format.he().unwrap().state.bss_color().get(),
            27
        );
        assert!(
            peer.associated
                .format
                .he()
                .is_some_and(|he| he.state.extended_range_single_user_disabled())
        );
        assert!(world.take().iter().any(|seen| matches!(
            seen,
            Seen::Notify(StaNotice::Connected { phy, .. }) if *phy == oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE
        )));
        assert_eq!(
            connected_phy(&world),
            Some(oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE)
        );
    });
}

#[test]
fn an_access_point_without_he_gets_the_ht_request() {
    installed(|mint| {
        let (mut world, request) = associating(
            mint,
            request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht),
        );
        // HT20 without the HE elements or the HE path's Power Capability.
        assert_eq!(request_elements(&request), HT_REQUEST);
        assert!(request[28..].windows(28).any(|w| w == own_ht(true)));

        world.receive(at(31), &response(&[]));
        assert!(world.station.is_connected());
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
            )
        );
        assert_eq!(
            connected_phy(&world),
            Some(
                oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                    oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
                )
            )
        );
    });
}

/// A probe says what the station is: before it has a network, what its request lets it be, and while it
/// has one, what it said to that one when it associated. It names the station's operating classes and
/// that it follows an extended channel switch.
#[test]
fn a_probe_says_what_the_station_is() {
    let every = PHY_NON_HT_AND_HT.union(PHY_HE);
    let [alone, linked] = [false, true].map(|peer| own_ht(peer)[2..].to_vec());
    type Says<'a> = Option<&'a Vec<u8>>;
    let rows: [(_, _, Says<'_>, Says<'_>); 5] = [
        (every, PhyFormat::He, Some(&alone), Some(&linked)),
        (every, PhyFormat::Ht, Some(&alone), Some(&linked)),
        (every, PhyFormat::NonHt, Some(&alone), None),
        (PHY_HE, PhyFormat::He, Some(&alone), Some(&linked)),
        (PHY_NON_HT, PhyFormat::Ht, None, None),
    ];
    for (formats, access_point, scanning, with_link) in rows {
        installed(|mint| {
            let beacon = match access_point {
                PhyFormat::NonHt => beacon().to_vec(),
                _ => access_point_beacon(access_point),
            };
            let (mut world, _) = associating(mint, request(formats, Width::Mhz20), &beacon);
            let check = |world: &World<'_>, ht: Option<&Vec<u8>>, he: bool| {
                let elements = elements(&world.frames, 0x40, 24);
                let of = |id| {
                    let mut all = elements.iter().filter(move |(of, _)| *of == id);
                    all.next().map(|(_, body)| body)
                };
                assert_eq!(of(45), ht, "{formats:?} with {access_point:?}");
                let own = HE_CAPABILITY[2..].to_vec();
                assert_eq!(
                    of(255),
                    he.then_some(&own),
                    "{formats:?} with {access_point:?}"
                );
                assert_eq!(of(59), Some(&std::vec![81, 81]));
                // Its reports of overlapping networks are of a station that is able of 40 MHz.
                let reports = ht.map_or(0, |ht| (ht[0] >> 1) & 1);
                // An HE station finds a network by another's beacon, and answers a request to go to another network.
                let first = 0x04 | reports;
                let says = if he {
                    std::vec![first, 0, 0x48]
                } else {
                    std::vec![first]
                };
                assert_eq!(of(127), Some(&says));
            };
            check(&world, scanning, formats.contains(PhyFormat::He));
            world.station.config.policy = waits(crate::link_monitor::tests::POLICY);
            let granted: &[&[u8]] = &[&HE_CAPABILITY, &HE_OPERATION];
            world.receive(at(31), &response(granted));
            assert!(world.station.is_connected());
            let before = world.frames.len();
            while lost::probes(&world.frames[before..]).is_empty() {
                world.advance();
            }
            check(
                &world,
                with_link,
                access_point == PhyFormat::He && formats.contains(PhyFormat::He),
            );
        });
    }
}

/// An access point that answers an HT request without HT has a non-HT link with a station whose request
/// admits one; another's connect ends, and says why.
#[test]
fn an_access_point_that_does_not_grant_ht_has_a_non_ht_link_or_none() {
    for (formats, links) in [(PHY_NON_HT_AND_HT, true), (PHY_HT, false)] {
        installed(|mint| {
            let beacon = access_point_beacon(PhyFormat::Ht);
            let (mut world, _) = associating(mint, request(formats, Width::Mhz20), &beacon);
            world.receive(at(31), &open_association_response());
            world.run(at(31));
            assert_eq!(world.station.is_connected(), links);
            assert_eq!(connected_phy(&world), links.then_some(PhyMode::NON_HT));
            let reason = StaCommandOutcome::ConnectFailed(StaDisconnectReason::HtNotGranted);
            let ended = |outcome: &StaCommandOutcome| *outcome == reason;
            let mut ends = world.completed.iter().map(|terminal| &terminal.outcome);
            assert_eq!(ends.any(ended), !links);
        });
    }
}

#[test]
fn an_access_point_that_does_not_grant_he_is_no_link() {
    // An HE request answered without the HE Operation, or without the HE
    // Capabilities, is an HE setup the access point did not make: the
    // station leaves rather than keep an HT link.
    for granted in [&[&HE_CAPABILITY[..]][..], &[&HE_OPERATION[..]][..], &[][..]] {
        installed(|mint| {
            let (mut world, _) = associating(
                mint,
                request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20),
                &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
            );
            world.receive(at(31), &response(granted));
            world.run(at(31));
            assert!(!world.station.is_connected());
            assert!(world.station.peer().is_none());
            assert_eq!(connected_phy(&world), None);
            assert!(
                !world
                    .take()
                    .iter()
                    .any(|seen| matches!(seen, Seen::Notify(StaNotice::Connected { .. })))
            );
            assert!(world.completed.iter().any(|terminal| matches!(
                terminal.outcome,
                StaCommandOutcome::ConnectFailed(StaDisconnectReason::HeNotGranted)
            )));
        });
    }
}

/// The station asked for HE20 from the HE access point and its response
/// carried `elements`: whether it connected, and its peer when it did.
/// What an association's answer left: whether the station connected, its
/// peer and the command's outcome.
struct Answer {
    connected: bool,
    peer: Option<StaAssociatedPeer>,
    outcome: Option<StaCommandOutcome>,
}

fn answered(elements: &[&[u8]]) -> Answer {
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        world.receive(at(31), &response(elements));
        world.run(at(31));
        Answer {
            connected: world.station.is_connected(),
            peer: world.station.peer().map(|peer| peer.associated),
            outcome: world.completed.last().map(|terminal| terminal.outcome),
        }
    })
}

fn refused_he(answer: Answer) {
    let Answer {
        connected,
        peer,
        outcome,
    } = answer;
    assert!(!connected);
    assert!(peer.is_none());
    assert_eq!(
        outcome,
        Some(StaCommandOutcome::ConnectFailed(
            StaDisconnectReason::HeNotGranted
        ))
    );
}

#[test]
fn he_elements_without_bodies_are_no_he_link() {
    // The HE Element ID Extensions alone: presence is not an HE setup.
    refused_he(answered(&[&[255, 1, 35], &[255, 1, 36]]));
}

#[test]
fn the_response_s_bss_color_is_the_link_s() {
    // The beacon announced BSS color 27; the association answers with 5.
    let mut operation = HE_OPERATION;
    operation[6] = 5;
    let Answer {
        connected, peer, ..
    } = answered(&[&HE_CAPABILITY, &operation]);
    assert!(connected);
    let peer = peer.unwrap();
    assert_eq!(
        peer.format.mode(),
        oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE
    );
    assert_eq!(peer.format.he().unwrap().state.bss_color().get(), 5);
    // Its other HE Operation parameters are the response's too: default PE
    // 2 and ER-SU permitted where the beacon said 4 and disabled.
    let mut operation = HE_OPERATION;
    operation[3] = 0x02;
    operation[5] = 0x00;
    let Answer { peer, .. } = answered(&[&HE_CAPABILITY, &operation]);
    let state = peer.unwrap().format.he().unwrap().state;
    assert_eq!(
        state.default_packet_extension_duration(),
        oer_protocols_ieee80211_wire::he::DefaultPeDuration::Us8
    );
    assert!(state.extended_range_single_user_permitted());
}

#[test]
fn a_response_that_no_longer_admits_he_is_refused() {
    // It asks each member for a second stream, or has none itself: not the HE that the scan admitted.
    let mut operation = HE_OPERATION;
    operation[7] = 0xf0;
    refused_he(answered(&[&HE_CAPABILITY, &operation]));
    let mut capability = HE_CAPABILITY;
    capability[20..24].copy_from_slice(&[0xff; 4]);
    refused_he(answered(&[&capability, &HE_OPERATION]));
}

/// A network of one stream whose basic set is all zeroes, eight streams of each member: under the policy that
/// disregards it the request and the link are HE ones, and the end of the Connect says that a demand was
/// disregarded; under the one that is bound the request has nothing of HE.
#[test]
fn a_basic_set_beyond_its_own_access_point_is_what_the_policy_says() {
    let mut operation = HE_OPERATION;
    operation[7..9].copy_from_slice(&[0; 2]);
    for unmet in [UnmetHe::Disregarded, UnmetHe::Binding] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.station.config.association = &ELEMENTS;
            world.station.config.policy.unmet_he = unmet;
            let profile = world.station.profile.as_mut();
            profile.expect("the world's profile").phy = prefer();
            let network =
                access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht);
            let network = with_element(&with_element(&network, &HE_CAPABILITY), &operation);
            let request = join(&mut world, 0, 1, &network);
            let asks_he = request[28..]
                .windows(HE_CAPABILITY.len())
                .any(|window| window == HE_CAPABILITY);
            world.receive(at(31), &response(&[&HE_CAPABILITY, &operation]));
            assert!(world.station.is_connected());
            let link = world
                .completed
                .iter()
                .find_map(|terminal| match terminal.outcome {
                    StaCommandOutcome::Connected { phy, demand, .. } => Some((phy, demand)),
                    _ => None,
                });
            use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
            let (he, expected) = match unmet {
                UnmetHe::Disregarded => (true, (PhyMode::HE, HeDemand::Disregarded)),
                UnmetHe::Binding => (false, (PhyMode::ht(Width::Mhz20), HeDemand::Met)),
            };
            assert_eq!((asks_he, link), (he, Some(expected)));
        });
    }
}

/// An access point of HE-MCS 0 to 7 alone, which asks no more of its members, has an HE link.
#[test]
fn an_access_point_of_he_mcs_0_to_7_is_an_he_link() {
    let mut capability = HE_CAPABILITY;
    capability[20..24].copy_from_slice(&[0xfc, 0xff, 0xfc, 0xff]);
    let answer = answered(&[&capability, &HE_OPERATION]);
    assert!(answer.connected);
    let format = answer.peer.unwrap().format;
    assert_eq!(
        format.he().unwrap().capabilities.receive_nss1(),
        oer_protocols_ieee80211_wire::he::HeMcsNssSupport::Mcs0To7
    );
}

#[test]
fn malformed_or_repeated_he_elements_are_refused() {
    let short_operation: &[u8] = &[255, 4, 36, 0, 0, 0];
    for elements in [
        &[&HE_CAPABILITY[..], short_operation][..],
        &[&HE_CAPABILITY[..], &HE_OPERATION[..], &HE_OPERATION[..]][..],
        &[&HE_CAPABILITY[..], &HE_CAPABILITY[..], &HE_OPERATION[..]][..],
    ] {
        refused_he(answered(elements));
    }
}

#[test]
fn a_station_not_asking_for_he_never_requests_it() {
    installed(|mint| {
        let (mut world, request) = associating(
            mint,
            request(PHY_NON_HT_AND_HT, Width::Mhz20),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        assert_eq!(request_elements(&request), HT_REQUEST);
        // The access point's HE elements in its response make no HE link.
        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        assert!(world.station.is_connected());
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
            )
        );
        assert_eq!(
            connected_phy(&world),
            Some(
                oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                    oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
                )
            )
        );
    });
}

#[test]
fn he_without_ht_is_nothing_to_a_request_without_he() {
    // An access point advertising HE elements but no HT Capabilities is refused
    // where the request admits HE; one that does not reads no HE element, and
    // the HT40 rules make a non-HT association with it.
    installed(|mint| {
        let mut beacon = beacon().to_vec();
        beacon = with_element(&beacon, &HE_CAPABILITY);
        beacon = with_element(&beacon, &HE_OPERATION);
        let (mut world, request) =
            associating(mint, request(PHY_NON_HT_AND_HT, Width::Mhz40), &beacon);
        assert_eq!(
            request_elements(&request),
            [(0, None), (1, None), (59, None), (127, None)]
        );
        world.receive(at(31), &open_association_response());
        assert!(world.station.is_connected());
        assert_eq!(
            connected_phy(&world),
            Some(oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::NON_HT)
        );
    });
}

/// The HE states the station set, in order of the actions it took.
pub(super) fn he_settings(
    seen: &[Seen],
) -> Vec<oer_protocols_ieee80211_contracts_lower_mac::StationHe> {
    seen.iter()
        .filter_map(|seen| match seen {
            Seen::He(he) => Some(*he),
            _ => None,
        })
        .collect()
}

/// The position of the first `seen` that `pick` names.
fn position(seen: &[Seen], pick: impl Fn(&Seen) -> bool) -> Option<usize> {
    seen.iter().position(pick)
}

/// The HE BSS the beacon's HE Operation names: color 27, enabled.
fn scanned_bss() -> oer_protocols_ieee80211_contracts_lower_mac::StationHe {
    oer_protocols_ieee80211_contracts_lower_mac::StationHe::Bss {
        color: oer_protocols_ieee80211_contracts_lower_mac::HeBssColor::of(
            &oer_protocols_ieee80211_wire::he::parse_he_operation(&HE_OPERATION).unwrap(),
        ),
        set: None,
    }
}

/// The HE request the joins below ask for.
fn prefer() -> StaPhyRequest<Caps> {
    request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20)
}

#[test]
fn a_profile_whose_request_admits_no_he_gets_the_ht_request() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.station.config.association = &ELEMENTS;
        world
            .station
            .profile
            .as_mut()
            .expect("the world's profile")
            .phy = request(PHY_NON_HT_AND_HT, Width::Mhz20);
        let request = join(
            &mut world,
            0,
            1,
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        assert_eq!(request_elements(&request), HT_REQUEST);
        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        assert_eq!(
            connected_phy(&world),
            Some(
                oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                    oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
                )
            )
        );
        // An HT join starts with the port's HE off, as the vendor's
        // non-HE connect does, and sets nothing more.
        assert_eq!(
            he_settings(&world.take()),
            [oer_protocols_ieee80211_contracts_lower_mac::StationHe::Off]
        );
    });
}

#[test]
fn an_he_join_sets_its_bss_before_authentication_and_its_association_before_its_data() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        let seen = world.take();
        // The BSS, with the scan's color, before the receive configuration
        // and the Authentication; the association before the link, which
        // goes with its EDCA set, and before the connection.
        let bss = position(&seen, |seen| *seen == Seen::He(scanned_bss()));
        let configure = position(&seen, |seen| *seen == Seen::Configure("bss"));
        let authentication = position(&seen, |seen| {
            matches!(
                seen,
                Seen::Transmit {
                    subtype: 0x00b0,
                    ..
                }
            )
        });
        let edca = position(&seen, |seen| matches!(seen, Seen::Edca(_)));
        let association = position(&seen, |seen| matches!(seen, Seen::He(StationHe::He { .. })));
        let connected = position(&seen, |seen| {
            matches!(seen, Seen::Notify(StaNotice::Connected { .. }))
        });
        assert!(
            bss.is_some() && bss < configure && configure < authentication,
            "{seen:?}"
        );
        assert!(
            authentication < association && association < edca && edca < connected,
            "{seen:?}"
        );
        let settings = he_settings(&seen);
        assert_eq!(settings.len(), 2, "{seen:?}");
        let StationHe::He {
            association,
            set: None,
        } = settings[1]
        else {
            panic!("the association: {seen:?}");
        };
        // The response's AID (0xc02a less its two top bits), the access
        // point's minimum MPDU start spacing (4 us) and its HE Operation:
        // default PE 4, ER-SU disabled, no co-hosted BSS.
        assert_eq!(association.association_id().value(), 0x2a);
        assert_eq!(
            association.minimum_mpdu_start_spacing(),
            oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::Us4
        );
        assert_eq!(
            association.default_packet_extension(),
            oer_protocols_ieee80211_wire::he::DefaultPeDuration::Us16
        );
        assert_eq!(association.max_co_hosted_bssid_indicator(), None);
        assert!(association.extended_range_single_user_disabled());

        // The leave ends it before receive goes off.
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        let seen = world.take();
        let off = position(&seen, |seen| *seen == Seen::He(StationHe::Off));
        let configure = position(&seen, |seen| *seen == Seen::Configure("off"));
        assert!(off.is_some() && off < configure, "{seen:?}");
        assert_eq!(he_settings(&seen), [StationHe::Off]);
    });
}

#[test]
fn an_ht_link_starts_with_he_off_and_sets_nothing_more() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht),
        );
        world.receive(at(31), &response(&[]));
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        assert_eq!(he_settings(&world.take()), [StationHe::Off]);
    });
}

#[test]
fn he_then_ht_then_he_sets_each_bss_and_association_and_ends_each() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        let first = he_settings(&world.take());
        assert!(
            matches!(
                first[..],
                [StationHe::Bss { .. }, StationHe::He { .. }, StationHe::Off]
            ),
            "{first:?}"
        );

        // The access point drops HE: the next link is HT and its join
        // starts with HE off.
        let request = join(
            &mut world,
            100,
            3,
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht),
        );
        assert!(!request_elements(&request).contains(&(255, Some(35))));
        world.receive(at(131), &response(&[]));
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
            )
        );
        world.command(at(140), 4, StaCommand::Disconnect).unwrap();
        world.run(at(140));
        assert_eq!(he_settings(&world.take()), [StationHe::Off]);

        // HE again: the BSS and the association are set once more.
        let request = join(
            &mut world,
            200,
            5,
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        assert!(request_elements(&request).contains(&(255, Some(35))));
        world.receive(at(231), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE
        );
        let again = he_settings(&world.take());
        assert!(
            matches!(again[..], [StationHe::Bss { .. }, StationHe::He { .. }]),
            "{again:?}"
        );
    });
}

#[test]
fn a_refused_association_between_the_stages_ends_the_bss_before_the_next_ht_join() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    // The BSS is set, then the access point refuses the association
    // (status 17): the leave ends the BSS; the next join of an access point
    // without HE starts with HE off and no association is ever set.
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        let mut refused = response(&[&HE_CAPABILITY, &HE_OPERATION]);
        refused[26..28].copy_from_slice(&17_u16.to_le_bytes());
        world.receive(at(31), &refused);
        world.run(at(31));
        assert!(!world.station.is_connected());
        let seen = world.take();
        assert_eq!(
            he_settings(&seen),
            [scanned_bss(), StationHe::Off],
            "{seen:?}"
        );
        let off = position(&seen, |seen| *seen == Seen::He(StationHe::Off));
        let configure = position(&seen, |seen| *seen == Seen::Configure("off"));
        assert!(off < configure, "{seen:?}");

        let request = join(
            &mut world,
            100,
            3,
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht),
        );
        assert!(!request_elements(&request).contains(&(255, Some(35))));
        world.receive(at(131), &response(&[]));
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::ht(
                oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20
            )
        );
        assert_eq!(he_settings(&world.take()), [StationHe::Off]);
    });
}

#[test]
fn an_he_response_with_an_aid_outside_its_field_is_no_link() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        let mut frame = response(&[&HE_CAPABILITY, &HE_OPERATION]);
        // AID 0, its two top bits set.
        frame[28..30].copy_from_slice(&0xc000_u16.to_le_bytes());
        world.receive(at(31), &frame);
        world.run(at(31));
        assert!(!world.station.is_connected());
        // The BSS set before authentication ends; no association is set.
        assert_eq!(he_settings(&world.take()), [scanned_bss(), StationHe::Off]);
        assert!(world.completed.iter().any(|terminal| matches!(
            terminal.outcome,
            StaCommandOutcome::ConnectFailed(StaDisconnectReason::HeNotGranted)
        )));
    });
}

#[test]
fn the_association_carries_the_response_s_color_over_the_scan_s() {
    use oer_protocols_ieee80211_contracts_lower_mac::StationHe;
    use oer_protocols_ieee80211_wire::he::BssColor;
    // The owner's counterexample: the beacon names color 27, the
    // Association Response 5. The BSS goes with the scan's 27 before
    // authentication; the association carries the response's 5.
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        let mut operation = HE_OPERATION;
        operation[6] = 5;
        world.receive(at(31), &response(&[&HE_CAPABILITY, &operation]));
        let settings = he_settings(&world.take());
        let [
            StationHe::Bss {
                color: scanned,
                set: None,
            },
            StationHe::He { association, .. },
        ] = settings[..]
        else {
            panic!("the BSS and the association: {settings:?}");
        };
        assert_eq!(scanned.get().0, BssColor::new(27).unwrap());
        assert_eq!(
            association.color().get(),
            (
                BssColor::new(5).unwrap(),
                oer_protocols_ieee80211_contracts_lower_mac::BssColorUse::Enabled,
                oer_protocols_ieee80211_contracts_lower_mac::BssColorScope::Full
            )
        );
        assert_eq!(
            world
                .station
                .peer()
                .unwrap()
                .associated
                .format
                .he()
                .unwrap()
                .state
                .bss_color()
                .get(),
            5
        );
    });
}

/// The data plane's link names the color of the Association Response, disabled or not
/// (IEEE Std 802.11-2024, 26.11.4).
#[test]
fn a_link_s_he_ppdus_take_the_response_s_color_disabled_or_not() {
    use oer_protocols_ieee80211_wire::he::BssColor;
    let link_color = |beacon, elements: &[&[u8]]| {
        installed(|mint| {
            let (mut world, _) = associating(mint, prefer(), &access_point_beacon(beacon));
            world.receive(at(31), &response(elements));
            world.run(at(31));
            let link = world.link.as_mut().expect("the link is handed over");
            link.data.bss.color
        })
    };
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    let mut operation = HE_OPERATION;
    operation[6] = 5;
    assert_eq!(
        link_color(PhyFormat::He, &[&HE_CAPABILITY, &operation]),
        BssColor::new(5).unwrap()
    );
    // The BSS Color Disabled subfield (IEEE 802.11-2024, 9.4.2.248).
    operation[6] = 0x80 | 5;
    assert_eq!(
        link_color(PhyFormat::He, &[&HE_CAPABILITY, &operation]),
        BssColor::new(5).unwrap()
    );
}

#[test]
fn a_restarted_station_sets_no_he_off_for_an_association_of_its_last_run() {
    installed(|mint| {
        let (mut world, _) = associating(
            mint,
            prefer(),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        world.receive(at(31), &response(&[&HE_CAPABILITY, &HE_OPERATION]));
        assert_eq!(
            world.station.peer().unwrap().associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::HE
        );
        let mut world = restarted(world);
        world.take();
        world.run(at(50));
        let seen = world.take();
        assert!(he_settings(&seen).is_empty(), "{seen:?}");
        // The port's stop ended the receive rule too: nothing is owed.
        assert_eq!(seen, []);
        assert_eq!(world.station.he, HeldHe::None);
    });
}

/// The negotiation of 088's table, every cell: the request's formats as a
/// set and its widest width against five access points (none with HT; HT
/// without a usable secondary; HT with one; HE on each of those two),
/// the format first and then the width.
#[test]
fn the_negotiation_takes_the_admitted_format_first_then_the_width() {
    let scanned = wide(13, ChannelWidth::Mhz20);
    let below = wide(13, ChannelWidth::Mhz40Below);
    let he = |mut record: ScanRecord| {
        record.set_he_capability_ie(&HE_CAPABILITY).unwrap();
        record.set_he_operation_ie(&HE_OPERATION).unwrap();
        record
    };
    let n = ht_access_point(None);
    let h = ht_access_point(Some(ChannelWidth::Mhz20));
    let w = ht_access_point(Some(ChannelWidth::Mhz40Below));
    let eh = he(h);
    let ew = he(w);
    let non_ht = Some((scanned, PhyMode::NON_HT));
    let ht20 = Some((scanned, PhyMode::ht(Width::Mhz20)));
    let ht40 = Some((below, PhyMode::ht(Width::Mhz40)));
    // Able of 40 MHz in a network that runs at 20.
    let able = Some((scanned, PhyMode::ht(Width::Mhz40)));
    let he20 = Some((scanned, PhyMode::HE));
    type Row = (
        StaPhyRequest<WideCaps>,
        [Option<(BssChannel<WideCaps>, PhyMode)>; 5],
    );
    let rows: [Row; 8] = [
        (
            request(PHY_NON_HT, Width::Mhz20),
            [non_ht, non_ht, non_ht, non_ht, non_ht],
        ),
        (
            request(PHY_NON_HT_AND_HT, Width::Mhz20),
            [non_ht, ht20, ht20, ht20, ht20],
        ),
        (
            request(PHY_NON_HT_AND_HT, Width::Mhz40),
            [non_ht, able, ht40, able, ht40],
        ),
        (
            request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20),
            [non_ht, ht20, ht20, he20, he20],
        ),
        (
            request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz40),
            [non_ht, able, ht40, he20, he20],
        ),
        (
            request(PHY_NONE.union(PHY_HE), Width::Mhz20),
            [None, None, None, he20, he20],
        ),
        (
            request(PHY_HT.union(PHY_HE), Width::Mhz40),
            [None, able, ht40, he20, he20],
        ),
        (
            request(PHY_HT.union(PHY_HE), Width::Mhz20),
            [None, ht20, ht20, he20, he20],
        ),
    ];
    for (row, (asked, expected)) in rows.iter().enumerate() {
        for (column, (access_point, expected)) in
            [&n, &h, &w, &eh, &ew].into_iter().zip(expected).enumerate()
        {
            let decided = negotiate(
                asked,
                (Some(power().ul_mu_power), UnmetHe::Binding),
                access_point,
                &[below],
                scanned,
            );
            assert_eq!(
                decided.map(|(channel, phy)| (channel, phy.mode())),
                expected.ok_or(NotNegotiated::NoAdmittedFormat),
                "row {row}, access point {column}"
            );
            // It takes the access point's HT facts along, and an HE one the channel's power.
            let peer = access_point.ht_peer_capabilities();
            match decided {
                Ok((_, NegotiatedPhy::Ht { peer: taken, .. })) => assert_eq!(Some(taken), peer),
                Ok((_, phy @ NegotiatedPhy::He { .. })) => assert_eq!(
                    phy,
                    NegotiatedPhy::He {
                        peer: peer.unwrap(),
                        he_ul_mu_power: power().ul_mu_power,
                    }
                ),
                Ok((_, NegotiatedPhy::NonHt)) | Err(_) => {}
            }
        }
    }
    // HE without HT contradicts itself: refused by name where HE is admitted, whatever else
    // is; where it is not, HE is nothing to the station.
    let bare = he(n);
    let decided = |formats| {
        negotiate(
            &request(formats, Width::Mhz20),
            (Some(power().ul_mu_power), UnmetHe::Binding),
            &bare,
            &[below],
            scanned,
        )
        .map(|(channel, phy)| (channel, phy.mode()))
    };
    for formats in [PHY_HE, PHY_HE.union(PHY_HT), PHY_HE.union(PHY_NON_HT)] {
        assert_eq!(
            decided(formats),
            Err(NotNegotiated::HeWithoutHtCapabilities)
        );
    }
    assert_eq!(decided(PHY_NON_HT_AND_HT), Ok((scanned, PhyMode::NON_HT)));
}

/// A request of HE alone refuses an access point without HE when the
/// candidate is chosen: no Authentication and no Association Request goes
/// to it, and the join ends with its own reason.
#[test]
fn an_he_only_request_refuses_an_access_point_without_he_before_any_frame() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.station.config.association = &ELEMENTS;
        world
            .station
            .profile
            .as_mut()
            .expect("the world's profile")
            .phy = request(PHY_NONE.union(PHY_HE), Width::Mhz20);
        let sent = world.frames.len();
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(
            at(13),
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht),
        );
        let refused = |world: &World<'_>| {
            world.seen.iter().any(|seen| {
                matches!(
                    seen,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::NoAdmittedFormat { .. }
                    ))
                )
            })
        };
        for _ in 0..16 {
            if refused(&world) {
                break;
            }
            world.advance();
        }
        assert!(refused(&world), "{:?}", world.seen);
        assert!(
            world.frames[sent..]
                .iter()
                .all(|frame| frame[0] & 0xfc != 0xb0 && frame[0] & 0xfc != 0x00),
            "no Authentication and no Association Request"
        );
    });
}

/// A network that asks of its members what nobody knows is not joined, and the end of the join names the
/// number; one that asks for SAE by hash to element alone is joined without SAE.
#[test]
fn a_network_that_asks_for_the_unknown_is_refused_with_its_number() {
    for (asked, refused) in [(85, true), (123, false)] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.station.config.association = &ELEMENTS;
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            let beacon = access_point_beacon(PhyFormat::Ht);
            // Extended Supported Rates.
            world.receive(at(13), &with_element(&beacon, &[50, 1, 0x80 | asked]));
            let told = |world: &World<'_>| {
                world.seen.iter().find_map(|seen| match seen {
                    Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::NotAMember {
                        asked,
                        ..
                    })) => Some(asked.number()),
                    _ => None,
                })
            };
            let authenticates =
                |world: &World<'_>| world.frames.iter().any(|frame| frame[0] & 0xfc == 0xb0);
            for _ in 0..16 {
                if told(&world).is_some() || authenticates(&world) {
                    break;
                }
                world.advance();
            }
            assert_eq!(told(&world), refused.then_some(asked));
            assert_eq!(authenticates(&world), !refused, "{asked}");
        });
    }
}

/// An access point whose beacon offers HE and no HT Capabilities is refused by that
/// name before any frame, though the request admits non-HT too.
#[test]
fn an_he_access_point_without_ht_capabilities_is_refused_by_name() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.station.config.association = &ELEMENTS;
        world
            .station
            .profile
            .as_mut()
            .expect("the world's profile")
            .phy = request(PHY_NON_HT_AND_HT.union(PHY_HE), Width::Mhz20);
        let sent = world.frames.len();
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let beacon =
            access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He);
        world.receive(at(13), &without_ht_capabilities(&beacon));
        let refused = |world: &World<'_>| {
            world.seen.iter().any(|seen| {
                matches!(
                    seen,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::HeWithoutHtCapabilities { .. }
                    ))
                )
            })
        };
        for _ in 0..16 {
            if refused(&world) {
                break;
            }
            world.advance();
        }
        assert!(refused(&world), "{:?}", world.seen);
        assert!(
            world.frames[sent..]
                .iter()
                .all(|frame| frame[0] & 0xfc != 0xb0 && frame[0] & 0xfc != 0x00),
            "no Authentication and no Association Request"
        );
    });
}

/// `beacon` without its HT Capabilities element: the header and the fixed fields are 36
/// octets, and the elements follow.
fn without_ht_capabilities(beacon: &[u8]) -> std::vec::Vec<u8> {
    let (fixed, mut elements) = beacon.split_at(36);
    let mut left = fixed.to_vec();
    while let [id, length, ..] = *elements {
        let (element, rest) = elements.split_at(2 + usize::from(length));
        if id != 45 {
            left.extend_from_slice(element);
        }
        elements = rest;
    }
    assert!(left.len() < beacon.len(), "it had the element");
    left
}

/// An HE request carries the power elements of the channel it was scanned
/// on: two scanned channels with different powers, an HE access point on
/// channel 6, and the request's Power Capability is channel 6's.
#[test]
fn an_he_request_carries_the_power_of_its_channel() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.station.config.association = &ELEMENTS;
        let lower = StaHePower {
            power_capability: StaPowerCapability::new(
                oer_portable_values_power::Dbm::new(-11),
                oer_portable_values_power::Dbm::new(12),
            )
            .unwrap(),
            ul_mu_power: HeUlMuPowerCapability::new(
                [12; 10].map(oer_portable_values_power::Dbm::new),
            )
            .unwrap(),
        };
        world.station.config.channels =
            scans([scanned(channel(1)), ScanChannel::with_he(channel(6), lower)]);
        world
            .station
            .profile
            .as_mut()
            .expect("the world's profile")
            .phy = prefer();
        let request = join(
            &mut world,
            0,
            1,
            &access_point_beacon(oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He),
        );
        let power_capability = [33, 2, (-11_i8) as u8, 12];
        assert!(
            request.windows(4).any(|window| window == power_capability),
            "{request:02x?}"
        );
        assert!(
            !request
                .windows(4)
                .any(|window| window == [33, 2, (-11_i8) as u8, 20])
        );
    });
}

/// [`HE_OPERATION`] with the TXOP Duration RTS Threshold `field`.
fn he_operation(field: u16) -> [u8; 9] {
    let mut operation = HE_OPERATION;
    let [low, high] = (u16::from_le_bytes([operation[3], operation[4]]) | field << 4).to_le_bytes();
    (operation[3], operation[4]) = (low, high);
    operation
}

/// The rules of the air that the link's holder was told last.
fn rules(world: &World<'_>) -> BssData<Caps> {
    world.link.as_ref().expect("the link is there").data.bss
}

/// How often the holder was told of other rules since it was asked last.
fn told(world: &mut World<'_>) -> usize {
    let told = core::mem::take(&mut world.link_actions);
    told.iter().filter(|seen| **seen == LinkSeen::Rules).count()
}

/// The threshold of time is the last that the access point named: 0 in a beacon, or no HE Operation
/// element, leaves the one there is, and leaves none where there was none; 1023 ends it (IEEE Std
/// 802.11-2024, 26.2.1).
#[test]
fn the_threshold_of_time_follows_the_beacons_that_name_one() {
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    let at_units = |units| {
        TxopRtsThreshold::At(
            oer_protocols_ieee80211_wire::he::HeTxopDurationRtsThreshold::new(units).unwrap(),
        )
    };
    let off = TxopRtsThreshold::Off;
    // The Association Response's field; the beacons' in their order, or none; what holds behind
    // each.
    type Row<'a> = (u16, &'a [(Option<u16>, TxopRtsThreshold)]);
    let rows: [Row<'_>; 5] = [
        (64, &[(Some(0), at_units(64)), (None, at_units(64))]),
        (64, &[(Some(1023), off), (Some(0), off)]),
        (0, &[(Some(0), off), (None, off)]),
        (1023, &[(Some(0), off), (Some(32), at_units(32))]),
        (64, &[(Some(32), at_units(32)), (Some(0), at_units(32))]),
    ];
    for (associated, beacons) in rows {
        installed(|mint| {
            let scanned = access_point_beacon(PhyFormat::He);
            let (mut world, _) = associating(mint, prefer(), &scanned);
            world.receive(
                at(31),
                &response(&[&HE_CAPABILITY, &he_operation(associated)]),
            );
            world.run(at(31));
            assert!(world.station.is_connected());
            let of = |world: &World<'_>| rules(world).protection.he_txop_rts_threshold;
            assert_eq!(
                of(&world),
                off.after(TxopRtsSaid::from_field(
                    oer_portable_values_bounded::bits::U16::new(associated).unwrap()
                ))
            );
            told(&mut world);
            for (turn, (said, holds)) in beacons.iter().enumerate() {
                let was = of(&world);
                let mut frame = access_point_beacon(PhyFormat::Ht);
                if let Some(field) = said {
                    frame = with_element(&frame, &he_operation(*field));
                }
                world.receive(at(40 + turn as u32), &frame);
                world.run(at(40 + turn as u32));
                assert_eq!(of(&world), *holds, "{associated} and then {beacons:?}");
                let changes = usize::from(was != *holds);
                assert_eq!(told(&mut world), changes, "it is told a change and no more");
            }
        });
    }
}

/// The HE Operation element of the association with the color information `color`.
fn colored(color: u8) -> [u8; HE_OPERATION.len()] {
    let mut element = HE_OPERATION;
    element[6] = color;
    element
}

/// The network's color is the one that its HE Operation element named last (IEEE Std 802.11-2024, 26.11.4): what is
/// sent carries it, disabled or not, and the port is told of each change once, of the disabled one too.
#[test]
fn the_color_follows_the_beacons_that_name_one() {
    use oer_protocols_ieee80211_contracts_lower_mac::{HeBssColor, PhyFormat, StationHe};
    use oer_protocols_ieee80211_wire::he::BssColorInformation;
    let of = |color| HeBssColor::named(BssColorInformation::from_bytes([color]));
    installed(|mint| {
        let (mut world, _) = associating(mint, prefer(), &access_point_beacon(PhyFormat::He));
        world.receive(at(31), &response(&[&HE_CAPABILITY, &colored(5)]));
        world.run(at(31));
        assert!(world.station.is_connected());
        let _joined = world.take();
        told(&mut world);
        assert_eq!(rules(&world).color.get(), 5);
        // What the beacon names, or that it has no HE Operation element; the color that is sent from there on; how
        // often the engine is told of other rules; what the port is told.
        let rows: [(Option<u8>, u8, usize, Option<u8>); 7] = [
            (Some(5), 5, 0, None),
            (None, 5, 0, None),
            // It counts down to another one: the use of the old one is disabled.
            (Some(0x80 | 5), 5, 0, Some(0x80 | 5)),
            (Some(0x80 | 5), 5, 0, None),
            (Some(6), 6, 1, Some(6)),
            (None, 6, 0, None),
            (Some(0x40 | 6), 6, 0, Some(0x40 | 6)),
        ];
        for (turn, (says, sent, rules_told, port_told)) in rows.into_iter().enumerate() {
            let mut frame = access_point_beacon(PhyFormat::Ht);
            if let Some(color) = says {
                frame = with_element(&frame, &colored(color));
            }
            let now = at(40 + turn as u32);
            world.receive(now, &frame);
            world.run(now);
            assert_eq!(rules(&world).color.get(), sent, "{turn}");
            assert_eq!(told(&mut world), rules_told, "{turn}");
            let expected: Vec<_> = port_told
                .map(|color| StationHe::Color(of(color)))
                .into_iter()
                .collect();
            assert_eq!(he_settings(&world.take()), expected, "{turn}");
        }
    });
}

/// The access point's announcement that it has `color` in `left` of its beacons.
const fn announced(left: u8, color: u8) -> [u8; 5] {
    [255, 3, 42, left, color]
}

/// An associated station of the network of color 5, which has told all that it had to.
fn of_color_5<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    let (mut world, _) = associating(mint, prefer(), &access_point_beacon(PhyFormat::He));
    world.receive(at(31), &response(&[&HE_CAPABILITY, &colored(5)]));
    world.run(at(31));
    assert!(world.station.is_connected());
    let _joined = world.take();
    told(&mut world);
    world
}

/// The network counts down to another color, its own disabled meanwhile. The station sends by the old one until the count
/// is over, and by the new one from then on, though no beacon is heard any more (IEEE Std 802.11-2024, 26.17.3.4). The
/// engine and the port are told once, at that time.
#[test]
fn an_announced_color_comes_with_the_end_of_its_count() {
    use oer_protocols_ieee80211_contracts_lower_mac::{HeBssColor, PhyFormat, StationHe};
    use oer_protocols_ieee80211_wire::he::BssColorInformation;
    let of = |color| HeBssColor::named(BssColorInformation::from_bytes([color]));
    // The interval of its beacons is 100 time units.
    let interval = Duration::from_micros(102_400);
    for lost in 0..3 {
        installed(|mint| {
            let mut world = of_color_5(mint);
            let first = at(100);
            for left in (1 + lost..=3).rev() {
                let now = first.saturating_add(interval.saturating_mul(u64::from(3 - left)));
                let mut frame =
                    with_element(&access_point_beacon(PhyFormat::Ht), &colored(0x80 | 5));
                frame = with_element(&frame, &announced(left, 41));
                world.receive(now, &frame);
                world.run(now);
                assert_eq!(rules(&world).color.get(), 5, "{left} left");
            }
            let ends = first.saturating_add(interval.saturating_mul(3));
            let before = ends.checked_sub(Duration::from_micros(1)).unwrap();
            world.run(before);
            assert_eq!(
                he_settings(&world.take()),
                [StationHe::Color(of(0x80 | 5))],
                "{lost} lost"
            );
            assert_eq!(rules(&world).color.get(), 5);
            assert!(world.station.poll_deadline().is_some_and(|at| at <= ends));
            world.run(ends);
            assert_eq!(he_settings(&world.take()), [StationHe::Color(of(41))]);
            assert_eq!(rules(&world).color.get(), 41);
            assert_eq!(told(&mut world), 1);
            // The beacon of the new color is no news, and what a later one names goes before the announcement.
            for (now, color, port) in [(410, 41, None), (510, 6, Some(6))] {
                let frame = with_element(&access_point_beacon(PhyFormat::Ht), &colored(color));
                world.receive(at(now), &frame);
                world.run(at(now));
                assert_eq!(rules(&world).color.get(), color);
                let expected: Vec<_> = port
                    .map(|color| StationHe::Color(of(color)))
                    .into_iter()
                    .collect();
                assert_eq!(he_settings(&world.take()), expected);
            }
        });
    }
}

/// An Action frame of its access point announces it as well, by the interval of the beacons before it.
#[test]
fn an_action_frame_announces_a_color_too() {
    installed(|mint| {
        let mut world = of_color_5(mint);
        let mut body = std::vec![31, 0];
        body.extend_from_slice(&announced(2, 41));
        let mut theirs = super::switch::action(&body);
        theirs[16] ^= 2;
        world.receive(at(100), &theirs);
        world.run(at(400));
        assert_eq!(rules(&world).color.get(), 5);
        world.receive(at(400), &super::switch::action(&body));
        world.run(at(604));
        assert_eq!(rules(&world).color.get(), 5);
        world.run(at(605));
        assert_eq!(rules(&world).color.get(), 41);
    });
}

/// A station that associated as an HT one has no color, whatever the beacons say.
#[test]
fn an_ht_station_takes_no_color() {
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    installed(|mint| {
        let ht = request(PHY_NON_HT_AND_HT, Width::Mhz20);
        let (mut world, _) = associating(mint, ht, &access_point_beacon(PhyFormat::Ht));
        world.receive(at(31), &response(&[]));
        world.run(at(31));
        assert!(world.station.is_connected());
        let _joined = world.take();
        let frame = with_element(&access_point_beacon(PhyFormat::Ht), &colored(6));
        let frame = with_element(&frame, &announced(0, 41));
        world.receive(at(40), &frame);
        world.run(at(40));
        assert_eq!(rules(&world).color.get(), 0);
        assert_eq!(he_settings(&world.take()), []);
    });
}

/// A station that associated as an HT one goes by no threshold of time, whatever the beacons say.
#[test]
fn an_ht_station_takes_no_threshold_of_time() {
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    installed(|mint| {
        let ht = request(PHY_NON_HT_AND_HT, Width::Mhz20);
        let (mut world, _) = associating(mint, ht, &access_point_beacon(PhyFormat::Ht));
        world.receive(at(31), &response(&[]));
        world.run(at(31));
        assert!(world.station.is_connected());
        let frame = with_element(&access_point_beacon(PhyFormat::Ht), &he_operation(64));
        world.receive(at(40), &frame);
        world.run(at(40));
        let threshold = rules(&world).protection.he_txop_rts_threshold;
        assert_eq!(threshold, TxopRtsThreshold::Off);
    });
}

/// The width and the protection of HT are those of the last HT Operation element, and the protection
/// of ERP is each beacon's own: one without an ERP element asks for none (IEEE Std 802.11-2024,
/// 11.15.4.2 and Table 10-26). The network's color and the rest stay.
#[test]
fn the_width_and_the_protection_follow_every_beacon() {
    use oer_protocols_ieee80211_wire::ht::{
        HtLocalCapabilities, ht_capability_ie, ht_operation_ie,
    };
    use oer_protocols_ieee80211_wire::protection::{
        ErpProtection, HtOperationProtection, HtProtectionMode as Mode,
    };
    let channel = |width| Channel::ghz2_4(6, width).unwrap();
    let operation = |width, mode| {
        let protection = HtOperationProtection {
            mode,
            non_greenfield_present: false,
        };
        ht_operation_ie(channel(width), protection)
    };
    // DSSS and CCK are allowed at 40 MHz: the network has no other rate.
    let info = oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0; 2])
        .with_dsss_cck_40(true);
    let capability = ht_capability_ie(
        HtLocalCapabilities::new(
            info,
            oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0]),
        ),
        channel(ChannelWidth::Mhz40Above),
    );
    let (wide, narrow) = (ChannelWidth::Mhz40Above, ChannelWidth::Mhz20);
    let asks = [42, 1, 0x03];
    installed(|mint| {
        let mut scanned = with_element(&beacon(), &capability);
        scanned = with_element(&scanned, &operation(wide, Mode::None));
        let ht40 = request(PHY_NON_HT_AND_HT, Width::Mhz40);
        let mut world = World::new(mint, 3);
        world.station.config.association = &ELEMENTS;
        let on = active(channel(wide));
        world.station.config.wide_channels = std::vec![on].leak();
        world.station.profile.as_mut().expect("the profile").phy = ht40;
        join(&mut world, 0, 1, &scanned);
        world.receive(
            at(31),
            &with_element(&open_association_response(), &capability),
        );
        world.run(at(31));
        assert_eq!(connected_phy(&world), Some(PhyMode::ht(Width::Mhz40)));
        let joined = rules(&world);
        // It named no operating class of 40 MHz yet.
        assert_eq!(joined.widest, Widest::Mhz20);
        told(&mut world);
        let none = ErpProtection::NONE;
        let erp = ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
        );
        let below = ChannelWidth::Mhz40Below;
        let [above, twenty] = [83, 81];
        for (turn, (elements, class, widest, ht, erp)) in [
            // It names one, and nothing else.
            (None, Some(above), Widest::Channel, Mode::None, none),
            // The network narrows, and its members ask for more.
            (
                Some((narrow, Mode::NonHtMixed)),
                None,
                Widest::Mhz20,
                Mode::NonHtMixed,
                erp,
            ),
            // No HT Operation element: those of the last one stay, and ERP's go.
            (None, None, Widest::Mhz20, Mode::NonHtMixed, none),
            // It is wide again.
            (
                Some((wide, Mode::TwentyMhz)),
                None,
                Widest::Channel,
                Mode::TwentyMhz,
                none,
            ),
            // Its second channel is not the one that the station stands on.
            (
                Some((below, Mode::None)),
                None,
                Widest::Mhz20,
                Mode::None,
                none,
            ),
            (
                Some((wide, Mode::None)),
                None,
                Widest::Channel,
                Mode::None,
                none,
            ),
            // Its class is of 20 MHz, whatever its HT Operation element says.
            (
                Some((wide, Mode::None)),
                Some(twenty),
                Widest::Mhz20,
                Mode::None,
                none,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut frame = beacon().to_vec();
            if let Some((width, mode)) = elements {
                frame = with_element(&frame, &operation(width, mode));
            }
            if let Some(class) = class {
                frame = with_element(&frame, &[59, 2, class, 81]);
            }
            if erp != none {
                frame = with_element(&frame, &asks);
            }
            let now = at(40 + turn as u32);
            world.receive(now, &frame);
            world.run(now);
            let mut expected = joined;
            expected.widest = widest;
            expected.protection.ht = ht;
            expected.protection.erp = erp;
            assert_eq!(rules(&world), expected, "beacon {turn}");
            assert_eq!(told(&mut world), 1, "beacon {turn}");
            // The same again tells nothing.
            world.receive(now, &frame);
            world.run(now);
            assert_eq!(told(&mut world), 0);
        }
    });
}

/// `frame` of a network that manages the spectrum: Germany's 20 dBm on channels 1 to 13, less `constraint`.
fn managed(frame: &[u8], constraint: u8) -> Vec<u8> {
    let mut frame = with_element(frame, &[7, 6, b'D', b'E', b' ', 1, 13, 20]);
    frame = with_element(&frame, &[32, 1, constraint]);
    frame[35] |= 1;
    frame
}

/// The network's most power is told before the first frame to it, once a change of it, and taken back as the station
/// leaves; a beacon that says nothing of it ends it, and so does one of a network that manages the spectrum no more.
#[test]
fn the_networks_most_power_is_followed_from_the_join_to_the_leave() {
    use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
    use oer_protocols_ieee80211_wire::network_power::NetworkPower;
    let most = |dbm| NetworkPower::AtMost(oer_portable_values_power::Dbm::new(dbm));
    let powers = |seen: &[Seen]| -> Vec<NetworkPower> {
        seen.iter()
            .filter_map(|seen| match seen {
                Seen::Power(limit) => Some(*limit),
                _ => None,
            })
            .collect()
    };
    installed(|mint| {
        let ht = access_point_beacon(PhyFormat::Ht);
        let request = request(PHY_NON_HT_AND_HT, Width::Mhz20);
        let (mut world, sent) = associating(mint, request, &managed(&ht, 6));
        // The request says that the station manages the spectrum, and the powers that it can send at.
        assert_eq!(sent[25] & 1, 1);
        assert!(
            sent.windows(4)
                .any(|element| element == [33, 2, (-11_i8) as u8, 20])
        );
        // Behind them the channels that it scans.
        let powers_at = sent.windows(2).position(|element| element == [33, 2]);
        let behind = powers_at.map(|place| &sent[place + 4..place + 10]);
        assert_eq!(behind, Some(&[36, 4, 1, 1, 6, 1][..]));
        let before = world.take();
        assert_eq!(powers(&before), [most(14)]);
        let told = position(&before, |seen| matches!(seen, Seen::Power(_)));
        let first = position(
            &before,
            |seen| matches!(seen, Seen::Transmit { subtype, .. } if *subtype == 0x00b0),
        );
        assert!(first.is_some() && told < first, "{before:?}");
        world.receive(at(31), &response(&[]));
        world.run(at(31));
        assert!(world.station.is_connected());
        let _joined = world.take();
        let rows = [
            (managed(&ht, 6), None),
            (managed(&ht, 17), Some(most(3))),
            (managed(&ht, 17), None),
            (ht.clone(), Some(NetworkPower::Unlimited)),
            (managed(&ht, 1), Some(most(19))),
        ];
        for (turn, (frame, expected)) in rows.into_iter().enumerate() {
            let now = at(40 + turn as u32);
            world.receive(now, &frame);
            world.run(now);
            let expected: Vec<_> = expected.into_iter().collect();
            assert_eq!(powers(&world.take()), expected, "{turn}");
        }
        world.command(at(60), 2, StaCommand::Disconnect).unwrap();
        world.run(at(60));
        assert_eq!(powers(&world.take()), [NetworkPower::Unlimited]);
    });
}
