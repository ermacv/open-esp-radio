//! The pairwise key renewed by a second four-way handshake.
use super::*;
use crate::test_engine::{Packet, Unstopped, software};

const NEW_ANONCE: Nonce = Nonce::new([14; 32]);
const NEW_SNONCE: Nonce = snonce(13);
const OTHER: Nonce = snonce(15);

/// The PTK of a handshake of these nonces.
fn ptk_of(authenticator_nonce: Nonce, supplicant_nonce: Nonce) -> Ptk {
    let context = PtkContext {
        authenticator_nonce,
        supplicant_nonce,
        ..context()
    };
    test_pmk()
        .derive_ptk(crate::Akm::Psk, context, &mut software())
        .done()
}

/// Message 1 of `nonce` under `replay`, its Secure bit as `secure`.
fn message1(replay: u64, nonce: Nonce, secure: crate::frames::SecureBit) -> Packet {
    let frame = RsnTxFrame::<512>::message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        ReplayCounter::new(replay),
        NEW_ANONCE,
    )
    .unwrap();
    let mut bytes = frame.as_bytes().to_vec();
    // The Key Nonce field, which the builder takes nonzero alone.
    bytes[17..49].copy_from_slice(nonce.octets());
    if secure == crate::frames::SecureBit::Set {
        bytes[5] |= 0x02;
    }
    Packet::of(&bytes)
}

