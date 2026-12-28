use super::*;
use crate::test_engine::{Unstopped, software};
use crate::{EapolKeyFrame, EapolKeyMessage, frames};
use oer_protocols_ieee80211_wire::eapol::EAPOL_KEY_PACKET_LEN;

#[test]
fn derives_known_ieee_pmk() {
    let pmk = { crate::test_engine::password_key(b"password", b"IEEE") };
    assert_eq!(
        pmk.0,
        [
            0xf4, 0x2c, 0x6f, 0xc5, 0x2d, 0xf0, 0xeb, 0xef, 0x9e, 0xbb, 0x4b, 0x90, 0xb3, 0x8a,
            0x5f, 0x90, 0x2e, 0x83, 0xfe, 0x1b, 0x13, 0x5a, 0x70, 0xe2, 0x3a, 0xed, 0x76, 0x2e,
            0x97, 0x10, 0xa1, 0x2e,
        ]
    );
}

#[test]
fn association_security_binding_commits_to_every_byte_and_the_pmk() {
    let pmk = Pmk::from_bytes([0x11; 32]);
    let other_pmk = Pmk::from_bytes([0x22; 32]);
    let association_security_ies = [0x30, 2, 1, 0, 0xf4, 1, 0x20];
    let binding = pmk
        .bind_association_security_ies(&association_security_ies, &mut software())
        .done();

    assert!(
        binding
            .matches(&pmk, &association_security_ies, &mut software())
            .done()
    );
    let mut changed = association_security_ies;
    changed[6] ^= 1;
    assert!(!binding.matches(&pmk, &changed, &mut software()).done());
    assert!(
        !binding
            .matches(&other_pmk, &association_security_ies, &mut software())
            .done()
    );
}

/// What a station adds to its Message 2 and we do not understand is passed over (IEEE Std
/// 802.11-2024, 12.7.2); its RSN element and RSNXE are the association's, once each and in
/// any order (IEEE Std 802.11-2024, 12.7.6.1).
#[test]
fn association_security_binding_passes_over_other_key_data() {
    const RSN: [u8; 4] = [0x30, 2, 1, 0];
    const RSNXE: [u8; 3] = [0xf4, 1, 0x20];
    const KDE: [u8; 9] = [0xdd, 7, 0x00, 0x0f, 0xac, 13, 1, 6, 0];
    const OTHER: [u8; 3] = [0xf3, 1, 9];
    let pmk = Pmk::from_bytes([0x11; 32]);
    let binding = pmk
        .bind_association_security_ies(&[&RSN[..], &RSNXE].concat(), &mut software())
        .done();
    let matches = |elements: &[&[u8]]| {
        binding
            .matches(&pmk, &elements.concat(), &mut software())
            .done()
    };

    assert!(matches(&[&RSN, &KDE, &RSNXE]));
    assert!(matches(&[&OTHER, &RSN, &RSNXE, &KDE]));
    assert!(!matches(&[&RSN, &KDE]), "without its RSNXE");
    assert!(!matches(&[&RSN, &RSNXE, &KDE, &RSNXE]), "one element twice");
    assert!(matches(&[&RSNXE, &KDE, &RSN]), "the other order");
    assert!(!matches(&[&RSN, &RSN, &RSNXE]), "one element twice");
    assert!(
        !matches(&[&RSN, &RSNXE, &[0xdd, 9, 0]]),
        "a length past the end"
    );
    assert!(!matches(&[&KDE]));
}

#[test]
fn association_security_binding_uses_its_domain_label() {
    // Expected value computed independently: HMAC-SHA1(PMK, label || u64be(len) || IEs)[..16].
    let pmk = Pmk::from_bytes([0x11; 32]);
    let association_security_ies = [0x30, 2, 1, 0, 0xf4, 1, 0x20];
    let binding = pmk
        .bind_association_security_ies(&association_security_ies, &mut software())
        .done();

    assert_eq!(
        RSN_ASSOCIATION_SECURITY_BINDING_LABEL,
        b"open-esp-radio AP association security IEs"
    );
    assert_eq!(
        binding.0,
        [
            0x99, 0x9e, 0xdf, 0xb6, 0x70, 0x1f, 0x68, 0x58, 0xf9, 0x34, 0x59, 0x53, 0xd5, 0x3e,
            0x59, 0x59,
        ]
    );
}

