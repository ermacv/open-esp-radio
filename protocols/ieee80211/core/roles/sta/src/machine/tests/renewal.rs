//! The access point renews the pairwise key inside the connection by a second
//! four-way handshake (IEEE Std 802.11-2020, 12.7.6).
use super::repeated_message3::response_counters;
use super::*;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{Ptk, PtkContext, frames::RsnTxFrame};
use oer_protocols_ieee80211_wire::eapol::ReplayCounter;
use oer_protocols_ieee80211_wire::security::rsn::Akm;

pub(super) const NEW_ANONCE: Nonce = Nonce::new([14; 32]);

/// The PTK of the second handshake.
pub(super) fn new_keys() -> Ptk {
    keys_of(NEW_ANONCE)
}

fn keys_of(authenticator_nonce: Nonce) -> Ptk {
    Pmk::from_bytes(PMK).derive_ptk(
        Akm::Psk,
        PtkContext {
            authenticator_address: Eui48::new(BSSID),
            supplicant_address: Eui48::new(LOCAL),
            authenticator_nonce,
            supplicant_nonce: SNONCE,
        },
    )
}

fn open_message1(counter: u64, nonce: Nonce) -> Vec<u8> {
    let message = RsnTxFrame::<512>::message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        ReplayCounter::new(counter),
        nonce,
    )
    .unwrap();
    eapol_frame(message.as_bytes())
}

/// The second handshake's Message 1, under the pairwise key.
pub(super) fn message1(counter: u64) -> Vec<u8> {
    protected_received(open_message1(counter, NEW_ANONCE), counter)
}

/// Its Message 3 with the group key `key_id` of octets `material`.
pub(super) fn message3(counter: u64, key_id: u8, material: u8) -> Vec<u8> {
    message3_of_handshake(counter, NEW_ANONCE, &RSN, key_id, material)
}

fn message3_of_handshake(
    counter: u64,
    nonce: Nonce,
    rsn: &[u8],
    key_id: u8,
    material: u8,
) -> Vec<u8> {
    let mut plain = Vec::from(rsn);
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, key_id, 0x00]);
    plain.extend_from_slice(&[material; 16]);
    plain.extend_from_slice(&[0xdd, 0]);
    message3_carrying(counter, nonce, &plain)
}

/// Message 3 of the handshake of `nonce`, with the key data `plain`.
fn message3_carrying(counter: u64, nonce: Nonce, plain: &[u8]) -> Vec<u8> {
    let ptk = keys_of(nonce);
    let wrapped = software_wrap(ptk.kek(), plain).unwrap();
    let message = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        ReplayCounter::new(counter),
        nonce,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut SoftwareAes128)
    .unwrap();
    protected_received(eapol_frame(message.as_bytes()), counter)
}

/// What the station did to its keys since the last look.
fn key_work(world: &mut World<'_>) -> Vec<Seen> {
    world
        .take()
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                Seen::InstallPairwise(_) | Seen::InstallGroup(_) | Seen::RemoveKey
            )
        })
        .collect()
}

/// A connected world whose renewal's Message 4 is out, from frame `usize` on.
fn message4_out<'id>(mint: Mint<'id, TestPools>) -> (World<'id>, usize) {
    let (mut world, _) = wpa2_connected::<2>(mint);
    world.receive_verified(at(50), &message1(3));
    world.switches.on(Switch::HoldTransmissions);
    let before = world.frames.len();
    world.receive_verified(at(51), &message3(4, 2, 0x77));
    assert_eq!(response_counters(&world, before), [4]);
    (world, before)
}

fn end_message4(world: &mut World<'_>, now: Instant, outcome: Outcome) {
    world.outcomes.push_back((outcome, true));
    world.end_transmissions(now);
    world.run(now);
}

