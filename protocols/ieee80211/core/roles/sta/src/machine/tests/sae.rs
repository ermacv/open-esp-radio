use super::*;
use crate::join::sae::peer::{AccessPoint, Curve, Eager, credential};
use oer_protocols_ieee80211_core_security_rsn::sae::computation::StoppedEngine;
use oer_protocols_ieee80211_core_security_rsn::{Ptk, PtkContext, frames::RsnTxFrame};
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use oer_protocols_ieee80211_wire::sae::SaeOfferedCommit;
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::security::rsn::{Akm, RsnElement};
use oer_protocols_ieee80211_wire::status::StatusCode;
use std::vec;

/// Whether a WPA3 network also admits WPA2's PSK: its transition mode.
#[derive(Clone, Copy, PartialEq)]
enum Transition {
    SaeOnly,
    WithPsk,
}

fn advertised(transition: Transition, pwe: SaePwe) -> Vec<u8> {
    let mut beacon = wpa2_beacon().to_vec();
    beacon[74] = 8;
    beacon[75] |= 0x80;
    if transition == Transition::WithPsk {
        beacon[56] += 4;
        beacon[69] = 2;
        beacon.splice(75..75, [0, 0x0f, 0xac, 2]);
    }
    if pwe == SaePwe::HashToElement {
        beacon.extend_from_slice(&[244, 1, 0x20]);
    }
    beacon
}

fn begin(world: &mut World<'_>, beacon: &[u8], start: u32, request: u64) {
    world
        .command(at(start), request, StaCommand::Connect)
        .unwrap();
    world.run(at(start));
    world.advance();
    world.receive(at(start + 13), beacon);
    world.advance();
}

/// Independent wire peer: verify all three addresses before decoding auth.
fn outgoing_authentication(frame: &[u8], algorithm: u16, transaction: u16) -> (u16, &[u8]) {
    assert_eq!(
        u16::from_le_bytes(frame[0..2].try_into().unwrap()) & 0x00fc,
        0x00b0
    );
    assert_eq!(&frame[4..10], &BSSID);
    assert_eq!(&frame[10..16], &LOCAL);
    assert_eq!(&frame[16..22], &BSSID);
    assert_eq!(
        u16::from_le_bytes(frame[24..26].try_into().unwrap()),
        algorithm
    );
    assert_eq!(
        u16::from_le_bytes(frame[26..28].try_into().unwrap()),
        transaction
    );
    (
        u16::from_le_bytes(frame[28..30].try_into().unwrap()),
        &frame[30..],
    )
}

fn peer_authentication(transaction: u16, status: u16, body: &[u8]) -> Vec<u8> {
    let mut wire = vec![0; 30];
    wire[0] = 0xb0;
    wire[4..10].copy_from_slice(&LOCAL);
    wire[10..16].copy_from_slice(&BSSID);
    wire[16..22].copy_from_slice(&BSSID);
    wire[24..26].copy_from_slice(&3_u16.to_le_bytes());
    wire[26..28].copy_from_slice(&transaction.to_le_bytes());
    wire[28..30].copy_from_slice(&status.to_le_bytes());
    wire.extend_from_slice(body);
    wire
}

/// What the station and the access point share after both Confirms.
struct Proven {
    pmk: Pmk,
    pmkid: oer_protocols_ieee80211_wire::security::Pmkid,
    /// The access point's Confirm.
    confirm: Vec<u8>,
}

/// Answer the station's Commit and take its Confirm, which verifies.
fn commit(world: &mut World<'_>, pwe: SaePwe, now: u32) -> Proven {
    let commit_wire = world.frames.last().unwrap();
    let (status, body) = outgoing_authentication(commit_wire, 3, 1);
    assert_eq!(
        status,
        match pwe {
            SaePwe::HashToElement => 126,
            SaePwe::HuntingAndPecking => 0,
        }
    );
    let mut peer = AccessPoint::new(BSSID, LOCAL, credential(SSID, b"password"));
    let reply = peer.commit(StatusCode::new(status), body);
    world.receive(
        at(now),
        &peer_authentication(1, status, reply.body.as_bytes()),
    );
    let (status, confirm) = outgoing_authentication(world.frames.last().unwrap(), 3, 2);
    assert_eq!(status, 0);
    let (accepted, confirm) = peer.confirm(confirm);
    Proven {
        pmk: accepted.pmk,
        pmkid: accepted.pmkid,
        confirm,
    }
}

fn authenticate(world: &mut World<'_>, pwe: SaePwe, now: u32) -> Proven {
    let keys = commit(world, pwe, now);
    world.receive(at(now + 1), &peer_authentication(2, 0, &keys.confirm));
    keys
}

fn association_rsn(world: &World<'_>) -> Vec<u8> {
    let wire = world.frames.last().unwrap();
    assert_eq!(wire[0] & 0xfc, 0);
    assert_eq!(&wire[4..10], &BSSID);
    assert_eq!(&wire[10..16], &LOCAL);
    assert_eq!(&wire[16..22], &BSSID);
    let mut ies = &wire[28..];
    while let [kind, length, rest @ ..] = ies {
        let element_length = usize::from(*length) + 2;
        if *kind == 48 {
            return ies[..element_length].to_vec();
        }
        ies = &rest[usize::from(*length)..];
    }
    panic!("association must carry RSN");
}

