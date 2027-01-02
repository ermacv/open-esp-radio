use super::*;
use crate::announced::AnnouncedParameters;
use crate::frames::{OwnedAssociationSecurityIes, RsnTxFrame};
use crate::test_engine::{Packet, Unstopped, refusing, software};
use crate::{
    EapolKeyMessage,
    frames::{RsnGtk, parse_gtk_key_data},
};
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::{
    ccmp::{CcmpPacketNumber, GroupKeyId},
    security::rsn::Akm,
};

const AP: [u8; 6] = [0x02, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [0x02, 0, 0, 0, 0, 2];
const ANONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([0x11; 32]);
const SNONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([0x22; 32]);
/// The counter of a handshake's first message.
const REPLAY: u64 = 1;
const STATION_RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0x0c, 0,
];
const AP_RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

fn pmk() -> Pmk {
    Pmk::from_bytes([0x33; 32])
}

fn ptk() -> Ptk {
    pmk()
        .derive_ptk(
            Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(AP),
                supplicant_address: Eui48::new(PEER),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done()
}

fn message2_at(rsn: &[u8], ptk: &Ptk, replay: u64) -> Packet {
    message2_with(rsn, ptk, replay, crate::frames::SecureBit::Clear)
}

fn message2_with(rsn: &[u8], ptk: &Ptk, replay: u64, secure: crate::frames::SecureBit) -> Packet {
    let frame = RsnTxFrame::<512>::message2_with_security_ies(
        Akm::Psk,
        Eui48::new(AP),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
        SNONCE,
        secure,
        &OwnedAssociationSecurityIes::<64>::try_copy_bytes(rsn).unwrap(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    Packet::of(frame.as_bytes())
}

fn message2(rsn: &[u8], ptk: &Ptk) -> Packet {
    message2_at(rsn, ptk, REPLAY)
}

fn signed_message4(replay: u64) -> Packet {
    let answer = RsnTxFrame::<512>::message4(
        Akm::Psk,
        Eui48::new(AP),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
    )
    .unwrap()
    .authenticate(&ptk(), &mut software())
    .unwrap();
    Packet::of(answer.as_bytes())
}

fn group_packet_number(value: u64) -> CcmpPacketNumber {
    CcmpPacketNumber::new(value).unwrap()
}

fn key_data() -> RsnPlainKeyData {
    let gtk = RsnGtk::new(GroupKeyId::new(1).unwrap(), &[0x55; 16]);
    RsnPlainKeyData::build(
        [&AP_RSN[..], &[], &[]],
        &gtk,
        None,
        PersonalTransition::Unsaid,
    )
    .unwrap()
}

fn material(key_data: &RsnPlainKeyData, packet_number: u64) -> Message3Material<'_, 128> {
    Message3Material {
        key_data,
        group_packet_number: group_packet_number(packet_number),
    }
}

/// A handshake whose association named `association_rsn`, before its
/// Message 1.
fn started(association_rsn: &[u8]) -> RsnApHandshake {
    RsnApHandshake::new(
        RsnApSuite::Psk,
        Eui48::new(AP),
        Eui48::new(PEER),
        FreshNonce::of(ANONCE).unwrap(),
        pmk()
            .bind_association_security_ies(association_rsn, &mut software())
            .done(),
    )
}

/// Build the handshake's Message 1: its replay counter.
fn send_message1(handshake: &mut RsnApHandshake) -> u64 {
    let RsnApMessage::Message1(message1) = handshake.message() else {
        panic!("Message 1 is the message of an unkeyed handshake");
    };
    let mut place = [0; 512];
    let length = message1.write(&mut place).unwrap().len();
    let key = EapolKeyFrame::parse(&place[..length]).unwrap();
    assert_eq!(key.message(), EapolKeyMessage::PairwiseMessage1);
    assert_eq!(key.nonce(), ANONCE);
    key.replay_counter().get()
}

/// The message of a keyed handshake.
fn keyed_message(handshake: &mut RsnApHandshake) -> Message3<'_> {
    match handshake.message() {
        RsnApMessage::Message3(message3) => message3,
        RsnApMessage::Message1(_) => panic!("Message 3 is the message of a keyed handshake"),
    }
}

/// Write the handshake's Message 3 in `N` octets on `engines`.
fn build_message3<const N: usize, E: Engines>(
    handshake: &mut RsnApHandshake,
    packet_number: u64,
    engines: &mut E,
) -> Result<Packet, RsnApUnbuilt<E::Stop>> {
    let key_data = key_data();
    let mut place = [0; N];
    let octets = &*keyed_message(handshake).write(
        &material(&key_data, packet_number),
        &mut place,
        engines,
    )?;
    Ok(Packet::of(octets))
}

/// Build Message 3: its replay counter.
fn send_message3(handshake: &mut RsnApHandshake) -> u64 {
    build_message3::<512, _>(handshake, 0, &mut software())
        .unwrap()
        .key_frame()
        .replay_counter()
        .get()
}

fn receive(
    handshake: &mut RsnApHandshake,
    frame: &Packet,
) -> Result<RsnApEapol, RsnApError<core::convert::Infallible>> {
    handshake.on_eapol(&pmk(), frame.key_frame(), &mut software())
}

/// A handshake whose Message 1 was built.
fn handshake(association_rsn: &[u8]) -> RsnApHandshake {
    let mut handshake = started(association_rsn);
    assert_eq!(send_message1(&mut handshake), REPLAY);
    handshake
}

/// A handshake whose first Message 3 (counter `REPLAY + 1`) was built.
fn awaiting_message4() -> RsnApHandshake {
    let mut handshake = handshake(&STATION_RSN);
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &ptk())),
        Ok(RsnApEapol::Keyed)
    );
    assert_eq!(send_message3(&mut handshake), REPLAY + 1);
    handshake
}

