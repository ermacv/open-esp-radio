use super::*;
use crate::announced::AnnouncedParameters;
use crate::bip::BipPacketNumber;
use crate::test_engine::software;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::bip::BigtkKeyId;
use oer_protocols_ieee80211_wire::element::ElementId;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;

/// The negotiated group management cipher of an association that protects
/// its management frames.
const BIP: Option<oer_protocols_ieee80211_wire::security::GroupManagementCipher> =
    Some(oer_protocols_ieee80211_wire::security::GroupManagementCipher::BipCmac128);
use crate::EapolKeyMessage;

fn rsn_ie() -> [u8; 22] {
    let mut bytes = [0; 22];
    bytes[0] = ElementId::RSN.value();
    bytes[1] = 20;
    bytes
}

fn association_ies() -> OwnedAssociationSecurityIes<22> {
    OwnedAssociationSecurityIes::try_copy(&rsn_ie(), &[]).unwrap()
}

#[test]
fn contiguous_association_security_ies_retain_exact_rsn_and_rsnxe() {
    let rsn = rsn_ie();
    let rsnxe = [ElementId::RSNX.value(), 2, 0x20, 0x00];
    let mut bytes = [0_u8; 26];
    bytes[..22].copy_from_slice(&rsn);
    bytes[22..].copy_from_slice(&rsnxe);
    let owned = OwnedAssociationSecurityIes::<128>::try_copy_bytes(&bytes).unwrap();
    assert_eq!(owned.as_bytes(), &bytes);
    assert_eq!((owned.rsn_ie(), owned.rsnxe()), (&rsn[..], &rsnxe[..]));

    bytes[23] = 3;
    assert_eq!(
        OwnedAssociationSecurityIes::<128>::try_copy_bytes(&bytes),
        Err(RsnFrameError::InvalidRsnxe)
    );
}

#[test]
fn gtk_key_data_round_trips_with_key_wrap_padding() {
    let rsn = rsn_ie();
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(2).unwrap(),
        &[0x5a; 16],
    );
    let data =
        RsnPlainKeyData::<64>::build([&rsn[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    assert_eq!(data.as_bytes().len() % 8, 0);
    let parsed = parse_gtk_key_data(
        data.as_bytes(),
        AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &[],
        },
        None,
        &mut software(),
    )
    .map(|keys| keys.gtk)
    .unwrap();
    assert_eq!(parsed.key_id().get(), 2);
    assert_eq!(parsed.key().as_bytes(), &[0x5a; 16]);
}

#[test]
fn protected_key_data_carries_the_rsnxe_and_an_igtk_the_station_reads() {
    let rsn = rsn_ie();
    let rsnxe = [ElementId::RSNX.value(), 1, 0x20];
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[0x5a; 16],
    );
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([1, 0, 0, 0, 0, 0]),
        &[0x6b; 16],
    );
    let data = RsnPlainKeyData::<96>::build(
        [&rsn[..], &rsnxe, &[]],
        &gtk,
        Some(&igtk),
        PersonalTransition::Unsaid,
    )
    .unwrap();
    assert_eq!(data.as_bytes().len() % 8, 0);
    let keys = parse_gtk_key_data(
        data.as_bytes(),
        AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &rsnxe,
        },
        BIP,
        &mut software(),
    )
    .unwrap();
    assert_eq!(keys.gtk.key().as_bytes(), &[0x5a; 16]);
    let parsed = keys.igtk.unwrap();
    assert_eq!(
        parsed.key_id(),
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four
    );
    assert_eq!(
        parsed.packet_number(),
        BipPacketNumber::from_bytes([1, 0, 0, 0, 0, 0])
    );
    assert_eq!(parsed.key().as_bytes(), &[0x6b; 16]);
}

/// A KDE of `selector` (its OUI and Data Type) with `octets` of data.
fn kde(selector: [u8; 4], octets: usize) -> std::vec::Vec<u8> {
    let length = u8::try_from(4 + octets).unwrap();
    let mut kde = std::vec![ElementId::VENDOR_SPECIFIC.value(), length];
    kde.extend(selector);
    kde.extend(std::iter::repeat_n(0xa5, octets));
    kde
}