fn finish_handshake(
    world: &mut World<'_>,
    advertisement: &[u8],
    akm: Akm,
    pmk: &Pmk,
    now: u32,
) -> Ptk {
    let (ptk, message3) = handshake_message3(world, advertisement, akm, pmk, now);
    world.receive(at(now + 2), &eapol_frame(message3.as_bytes()));
    assert!(
        world.station.is_connected(),
        "wire SAE/PSK handshake completes"
    );
    ptk
}

/// Associate, answer Message 1 and build the access point's Message 3.
fn handshake_message3(
    world: &mut World<'_>,
    advertisement: &[u8],
    akm: Akm,
    pmk: &Pmk,
    now: u32,
) -> (Ptk, RsnTxFrame<512>) {
    world.receive(at(now), &association_response(0));
    let message1 = RsnTxFrame::<512>::message1(
        akm,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    world.receive(at(now + 1), &eapol_frame(message1.as_bytes()));
    let ptk = pmk
        .derive_ptk(
            akm,
            PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done();
    let message2 = EapolKeyFrame::parse(&world.frames.last().unwrap()[32..]).unwrap();
    assert!(
        message2.check_mic(&ptk, &mut software()).is_ok(),
        "wire M2 must use the authenticated PMK"
    );
    let mut plain = advertisement[55..].to_vec();
    plain.extend_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
    plain.extend_from_slice(&[0x99; 16]);
    if akm == Akm::Sae {
        plain.extend_from_slice(&[0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0]);
        plain.extend_from_slice(&[0x77; 16]);
    }
    if !plain.len().is_multiple_of(8) {
        plain.push(0xdd);
        while !plain.len().is_multiple_of(8) {
            plain.push(0);
        }
    }
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message3 = RsnTxFrame::<512>::message3(
        akm,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    (ptk, message3)
}

/// An engine that refuses Message 4's MIC ends the handshake where the
/// role ends every handshake: the engine is given no key, no Message 4
/// goes and the station does not connect. SAE computes the MIC with
/// AES-CMAC on the engine.
#[test]
fn a_refused_message4_mic_ends_the_handshake_and_installs_nothing() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = advertised(Transition::SaeOnly, SaePwe::HuntingAndPecking);
        begin(&mut world, &beacon, 0, 91);
        let keys = authenticate(&mut world, SaePwe::HuntingAndPecking, 30);
        let pmk = keys.pmk.duplicate();
        let (_, message3) = handshake_message3(&mut world, &beacon, Akm::Sae, &pmk, 32);
        let eapol = world.eapol.len();
        // Message 3's key data is unwrapped as it comes, and Message 4 is built in the next action.
        world
            .deliver(at(34), &eapol_frame(message3.as_bytes()), meta())
            .unwrap();
        world.engines.aes.refuse = true;
        world.run(at(36));
        world.engines.aes.refuse = false;
        world.run(at(37));
        assert!(!world.station.is_connected());
        assert_eq!(world.eapol.len(), eapol, "no Message 4 goes");
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|event| **event == Seen::RemoveKey)
                .count(),
            0,
            "the engine was given no key"
        );
        assert!(
            !world
                .seen
                .iter()
                .any(|event| matches!(event, Seen::Notify(StaNotice::Connected { .. })))
        );
    });
}

#[test]
fn review_sae_selection_transmits_a_wire_commit() {
    for transition in [Transition::SaeOnly, Transition::WithPsk] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            begin(
                &mut world,
                &advertised(transition, SaePwe::HuntingAndPecking),
                0,
                91,
            );
            let (_, body) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
            assert!(
                SaeOfferedCommit::parse(
                    body,
                    oer_protocols_ieee80211_wire::security::SaePwe::HuntingAndPecking
                )
                .is_ok()
            );
        });
    }
}

#[test]
fn wire_peer_connects_sae_only_transition_and_resumes_pmksa() {
    let profiles = [(personal as fn() -> StaSecurity, false), (sae_alone, true)];
    for (transition, (profile, required)) in [Transition::SaeOnly, Transition::WithPsk]
        .into_iter()
        .flat_map(|transition| profiles.map(|profile| (transition, profile)))
    {
        for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
            installed(|mint| {
                let mut world = World::with_security(mint, 3, profile());
                let beacon = advertised(transition, pwe);
                begin(&mut world, &beacon, 0, 91);
                let keys = authenticate(&mut world, pwe, 30);
                let association = association_rsn(&world);
                let rsn = RsnElement::parse(&association).unwrap();
                assert!(rsn.akm_suites().contains(
                    oer_protocols_ieee80211_wire::security::rsn::AkmSuite::from_octets([
                        0, 0x0f, 0xac, 8
                    ])
                ));
                assert!(!rsn.akm_suites().contains(
                    oer_protocols_ieee80211_wire::security::rsn::AkmSuite::from_octets([
                        0, 0x0f, 0xac, 2
                    ])
                ));
                let capabilities = rsn.capabilities().unwrap();
                assert!(capabilities.mfpc());
                // A station that takes SAE alone asks for the protection.
                assert_eq!(capabilities.mfpr(), required);
                let pmk = keys.pmk.duplicate();
                finish_handshake(&mut world, &beacon, Akm::Sae, &pmk, 32);
                world.command(at(40), 92, StaCommand::Disconnect).unwrap();
                world.run(at(40));
                assert!(matches!(world.station.state, State::Idle));
                begin(&mut world, &beacon, 100, 93);
                outgoing_authentication(world.frames.last().unwrap(), 0, 1);
                world.answer_authentication(at(130), 0);
                let association = association_rsn(&world);
                let rsn = RsnElement::parse(&association).unwrap();
                assert_eq!(rsn.pmkids().collect::<Vec<_>>(), [keys.pmkid]);
                assert!(rsn.akm_suites().contains(
                    oer_protocols_ieee80211_wire::security::rsn::AkmSuite::from_octets([
                        0, 0x0f, 0xac, 8
                    ])
                ));
                finish_handshake(&mut world, &beacon, Akm::Sae, &pmk, 131);
            });
        }
    }
}