/// Message 3 of `nonce` under `replay`, authenticated under `ptk`, with the
/// tests' group key and the RSN element `rsn`.
fn message3_with(replay: u64, nonce: Nonce, ptk: &Ptk, rsn: &[u8]) -> Packet {
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(2).unwrap(),
        &[0x5a; 16],
    );
    let plain =
        RsnPlainKeyData::<64>::build([rsn, &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    let wrapped = software_wrap(ptk.kek().as_bytes(), plain.as_bytes()).unwrap();
    let frame = RsnTxFrame::<512>::message3(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        ReplayCounter::new(replay),
        nonce,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    owned(&frame)
}

fn message3(replay: u64, nonce: Nonce, ptk: &Ptk) -> Packet {
    message3_with(replay, nonce, ptk, &RSN)
}

fn begin(
    connected: &mut RsnConnectedSupplicant,
    frame: &Packet,
    supplicant_nonce: Nonce,
) -> Result<RsnTxFrame<512>, RsnConnectedSupplicantError<Infallible>> {
    connected.on_message1(
        frame.key_frame(),
        &test_pmk(),
        drawn(supplicant_nonce),
        &mut software(),
    )?;
    Ok(written(&connected.message2().unwrap()))
}

/// The renewal a Message 3 gives, or why it gives none; a repeat gives
/// `None`.
fn renew(
    connected: &mut RsnConnectedSupplicant,
    frame: Packet,
) -> Result<Option<RsnPairwiseKeys>, RsnConnectedSupplicantError<Infallible>> {
    connected
        .on_message3(frame.key_frame(), b"ssid", &mut software())
        .map(|message3| match message3 {
            RsnConnectedMessage3::Renewed(renewal) => Some(renewal),
            RsnConnectedMessage3::Again(_) => None,
        })
}

fn refused<T>(
    result: Result<T, RsnConnectedSupplicantError<Infallible>>,
) -> RsnConnectedSupplicantError<Infallible> {
    match result {
        Ok(_) => panic!("it is refused"),
        Err(error) => error,
    }
}

const CLEAR: crate::frames::SecureBit = crate::frames::SecureBit::Clear;

/// The second handshake gives a key of the new nonces, its Message 4 under the
/// new KCK; from its Message 3 on the supplicant takes what the new PTK
/// authenticates, and nothing of the old one's.
#[test]
fn a_second_handshake_gives_the_new_key_and_the_supplicant_follows_it() {
    let (mut connected, _, old) = completed_connected();
    let message2 = begin(&mut connected, &message1(3, NEW_ANONCE, CLEAR), NEW_SNONCE).unwrap();
    let key = message2.key_frame().unwrap();
    assert_eq!(key.message(), crate::EapolKeyMessage::PairwiseMessage2);
    assert_eq!(key.replay_counter(), ReplayCounter::new(3));
    assert_eq!(key.nonce(), NEW_SNONCE);
    let new = ptk_of(NEW_ANONCE, NEW_SNONCE);
    assert!(key.check_mic(&new, &mut software()).is_ok());

    let renewal = renew(&mut connected, message3(4, NEW_ANONCE, &new))
        .unwrap()
        .unwrap();
    assert_eq!(renewal.pairwise.kind(), RsnKeyKind::Pairwise);
    assert_eq!(
        renewal.pairwise.key().as_bytes(),
        new.temporal_key().as_bytes()
    );
    assert_ne!(
        renewal.pairwise.key().as_bytes(),
        old.temporal_key().as_bytes()
    );
    assert_eq!(renewal.group.group().key().as_bytes(), &[0x5a; 16]);
    assert!(connected.message2().is_none());
    let message4 = written(&connected.answer(renewal.group.response()));
    let message4 = message4.key_frame().unwrap();
    assert_eq!(message4.message(), crate::EapolKeyMessage::PairwiseMessage4);
    assert_eq!(message4.replay_counter(), ReplayCounter::new(4));
    assert!(message4.check_mic(&new, &mut software()).is_ok());

    // The same Message 3 again is dropped.
    let again = message3(4, NEW_ANONCE, &new);
    assert_eq!(
        refused(renew(&mut connected, again)),
        RsnConnectedSupplicantError::StaleReplayCounter
    );

    let group = |ptk: &Ptk, replay| {
        let data = group_key_data(ptk);
        let frame = RsnTxFrame::<512>::group_message1(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            ReplayCounter::new(replay),
            [0; 8],
            data.as_bytes(),
        )
        .unwrap()
        .authenticate(ptk, &mut software())
        .unwrap();
        owned(&frame)
    };
    assert!(matches!(
        group_message1(&mut connected, group(&old, 5)),
        Err(RsnConnectedSupplicantError::InvalidMic)
    ));
    assert!(group_message1(&mut connected, group(&new, 5)).is_ok());
}

/// Until the new Message 3 the keys in use stay in use: the completed handshake's Message 3
/// again, under a larger counter, is answered under the old PTK, and a forged Message 3 changes
/// nothing.
#[test]
fn a_renewal_begun_leaves_the_old_keys_in_use() {
    let (mut connected, completed, old) = completed_connected();
    begin(&mut connected, &message1(3, NEW_ANONCE, CLEAR), NEW_SNONCE).unwrap();
    let again = resign_eapol_key_variant(&completed, &old, Mic::Resigned, |bytes| {
        bytes[9..17].copy_from_slice(&4_u64.to_be_bytes());
    });
    let Ok(RsnConnectedMessage3::Again(request)) =
        connected.on_message3(again.key_frame(), b"ssid", &mut software())
    else {
        panic!("the completed Message 3 is still the one completed");
    };
    let message4 = written(&connected.answer(request.response()));
    let key = message4.key_frame().unwrap();
    assert!(key.check_mic(&old, &mut software()).is_ok());

    // Forged: under the PTK of another SNonce.
    let forged = message3(5, NEW_ANONCE, &ptk_of(NEW_ANONCE, OTHER));
    assert_eq!(
        refused(renew(&mut connected, forged)),
        RsnConnectedSupplicantError::Renewal(RsnStateError::InvalidMic)
    );
    assert_eq!(connected.replay_counter(), ReplayCounter::new(4));
    let new = ptk_of(NEW_ANONCE, NEW_SNONCE);
    assert!(
        renew(&mut connected, message3(5, NEW_ANONCE, &new))
            .unwrap()
            .is_some()
    );
    assert_eq!(connected.replay_counter(), ReplayCounter::new(5));
}

/// One renewal has the nonce it began with, whatever nonce the caller has ready: a Message 1
/// that comes again, under the same counter or a larger one, is answered under it, so the
/// answer to the first is as good to the authenticator as the answer to the last. Another ANonce
/// is another key of the same nonce, and the handshake it began alone goes on. No Message 1 sets a
/// floor: a lower counter than the last one's is answered too, above the last verified. The next
/// renewal has its own.
#[test]
fn a_renewal_has_one_nonce_until_its_message_3() {
    let (mut connected, _, _) = completed_connected();
    let first = begin(&mut connected, &message1(3, NEW_ANONCE, CLEAR), NEW_SNONCE).unwrap();
    let again = begin(&mut connected, &message1(3, NEW_ANONCE, CLEAR), OTHER).unwrap();
    assert_eq!(first, again);
    let counted = begin(&mut connected, &message1(4, NEW_ANONCE, CLEAR), OTHER).unwrap();
    assert_eq!(counted.key_frame().unwrap().nonce(), NEW_SNONCE);
    let anew = begin(&mut connected, &message1(5, OTHER, CLEAR), OTHER).unwrap();
    assert_eq!(anew.key_frame().unwrap().nonce(), NEW_SNONCE);
    begin(&mut connected, &message1(u64::MAX, OTHER, CLEAR), OTHER).unwrap();
    let lower = begin(&mut connected, &message1(3, OTHER, CLEAR), OTHER).unwrap();
    assert_eq!(
        lower.key_frame().unwrap().replay_counter(),
        ReplayCounter::new(3)
    );
    // The abandoned handshake's Message 3 is nobody's.
    let abandoned = message3(6, NEW_ANONCE, &ptk_of(NEW_ANONCE, NEW_SNONCE));
    assert_eq!(
        refused(renew(&mut connected, abandoned)),
        RsnConnectedSupplicantError::AuthenticatorNonceMismatch
    );
    let renewed = renew(
        &mut connected,
        message3(6, OTHER, &ptk_of(OTHER, NEW_SNONCE)),
    );
    assert!(renewed.unwrap().is_some());
    let next = begin(&mut connected, &message1(7, NEW_ANONCE, CLEAR), OTHER).unwrap();
    assert_eq!(next.key_frame().unwrap().nonce(), OTHER);
}

/// A Message 1 is refused under a counter used before and without a nonce; neither begins a renewal.
#[test]
fn a_message_1_of_a_used_counter_or_without_a_nonce_begins_nothing() {
    let (mut connected, _, _) = completed_connected();
    let zero = Nonce::new([0; 32]);
    for (replay, anonce, reason) in [
        (1, NEW_ANONCE, RsnStateError::StaleReplayCounter),
        (2, NEW_ANONCE, RsnStateError::StaleReplayCounter),
        (3, zero, RsnStateError::ZeroNonce),
    ] {
        assert_eq!(
            refused(begin(
                &mut connected,
                &message1(replay, anonce, CLEAR),
                NEW_SNONCE
            )),
            RsnConnectedSupplicantError::Renewal(reason)
        );
    }
    assert!(matches!(connected.renewal, Renewal::None));
}

/// A renewal's Message 1 may have the Secure bit set; Message 2 repeats it.
#[test]
fn message_2_repeats_the_secure_bit_of_message_1() {
    for secure in [CLEAR, crate::frames::SecureBit::Set] {
        let (mut connected, _, _) = completed_connected();
        let message2 = begin(&mut connected, &message1(3, NEW_ANONCE, secure), NEW_SNONCE).unwrap();
        let information = message2.key_frame().unwrap().key_info();
        assert_eq!(crate::frames::SecureBit::of(information), secure);
        assert!(information.mic());
    }
}

/// An authentic Message 3 whose elements are not the access point's ends the
/// association (IEEE Std 802.11-2024, 12.7.6.4, a)).
#[test]
fn a_renewal_with_other_elements_ends() {
    let (mut connected, _, _) = completed_connected();
    begin(&mut connected, &message1(3, NEW_ANONCE, CLEAR), NEW_SNONCE).unwrap();
    let mut rsn = RSN;
    rsn[20] ^= 0x01;
    let new = ptk_of(NEW_ANONCE, NEW_SNONCE);
    assert_eq!(
        refused(renew(
            &mut connected,
            message3_with(4, NEW_ANONCE, &new, &rsn)
        )),
        RsnConnectedSupplicantError::RenewalEnded(RsnStaEnd::KeyData(RsnFrameError::RsnIeMismatch))
    );
}

/// A renewal of the key names the network as the first handshake does.
#[test]
fn a_renewal_that_names_another_network_ends() {
    for (name, connects) in [(&b"\0\x04ssid"[..], true), (b"\0\x04SSID", false)] {
        let (mut connected, _, _) = completed_connected();
        let own = [&RSN[..], &NAMED].concat();
        connected.association.association_security_ies =
            OwnedAssociationSecurityIes::try_copy_bytes(&own).unwrap();
        begin(
            &mut connected,
            &message1(3, NEW_ANONCE, crate::frames::SecureBit::Set),
            NEW_SNONCE,
        )
        .unwrap();
        let new = ptk_of(NEW_ANONCE, NEW_SNONCE);
        let plain = plain_with(&[], &[name]);
        let wrapped = software_wrap(new.kek().as_bytes(), &plain).unwrap();
        let frame = RsnTxFrame::<512>::message3(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            ReplayCounter::new(4),
            NEW_ANONCE,
            [0; 8],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&new, &mut software())
        .unwrap();
        assert_eq!(renew(&mut connected, owned(&frame)).is_ok(), connects);
    }
}