#[test]
fn derives_known_ptk_and_builds_message_2() {
    let pmk = Pmk(core::array::from_fn(|index| index as u8));
    let context = PtkContext {
        authenticator_address: Eui48::new([0x00, 0x11, 0x22, 0x33, 0x44, 0x55]),
        supplicant_address: Eui48::new([0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb]),
        authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce::new(core::array::from_fn(
            |index| index as u8 + 32,
        )),
        supplicant_nonce: oer_protocols_ieee80211_wire::eapol::Nonce::new(core::array::from_fn(
            |index| index as u8 + 64,
        )),
    };
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context, &mut software())
        .done();
    assert_eq!(
        [
            *ptk.kck().as_bytes(),
            *ptk.kek().as_bytes(),
            *ptk.temporal_key().as_bytes()
        ]
        .as_flattened(),
        [
            0x35, 0x07, 0x82, 0xa5, 0x49, 0x8c, 0x27, 0x32, 0x15, 0xbf, 0x37, 0x70, 0x79, 0xe3,
            0x65, 0x0f, 0x63, 0x13, 0xd9, 0x26, 0xdb, 0xe9, 0xed, 0x87, 0x53, 0xa6, 0x0f, 0x1b,
            0x6e, 0x62, 0x25, 0xea, 0x5c, 0xbe, 0xca, 0x83, 0xd7, 0xbb, 0xa7, 0x6c, 0x9e, 0x6d,
            0x02, 0xa8, 0x48, 0xd1, 0xe5, 0x5f,
        ]
    );
    let rsn = [
        0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
    ];
    let security_ies = frames::OwnedAssociationSecurityIes::<128>::try_copy_bytes(&rsn).unwrap();
    let message = frames::RsnTxFrame::<512>::message2_with_security_ies(
        crate::Akm::Psk,
        context.authenticator_address,
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(7),
        context.supplicant_nonce,
        crate::frames::SecureBit::Clear,
        &security_ies,
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let parsed = EapolKeyFrame::parse(message.as_bytes()).unwrap();
    assert_eq!(parsed.message(), EapolKeyMessage::PairwiseMessage2);
    assert_eq!(parsed.replay_counter().get(), 7);
    assert_eq!(parsed.nonce(), context.supplicant_nonce);
    assert_ne!(parsed.mic(), &[0; 16]);
    assert_eq!(parsed.key_data(), &rsn);

    let message4 = frames::RsnTxFrame::<512>::message4(
        crate::Akm::Psk,
        context.authenticator_address,
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(8),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let parsed4 = EapolKeyFrame::parse(message4.as_bytes()).unwrap();
    assert_eq!(
        parsed4.protocol_version(),
        oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion::V2001
    );
    assert_eq!(parsed4.message(), EapolKeyMessage::PairwiseMessage4);
    assert_eq!(parsed4.replay_counter().get(), 8);
    assert!(parsed4.check_mic(&ptk, &mut software()).is_ok());

    let mut changed = [0; EAPOL_KEY_PACKET_LEN];
    changed.copy_from_slice(message4.as_bytes());
    changed[17] ^= 1;
    assert_eq!(
        EapolKeyFrame::parse(&changed)
            .unwrap()
            .check_mic(&ptk, &mut software()),
        Err(crate::MicFailure::Mismatch)
    );
}

/// A PTK erases its KCK, KEK and temporal key, as its one array of the three
/// did; the connected keys it leaves erase theirs.
#[test]
fn a_ptk_and_its_connected_keys_erase_every_key_they_hold() {
    let context = PtkContext {
        authenticator_address: Eui48::new([2; 6]),
        supplicant_address: Eui48::new([4; 6]),
        authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce::new([6; 32]),
        supplicant_nonce: oer_protocols_ieee80211_wire::eapol::Nonce::new([8; 32]),
    };
    let ptk = Pmk([1; 32])
        .derive_ptk(crate::Akm::Psk, context, &mut software())
        .done();
    let mut erased = Pmk([1; 32])
        .derive_ptk(crate::Akm::Psk, context, &mut software())
        .done();
    erased.zeroize();
    assert_eq!(erased.kck().as_bytes(), &[0; 16]);
    assert_eq!(erased.kek().as_bytes(), &[0; 16]);
    assert_eq!(erased.temporal_key().as_bytes(), &[0; 16]);
    assert_ne!(ptk.kck().as_bytes(), &[0; 16]);

    let kck = *ptk.kck().as_bytes();
    let kek = *ptk.kek().as_bytes();
    let (mut confirmation, mut encryption) = ptk.connected_keys();
    assert_eq!(confirmation.kck().as_bytes(), &kck);
    assert_eq!(encryption.as_bytes(), &kek);
    confirmation.zeroize();
    encryption.zeroize();
    assert_eq!(confirmation.kck().as_bytes(), &[0; 16]);
    assert_eq!(encryption.as_bytes(), &[0; 16]);

    let mut pmk = Pmk([1; 32]);
    pmk.zeroize();
    assert_eq!(pmk.as_bytes(), &[0; 32]);
}

/// Every key that a role keeps between two steps erases itself as its owner lets it go: a role's own drop is all
/// of its take-down.
#[test]
fn every_key_of_a_role_is_erased_as_it_is_dropped() {
    fn erased_on_drop<T: ZeroizeOnDrop>() {}
    erased_on_drop::<Pmk>();
    erased_on_drop::<Ptk>();
    erased_on_drop::<Kck>();
    erased_on_drop::<Kek>();
    erased_on_drop::<AssociationSecurityBinding>();
    erased_on_drop::<crate::frames::RsnGtk>();
    erased_on_drop::<crate::frames::Igtk>();
    erased_on_drop::<crate::frames::RsnIgtk>();
}