/// A station that was linked by SAE comes again and names the key that it kept: its Open System authentication is out.
fn comes_again(world: &mut World<'_>, beacon: &[u8], pwe: SaePwe) {
    begin(world, beacon, 0, 91);
    let keys = authenticate(world, pwe, 30);
    finish_handshake(world, beacon, Akm::Sae, &keys.pmk, 32);
    world.command(at(40), 92, StaCommand::Disconnect).unwrap();
    world.run(at(40));
    world.take();
    begin(world, beacon, 100, 93);
    outgoing_authentication(world.frames.last().unwrap(), 0, 1);
}

fn pmkids(world: &World<'_>) -> usize {
    let association = association_rsn(world);
    RsnElement::parse(&association).unwrap().pmkids().count()
}

/// Why the station said that it is not connected, if it did.
fn gave_up(world: &World<'_>) -> Option<StaDisconnectReason> {
    world.seen.iter().find_map(|seen| match seen {
        Seen::Notify(StaNotice::Disconnected(why)) => Some(*why),
        _ => None,
    })
}

/// The access point started anew and has no key of anybody's. The station goes on in the same join, with a whole exchange
/// and no word to its application, whether the association is refused or the authentication before it.
#[test]
fn an_access_point_that_forgot_the_key_is_joined_by_a_whole_exchange() {
    for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
        for at_the_association in [true, false] {
            installed(|mint| {
                let mut world = World::with_security(mint, 3, sae_alone());
                let beacon = advertised(Transition::SaeOnly, pwe);
                comes_again(&mut world, &beacon, pwe);
                let before = world.frames.len();
                if at_the_association {
                    world.answer_authentication(at(130), 0);
                    assert_eq!(pmkids(&world), 1);
                    world.receive(at(131), &association_response(53));
                } else {
                    world.answer_authentication(at(130), 13);
                }
                let keys = authenticate(&mut world, pwe, 132);
                assert_eq!(pmkids(&world), 0, "the new association names no key");
                // Behind the refusal went a Commit, a Confirm and a request, and no Probe Request.
                let kinds: Vec<_> = world.frames[before..].iter().map(|wire| wire[0]).collect();
                assert!(kinds.ends_with(&[0xb0, 0xb0, 0]), "{kinds:x?}");
                assert!(!kinds.contains(&0x40));
                assert_eq!(gave_up(&world), None);
                finish_handshake(&mut world, &beacon, Akm::Sae, &keys.pmk, 140);
            });
        }
    }
}

/// Once a join, and for no other refusal: the next one would come to the same.
#[test]
fn a_join_exchanges_anew_once_and_only_where_the_key_was_refused() {
    let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
    // The access point has no room, or refuses for no said reason.
    for status in [1, 17] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, sae_alone());
            comes_again(&mut world, &beacon, SaePwe::HashToElement);
            world.answer_authentication(at(130), 0);
            world.receive(at(131), &association_response(status));
            world.run(at(132));
            assert_eq!(
                gave_up(&world),
                Some(StaDisconnectReason::AssociationFailed)
            );
        });
        installed(|mint| {
            let mut world = World::with_security(mint, 3, sae_alone());
            comes_again(&mut world, &beacon, SaePwe::HashToElement);
            world.answer_authentication(at(130), status);
            world.run(at(132));
            assert_eq!(
                gave_up(&world),
                Some(StaDisconnectReason::AuthenticationFailed)
            );
        });
    }
    // The second association named no key, and is refused as if it had.
    installed(|mint| {
        let mut world = World::with_security(mint, 3, sae_alone());
        comes_again(&mut world, &beacon, SaePwe::HashToElement);
        world.answer_authentication(at(130), 0);
        world.receive(at(131), &association_response(53));
        authenticate(&mut world, SaePwe::HashToElement, 132);
        world.receive(at(140), &association_response(53));
        world.run(at(141));
        assert_eq!(
            gave_up(&world),
            Some(StaDisconnectReason::AssociationFailed)
        );
    });
}