/// What a station meets in Key Data and does not understand: a WIGTK KDE (IEEE Std 802.11-2024, 12.7.2,
/// Table 12-10), a KDE of a Data Type that is reserved, the Wi-Fi Alliance's Transition Disable KDE (WPA3 Specification 4.0, 9.3,
/// Table 5), another vendor's element, and an element no edition named.
fn not_understood() -> [std::vec::Vec<u8>; 5] {
    [
        kde([0x00, 0x0f, 0xac, 15], 24),
        kde([0x00, 0x0f, 0xac, 0xf0], 3),
        kde([0x50, 0x6f, 0x9a, 0x20], 1),
        std::vec![ElementId::VENDOR_SPECIFIC.value(), 2, 0x12, 0x34],
        std::vec![0xf3, 3, 1, 2, 3],
    ]
}

/// The elements of a Key Data body that `build` made, its padding left out.
fn elements(body: &[u8]) -> std::vec::Vec<std::vec::Vec<u8>> {
    oer_protocols_ieee80211_wire::eapol::KeyDataElements::new(body)
        .map(|element| element.unwrap().to_vec())
        .collect()
}

/// A station passes over what it does not understand, wherever that stands (IEEE Std
/// 802.11-2024, 12.7.2), in Message 3 and in Group Message 1, and refuses what it has to all the
/// same.
#[test]
fn key_data_that_is_not_understood_is_passed_over() {
    let rsn = rsn_ie();
    let rsnxe = [ElementId::RSNX.value(), 1, 0x20];
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[0x5a; 16],
    );
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([1, 0, 0, 0, 0, 0]),
        &[0x6b; 16],
    );
    let built = RsnPlainKeyData::<96>::build(
        [&rsn[..], &rsnxe, &[]],
        &gtk,
        Some(&igtk),
        PersonalTransition::Unsaid,
    )
    .unwrap();
    let known = elements(built.as_bytes());
    let message3 = |body: &[u8]| {
        parse_gtk_key_data(
            body,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &rsnxe,
            },
            BIP,
            &mut software(),
        )
    };
    for foreign in not_understood() {
        for place in 0..=known.len() {
            let mut body = known.clone();
            body.insert(place, foreign.clone());
            let keys = message3(&body.concat()).unwrap();
            assert_eq!(
                keys.gtk.key().as_bytes(),
                &[0x5a; 16],
                "{foreign:02x?} {place}"
            );
            assert_eq!(keys.igtk.unwrap().key().as_bytes(), &[0x6b; 16]);
        }
        // Group Message 1 has the two KDEs alone, the third and the fourth of them.
        let rekey = [&foreign, &known[2], &foreign, &known[3]].map(Clone::clone);
        let keys = parse_group_gtk_key_data(&rekey.concat(), BIP).unwrap();
        assert_eq!(keys.gtk.key().as_bytes(), &[0x5a; 16]);
        assert!(keys.igtk.is_some());

        let refused = |body: &[&std::vec::Vec<u8>]| {
            let body = body.iter().flat_map(|element| element.iter().copied());
            message3(&body.collect::<std::vec::Vec<_>>()).err()
        };
        let [rsn, rsnxe, gtk, igtk] = &known[..] else {
            panic!("the body has four elements");
        };
        assert_eq!(
            refused(&[rsn, rsnxe, &foreign, igtk]),
            Some(KeyDataUnread::Frame(RsnFrameError::MissingGtk))
        );
        assert_eq!(
            refused(&[rsn, rsnxe, gtk, &foreign]),
            Some(KeyDataUnread::Frame(RsnFrameError::MissingIgtk))
        );
        assert_eq!(
            refused(&[rsn, rsnxe, gtk, &foreign, gtk, igtk]),
            Some(KeyDataUnread::Frame(RsnFrameError::DuplicateGtk))
        );
        assert_eq!(
            refused(&[rsn, &foreign, gtk, igtk]),
            Some(KeyDataUnread::Frame(RsnFrameError::MissingRsnxe))
        );
    }
}