/// `frame` with one bit of its MIC flipped.
fn forged(frame: &Packet) -> Packet {
    let mut bytes = [0; 512];
    let len = frame.as_bytes().len();
    bytes[..len].copy_from_slice(frame.as_bytes());
    bytes[81] ^= 1;
    Packet::of(&bytes[..len])
}

const STALE: Result<RsnApEapol, RsnApError<core::convert::Infallible>> =
    Err(RsnApError::Rejected(RsnStateError::ReplayCounterMismatch));

/// A client's RSNXE of three octets is compared whole, what of it nobody here knows too.
#[test]
fn a_message2_repeats_a_long_rsnxe_whole() {
    let said = [&STATION_RSN[..], &[244, 3, 0x22, 0, 0x20]].concat();
    let ptk = ptk();
    let mut kept = handshake(&said);
    assert_eq!(
        receive(&mut kept, &message2(&said, &ptk)),
        Ok(RsnApEapol::Keyed)
    );
    let changed = [&STATION_RSN[..], &[244, 3, 0x22, 0, 0]].concat();
    for other in [&changed[..], &STATION_RSN] {
        let mut kept = handshake(&said);
        let taken = receive(&mut kept, &message2(other, &ptk));
        assert_ne!(taken, Ok(RsnApEapol::Keyed));
    }
}

#[test]
fn a_verified_message2_keys_and_message3_carries_the_numbers_of_its_own_moment() {
    let mut handshake = handshake(&STATION_RSN);
    let ptk = ptk();
    assert!(handshake.ptk().is_none());
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &ptk)),
        Ok(RsnApEapol::Keyed)
    );
    assert_eq!(
        handshake.ptk().map(|ptk| ptk.temporal_key().as_bytes()),
        Some(ptk.temporal_key().as_bytes())
    );
    let mut plain = std::vec::Vec::new();
    // The first and the repeat: one build, each under the next counter and
    // with the group's packet number it is given.
    for (counter, number, sequence) in [
        (REPLAY + 1, 0x0605_0403_0201, [1, 2, 3, 4, 5, 6, 0, 0]),
        (REPLAY + 2, 0x0605_0403_0209, [9, 2, 3, 4, 5, 6, 0, 0]),
    ] {
        let message3 = build_message3::<512, _>(&mut handshake, number, &mut software()).unwrap();
        let key = message3.key_frame();
        assert_eq!(key.message(), EapolKeyMessage::PairwiseMessage3);
        assert_eq!(key.replay_counter().get(), counter);
        assert_eq!(
            key.key_receive_sequence(),
            CcmpPacketNumber::from_receive_sequence(sequence)
        );
        assert!(key.check_mic(&ptk, &mut software()).is_ok());
        plain.push(crate::test_unwrap_bytes(ptk.kek(), key.key_data()).unwrap());
    }
    assert!(
        parse_gtk_key_data(
            plain[0].as_slice(),
            AnnouncedParameters::Plain {
                rsn_ie: &AP_RSN,
                rsnxe: &[]
            },
            None,
            &mut software()
        )
        .is_ok()
    );
    assert_eq!(plain[0], plain[1]);
    // Message 4 of the first Message 3 is still awaited after the repeat.
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY + 1)),
        Ok(RsnApEapol::Authorized)
    );
}

