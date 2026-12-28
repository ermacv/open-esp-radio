//! The key-data unwrap runs in the step, over the composition's engine: no
//! ticket, no action, no wait.

use super::*;
use oer_protocols_ieee80211_testing_model::engines::software;

/// Message 3 with group key 1 and replay counter `counter`.
fn message3(ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk, counter: u64) -> Vec<u8> {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    let mut plain = Vec::from(RSN);
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
    plain.extend_from_slice(&[0x99; 16]);
    plain.extend_from_slice(&[0xdd, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message3 = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    eapol_frame(message3.as_bytes())
}

/// Group Message 1 of key `key_id` with replay counter `replay`, protected
/// under packet number `pn`; [`KeyData::Corrupt`] flips a bit of the wrapped
/// key data.
/// Whether a test frame's wrapped key data is as built or changed.
#[derive(Clone, Copy, PartialEq)]
enum KeyData {
    Intact,
    Corrupt,
}

fn group_message1_at(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    replay: u64,
    key_id: u8,
    pn: u64,
    key_data: KeyData,
) -> Vec<u8> {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    let mut plain = Vec::new();
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, key_id, 0x00]);
    plain.extend_from_slice(&[0x77; 16]);
    plain.extend_from_slice(&[0xdd, 0, 0, 0, 0, 0, 0, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let mut wrapped = wrapped.as_bytes().to_vec();
    if key_data == KeyData::Corrupt {
        wrapped[0] ^= 1;
    }
    let message = RsnTxFrame::<512>::group_message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
        [0; 8],
        &wrapped,
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    protected_received(eapol_frame(message.as_bytes()), pn)
}

#[test]
fn message3_key_data_is_unwrapped_in_the_step_that_takes_it() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let before = world.unwraps();
        // The receive and the actions it owes connect: nothing waits for an
        // engine or a later input.
        world.receive(at(33), &message3(&ptk, 2));
        assert_eq!(world.unwraps(), before + 1);
        assert!(world.station.is_connected());
    });
}

#[test]
fn a_group_rekey_unwraps_each_frame_in_its_step_and_answers_each() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.unwraps();
        let frames = world.frames.len();
        world.receive_verified(at(50), &group_message1_at(&ptk, 3, 2, 3, KeyData::Intact));
        world.run(at(50));
        world.receive_verified(at(51), &group_message1_at(&ptk, 4, 1, 4, KeyData::Intact));
        world.run(at(51));
        assert_eq!(world.unwraps(), before + 2);
        assert_eq!(world.frames.len(), frames + 2, "GM2 for each counter");
        assert!(world.station.is_connected());
    });
}

/// The MIC of a Group Message 1 verifies and its key data is none: it draws no answer and the link stays, and its
/// counter is used. What comes under it again is refused, whole as it may be, and the next one is answered.
fn brings_no_key(refuses: bool, first: KeyData) {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let frames = world.frames.len();
        let keys = world.groups();
        world.engines.aes.refuse = refuses;
        let none = world.deliver(
            at(50),
            &group_message1_at(&ptk, 3, 2, 3, first),
            verified_meta(),
        );
        world.engines.aes.refuse = false;
        assert!(matches!(
            none,
            Err(StaRxError::Security(
                RsnConnectedSupplicantError::KeyUnwrap(_)
            ))
        ));
        world.run(at(50));
        let again = group_message1_at(&ptk, 3, 2, 4, KeyData::Intact);
        assert_eq!(
            world.deliver(at(51), &again, verified_meta()),
            Err(StaRxError::Security(
                RsnConnectedSupplicantError::StaleReplayCounter
            ))
        );
        world.run(at(51));
        assert_eq!(world.frames.len(), frames, "no Group Message 2");
        assert_eq!(world.groups(), keys);
        assert!(world.station.is_connected());
        world.receive_verified(at(52), &group_message1_at(&ptk, 4, 2, 5, KeyData::Intact));
        assert_eq!(world.frames.len(), frames + 1);
        assert!(world.groups().contains(&(2, 0x77)));
    });
}

#[test]
fn key_data_that_is_none_draws_no_answer_and_uses_its_counter() {
    brings_no_key(false, KeyData::Corrupt);
}

#[test]
fn an_engine_that_refuses_the_unwrap_draws_no_answer_and_uses_the_counter() {
    brings_no_key(true, KeyData::Intact);
}

/// Octets behind the packet of Message 3, more than an EAPOL buffer has room
/// for, are ignored (IEEE Std 802.1X-2020, 11.4): the handshake ends.
#[test]
fn a_message3_with_octets_behind_it_connects_the_station() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<1>(mint);
        let mut padded = message3(&ptk, 2);
        padded.extend([0xa5; 450]);
        world.receive(at(33), &padded);
        assert!(world.station.is_connected());
    });
}