/// A station that takes SAE alone joins no network of its name that has a pre-shared key and nothing
/// else, where the one that takes both does.
#[test]
fn a_station_of_sae_alone_leaves_a_network_of_a_pre_shared_key() {
    for (profile, joins) in [(personal as fn() -> StaSecurity, true), (sae_alone, false)] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, profile());
            let sent = world.frames.len();
            begin(&mut world, &wpa2_beacon(), 0, 91);
            assert_eq!(matches!(world.station.state, State::Join(_)), joins);
            let spoke = world.frames[sent..].iter().any(|frame| frame[0] == 0xb0);
            assert_eq!(spoke, joins, "an Authentication frame goes");
            let not_found = world.take().iter().any(|event| {
                matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::NotFound { .. }
                    ))
                )
            });
            assert_eq!(not_found, !joins);
        });
    }
}

/// The RSNE Override element of an access point whose own RSN element says a pre-shared key alone, and its RSNXE
/// Override: SAE with protected management frames and hash to element.
const RSNE_OVERRIDE: [u8; 26] = [
    0xdd, 24, 0x50, 0x6f, 0x9a, 0x29, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0,
    0x0f, 0xac, 8, 0xc0, 0,
];
const RSNXE_OVERRIDE: [u8; 7] = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2b, 0x20];

fn compatible() -> Vec<u8> {
    [&wpa2_beacon()[..], &RSNE_OVERRIDE, &RSNXE_OVERRIDE].concat()
}

/// The RSN Selection element of `variant`.
const fn selection(variant: u8) -> [u8; 7] {
    [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, variant]
}

/// The key data of the last Message 2.
fn message2_data<'w>(world: &'w World<'_>) -> &'w [u8] {
    let packet = &world.frames.last().unwrap()[32..];
    EapolKeyFrame::parse(packet).unwrap().key_data()
}

#[test]
fn an_access_point_with_rsn_overriding_is_joined_by_the_element_that_is_taken() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, sae_alone());
        let beacon = compatible();
        begin(&mut world, &beacon, 0, 91);
        let keys = authenticate(&mut world, SaePwe::HashToElement, 30);
        let rsn = association_rsn(&world);
        assert_eq!(rsn[19], 8, "the request asks for SAE");
        assert!(world.frames.last().unwrap().ends_with(&selection(1)));
        let (_, message3) = handshake_message3(&mut world, &beacon, Akm::Sae, &keys.pmk, 32);
        assert!(message2_data(&world).starts_with(&rsn));
        assert!(message2_data(&world).ends_with(&selection(1)));
        world.receive(at(34), &eapol_frame(message3.as_bytes()));
        assert!(world.station.is_connected());
    });
    // By the pre-shared key it is the RSN element, and the station names that too.
    installed(|mint| {
        let security = StaSecurity::Wpa2 {
            pmk: Pmk::from_bytes(PMK),
        };
        let mut world = World::with_security(mint, 3, security);
        let beacon = compatible();
        begin(&mut world, &beacon, 0, 91);
        world.answer_authentication(at(30), 0);
        assert_eq!(association_rsn(&world)[19], 2);
        assert!(world.frames.last().unwrap().ends_with(&selection(0)));
        finish_handshake(&mut world, &beacon, Akm::Psk, &Pmk::from_bytes(PMK), 32);
    });
}

/// Who takes the stronger element out of the beacon, or changes one of them, is found by Message 3,
/// which the access point alone can sign.
#[test]
fn a_beacon_that_was_changed_ends_the_handshake() {
    let whole = compatible();
    let mut weaker = whole.clone();
    let capabilities = wpa2_beacon().len() + 24;
    assert_eq!(weaker[capabilities], 0xc0);
    weaker[capabilities] = 0x80;
    // The station joins by the pre-shared key where it hears of nothing else.
    for (heard, said, akm) in [
        (wpa2_beacon().to_vec(), &whole, Akm::Psk),
        (weaker, &whole, Akm::Sae),
        (whole.clone(), &wpa2_beacon().to_vec(), Akm::Sae),
    ] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            begin(&mut world, &heard, 0, 91);
            let pmk = if akm == Akm::Sae {
                authenticate(&mut world, SaePwe::HashToElement, 30).pmk
            } else {
                world.answer_authentication(at(30), 0);
                Pmk::from_bytes(PMK)
            };
            let (_, message3) = handshake_message3(&mut world, said, akm, &pmk, 32);
            world.receive(at(34), &eapol_frame(message3.as_bytes()));
            assert!(!world.station.is_connected());
            let farewell = world.frames.last().unwrap();
            assert_eq!(farewell[0], 0xc0);
            assert!(farewell[24..].starts_with(&[17, 0]), "{farewell:?}");
        });
    }
}

/// The network's word that its transition to WPA3 is over.
const OVER: [u8; 7] = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x20, 1];

/// How often the application was told that the transition is over.
fn told_over(world: &mut World<'_>) -> usize {
    let seen = world.take();
    let over = |event: &&Seen| matches!(event, Seen::Notify(StaNotice::TransitionOver));
    seen.iter().filter(over).count()
}

/// Come again after a Disconnect, at `now`: whether the station joins the network of `beacon`.
fn joins_again(world: &mut World<'_>, beacon: &[u8], now: u32) -> bool {
    world.command(at(now), 92, StaCommand::Disconnect).unwrap();
    world.run(at(now));
    begin(world, beacon, now + 100, 93);
    matches!(world.station.state, State::Join(_))
}