#[test]
fn an_answer_to_a_message_that_was_never_built_is_stale() {
    let mut handshake = started(&STATION_RSN);
    for counter in 0..3 {
        assert_eq!(
            receive(&mut handshake, &message2_at(&STATION_RSN, &ptk(), counter)),
            STALE
        );
    }
    assert_eq!(send_message1(&mut handshake), REPLAY);
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &ptk())),
        Ok(RsnApEapol::Keyed)
    );
    // Message 3 is not built yet: no Message 4 authorizes.
    for counter in 0..3 {
        assert_eq!(receive(&mut handshake, &signed_message4(counter)), STALE);
    }
}

#[test]
fn a_verified_message2_with_other_security_ies_ends_the_handshake() {
    let mut handshake = handshake(&STATION_RSN);
    assert_eq!(
        receive(&mut handshake, &message2(&AP_RSN, &ptk())),
        Ok(RsnApEapol::SecurityIesMismatch)
    );
    assert!(handshake.ptk().is_none());
}

/// A stop at the PTK, at the MIC or at the commitment of a Message 2: the handshake is as it was, and the
/// message is taken when it comes again.
#[test]
fn a_stop_at_any_hash_of_a_message2_changes_nothing() {
    for runs in 0..3 {
        let mut handshake = handshake(&STATION_RSN);
        let message2 = message2(&STATION_RSN, &ptk());
        assert_eq!(
            handshake.on_eapol(&pmk(), message2.key_frame(), &mut refusing(runs)),
            Err(RsnApError::Engine(
                oer_portable_crypto_contracts_engine::block::EngineStopped
            )),
            "behind {runs}"
        );
        assert!(handshake.ptk().is_none());
        assert_eq!(receive(&mut handshake, &message2), Ok(RsnApEapol::Keyed));
    }
}

/// The wrap of a Message 3 meets the stop of AES: it may be built again.
#[test]
fn a_stopped_engine_builds_no_message3_and_the_next_build_does() {
    let mut handshake = awaiting_message4();
    assert!(matches!(
        build_message3::<512, _>(&mut handshake, 0, &mut refusing(usize::MAX)),
        Err(RsnApUnbuilt::Engine(_))
    ));
    assert_eq!(send_message3(&mut handshake), REPLAY + 3);
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY + 1)),
        Ok(RsnApEapol::Authorized)
    );
}

#[test]
fn a_message2_under_another_pmk_keys_nothing() {
    let mut handshake = handshake(&STATION_RSN);
    let other = Pmk::from_bytes([0x44; 32])
        .derive_ptk(
            Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(AP),
                supplicant_address: Eui48::new(PEER),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done();
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &other)),
        Ok(RsnApEapol::None)
    );
    assert!(handshake.ptk().is_none());
}

#[test]
fn message4_before_message2_is_refused_and_message1_stays_the_message() {
    let mut handshake = handshake(&STATION_RSN);
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY)),
        Err(RsnApError::Rejected(RsnStateError::UnexpectedMessage))
    );
    assert_eq!(send_message1(&mut handshake), REPLAY + 1);
    // Both built Message 1 are awaited, a later counter is not.
    assert_eq!(
        receive(
            &mut handshake,
            &message2_at(&STATION_RSN, &ptk(), REPLAY + 2)
        ),
        STALE
    );
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &ptk())),
        Ok(RsnApEapol::Keyed)
    );
    assert_eq!(send_message3(&mut handshake), REPLAY + 2);
}

#[test]
fn a_message3_that_failed_to_build_is_not_awaited_and_its_counter_stays_spent() {
    let mut handshake = awaiting_message4();
    // 128 octets hold Message 1 but not Message 3.
    assert_eq!(
        build_message3::<128, _>(&mut handshake, 0, &mut software()).err(),
        Some(RsnApUnbuilt::KeyData)
    );
    assert_eq!(receive(&mut handshake, &signed_message4(REPLAY + 2)), STALE);
    // The next one takes a newer counter; the failed one is never reused.
    assert_eq!(send_message3(&mut handshake), REPLAY + 3);
    assert_eq!(receive(&mut handshake, &signed_message4(REPLAY + 2)), STALE);
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY + 3)),
        Ok(RsnApEapol::Authorized)
    );
}

