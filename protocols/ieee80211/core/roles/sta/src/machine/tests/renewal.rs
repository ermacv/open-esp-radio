//! The access point renews the pairwise key inside the connection by a second
//! four-way handshake (IEEE Std 802.11-2024, 12.7.6).
use super::repeated_message3::response_counters;
use super::*;
use oer_protocols_ieee80211_core_security_rsn::{Ptk, PtkContext, frames::RsnTxFrame};
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use oer_protocols_ieee80211_wire::eapol::ReplayCounter;
use oer_protocols_ieee80211_wire::security::rsn::Akm;

pub(super) const NEW_ANONCE: Nonce = Nonce::new([14; 32]);

/// The PTK of the second handshake.
pub(super) fn new_keys() -> Ptk {
    keys_of(NEW_ANONCE)
}

fn keys_of(authenticator_nonce: Nonce) -> Ptk {
    Pmk::from_bytes(PMK)
        .derive_ptk(
            Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done()
}

pub(super) fn open_message1(counter: u64, nonce: Nonce) -> Vec<u8> {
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
    .authenticate(&ptk, &mut software())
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

fn end_message4(world: &mut World<'_>, now: Instant, outcome: FrameEnd) {
    world.outcomes.push_back(outcome);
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
        end_message4(&mut world, at(52), FrameEnd::Delivered);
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
        assert_eq!(world.deadline(), None);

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
            Err(StaRxError::Security(
                RsnConnectedSupplicantError::UnsupportedMessage
            ))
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
/// change its own, sends Message 3 again, under a larger counter, and is answered
/// under that one.
#[test]
fn an_undelivered_message_4_keeps_the_old_key_until_message_3_comes_again() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        end_message4(&mut world, at(52), FrameEnd::NotAcknowledged);
        assert_eq!(world.frames.len(), before + 1, "it waits for Message 3");
        assert_eq!(key_work(&mut world), []);
        world.receive_verified(at(53), &message3(5, 2, 0x77));
        assert_eq!(response_counters(&world, before), [4, 5]);
        assert_eq!(key_work(&mut world), []);
        end_message4(&mut world, at(54), FrameEnd::Delivered);
        assert!(matches!(
            key_work(&mut world)[..],
            [Seen::InstallPairwise(_), Seen::InstallGroup(2)]
        ));
        assert!(world.station.is_connected());
    });
}

/// A Message 3 that comes again while Message 4 is out is answered again only
/// if that one was not delivered.
#[test]
fn a_message_3_again_while_message_4_is_out_is_answered_by_its_end() {
    for (outcome, answers) in [(FrameEnd::Delivered, 1), (FrameEnd::NotAcknowledged, 2)] {
        installed(|mint| {
            let (mut world, before) = message4_out(mint);
            world.receive_verified(at(52), &message3(5, 2, 0x77));
            assert_eq!(world.frames.len(), before + 1);
            end_message4(&mut world, at(53), outcome);
            assert_eq!(response_counters(&world, before), [4, 5][..answers],);
            assert_eq!(key_work(&mut world).is_empty(), answers == 2);
        });
    }
}

/// The access point never answers for its Message 4: six seconds after
/// Message 3 the station leaves, under the old key.
#[test]
fn a_renewal_whose_message_4_is_never_delivered_ends_the_connection() {
    installed(|mint| {
        let (mut world, _) = message4_out(mint);
        end_message4(&mut world, at(52), FrameEnd::NotAcknowledged);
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
        assert_eq!(
            world.deauthentications,
            [ReasonCode::HANDSHAKE_ELEMENT_MISMATCH]
        );
        assert!(world.no_keys());
    });
}

/// A Message 3 that comes again while Message 4 is out, and with another group key: the delivered
/// Message 4 brought the first one alone, so the other is installed behind an answer of its own. An
/// undelivered one goes again with the other.
#[test]
fn another_group_key_that_comes_while_message_4_is_out_is_installed() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        world.receive_verified(at(52), &message3(5, 1, 0x88));
        world.outcomes.push_back(FrameEnd::Delivered);
        world.end_transmissions(at(53));
        assert!(matches!(
            key_work(&mut world)[..],
            [Seen::InstallPairwise(_), Seen::InstallGroup(2)]
        ));
        world.run(at(53));
        // The first handshake's key had this ID.
        assert_eq!(
            key_work(&mut world),
            [Seen::RemoveKey, Seen::InstallGroup(1)]
        );
        assert_eq!(response_counters(&world, before), [4, 5]);
        assert!(world.station.is_connected());
        assert!(world.groups().contains(&(1, 0x88)));
    });
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        world.receive_verified(at(52), &message3(5, 1, 0x88));
        end_message4(&mut world, at(53), FrameEnd::NotAcknowledged);
        assert_eq!(key_work(&mut world), []);
        end_message4(&mut world, at(54), FrameEnd::Delivered);
        assert!(matches!(
            key_work(&mut world)[..],
            [
                Seen::InstallPairwise(_),
                Seen::RemoveKey,
                Seen::InstallGroup(1)
            ]
        ));
        assert_eq!(response_counters(&world, before), [4, 5]);
    });
}