#[test]
fn a_network_whose_transition_is_over_is_joined_by_sae_alone_from_then_on() {
    let beacon = advertised(Transition::WithPsk, SaePwe::HashToElement);
    let said = [&beacon[..], &OVER].concat();
    for (over, message3) in [(false, &beacon), (true, &said)] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            begin(&mut world, &beacon, 0, 91);
            let keys = authenticate(&mut world, SaePwe::HashToElement, 30);
            finish_handshake(&mut world, message3, Akm::Sae, &keys.pmk, 32);
            let policy = if over {
                StaSecurityPolicy::Wpa3(SaeMethods::Either)
            } else {
                StaSecurityPolicy::Wpa2AndWpa3(SaeMethods::Either)
            };
            assert_eq!(world.station.policy(), Some(policy));
            // Once, behind the word that it is connected.
            assert_eq!(told_over(&mut world), usize::from(over));
            world.run(at(40));
            assert_eq!(told_over(&mut world), 0);
            // Another access point of the name has a pre-shared key alone.
            assert_eq!(joins_again(&mut world, &wpa2_beacon(), 50), !over);
        });
    }
}

/// The network's SAE is without hash to element, and the password has an identifier: the station says that and sends
/// nothing, and does not blame the password. With hash to element it joins.
#[test]
fn a_network_without_hash_to_element_is_named_to_a_password_with_an_identifier() {
    for (offered, joined) in [
        (SaePwe::HuntingAndPecking, false),
        (SaePwe::HashToElement, true),
    ] {
        installed(|mint| {
            let credential = SaeStationCredential {
                credential: crate::join::sae::peer::credential(SSID, b"password"),
                identifier: Some(SaePasswordIdentifier::new(b"guest").unwrap()),
            };
            let mut world = World::with_security(mint, 3, StaSecurity::Wpa3 { credential });
            begin(&mut world, &advertised(Transition::SaeOnly, offered), 0, 91);
            assert_eq!(matches!(world.station.state, State::Join(_)), joined);
            let said = |world: &World<'_>| {
                world.seen.iter().any(|seen| {
                    let Seen::Notify(StaNotice::Disconnected(why)) = seen else {
                        return false;
                    };
                    matches!(why, StaDisconnectReason::NoHashToElement { .. })
                })
            };
            for _ in 0..16 {
                if !joined && !said(&world) {
                    world.advance();
                }
            }
            assert_eq!(said(&world), !joined, "{:?}", world.seen);
            // No frame of an authentication went to the one that was not joined.
            assert!(joined || world.frames.iter().all(|frame| frame[0] != 0xb0));
        });
    }
}

/// The pre-shared key that a transition took stays away from a Connect to the same network, for the network's word holds
/// whoever asks again. Another network's does not go with it, and behind that one this is a new one.
#[test]
fn the_same_network_does_not_bring_back_a_pre_shared_key_that_is_over() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = advertised(Transition::WithPsk, SaePwe::HashToElement);
        begin(&mut world, &beacon, 0, 91);
        let keys = authenticate(&mut world, SaePwe::HashToElement, 30);
        let said = [&beacon[..], &OVER].concat();
        finish_handshake(&mut world, &said, Akm::Sae, &keys.pmk, 32);
        assert!(!joins_again(&mut world, &wpa2_beacon(), 50));
        while !matches!(world.station.state, State::Idle) {
            world.advance();
        }
        world.run(at(400));
        world.joins.ssid = heapless::Vec::from_slice(b"another").unwrap();
        for (at_ms, joined) in [(500, false), (900, true)] {
            begin(&mut world, &wpa2_beacon(), at_ms, 93);
            assert_eq!(matches!(world.station.state, State::Join(_)), joined);
            while !joined && !matches!(world.station.state, State::Idle) {
                world.advance();
            }
            world.run(at(at_ms + 300));
            world.joins = test_profile(personal());
        }
    });
}

/// To a station that came by the pre-shared key it says nothing, whoever sends it.
#[test]
fn a_station_that_came_by_the_pre_shared_key_hears_no_end_of_the_transition() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        begin(&mut world, &wpa2_beacon(), 0, 91);
        world.answer_authentication(at(30), 0);
        let said = [&wpa2_beacon()[..], &OVER].concat();
        finish_handshake(&mut world, &said, Akm::Psk, &Pmk::from_bytes(PMK), 32);
        assert_eq!(told_over(&mut world), 0);
        assert_eq!(
            world.station.policy(),
            Some(StaSecurityPolicy::Wpa2AndWpa3(SaeMethods::Either))
        );
    });
}