/// Message 2 and Message 4 go under the key in use; the new pairwise key is
/// asked for once Message 4 was delivered, and the group key after it.
#[test]
fn the_new_key_is_installed_after_message_4_was_delivered_under_the_old_one() {
    installed(|mint| {
        let (mut world, old) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        world.receive_verified(at(50), &message1(3));
        assert_eq!(response_counters(&world, before), [3]);
        assert_eq!(world.frames[before][1] & 0x40, 0x40, "protected");
        assert_eq!(key_work(&mut world), []);

        world.switches.on(Switch::HoldTransmissions);
        world.receive_verified(at(51), &message3(4, 2, 0x77));
        assert_eq!(response_counters(&world, before), [3, 4]);
        assert_eq!(world.frames[before + 1][1] & 0x40, 0x40, "protected");
        assert_eq!(key_work(&mut world), [], "Message 4 is still out");
        end_message4(&mut world, at(52), ended(End::Delivered));
        let new = new_keys();
        assert_ne!(new.temporal_key().as_bytes(), old.temporal_key().as_bytes());
        assert_eq!(
            key_work(&mut world),
            [
                Seen::InstallPairwise(*new.temporal_key().as_bytes()),
                Seen::InstallGroup(2)
            ]
        );
        assert!(world.station.is_connected());
        assert_eq!(world.station.poll_deadline(), None);

        // The next group key comes under the new PTK, and one under the old is
        // a forgery.
        world.switches.off(Switch::HoldTransmissions);
        assert!(
            world
                .deliver(at(60), &group_message1(&old, 5, 1), verified_meta())
                .is_err()
        );
        world.receive_verified(at(61), &group_message1(&new, 5, 1));
        assert_eq!(response_counters(&world, before), [3, 4, 5]);
    });
}

/// The group key the station already has is not installed again.
#[test]
fn a_renewal_with_the_same_group_key_installs_the_pairwise_key_alone() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &message1(3));
        world.receive_verified(at(51), &message3(4, 1, 0x99));
        assert!(matches!(
            key_work(&mut world)[..],
            [Seen::InstallPairwise(_)]
        ));
        assert!(world.station.is_connected());
    });
}

/// Message 1 has no MIC: one that came open begins nothing, and draws no
/// answer.
#[test]
fn a_message_1_in_the_open_begins_no_renewal() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        assert_eq!(
            world.deliver(at(50), &open_message1(3, NEW_ANONCE), meta()),
            Err(StaRxError::Security(RsnConnectedProcessError::Supplicant(
                RsnConnectedSupplicantError::UnsupportedMessage
            )))
        );
        world.run(at(50));
        assert_eq!(world.frames.len(), before);
        // So the Message 3 of such a handshake is nobody's.
        let message3 = message3(4, 2, 0x77);
        assert!(world.deliver(at(51), &message3, verified_meta()).is_err());
        world.run(at(51));
        assert_eq!(key_work(&mut world), []);
        assert!(world.station.is_connected());
    });
}

/// An undelivered Message 4 leaves the old key: the access point, which did not
/// change its own, sends Message 3 again, under the same counter or a larger
/// one, and is answered under that one.
#[test]
fn an_undelivered_message_4_keeps_the_old_key_until_message_3_comes_again() {
    for counter in [4, 5] {
        installed(|mint| {
            let (mut world, before) = message4_out(mint);
            end_message4(&mut world, at(52), ended(End::AckTimeout));
            assert_eq!(world.frames.len(), before + 1, "it waits for Message 3");
            assert_eq!(key_work(&mut world), []);
            world.receive_verified(at(53), &message3(counter, 2, 0x77));
            assert_eq!(response_counters(&world, before), [4, counter]);
            assert_eq!(key_work(&mut world), []);
            end_message4(&mut world, at(54), ended(End::Delivered));
            assert!(matches!(
                key_work(&mut world)[..],
                [Seen::InstallPairwise(_), Seen::InstallGroup(2)]
            ));
            assert!(world.station.is_connected());
        });
    }
}

