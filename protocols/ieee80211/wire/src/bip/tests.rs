use super::*;

/// The highest IPN: six octets.
const HIGHEST: u64 = (1 << 48) - 1;

fn ipn(value: u64) -> oer_portable_values_bounded::bits::U64<48> {
    oer_portable_values_bounded::bits::U64::new(value).unwrap()
}

/// A group Deauthentication to the broadcast address from 02:..:01 with
/// Retry, Power Management and More Data set and a two-octet reason.
fn deauthentication() -> [u8; 26 + MANAGEMENT_MIC_ELEMENT_LEN] {
    let mut frame = [0; 26 + MANAGEMENT_MIC_ELEMENT_LEN];
    frame[..2].copy_from_slice(&[0xc0, 0x38]);
    frame[4..10].copy_from_slice(&[0xff; 6]);
    frame[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[24..26].copy_from_slice(&[7, 0]);
    frame
}

#[test]
fn an_appended_element_has_the_reference_layout_and_parses_back() {
    let mut frame = deauthentication();
    let protection =
        BipProtection::append(&mut frame, IgtkKeyId::Four, ipn(0x0102_0304_0506)).unwrap();
    let [aad, front, body, element, zero] = protection.mic_input();
    assert!(front.is_empty(), "the body is covered as it is");
    let mut expected_aad = std::vec![0xc0, 0x00];
    expected_aad.extend_from_slice(&[0xff; 6]);
    expected_aad.extend_from_slice(&[2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 1]);
    assert_eq!(aad, expected_aad);
    assert_eq!(body, &[7, 0]);
    assert_eq!(element, &[76, 16, 4, 0, 6, 5, 4, 3, 2, 1]);
    assert_eq!(zero, &[0; 8]);
    protection.finish(&[0xa5; 8]);
    assert_eq!(&frame[26 + 10..], &[0xa5; 8]);

    let parsed = BipFrame::parse(&frame).unwrap();
    assert_eq!(
        (parsed.key_id().key_id(), parsed.packet_number().get()),
        (4, 0x0102_0304_0506)
    );
    assert_eq!(parsed.mic(), &[0xa5; 8]);
    let [aad, front, body, element, zero] = parsed.mic_input();
    assert!(front.is_empty());
    assert_eq!(aad, expected_aad);
    assert_eq!(
        (body, element, zero),
        (&[7, 0][..], &frame[26..36], &[0; 8][..])
    );
}

#[test]
fn a_frame_without_its_element_or_room_is_refused_and_untouched() {
    let mut frame = deauthentication();
    assert_eq!(
        BipFrame::parse(&frame).err(),
        Some(BipFormatError::MissingManagementMic)
    );
    assert_eq!(
        BipFrame::parse(&frame[..23 + MANAGEMENT_MIC_ELEMENT_LEN]).err(),
        Some(BipFormatError::Truncated)
    );
    let before = frame;
    assert_eq!(
        BipProtection::append(&mut frame[..41], IgtkKeyId::Four, ipn(1)).err(),
        Some(BipFormatError::Truncated)
    );
    assert_eq!(
        BipProtection::append(&mut [], IgtkKeyId::Four, ipn(1)).err(),
        Some(BipFormatError::Truncated)
    );
    assert_eq!(frame, before);
}

#[test]
fn a_data_frame_or_another_version_with_a_valid_element_is_refused() {
    let mut protected = deauthentication();
    BipProtection::append(&mut protected, IgtkKeyId::Four, ipn(1))
        .unwrap()
        .finish(&[0xa5; 8]);
    assert!(BipFrame::parse(&protected).is_ok());
    for (byte, value) in [(0, 0x08), (0, 0x88), (0, 0xc1), (0, 0xc4)] {
        let mut frame = protected;
        frame[byte] = value;
        assert_eq!(
            BipFrame::parse(&frame).err(),
            Some(BipFormatError::NotManagement),
            "{value:#04x}"
        );
        let before = frame;
        assert_eq!(
            BipProtection::append(&mut frame, IgtkKeyId::Four, ipn(1)).err(),
            Some(BipFormatError::NotManagement)
        );
        assert_eq!(frame, before);
    }
}

/// The highest IPN is written and read whole.
#[test]
fn the_highest_ipn_round_trips() {
    let mut frame = [0_u8; 26 + MANAGEMENT_MIC_ELEMENT_LEN];
    frame[..26].copy_from_slice(&deauthentication()[..26]);
    let protection = BipProtection::append(&mut frame, IgtkKeyId::Four, ipn(HIGHEST)).unwrap();
    protection.finish(&[0; BIP_MIC_LEN]);
    assert_eq!(
        BipFrame::parse(&frame).unwrap().packet_number().get(),
        HIGHEST
    );
    assert_eq!(ipn_from_bytes([0xff; IPN_LEN]).get(), HIGHEST);
    assert_eq!(
        ipn_to_bytes(ipn_from_bytes([1, 2, 3, 4, 5, 6])),
        [1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn an_igtk_is_named_four_or_five_and_by_no_other_field() {
    for value in 0..=u16::MAX {
        let field = KeyIdField::from_bytes(value.to_le_bytes());
        let key_id = IgtkKeyId::from_field(field);
        assert_eq!(key_id.is_some(), matches!(value, 4 | 5));
        if let Some(key_id) = key_id {
            assert_eq!(key_id.field(), field);
        }
    }
}

/// The element's identifier and its length each refuse a frame alone.
#[test]
fn an_element_of_another_identifier_or_length_is_no_management_mic() {
    for (octet, value) in [(26, 75), (27, 15)] {
        let mut frame = deauthentication();
        BipProtection::append(&mut frame, IgtkKeyId::Four, ipn(1))
            .unwrap()
            .finish(&[0; 8]);
        frame[octet] = value;
        assert_eq!(
            BipFrame::parse(&frame).err(),
            Some(BipFormatError::MissingManagementMic)
        );
    }
}

/// The MIC of a beacon covers zeroes for its Timestamp, so the access point may write that behind it.
#[test]
fn a_beacon_is_covered_without_its_timestamp() {
    let mut frame = deauthentication().to_vec();
    (frame[0], frame[1]) = (0x80, 0);
    let body = frame.len() - MANAGEMENT_MIC_ELEMENT_LEN - 2;
    frame.splice(body..body, [0xab; 8]);
    let covered = |frame: &mut [u8]| {
        let protection = BipProtection::append(frame, BigtkKeyId::Seven, ipn(1)).unwrap();
        let sent = protection.mic_input().concat();
        assert_eq!(BipFrame::parse(frame).unwrap().mic_input().concat(), sent);
        sent
    };
    let one = covered(&mut frame);
    assert_eq!(one[20..30], [0, 0, 0, 0, 0, 0, 0, 0, 7, 0]);
    frame[body..body + 8].fill(0x11);
    assert_eq!(covered(&mut frame), one);
    frame[body + 8] ^= 1;
    assert_ne!(covered(&mut frame), one);
    // One that is too short for a Timestamp is no beacon.
    let mut short = deauthentication();
    short[0] = 0x80;
    assert_eq!(
        BipFrame::parse(&short).err(),
        Some(BipFormatError::MissingManagementMic)
    );
    assert_eq!(
        BipProtection::append(&mut short, BigtkKeyId::Six, ipn(1)).err(),
        Some(BipFormatError::Truncated)
    );
}

#[test]
fn a_key_of_beacons_has_the_numbers_6_and_7() {
    for number in 0..=8 {
        let field = KeyIdField::from_bytes([0; 2]).with_key_id(number);
        let id = <BigtkKeyId as BipKeyId>::from_field(field);
        assert_eq!(id.is_some(), matches!(number, 6 | 7), "{number}");
        assert!(id.is_none_or(|id| id.field() == field));
    }
}