/// An access point may come to say it as it renews the pairwise key.
#[test]
fn the_message3_of_a_renewal_says_it_too() {
    use super::renewal::NEW_ANONCE;
    use oer_protocols_ieee80211_wire::eapol::ReplayCounter;
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = advertised(Transition::WithPsk, SaePwe::HashToElement);
        begin(&mut world, &beacon, 0, 91);
        let keys = authenticate(&mut world, SaePwe::HashToElement, 30);
        finish_handshake(&mut world, &beacon, Akm::Sae, &keys.pmk, 32);
        assert_eq!(told_over(&mut world), 0);
        let message1 = RsnTxFrame::<512>::message1(
            Akm::Sae,
            Eui48::new(LOCAL),
            ReplayCounter::new(3),
            NEW_ANONCE,
        )
        .unwrap();
        let message1 = protected_received(eapol_frame(message1.as_bytes()), 3);
        world.receive_verified(at(40), &message1);
        let ptk = keys
            .pmk
            .derive_ptk(
                Akm::Sae,
                PtkContext {
                    authenticator_address: Eui48::new(BSSID),
                    supplicant_address: Eui48::new(LOCAL),
                    authenticator_nonce: NEW_ANONCE,
                    supplicant_nonce: SNONCE,
                },
                &mut software(),
            )
            .done();
        let mut plain = [&beacon[55..], &OVER].concat();
        plain.extend_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
        plain.extend_from_slice(&[0x99; 16]);
        plain.extend_from_slice(&[0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0]);
        plain.extend_from_slice(&[0x77; 16]);
        plain.push(0xdd);
        plain.resize(plain.len().next_multiple_of(8), 0);
        let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
        let message3 = RsnTxFrame::<512>::message3(
            Akm::Sae,
            Eui48::new(LOCAL),
            ReplayCounter::new(4),
            NEW_ANONCE,
            [0; 8],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.receive_verified(
            at(41),
            &protected_received(eapol_frame(message3.as_bytes()), 4),
        );
        assert_eq!(told_over(&mut world), 1);
        assert_eq!(
            world.station.policy(),
            Some(StaSecurityPolicy::Wpa3(SaeMethods::Either))
        );
    });
}

/// How the second link ended: by the access point's word, or by nothing.
#[derive(Clone, Copy, Debug)]
enum Second {
    AssociationRefused(u16),
    NoAnswer,
    HandshakeOver,
    Farewell(u16),
    Left,
}

/// A key of an earlier exchange that the access point may not know any more is offered once: the next
/// join makes another. Every other end keeps it.
#[test]
fn a_key_that_no_longer_serves_is_offered_once() {
    use oer_protocols_ieee80211_wire::status::ReasonCode;
    let farewells = [2, 6, 7, 15, 49, 50, 51].map(|code| (Second::Farewell(code), false));
    let others = [
        // The refusal of the key itself goes on in the same join: `an_access_point_that_forgot_the_key_is_joined_by_a_whole_exchange`.
        (Second::AssociationRefused(17), false),
        (Second::NoAnswer, false),
        (Second::HandshakeOver, false),
        (Second::Farewell(ReasonCode::DEAUTH_LEAVING.value()), true),
        (Second::Farewell(ReasonCode::INACTIVITY.value()), true),
        (Second::Left, true),
    ];
    for (second, kept) in farewells.into_iter().chain(others) {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
            begin(&mut world, &beacon, 0, 91);
            let keys = authenticate(&mut world, SaePwe::HashToElement, 30);
            let pmk = keys.pmk.duplicate();
            finish_handshake(&mut world, &beacon, Akm::Sae, &pmk, 32);
            world.command(at(40), 92, StaCommand::Disconnect).unwrap();
            world.run(at(40));
            begin(&mut world, &beacon, 100, 93);
            world.answer_authentication(at(130), 0);
            match second {
                Second::AssociationRefused(status) => {
                    world.receive(at(131), &association_response(status));
                }
                // The request goes again, and is answered no more than before.
                Second::NoAnswer => {
                    for _ in 0..8 {
                        if !matches!(world.station.state, State::Idle) {
                            world.advance();
                        }
                    }
                }
                Second::HandshakeOver => {
                    world.receive(at(131), &association_response(0));
                    world.advance();
                }
                Second::Farewell(code) => {
                    // The link protects its management frames: one in the open ends nothing.
                    finish_handshake(&mut world, &beacon, Akm::Sae, &pmk, 131);
                    let mut farewell = std::vec![0_u8; 26];
                    farewell[0] = 0xc0;
                    farewell[4..10].copy_from_slice(&LOCAL);
                    farewell[10..16].copy_from_slice(&BSSID);
                    farewell[16..22].copy_from_slice(&BSSID);
                    farewell[24..26].copy_from_slice(&code.to_le_bytes());
                    world.receive_verified(at(134), &protected_received(farewell, 1));
                }
                Second::Left => {
                    world.command(at(131), 94, StaCommand::Disconnect).unwrap();
                    world.run(at(131));
                }
            }
            assert!(
                matches!(world.station.state, State::Idle),
                "{second:?}: the second link is over"
            );
            let bssid = oer_protocols_ieee80211_wire::address::Bssid::new(
                IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
            )
            .unwrap();
            let offers = world.station.pmksa.resume(bssid, SSID).is_some();
            assert_eq!(offers, kept, "{second:?}");
        });
    }
}

#[test]
fn wire_peer_connects_psk_only_using_the_provisioned_pmk() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = wpa2_beacon();
        begin(&mut world, &beacon, 0, 91);
        outgoing_authentication(world.frames.last().unwrap(), 0, 1);
        world.answer_authentication(at(30), 0);
        let association = association_rsn(&world);
        let rsn = RsnElement::parse(&association).unwrap();
        assert!(rsn.akm_suites().contains(
            oer_protocols_ieee80211_wire::security::rsn::AkmSuite::from_octets([0, 0x0f, 0xac, 2])
        ));
        assert!(!rsn.akm_suites().contains(
            oer_protocols_ieee80211_wire::security::rsn::AkmSuite::from_octets([0, 0x0f, 0xac, 8])
        ));
        finish_handshake(&mut world, &beacon, Akm::Psk, &Pmk::from_bytes(PMK), 31);
    });
}