#[test]
fn a_forged_message4_changes_nothing() {
    let mut handshake = awaiting_message4();
    assert_eq!(
        receive(&mut handshake, &forged(&signed_message4(REPLAY + 1))),
        Ok(RsnApEapol::None)
    );
    let genuine = signed_message4(REPLAY + 1);
    assert_eq!(
        receive(&mut handshake, &genuine),
        Ok(RsnApEapol::Authorized)
    );
}

#[test]
fn a_forged_message2_is_ignored_and_the_genuine_one_keys() {
    let mut handshake = handshake(&STATION_RSN);
    let genuine = message2(&STATION_RSN, &ptk());
    assert_eq!(
        receive(&mut handshake, &forged(&genuine)),
        Ok(RsnApEapol::None)
    );
    assert_eq!(receive(&mut handshake, &genuine), Ok(RsnApEapol::Keyed));
}

/// An SAE association's Message 1 names its PMK, each repeat too; a PSK's
/// carries nothing.
#[test]
fn message1_of_an_sae_association_carries_its_pmkid() {
    let pmkid = Pmkid::from_octets([0x77; 16]);
    let key_data = |suite| {
        let mut handshake = RsnApHandshake::new(
            suite,
            Eui48::new(AP),
            Eui48::new(PEER),
            FreshNonce::of(ANONCE).unwrap(),
            pmk()
                .bind_association_security_ies(&STATION_RSN, &mut software())
                .done(),
        );
        let mut last = std::vec::Vec::new();
        for _ in 0..2 {
            let RsnApMessage::Message1(message) = handshake.message() else {
                panic!("Message 1 is the message of an unkeyed handshake");
            };
            let mut place = [0; 256];
            let length = message.write(&mut place).unwrap().len();
            let key = EapolKeyFrame::parse(&place[..length]).unwrap();
            assert_eq!(key.message(), EapolKeyMessage::PairwiseMessage1);
            assert_eq!(
                key.key_info().descriptor_version(),
                suite.akm().key_descriptor_version()
            );
            last = key.key_data().to_vec();
        }
        last
    };
    assert!(key_data(RsnApSuite::Psk).is_empty());
    let mut kde = std::vec![0xdd, 20, 0x00, 0x0f, 0xac, 4];
    kde.extend([0x77; 16]);
    assert_eq!(key_data(RsnApSuite::Sae(pmkid)), kde);
}

/// The window holds the latest `RSN_AP_REPLAY_WINDOW` built Message 3:
/// a Message 4 answering an older one is refused.
#[test]
fn the_window_holds_only_the_latest_built_message3() {
    let mut handshake = awaiting_message4();
    for _ in 0..RSN_AP_REPLAY_WINDOW {
        send_message3(&mut handshake);
    }
    assert_eq!(receive(&mut handshake, &signed_message4(REPLAY + 1)), STALE);
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY + 2)),
        Ok(RsnApEapol::Authorized)
    );
}

/// Every built Message 1 of a full window stays awaited: the first and each
/// repeat, whichever the station answers.
#[test]
fn every_built_message1_of_a_full_window_is_awaited() {
    for answered in 0..RSN_AP_REPLAY_WINDOW as u64 {
        let mut handshake = handshake(&STATION_RSN);
        for _ in 1..RSN_AP_REPLAY_WINDOW {
            send_message1(&mut handshake);
        }
        assert_eq!(
            receive(
                &mut handshake,
                &message2_at(&STATION_RSN, &ptk(), REPLAY + answered)
            ),
            Ok(RsnApEapol::Keyed),
            "the Message 1 under counter {} is awaited",
            REPLAY + answered
        );
    }
}

/// A Message 2 whose Secure bit is set, as in a handshake that renews the key, keys the handshake too,
/// and behind Message 3 it is no Message 4.
#[test]
fn a_message2_with_the_secure_bit_is_a_message2() {
    let mut first = handshake(&STATION_RSN);
    let secure = message2_with(&STATION_RSN, &ptk(), REPLAY, crate::frames::SecureBit::Set);
    assert_eq!(receive(&mut first, &secure), Ok(RsnApEapol::Keyed));
    let mut awaiting = awaiting_message4();
    let late = message2_with(
        &STATION_RSN,
        &ptk(),
        REPLAY + 1,
        crate::frames::SecureBit::Set,
    );
    assert_eq!(receive(&mut awaiting, &late), Ok(RsnApEapol::None));
}