/// A Message 3 that comes again while Message 4 is out is answered again only
/// if that one was not delivered.
#[test]
fn a_message_3_again_while_message_4_is_out_is_answered_by_its_end() {
    for counter in [4, 5] {
        for (outcome, answers) in [(End::Delivered, 1), (End::AckTimeout, 2)] {
            installed(|mint| {
                let (mut world, before) = message4_out(mint);
                world.receive_verified(at(52), &message3(counter, 2, 0x77));
                assert_eq!(world.frames.len(), before + 1);
                end_message4(&mut world, at(53), ended(outcome));
                assert_eq!(response_counters(&world, before), [4, counter][..answers],);
                assert_eq!(key_work(&mut world).is_empty(), answers == 2);
            });
        }
    }
}

/// The access point never answers for its Message 4: six seconds after
/// Message 3 the station leaves, under the old key.
#[test]
fn a_renewal_whose_message_4_is_never_delivered_ends_the_connection() {
    installed(|mint| {
        let (mut world, _) = message4_out(mint);
        end_message4(&mut world, at(52), ended(End::AckTimeout));
        world.switches.off(Switch::HoldTransmissions);
        assert_eq!(world.station.poll_deadline(), Some(at(6051)));
        world.input(at(6050), StaInput::Tick);
        world.run(at(6050));
        assert!(world.station.is_connected());
        world.input(at(6051), StaInput::Tick);
        world.run(at(6051));
        assert!(!world.station.is_connected());
        assert_eq!(
            disconnected(&mut world),
            [StaDisconnectReason::HandshakeFailed]
        );
        let last = world.frames.last().unwrap();
        assert_eq!(last[0], 0xc0);
        assert_eq!(last[24..26], [15, 0], "4-way handshake timeout");
    });
}

fn disconnected(world: &mut World<'_>) -> Vec<StaDisconnectReason> {
    world
        .take()
        .into_iter()
        .filter_map(|event| match event {
            Seen::Notify(StaNotice::Disconnected(reason)) => Some(reason),
            _ => None,
        })
        .collect()
}

/// A Message 3 of the access point whose elements are not its beacon's ends the
/// connection, and the access point is told.
#[test]
fn a_renewal_with_other_elements_ends_the_connection() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &message1(3));
        let mut rsn = RSN;
        rsn[20] ^= 1;
        let other = message3_of_handshake(4, NEW_ANONCE, &rsn, 2, 0x77);
        world.receive_verified(at(51), &other);
        assert_eq!(
            disconnected(&mut world),
            [StaDisconnectReason::HandshakeFailed]
        );
        assert_eq!(world.frames.last().unwrap()[0], 0xc0);
        assert!(world.station.keys.clear());
    });
}

/// While the key is being replaced nothing of the station's goes; what it owes
/// goes once the key is there.
#[test]
fn nothing_goes_while_the_pairwise_key_is_being_replaced() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        end_message4(&mut world, at(52), ended(End::Delivered));
        assert!(matches!(
            key_work(&mut world)[..],
            [Seen::InstallPairwise(_)]
        ));
        world.receive_verified(at(53), &message3(4, 2, 0x77));
        assert_eq!(world.frames.len(), before + 1);
        world.switches.off(Switch::HoldKeyInstalls);
        let written = world.pending_installs.pop().unwrap();
        world.input(at(54), written);
        world.run(at(54));
        assert_eq!(response_counters(&world, before), [4, 4]);
        assert_eq!(key_work(&mut world), [Seen::InstallGroup(2)]);
    });
}