#[test]
fn invalid_confirm_returns_credits_and_never_caches_the_pmk() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = advertised(Transition::WithPsk, SaePwe::HuntingAndPecking);
        begin(&mut world, &beacon, 0, 91);
        let keys = commit(&mut world, SaePwe::HuntingAndPecking, 30);
        let mut confirm = keys.confirm;
        confirm[2] ^= 1;
        world.receive(at(31), &peer_authentication(2, 0, &confirm));
        assert!(world.seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Sae(StaSaeFailure::Protocol(
                oer_protocols_ieee80211_core_security_rsn::sae::SaeError::ConfirmMismatch
            ))
        ))));
        assert!(matches!(world.station.state, State::Idle));
        assert!(
            world
                .station
                .pmksa
                .resume(
                    oer_protocols_ieee80211_wire::address::Bssid::new(
                        IndividualAddress::new(Eui48::new(BSSID)).unwrap()
                    )
                    .unwrap(),
                    SSID
                )
                .is_none()
        );
        begin(&mut world, &beacon, 100, 92);
        outgoing_authentication(world.frames.last().unwrap(), 3, 1);
    });
}

#[test]
fn anti_clogging_response_waits_for_the_commit_out_without_extending_the_deadline() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        begin(
            &mut world,
            &advertised(Transition::WithPsk, SaePwe::HuntingAndPecking),
            0,
            91,
        );
        let first_commit = world.frames.last().unwrap().clone();
        let deadline = world.station.poll_deadline().unwrap();
        // An SAE frame is still out, with the station's block.
        let earlier = world.out(TxPurpose::SaeAuthentication);
        let before = world.frames.len();
        world.receive(at(30), &peer_authentication(1, 76, &[19, 0, 7, 8, 9]));
        assert_eq!(world.frames.len(), before);
        assert_eq!(world.station.poll_deadline(), Some(deadline));
        // Its end brings the block: the token commit goes.
        world.end_transmission(at(31), earlier, FrameEnd::Delivered);
        world.run(at(31));
        let (_, token_commit) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
        assert_eq!(&token_commit[2..5], &[7, 8, 9]);
        assert_eq!(&token_commit[5..], &first_commit[32..]);
        world.input(deadline, StaInput::Tick);
        world.run(deadline);
        assert!(world.seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Sae(StaSaeFailure::Timeout)
        ))));
    });
}

/// The one completion the engine holds.
fn held(world: &mut World<'_>) -> Computed {
    let CurveEngine::Holds(held) = &mut world.curve else {
        panic!("the engine holds");
    };
    assert_eq!(held.len(), 1, "one operation is out at a time");
    held.pop().unwrap()
}

/// A stop of the engine, at our Commit and at the keys, ends the attempt by
/// a reason of its own, and the next attempt goes through.
#[test]
fn a_stopped_curve_engine_ends_one_attempt_and_nothing_else() {
    for (stop, commits) in [(0, 0), (1, 0), (2, 1), (5, 1)] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
            world.curve = CurveEngine::Runs(Curve {
                stop: Some(stop),
                asked: 0,
            });
            begin(&mut world, &beacon, 0, 91);
            if commits == 1 {
                let (status, body) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
                let mut peer = AccessPoint::new(BSSID, LOCAL, credential(SSID, b"password"));
                let reply = peer.commit(StatusCode::new(status), body);
                world.receive(
                    at(30),
                    &peer_authentication(1, status, reply.body.as_bytes()),
                );
            }
            assert!(
                world.seen.contains(&Seen::Notify(StaNotice::Disconnected(
                    StaDisconnectReason::Sae(StaSaeFailure::EngineStopped(StoppedEngine::Curve))
                ))),
                "{stop}"
            );
            assert!(matches!(world.station.state, State::Idle));
            begin(&mut world, &beacon, 100, 92);
            let keys = authenticate(&mut world, SaePwe::HashToElement, 130);
            finish_handshake(&mut world, &beacon, Akm::Sae, &keys.pmk, 132);
        });
    }
}

/// While the keys are computed no deadline of the join's runs: an engine that
/// takes a minute is not an access point that is silent.
#[test]
fn a_slow_engine_is_not_told_as_a_silent_access_point() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
        begin(&mut world, &beacon, 0, 91);
        assert!(world.station.poll_deadline().is_some());
        let (status, body) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
        let mut peer = AccessPoint::new(BSSID, LOCAL, credential(SSID, b"password"));
        let reply = peer.commit(StatusCode::new(status), body);
        world.curve = CurveEngine::Holds(Vec::new());
        world.receive(
            at(30),
            &peer_authentication(1, status, reply.body.as_bytes()),
        );
        for operation in 1..=4 {
            let now = at(30 + 15_000 * operation);
            assert_eq!(world.station.poll_deadline(), None);
            world.input(now, StaInput::Tick);
            world.run(now);
            let completion = held(&mut world);
            world.computed(now, completion);
            world.run(now);
        }
        let (_, confirm) = outgoing_authentication(world.frames.last().unwrap(), 3, 2);
        drop(peer.confirm(confirm));
        assert_eq!(world.station.poll_deadline(), Some(at(60_030 + 2_000)));
    });
}

