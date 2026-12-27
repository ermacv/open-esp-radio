use super::*;
use crate::EapolKeyFrame;
use crate::frames::{OwnedAssociationSecurityIes, RsnTxFrame};
use crate::{
    EapolKeyMessage, RsnInterface,
    frames::{OwnedRsnIe, RsnGtk, parse_gtk_key_data},
};
use oer_portable_crypto_software_aes::SoftwareAes128;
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
    pmk().derive_ptk(
        Akm::Psk,
        PtkContext {
            authenticator_address: Eui48::new(AP),
            supplicant_address: Eui48::new(PEER),
            authenticator_nonce: ANONCE,
            supplicant_nonce: SNONCE,
        },
    )
}

fn message2_at(rsn: &[u8], ptk: &Ptk, replay: u64) -> OwnedEapolFrame<512> {
    message2_with(rsn, ptk, replay, crate::frames::SecureBit::Clear)
}

fn message2_with(
    rsn: &[u8],
    ptk: &Ptk,
    replay: u64,
    secure: crate::frames::SecureBit,
) -> OwnedEapolFrame<512> {
    let rsn = OwnedRsnIe::<64>::try_copy(rsn).unwrap();
    let frame = RsnTxFrame::<512>::message2_with_security_ies(
        Akm::Psk,
        Eui48::new(AP),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
        SNONCE,
        secure,
        &OwnedAssociationSecurityIes::<64>::try_copy(&rsn, &[]).unwrap(),
    )
    .unwrap()
    .authenticate(ptk, &mut SoftwareAes128)
    .unwrap();
    OwnedEapolFrame::try_copy(
        RsnInterface::AccessPoint,
        Eui48::new(PEER),
        frame.as_bytes(),
    )
    .unwrap()
}

fn message2(rsn: &[u8], ptk: &Ptk) -> OwnedEapolFrame<512> {
    message2_at(rsn, ptk, REPLAY)
}

fn signed_message4(replay: u64) -> OwnedEapolFrame<512> {
    let answer = RsnTxFrame::<512>::message4(
        Akm::Psk,
        Eui48::new(AP),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
    )
    .unwrap()
    .authenticate(&ptk(), &mut SoftwareAes128)
    .unwrap();
    OwnedEapolFrame::try_copy(
        RsnInterface::AccessPoint,
        Eui48::new(PEER),
        answer.as_bytes(),
    )
    .unwrap()
}

fn group_packet_number(value: u64) -> CcmpPacketNumber {
    CcmpPacketNumber::new(value).unwrap()
}

fn key_data() -> RsnPlainKeyData {
    let gtk = RsnGtk::new(GroupKeyId::new(1).unwrap(), &[0x55; 16]);
    RsnPlainKeyData::build(&AP_RSN, &[], &gtk, None).unwrap()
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
        ANONCE,
        pmk().bind_association_security_ies(association_rsn),
    )
    .unwrap()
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

/// Write the handshake's Message 3 in `N` octets on `engine`.
fn build_message3<const N: usize, E: Aes128Engine>(
    handshake: &mut RsnApHandshake,
    packet_number: u64,
    engine: &mut E,
) -> Result<OwnedEapolFrame<N>, RsnApUnbuilt<E::Stop>> {
    let key_data = key_data();
    let mut place = [0; N];
    let octets = &*keyed_message(handshake).write(
        &material(&key_data, packet_number),
        &mut place,
        engine,
    )?;
    Ok(OwnedEapolFrame::try_copy(RsnInterface::Station, Eui48::new(AP), octets).unwrap())
}

/// Build Message 3: its replay counter.
fn send_message3(handshake: &mut RsnApHandshake) -> u64 {
    build_message3::<512, _>(handshake, 0, &mut SoftwareAes128)
        .unwrap()
        .key_frame()
        .unwrap()
        .replay_counter()
        .get()
}

fn receive(
    handshake: &mut RsnApHandshake,
    frame: &OwnedEapolFrame<512>,
) -> Result<RsnApEapol, RsnApError<core::convert::Infallible>> {
    handshake.on_eapol(&pmk(), frame, &mut SoftwareAes128)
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
fn forged(frame: &OwnedEapolFrame<512>) -> OwnedEapolFrame<512> {
    let mut bytes = [0; 512];
    let len = frame.as_bytes().len();
    bytes[..len].copy_from_slice(frame.as_bytes());
    bytes[81] ^= 1;
    OwnedEapolFrame::try_copy(RsnInterface::AccessPoint, Eui48::new(PEER), &bytes[..len]).unwrap()
}

const STALE: Result<RsnApEapol, RsnApError<core::convert::Infallible>> =
    Err(RsnApError::Rejected(RsnStateError::ReplayCounterMismatch));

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
        let message3 =
            build_message3::<512, _>(&mut handshake, number, &mut SoftwareAes128).unwrap();
        let key = message3.key_frame().unwrap();
        assert_eq!(key.message(), EapolKeyMessage::PairwiseMessage3);
        assert_eq!(key.replay_counter().get(), counter);
        assert_eq!(key.key_receive_sequence(), &sequence);
        assert!(key.check_mic(&ptk, &mut SoftwareAes128).is_ok());
        plain.push(crate::test_unwrap_bytes(ptk.kek(), key.key_data()).unwrap());
    }
    assert!(parse_gtk_key_data(plain[0].as_slice(), &AP_RSN, &[], None).is_ok());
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

/// Under PSK the MICs are HMAC-SHA1 and take no engine, so only the wrap
/// meets the engine's stop: Message 3 may be built again.
#[test]
fn a_stopped_engine_builds_no_message3_and_the_next_build_does() {
    let mut handshake = awaiting_message4();
    assert!(matches!(
        build_message3::<512, _>(&mut handshake, 0, &mut crate::test_engine::Refusing),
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
    let other = Pmk::from_bytes([0x44; 32]).derive_ptk(
        Akm::Psk,
        PtkContext {
            authenticator_address: Eui48::new(AP),
            supplicant_address: Eui48::new(PEER),
            authenticator_nonce: ANONCE,
            supplicant_nonce: SNONCE,
        },
    );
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
        build_message3::<128, _>(&mut handshake, 0, &mut SoftwareAes128).err(),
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
fn forged_and_foreign_frames_change_nothing() {
    let mut handshake = awaiting_message4();
    assert_eq!(
        receive(&mut handshake, &forged(&signed_message4(REPLAY + 1))),
        Ok(RsnApEapol::None)
    );
    let genuine = signed_message4(REPLAY + 1);
    for (interface, peer, error) in [
        (RsnInterface::Station, PEER, RsnStateError::WrongInterface),
        (RsnInterface::AccessPoint, AP, RsnStateError::WrongPeer),
    ] {
        let foreign =
            OwnedEapolFrame::<512>::try_copy(interface, Eui48::new(peer), genuine.as_bytes())
                .unwrap();
        assert_eq!(
            receive(&mut handshake, &foreign),
            Err(RsnApError::Rejected(error))
        );
    }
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
            ANONCE,
            pmk().bind_association_security_ies(&STATION_RSN),
        )
        .unwrap();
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

#[test]
fn a_zero_nonce_starts_no_handshake() {
    assert_eq!(
        RsnApHandshake::new(
            RsnApSuite::Psk,
            Eui48::new(AP),
            Eui48::new(PEER),
            Nonce::ZERO,
            pmk().bind_association_security_ies(&STATION_RSN),
        )
        .err(),
        Some(RsnStateError::ZeroNonce)
    );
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