/// The access point ends the station's transmit agreement in the midst of the
/// renewal, as it may when it changes its key: the link's holder hears it at
/// once, while Message 4 is out and while the key is being replaced, and the
/// renewal goes on.
#[test]
fn a_delba_in_the_midst_of_a_renewal_is_followed_at_once() {
    use oer_protocols_ieee80211_wire::block_ack::frame::{DelbaInitiator, encode_delba};
    for replacing in [false, true] {
        installed(|mint| {
            let (mut world, _) = wpa2_connected::<2>(mint);
            world.station.config.tx_block_ack =
                Some(crate::machine::tx_block_ack::tests::operational());
            let State::Connected(connected) = &mut world.station.state else {
                panic!("the world is connected");
            };
            connected.tx_block_ack = crate::machine::TxAgreements::Started;
            world.run(at(49));
            world.receive_verified(at(50), &message1(3));
            world.switches.on(Switch::HoldTransmissions);
            world.switches.on(Switch::HoldKeyInstalls);
            world.receive_verified(at(51), &message3(4, 2, 0x77));
            if replacing {
                end_message4(&mut world, at(52), ended(End::Delivered));
                assert_eq!(world.pending_installs.len(), 1);
            }
            world.link_actions.clear();
            let mut delba = std::vec![0_u8; 24];
            delba[0] = 0xd0;
            delba[4..10].copy_from_slice(&LOCAL);
            delba[10..16].copy_from_slice(&BSSID);
            delba[16..22].copy_from_slice(&BSSID);
            delba.extend_from_slice(&encode_delba(
                oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
                DelbaInitiator::Recipient,
                oer_protocols_ieee80211_wire::status::ReasonCode::UNSPECIFIED,
            ));
            world.receive(at(53), &delba);
            assert_eq!(world.link_actions, [LinkSeen::Agreement(0, None)]);
            if !replacing {
                end_message4(&mut world, at(54), ended(End::Delivered));
            }
            world.switches.off(Switch::HoldKeyInstalls);
            let written = world.pending_installs.pop().unwrap();
            world.input(at(55), written);
            world.run(at(55));
            assert!(world.station.is_connected());
            assert!(world.take().contains(&Seen::InstallGroup(2)));
        });
    }
}

/// A third handshake begun before the second one's key is installed takes its
/// place.
#[test]
fn a_newer_renewal_replaces_one_whose_message_4_was_not_delivered() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        end_message4(&mut world, at(52), ended(End::AckTimeout));
        world.switches.off(Switch::HoldTransmissions);
        let newer = Nonce::new([15; 32]);
        let message1 = protected_received(open_message1(5, newer), 5);
        world.receive_verified(at(53), &message1);
        world.receive_verified(at(54), &message3_of_handshake(6, newer, &RSN, 2, 0x77));
        assert_eq!(response_counters(&world, before), [4, 5, 6]);
        assert_eq!(
            key_work(&mut world),
            [
                Seen::InstallPairwise(*keys_of(newer).temporal_key().as_bytes()),
                Seen::InstallGroup(2)
            ]
        );
    });
}

/// The connected station takes a protected Deauthentication under the key in
/// use alone: after a renewal one under the old key is nobody's.
#[test]
fn a_deauthentication_under_the_old_key_does_not_end_a_renewed_connection() {
    for renews in [false, true] {
        installed(|mint| {
            let (mut world, _, _) = super::management::connected(mint);
            if renews {
                let mut rsn = RSN;
                rsn[20] |= 0x80;
                let keys = super::management::key_data(Some(&rsn), 0x55, 0x66);
                world.receive_verified(at(50), &message1(3));
                world.receive_verified(at(51), &message3_carrying(4, NEW_ANONCE, &keys));
                assert!(
                    world
                        .take()
                        .iter()
                        .any(|event| matches!(event, Seen::InstallPairwise(_)))
                );
            }
            assert!(world.station.is_connected());
            world.receive(at(60), &super::management::protected_deauthentication());
            assert_eq!(world.station.is_connected(), renews);
        });
    }
}

/// Protected management frames are taken under the new key from the renewal on,
/// and under the old one no more.
#[test]
fn protected_management_frames_follow_the_renewed_key() {
    let mut management =
        ManagementProtection::new(Ccmp128Key::new(new_keys().temporal_key().as_bytes()));
    let deauthentication = super::management::protected_deauthentication();
    let heard = |management: &mut ManagementProtection| {
        management
            .receive(
                &mut SoftwareAes128,
                &deauthentication,
                OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap()),
                Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap(),
            )
            .is_some()
    };
    let old = keys_of(ANONCE);
    assert!(!heard(&mut management));
    management.renew(Ccmp128Key::new(old.temporal_key().as_bytes()));
    assert!(heard(&mut management));
    management.renew(Ccmp128Key::new(new_keys().temporal_key().as_bytes()));
    assert!(!heard(&mut management));
}