/// An operation that outlives its join says nothing to the next one, which
/// sends nothing and asks for nothing until it came, and then computes its
/// own. A run's end does not wait for it either, and the station gives its permits
/// with the right that it brings.
#[test]
fn a_new_attempt_waits_for_the_operation_of_the_one_given_up() {
    /// How the first attempt ends.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum GivenUp {
        Command,
        PortStop,
        /// Its access point sends it away while the keys are computed.
        Peer,
    }
    for given_up in [GivenUp::Command, GivenUp::PortStop, GivenUp::Peer] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
            if given_up == GivenUp::Peer {
                begin(&mut world, &beacon, 0, 91);
                let (status, body) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
                let mut peer = AccessPoint::new(BSSID, LOCAL, credential(SSID, b"password"));
                let reply = peer.commit(StatusCode::new(status), body);
                world.curve = CurveEngine::Holds(Vec::new());
                world.receive(
                    at(30),
                    &peer_authentication(1, status, reply.body.as_bytes()),
                );
            } else {
                world.curve = CurveEngine::Holds(Vec::new());
                begin(&mut world, &beacon, 0, 91);
            }
            let late = held(&mut world);
            match given_up {
                GivenUp::PortStop => {
                    port_stops(&mut world);
                    assert_eq!(world.station.permits_at(), PermitsAt::Out);
                    world.computed(at(51), late);
                    assert_eq!(world.station.permits_at(), PermitsAt::Owed);
                    let mut world = restarts(world);
                    world.curve = CurveEngine::Runs(Curve::default());
                    begin(&mut world, &beacon, 100, 93);
                    let keys = authenticate(&mut world, SaePwe::HashToElement, 130);
                    finish_handshake(&mut world, &beacon, Akm::Sae, &keys.pmk, 132);
                    return;
                }
                GivenUp::Command => {
                    world.command(at(40), 92, StaCommand::Disconnect).unwrap();
                    world.run(at(40));
                }
                GivenUp::Peer => {
                    let mut away = peer_authentication(3, 0, &[]);
                    away[0] = 0xc0;
                    world.receive(at(40), &away);
                }
            }
            assert!(matches!(world.station.state, State::Idle));
            assert_eq!(world.station.permits_at(), PermitsAt::Out, "{given_up:?}");
            let frames = world.frames.len();
            begin(&mut world, &beacon, 100, 93);
            assert!(matches!(
                world.station.state,
                State::Join(Join {
                    step: JoinStep::Sae(_),
                    ..
                })
            ));
            assert_eq!(world.station.poll_deadline(), None);
            world.input(at(9_000), StaInput::Tick);
            world.run(at(9_000));
            let CurveEngine::Holds(held) = &world.curve else {
                panic!("the engine holds");
            };
            assert!(held.is_empty(), "nothing is asked for");
            // The probes alone.
            assert!(
                world.frames[frames..]
                    .iter()
                    .all(|frame| frame[0] & 0xfc == 0x40)
            );
            world.curve = CurveEngine::Runs(Curve::default());
            world.computed(at(9_001), late);
            world.run(at(9_001));
            let CurveEngine::Runs(curve) = &world.curve else {
                panic!("the engine runs");
            };
            assert_eq!(curve.asked, 2, "the new attempt computes its own Commit");
            let keys = authenticate(&mut world, SaePwe::HashToElement, 9_002);
            finish_handshake(&mut world, &beacon, Akm::Sae, &keys.pmk, 9_004);
        });
    }
}

/// An access point that sends its Commit and its Confirm together: the
/// station sends its own Confirm and then associates, whether the engine takes
/// no time or the Confirm meets an operation on its way.
#[test]
fn an_access_point_that_confirms_with_its_commit_is_joined() {
    for holds in [false, true] {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            let beacon = advertised(Transition::SaeOnly, SaePwe::HashToElement);
            begin(&mut world, &beacon, 0, 91);
            let (status, body) = outgoing_authentication(world.frames.last().unwrap(), 3, 1);
            let eager = Eager::new(
                BSSID,
                LOCAL,
                &credential(SSID, b"password"),
                SaePwe::HashToElement,
                body,
            );
            // Both are heard before the station does anything else.
            if holds {
                world.curve = CurveEngine::Holds(Vec::new());
            }
            // The access point's Confirm meets our own still to go.
            let earlier = world.out(TxPurpose::SaeAuthentication);
            world.receive(at(30), &peer_authentication(1, status, &eager.commit));
            world.receive(at(30), &peer_authentication(2, 0, &eager.confirm));
            if holds {
                let completion = held(&mut world);
                world.curve = CurveEngine::Runs(Curve::default());
                world.computed(at(31), completion);
                world.run(at(31));
            }
            let before = world.frames.len();
            world.end_transmission(at(32), earlier, FrameEnd::Delivered);
            world.run(at(32));
            let sent = &world.frames[before..];
            assert_eq!(sent.len(), 2);
            assert_eq!(outgoing_authentication(&sent[0], 3, 2).0, 0);
            assert_eq!(sent[1][0] & 0xfc, 0, "the Association Request");
        });
    }
}