#[test]
fn builders_produce_classified_m1_to_m4() {
    let rsn = rsn_ie();
    let m1 = RsnTxFrame::<128>::message1(
        crate::Akm::Psk,
        Eui48::new([2; 6]),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(7),
        oer_protocols_ieee80211_wire::eapol::Nonce::new([3; 32]),
    )
    .unwrap();
    let m2 = RsnTxFrame::<128>::message2_with_security_ies(
        crate::Akm::Psk,
        Eui48::new([1; 6]),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(7),
        oer_protocols_ieee80211_wire::eapol::Nonce::new([4; 32]),
        crate::frames::SecureBit::Clear,
        &OwnedAssociationSecurityIes::<64>::try_copy(&rsn, &[]).unwrap(),
    )
    .unwrap();
    let m3 = RsnTxFrame::<128>::message3(
        crate::Akm::Psk,
        Eui48::new([2; 6]),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(8),
        oer_protocols_ieee80211_wire::eapol::Nonce::new([3; 32]),
        [5; 8],
        &[6; 24],
    )
    .unwrap();
    let m4 = RsnTxFrame::<128>::message4(
        crate::Akm::Psk,
        Eui48::new([1; 6]),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(8),
    )
    .unwrap();
    assert_eq!(
        m1.key_frame().unwrap().message(),
        EapolKeyMessage::PairwiseMessage1
    );
    assert_eq!(
        m2.key_frame().unwrap().message(),
        EapolKeyMessage::PairwiseMessage2
    );
    assert_eq!(
        m3.key_frame().unwrap().message(),
        EapolKeyMessage::PairwiseMessage3
    );
    assert!(m3.key_frame().unwrap().key_info().encrypted_key_data());
    assert_eq!(
        m4.key_frame().unwrap().message(),
        EapolKeyMessage::PairwiseMessage4
    );
    assert_eq!(
        m1.key_frame().unwrap().key_length().value(),
        RSN_GTK_LEN as u16
    );
    assert_eq!(m2.key_frame().unwrap().key_length().value(), 0);
    assert_eq!(
        m3.key_frame().unwrap().key_length().value(),
        RSN_GTK_LEN as u16
    );
    assert_eq!(m4.key_frame().unwrap().key_length().value(), 0);
    assert_eq!(
        m1.key_frame().unwrap().protocol_version(),
        oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion::V2004
    );
    assert_eq!(
        m2.key_frame().unwrap().protocol_version(),
        oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion::V2001
    );
    assert_eq!(
        m3.key_frame().unwrap().protocol_version(),
        oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion::V2004
    );
    assert_eq!(
        m4.key_frame().unwrap().protocol_version(),
        oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion::V2001
    );
}

#[test]
fn message2_is_bound_to_its_peer_nonce_and_association_ies() {
    let security_ies = association_ies();
    let m2 = RsnTxFrame::<128>::message2_with_security_ies(
        crate::Akm::Psk,
        Eui48::new([2; 6]),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(7),
        oer_protocols_ieee80211_wire::eapol::Nonce::new([3; 32]),
        crate::frames::SecureBit::Clear,
        &security_ies,
    )
    .unwrap();
    assert_eq!(m2.peer(), Eui48::new([2; 6]));
    let key = m2.key_frame().unwrap();
    assert_eq!(
        key.nonce(),
        oer_protocols_ieee80211_wire::eapol::Nonce::new([3; 32])
    );
    assert_eq!(key.replay_counter().get(), 7);
    assert_eq!(key.key_data(), security_ies.as_bytes());
}

#[test]
fn parser_rejects_changed_rsn_ie_and_duplicate_gtk() {
    let rsn = rsn_ie();
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[7; 16],
    );
    let data =
        RsnPlainKeyData::<64>::build([&rsn[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    let mut other = [0; 22];
    other[0] = ElementId::RSN.value();
    other[1] = 20;
    other[2] = 1;
    assert_eq!(
        parse_gtk_key_data(
            data.as_bytes(),
            AnnouncedParameters::Plain {
                rsn_ie: &other,
                rsnxe: &[]
            },
            None,
            &mut software()
        )
        .map(|keys| keys.gtk)
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::RsnIeMismatch))
    );

    let mut duplicate = [0; 70];
    let source = data.as_bytes();
    duplicate[..46].copy_from_slice(&source[..46]);
    duplicate[46..70].copy_from_slice(&source[22..46]);
    assert_eq!(
        parse_gtk_key_data(
            &duplicate,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            None,
            &mut software()
        )
        .map(|keys| keys.gtk)
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::DuplicateGtk))
    );
}