/// A repeat of the verified Message 2 changes neither the PTK nor Message
/// 3's window.
#[test]
fn a_second_message2_changes_nothing() {
    let mut handshake = awaiting_message4();
    assert_eq!(
        receive(&mut handshake, &message2(&STATION_RSN, &ptk())),
        Ok(RsnApEapol::None)
    );
    assert_eq!(
        receive(&mut handshake, &signed_message4(REPLAY + 1)),
        Ok(RsnApEapol::Authorized)
    );
}

/// The client's answer to the Group Message 1 of `counter`, signed under `ptk`.
fn group_answer(ptk: &Ptk, counter: u64) -> Packet {
    let answer = RsnSigned {
        fields: crate::frames::group_message2(
            Akm::Psk,
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ),
        akm: ptk.akm(),
        kck: ptk.kck(),
    };
    let mut place = [0; 512];
    Packet::of(answer.write(&mut place, &mut software()).unwrap())
}

/// Tell `connected` of the key 2, whose last packet number is `number`.
fn group_message1(connected: &mut RsnApConnected, number: u64) -> Packet {
    let gtk = RsnGtk::new(GroupKeyId::new(2).unwrap(), &[0x66; 16]);
    let key_data = RsnPlainKeyData::<128>::group(&gtk, None).unwrap();
    let mut place = [0; 512];
    let message =
        connected.group_message1(&material(&key_data, number), &mut place, &mut software());
    Packet::of(message.unwrap())
}

/// A Group Message 1 goes under a counter above the handshake's, says what IEEE Std 802.11-2024, 12.7.7.2, has it say, and
/// brings the key wrapped; each repeat has a counter of its own.
#[test]
fn a_group_message1_goes_on_behind_the_handshake() {
    assert!(started(&STATION_RSN).connected().is_none());
    let mut connected = awaiting_message4().connected().unwrap();
    for (repeat, number) in [(0, 0), (1, 9)] {
        let message = group_message1(&mut connected, number);
        let key = message.key_frame();
        assert_eq!(key.message(), EapolKeyMessage::GroupMessage1);
        assert_eq!(key.replay_counter().get(), REPLAY + 2 + repeat);
        assert!(key.nonce().is_zero());
        assert!(key.key_info().secure() && key.key_info().encrypted_key_data());
        assert_eq!(key.key_receive_sequence(), Ok(group_packet_number(number)));
        assert_eq!(key.check_mic(&ptk(), &mut software()), Ok(()));
        let mut buffer = RsnKeyData::new();
        let mut engines = software();
        let ptk = ptk();
        let wrapped = buffer.wrapped(key.key_data()).unwrap();
        let plain = rfc3394::unwrap(engines.aes(), ptk.kek().aes_key(), wrapped);
        let plain = plain.unwrap_or_else(|_| panic!("the key data is wrapped under the KEK"));
        // The GTK's KDE: its key's identifier behind the OUI and the data type.
        assert_eq!(plain[..8], [0xdd, 22, 0x00, 0x0f, 0xac, 1, 2, 0]);
        assert_eq!(plain[8..24], [0x66; 16]);
    }
}

/// An answer to any repeat is the answer. One in another client's keys, of another counter or of an exchange before is
/// none, and neither is another message.
#[test]
fn a_group_message2_answers_what_is_awaited_alone() {
    let refused = |why| Err(RsnApError::Rejected(why));
    let mut connected = awaiting_message4().connected().unwrap();
    let answers = |connected: &RsnApConnected, frame: &Packet| {
        connected.on_group_message2(frame.key_frame(), &mut software())
    };
    let (first, second) = (REPLAY + 2, REPLAY + 3);
    let stale = refused(RsnStateError::ReplayCounterMismatch);
    assert_eq!(answers(&connected, &group_answer(&ptk(), first)), stale);
    let _first = group_message1(&mut connected, 0);
    let _second = group_message1(&mut connected, 0);
    for counter in [first, second] {
        let answer = group_answer(&ptk(), counter);
        assert_eq!(answers(&connected, &answer), Ok(()));
        let invalid = refused(RsnStateError::InvalidMic);
        assert_eq!(answers(&connected, &forged(&answer)), invalid);
    }
    assert_eq!(
        answers(&connected, &signed_message4(first)),
        refused(RsnStateError::UnsupportedMessage)
    );
    connected.begins();
    assert_eq!(answers(&connected, &group_answer(&ptk(), first)), stale);
    let _third = group_message1(&mut connected, 0);
    assert_eq!(answers(&connected, &group_answer(&ptk(), second)), stale);
    assert_eq!(
        answers(&connected, &group_answer(&ptk(), REPLAY + 4)),
        Ok(())
    );
}