/// The end of Message 4 comes once the engine has the new keys in place: until then it is out, and
/// nothing of the station's goes. A Message 3 that came again meanwhile is answered by it.
#[test]
fn nothing_goes_while_message_4_and_its_keys_are_out() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        world.receive_verified(at(53), &message3(5, 2, 0x77));
        assert_eq!(world.frames.len(), before + 1);
        end_message4(&mut world, at(54), FrameEnd::Delivered);
        assert!(matches!(
            key_work(&mut world)[..],
            [Seen::InstallPairwise(_), Seen::InstallGroup(2)]
        ));
        world.switches.off(Switch::HoldTransmissions);
        world.run(at(54));
        assert_eq!(response_counters(&world, before), [4]);
        assert_eq!(key_work(&mut world), []);
    });
}

/// The access point ends the station's transmit agreement in the midst of the
/// renewal, as it may when it changes its key: the engine hears it at once, while
/// Message 4 is out, and the renewal goes on.
#[test]
fn a_delba_in_the_midst_of_a_renewal_is_followed_at_once() {
    use oer_protocols_ieee80211_wire::block_ack::frame::{DelbaInitiator, encode_delba};
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        super::block_ack::agrees(&mut world, at(49));
        world.receive_verified(at(50), &message1(3));
        world.switches.on(Switch::HoldTransmissions);
        world.receive_verified(at(51), &message3(4, 2, 0x77));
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
        assert_eq!(
            world.link_actions,
            [LinkSeen::Agreement(0, Agreed::Nothing)]
        );
        end_message4(&mut world, at(54), FrameEnd::Delivered);
        assert!(world.station.is_connected());
        assert!(world.take().contains(&Seen::InstallGroup(2)));
    });
}

/// A third handshake begun before the second one's key is installed takes its
/// place.
#[test]
fn a_newer_renewal_replaces_one_whose_message_4_was_not_delivered() {
    installed(|mint| {
        let (mut world, before) = message4_out(mint);
        end_message4(&mut world, at(52), FrameEnd::NotAcknowledged);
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

/// The connected station takes a protected Deauthentication that the port verified, before a renewal
/// of the key and after it, and no other: one under the old key comes unverified.
#[test]
fn a_deauthentication_ends_a_renewed_connection_only_when_it_was_verified() {
    for (renews, verified) in [(false, false), (false, true), (true, false), (true, true)] {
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
            let frame = super::management::protected_deauthentication();
            if verified {
                world.receive_verified(at(60), &frame);
            } else {
                world.receive(at(60), &frame);
            }
            assert_eq!(world.station.is_connected(), !verified);
        });
    }
}

/// Who holds the group's key alone, which is each client, begins no renewal by it: a Message 1 to
/// the group is not of the access point's own under the pairwise key.
#[test]
fn a_message1_under_the_group_key_begins_no_renewal() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        for group in [[0xff; 6], [0x01, 0x80, 0xc2, 0, 0, 0x03]] {
            let mut frame = message1(3);
            frame[4..10].copy_from_slice(&group);
            assert_eq!(
                world.deliver(at(50), &frame, verified_meta()),
                Err(StaRxError::Security(
                    RsnConnectedSupplicantError::UnsupportedMessage
                ))
            );
            world.run(at(50));
        }
        assert_eq!(world.frames.len(), before, "no Message 2");
        world.receive_verified(at(51), &message1(3));
        assert_eq!(response_counters(&world, before), [3]);
    });
}

/// A third handshake replaces the second one while the second's Message 4 is out. The end of that one says nothing of the
/// new: its own Message 4 is owed still, and goes.
#[test]
fn the_end_of_a_replaced_renewals_message_4_leaves_the_newer_one_owed() {
    for ended in [FrameEnd::Delivered, FrameEnd::NotAcknowledged] {
        installed(|mint| {
            let (mut world, before) = message4_out(mint);
            let newer = Nonce::new([15; 32]);
            let message1 = protected_received(open_message1(5, newer), 5);
            world.receive_verified(at(52), &message1);
            world.receive_verified(at(53), &message3_of_handshake(6, newer, &RSN, 2, 0x77));
            assert_eq!(response_counters(&world, before), [4], "one at a time");
            end_message4(&mut world, at(54), ended);
            end_message4(&mut world, at(55), FrameEnd::Delivered);
            world.switches.off(Switch::HoldTransmissions);
            world.run(at(56));
            let went = response_counters(&world, before);
            assert_eq!(went.iter().filter(|counter| **counter == 6).count(), 1);
            let installed = Seen::InstallPairwise(*keys_of(newer).temporal_key().as_bytes());
            assert!(key_work(&mut world).contains(&installed));
            assert!(world.station.is_connected());
        });
    }
}