#[test]
fn an_rsnxe_that_is_not_the_access_points_is_refused() {
    let rsn = rsn_ie();
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[7; 16],
    );
    let data =
        RsnPlainKeyData::<64>::build([&rsn[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    let rsnxe = [ElementId::RSNX.value(), 2, 0x20, 0x00];
    let mut with_rsnxe = [0; 64];
    let source = data.as_bytes();
    with_rsnxe[..22].copy_from_slice(&source[..22]);
    with_rsnxe[22..26].copy_from_slice(&rsnxe);
    with_rsnxe[26..50].copy_from_slice(&source[22..46]);
    with_rsnxe[50] = ElementId::VENDOR_SPECIFIC.value();

    let parsed = parse_gtk_key_data(
        &with_rsnxe,
        AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &rsnxe,
        },
        None,
        &mut software(),
    )
    .map(|keys| keys.gtk)
    .unwrap();
    assert_eq!(parsed.key_id().get(), 1);
    assert_eq!(parsed.key().as_bytes(), &[7; 16]);

    assert_eq!(
        parse_gtk_key_data(
            &with_rsnxe,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            None,
            &mut software()
        )
        .map(|keys| keys.gtk)
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::UnexpectedRsnxe))
    );
    assert_eq!(
        parse_gtk_key_data(
            source,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &rsnxe
            },
            None,
            &mut software()
        )
        .map(|keys| keys.gtk)
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::MissingRsnxe))
    );

    let changed = [ElementId::RSNX.value(), 2, 0x21, 0x00];
    assert_eq!(
        parse_gtk_key_data(
            &with_rsnxe,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &changed
            },
            None,
            &mut software()
        )
        .map(|keys| keys.gtk)
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::RsnxeMismatch))
    );
}

fn igtk_kde(key_id: u16) -> [u8; 30] {
    let mut kde = [0; 30];
    kde[0] = 0xdd;
    kde[1] = 28;
    kde[2..5].copy_from_slice(&[0x00, 0x0f, 0xac]);
    kde[5] = 9;
    kde[6..8].copy_from_slice(&key_id.to_le_bytes());
    kde[8..14].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    kde[14..30].copy_from_slice(&[0x77; 16]);
    kde
}

#[test]
fn protected_management_requires_exactly_one_igtk_beside_the_gtk() {
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[0x55; 16],
    );
    let rsn = rsn_ie();
    let data =
        RsnPlainKeyData::<96>::build([&rsn[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    let mut with_igtk = std::vec::Vec::from(&data.as_bytes()[..&rsn.len() + 24]);
    with_igtk.extend_from_slice(&igtk_kde(4));

    let keys = parse_gtk_key_data(
        &with_igtk,
        AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &[],
        },
        BIP,
        &mut software(),
    )
    .unwrap();
    assert_eq!(keys.gtk.key_id().get(), 1);
    let igtk = keys.igtk.expect("IGTK KDE");
    assert_eq!(
        igtk.key_id(),
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four
    );
    assert_eq!(
        igtk.packet_number(),
        BipPacketNumber::from_bytes([1, 2, 3, 4, 5, 6])
    );
    assert_eq!(igtk.key().as_bytes(), &[0x77; 16]);

    assert_eq!(
        parse_gtk_key_data(
            &with_igtk,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            None,
            &mut software()
        )
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::UnexpectedIgtk))
    );
    assert_eq!(
        parse_gtk_key_data(
            data.as_bytes(),
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            BIP,
            &mut software()
        )
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::MissingIgtk))
    );
    let mut duplicate = with_igtk.clone();
    duplicate.extend_from_slice(&igtk_kde(5));
    assert_eq!(
        parse_gtk_key_data(
            &duplicate,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            BIP,
            &mut software()
        )
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::DuplicateIgtk))
    );
    let mut wrong_id = std::vec::Vec::from(&data.as_bytes()[..&rsn.len() + 24]);
    wrong_id.extend_from_slice(&igtk_kde(1));
    assert_eq!(
        parse_gtk_key_data(
            &wrong_id,
            AnnouncedParameters::Plain {
                rsn_ie: &rsn,
                rsnxe: &[]
            },
            BIP,
            &mut software()
        )
        .err(),
        Some(KeyDataUnread::Frame(RsnFrameError::InvalidKeyId))
    );
}

#[test]
fn a_group_rekey_carries_the_igtk_of_a_protected_association() {
    let mut body = std::vec::Vec::new();
    body.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 1, 2, 0]);
    body.extend_from_slice(&[0x66; 16]);
    body.extend_from_slice(&igtk_kde(5));
    let keys = parse_group_gtk_key_data(&body, BIP).unwrap();
    assert_eq!(keys.gtk.key_id().get(), 2);
    assert_eq!(
        keys.igtk.unwrap().key_id(),
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Five
    );
    assert_eq!(
        parse_group_gtk_key_data(&body, None).err(),
        Some(RsnFrameError::UnexpectedIgtk)
    );
}

/// A GTK and an IGTK erase their keys and the IGTK its IPN, as their arrays
/// were; a second owner of an IGTK is a copy erased on its own.
#[test]
fn group_key_owners_erase_their_keys() {
    use zeroize::Zeroize;
    let mut gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[0x5a; 16],
    );
    let installed = gtk.install_key();
    gtk.zeroize();
    assert_eq!(gtk.key().as_bytes(), &[0; 16]);
    assert_eq!(installed.as_bytes(), &[0x5a; 16]);

    let mut igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([1, 2, 3, 4, 5, 6]),
        &[0x6b; 16],
    );
    igtk.zeroize();
    assert_eq!(igtk.key().as_bytes(), &[0; 16]);
}

/// What an access point says of its network stands in its Message 3 alone.
#[test]
fn message3_says_that_the_transition_is_over() {
    let rsn = rsn_ie();
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap(),
        &[7; 16],
    );
    for transition in [PersonalTransition::Unsaid, PersonalTransition::Over] {
        let data =
            RsnPlainKeyData::<96>::build([&rsn[..], &[], &[]], &gtk, None, transition).unwrap();
        assert!(data.as_bytes().len().is_multiple_of(8));
        let announced = AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &[],
        };
        let keys = parse_gtk_key_data(data.as_bytes(), announced, None, &mut software()).unwrap();
        assert_eq!(keys.transition, transition);
        assert_eq!(keys.gtk.key().as_bytes(), &[7; 16]);
        let keys = parse_group_gtk_key_data(data.as_bytes(), None).unwrap();
        assert_eq!(keys.transition, PersonalTransition::Unsaid);
    }
}

/// A BIGTK KDE is read where the association protects its management frames, and passed over where it does not
/// (IEEE Std 802.11-2024, 11.52). One that is doubled, of another length or of an IGTK's number is refused.
#[test]
fn a_key_of_beacons_is_read_beside_protected_management_frames_alone() {
    let known = |octets: &[u8]| {
        let gtk = [&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0][..], &[0x5a; 16]].concat();
        let igtk = [
            &[0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0][..],
            &[0x6b; 16],
        ];
        [gtk, igtk.concat(), octets.to_vec()].concat()
    };
    let bigtk = |id: u8| {
        [
            &[0xdd, 28, 0, 0x0f, 0xac, 14, id, 0, 5, 0, 0, 0, 0, 0][..],
            &[0x7c; 16],
        ]
        .concat()
    };
    for (id, is) in [(6, BigtkKeyId::Six), (7, BigtkKeyId::Seven)] {
        let keys = parse_group_gtk_key_data(&known(&bigtk(id)), BIP).unwrap();
        let key = keys.bigtk.unwrap();
        assert_eq!(key.key_id(), is);
        assert_eq!(
            key.packet_number(),
            BipPacketNumber::from_bytes([5, 0, 0, 0, 0, 0])
        );
        assert_eq!(key.key().as_bytes(), &[0x7c; 16]);
    }
    for (octets, why) in [
        (bigtk(4), RsnFrameError::InvalidKeyId),
        ([bigtk(6), bigtk(7)].concat(), RsnFrameError::DuplicateBigtk),
        (
            kde([0x00, 0x0f, 0xac, 14], 23),
            RsnFrameError::UnsupportedKeyData,
        ),
    ] {
        assert_eq!(
            parse_group_gtk_key_data(&known(&octets), BIP).err(),
            Some(why)
        );
    }
    let gtk_alone = [&known(&[])[..24], &bigtk(6)].concat();
    assert!(
        parse_group_gtk_key_data(&gtk_alone, None)
            .unwrap()
            .bigtk
            .is_none()
    );
}
