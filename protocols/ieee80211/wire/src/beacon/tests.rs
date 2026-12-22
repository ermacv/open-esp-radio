use crate::ap::profile::tests::TEST_ADVERTISEMENT;
use crate::sequence::seq;
use oer_protocols_ieee802_wire::Eui48;

use super::{
    AP_BEACON_CAPACITY, ApBeaconBuildError, ApBeaconProtectionError, dtim, stamp,
    update_bss_protection, write_ht_beacon, write_tim,
};
use crate::management::AssociationId;
use crate::{
    channel::{ChannelWidth, Ghz2_4Channel},
    ht::HtDuplicateMcs32,
    protection::{ApBssProtection, ErpProtection, HtOperationProtection, HtProtectionMode},
    scan::parse_management,
    security::{BssSecurityElements, test_elements},
    ssid::Ssid,
};

/// The identifiers `values`, as the clients that wait.
fn aids(values: &[u16]) -> impl Iterator<Item = AssociationId> + Clone {
    values
        .iter()
        .map(|value| AssociationId::new(*value).unwrap())
}

fn beacon() -> [u8; 44] {
    let mut bytes = [0_u8; 44];
    bytes[..2].copy_from_slice(&0x0080_u16.to_le_bytes());
    bytes[32..34].copy_from_slice(&100_u16.to_le_bytes());
    // SSID with zero-length payload, followed by a complete TIM.
    bytes[36] = 0;
    bytes[37] = 0;
    bytes[38] = 5;
    bytes[39] = 4;
    bytes[40] = 1;
    bytes[41] = 2;
    bytes
}

#[test]
fn the_access_point_s_tsf_drives_dtim_and_group_indication_and_the_timestamp_stays_zero() {
    let mut bytes = beacon();
    bytes[24..32].copy_from_slice(&[0xa5; 8]);

    assert_eq!(
        stamp(
            &mut bytes,
            crate::tsf::TsfInstant::from_micros(0),
            crate::station_beacon::BufferedTraffic::Buffered
        ),
        Some((1, 2))
    );
    assert_eq!(dtim(&bytes), Some((38, 1, 2)));
    assert_eq!(bytes[42] & 1, 0);

    assert_eq!(
        stamp(
            &mut bytes,
            crate::tsf::TsfInstant::from_micros(100 * 1_024),
            crate::station_beacon::BufferedTraffic::Buffered
        ),
        Some((0, 2))
    );
    assert_eq!(dtim(&bytes), Some((38, 0, 2)));
    assert_eq!(bytes[42] & 1, 1);

    assert_eq!(
        stamp(
            &mut bytes,
            crate::tsf::TsfInstant::from_micros(3 * 100 * 1_024),
            crate::station_beacon::BufferedTraffic::Clear
        ),
        Some((0, 2))
    );
    assert_eq!(bytes[42] & 1, 0);
    assert_eq!(
        bytes[24..32],
        [0; 8],
        "the transmitter writes the Timestamp"
    );
}

#[test]
fn a_wpa3_beacon_carries_its_rsne_and_rsnxe_to_the_scan_record() {
    let ap = [0x02, 0, 0, 0, 0, 1];
    let ssid = Ssid::new(b"open-radio-ap").unwrap();
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new(ap),
        &ssid,
        crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(6).unwrap()),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(1),
        test_elements::WPA3_PERSONAL,
        ApBssProtection::default(),
    )
    .unwrap();
    let beacon = &bytes[..len];
    assert_ne!(u16::from_le_bytes([beacon[34], beacon[35]]) & 0x0010, 0);
    assert!(
        beacon
            .windows(test_elements::WPA3_PERSONAL_RSNE.len())
            .any(|window| window == test_elements::WPA3_PERSONAL_RSNE)
    );
    assert!(beacon.ends_with(&test_elements::SAE_H2E_RSNXE));

    let record = parse_management(beacon).unwrap();
    assert!(record.privacy());
    assert_eq!(record.rsn_ie_bytes(), test_elements::WPA3_PERSONAL_RSNE);
    assert_eq!(record.rsnxe_bytes(), test_elements::SAE_H2E_RSNXE);
}

/// A management frame of another subtype with a beacon's body is no scan
/// record.
#[test]
fn only_a_beacon_or_a_probe_response_is_a_scan_record() {
    let ap = [0x02, 0, 0, 0, 0, 1];
    let ssid = Ssid::new(b"open-radio-ap").unwrap();
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new(ap),
        &ssid,
        crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(6).unwrap()),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(1),
        test_elements::WPA3_PERSONAL,
        ApBssProtection::default(),
    )
    .unwrap();
    let frame = &mut bytes[..len];
    assert!(parse_management(frame).is_some());
    // Probe Response, subtype 5.
    frame[0] = 0x50;
    assert!(parse_management(frame).is_some());
    // Probe Request, subtype 4.
    frame[0] = 0x40;
    assert!(parse_management(frame).is_none());
}

#[test]
fn builds_the_bounded_wpa2_ht20_beacon() {
    let ap = [0x02, 0, 0, 0, 0, 1];
    let ssid = Ssid::new(b"open-radio-ap").unwrap();
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new(ap),
        &ssid,
        crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(6).unwrap()),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(0x0abc),
        test_elements::WPA2_PERSONAL,
        ApBssProtection::default(),
    )
    .unwrap();

    assert_eq!(&bytes[..2], &0x0080_u16.to_le_bytes());
    assert_eq!(&bytes[4..10], &[0xff; 6]);
    assert_eq!(&bytes[10..16], &ap);
    assert_eq!(&bytes[16..22], &ap);
    assert_eq!(&bytes[22..24], &0xabc0_u16.to_le_bytes());
    assert_eq!(dtim(&bytes[..len]), Some((64, 1, 2)));
    assert!(bytes[..len].windows(3).any(|window| window == [42, 1, 0]));
    assert!(
        bytes[..len]
            .windows(22)
            .any(|window| window == test_elements::WPA2_PERSONAL_RSNE)
    );
    assert!(bytes[..len].windows(3).any(|window| window == [3, 1, 6]));
    assert!(bytes[..len].windows(2).any(|window| window == [45, 26]));
    assert!(bytes[..len].windows(3).any(|window| window == [61, 22, 6]));
}

#[test]
fn ht40_beacon_advertises_the_validated_secondary_channel() {
    let ssid = Ssid::new(b"open-radio-ap").unwrap();
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let channel = Ghz2_4Channel::new(6, ChannelWidth::Mhz40Above).unwrap();
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new([2; 6]),
        &ssid,
        crate::channel::Channel::from_ghz2_4_channel(channel),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(0),
        test_elements::WPA2_PERSONAL,
        ApBssProtection::default(),
    )
    .unwrap();
    assert!(
        bytes[..len]
            .windows(4)
            .any(|window| window == [45, 26, 0x6e, 0x10])
    );
    assert!(
        bytes[..len]
            .windows(4)
            .any(|window| window == [61, 22, 6, 0x05])
    );
    let ht_capability = bytes[..len]
        .windows(2)
        .position(|window| window == [45, 26])
        .expect("the HT40 beacon includes HT Capabilities");
    assert_eq!(
        bytes[ht_capability + HtDuplicateMcs32::CAPABILITY_IE_BYTE]
            & HtDuplicateMcs32::CAPABILITY_IE_MASK,
        0,
        "the AP must not advertise unqualified local MCS32 reception"
    );
    assert_eq!(
        bytes[ht_capability + 17],
        0x01,
        "the AP must advertise only the implemented equal MCS0..MCS7 sets"
    );
}

#[test]
fn rejects_unrepresentable_beacon_policy_before_mutation() {
    let ssid = Ssid::new(b"ap").unwrap();
    let mut bytes = [0xaa; AP_BEACON_CAPACITY];
    assert_eq!(
        write_ht_beacon(
            &TEST_ADVERTISEMENT,
            &mut bytes,
            Eui48::new([0; 6]),
            &ssid,
            crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(14).unwrap()),
            crate::tsf::TimeUnits::new(100),
            2,
            seq(0),
            test_elements::WPA2_PERSONAL,
            ApBssProtection::default(),
        ),
        Err(ApBeaconBuildError::InvalidPrimaryChannel)
    );
    assert!(bytes.iter().all(|byte| *byte == 0xaa));
}

#[test]
fn protection_update_rewrites_only_erp_and_ht_operation_after_tim_growth() {
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new([2; 6]),
        &Ssid::new(b"ap").unwrap(),
        crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(6).unwrap()),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(0),
        BssSecurityElements::OPEN,
        ApBssProtection::default(),
    )
    .unwrap();
    let len = write_tim(&mut bytes, len, aids(&[25])).unwrap();
    let before = bytes;

    let protection = ApBssProtection {
        non_erp_present: true,
        erp: ErpProtection::new(
            crate::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true),
        ),
        ht: HtOperationProtection {
            mode: HtProtectionMode::NonHtMixed,
            non_greenfield_present: true,
        },
    };
    update_bss_protection(&mut bytes[..len], protection).unwrap();
    let erp = bytes[..len]
        .windows(2)
        .position(|window| window == [42, 1])
        .unwrap();
    let ht_operation = bytes[..len]
        .windows(3)
        .position(|window| window == [61, 22, 6])
        .unwrap();
    assert_eq!(bytes[erp + 2], 0x07);
    assert_eq!(bytes[ht_operation + 4], 0x07);
    for index in 0..len {
        let rewritten = index == erp + 2 || index == ht_operation + 4;
        assert_eq!(bytes[index] != before[index], rewritten, "byte {index}");
    }

    assert_eq!(
        update_bss_protection(&mut bytes[..erp], protection),
        Err(ApBeaconProtectionError::MissingProtectionElement)
    );
}

/// The test advertisement with the OFDM rates a 5 GHz BSS carries: 6, 12
/// and 24 Mbit/s basic.
const OFDM_ADVERTISEMENT: crate::ap::profile::Advertisement =
    crate::ap::profile::Advertisement::new(
        crate::ap::profile::LegacyRates::new(
            [0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c],
            [0x8c, 0x98, 0xb0, 0x6c],
        ),
        TEST_ADVERTISEMENT.ht,
        TEST_ADVERTISEMENT.wmm,
        crate::management::CapabilityInformation::from_bytes([0x01, 0x00]),
    )
    .unwrap();

#[test]
fn a_5_ghz_beacon_carries_no_dsss_parameter_set_erp_or_dsss_rate() {
    use crate::channel::{Channel, ChannelWidth};

    let ap = [0x02, 0, 0, 0, 0, 1];
    let ssid = Ssid::new(b"open-radio-ap").unwrap();
    let channel = Channel::ghz5(36, ChannelWidth::Mhz40Above).unwrap();
    let mut bytes = [0; AP_BEACON_CAPACITY];
    // DSSS rates have no place in the band.
    assert_eq!(
        write_ht_beacon(
            &TEST_ADVERTISEMENT,
            &mut bytes,
            Eui48::new(ap),
            &ssid,
            channel,
            crate::tsf::TimeUnits::new(100),
            1,
            seq(0),
            test_elements::WPA2_PERSONAL,
            ApBssProtection::default(),
        ),
        Err(ApBeaconBuildError::DsssRateIn5Ghz)
    );
    let len = write_ht_beacon(
        &OFDM_ADVERTISEMENT,
        &mut bytes,
        Eui48::new(ap),
        &ssid,
        channel,
        crate::tsf::TimeUnits::new(100),
        1,
        seq(0),
        test_elements::WPA2_PERSONAL,
        ApBssProtection::default(),
    )
    .unwrap();
    let frame = &mut bytes[..len];
    let ids: [bool; 3] = [3, 42, 61].map(|id| {
        let mut offset = 36;
        let mut found = false;
        while offset + 2 <= frame.len() {
            found |= frame[offset] == id;
            offset += 2 + usize::from(frame[offset + 1]);
        }
        found
    });
    // No DSSS Parameter Set, no ERP; the HT Operation names channel 36 with
    // its secondary above.
    assert_eq!(ids, [false, false, true]);
    let parsed = parse_management(frame).unwrap();
    assert!(
        parsed
            .ht_operation_ie_bytes()
            .is_some_and(|ht| ht[2] == 36 && ht[3] & 0x03 == 1)
    );
    // The protection update needs no ERP element in the band.
    let protection = ApBssProtection {
        non_erp_present: false,
        erp: ErpProtection::new(
            crate::protection::ErpInformation::from_bytes([0])
                .with_use_protection(false)
                .with_barker(false),
        ),
        ht: HtOperationProtection {
            mode: HtProtectionMode::NonHtMixed,
            non_greenfield_present: false,
        },
    };
    assert_eq!(update_bss_protection(frame, protection), Ok(()));
}

#[test]
fn protection_update_refuses_truncated_elements_before_mutating_the_frame() {
    let mut frame = [0; 66];
    frame[..2].copy_from_slice(&[0x80, 0]);
    frame[36..39].copy_from_slice(&[42, 1, 0]);
    frame[39..63].copy_from_slice(&[
        61, 22, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    frame[63..].copy_from_slice(&[1, 255, 0]);
    for length in [0, 35, 37, 38, 40, 62, 64, 65, 66] {
        let before = frame;
        assert_eq!(
            update_bss_protection(&mut frame[..length], ApBssProtection::default()),
            Err(ApBeaconProtectionError::MalformedElement)
        );
        assert_eq!(frame, before);
    }
}

#[test]
fn the_tim_is_the_canonical_bitmap_of_who_waits_and_moves_what_follows() {
    // (who waits, Bitmap Control, the Partial Virtual Bitmap).
    for (waiting, control, bitmap) in [
        (&[][..], 0, &[0][..]),
        (&[1], 0, &[0x02]),
        (&[7, 8, 15], 0, &[0x80, 0x81]),
        // N1 is even: a bit in octet 1 keeps octet 0.
        (&[9], 0, &[0x00, 0x02]),
        (&[25], 2, &[0x00, 0x02]),
        (&[16, 40], 2, &[0x01, 0, 0, 0x01]),
        (&[2007], 250, &[0x80]),
    ] {
        let mut storage = [0; 64];
        storage[..44].copy_from_slice(&beacon());
        // The group's bit stays, and an element follows the TIM.
        storage[42] |= 1;
        storage[44..47].copy_from_slice(&[42, 1, 7]);
        let length = write_tim(&mut storage, 47, aids(waiting)).unwrap();
        assert_eq!(length, 46 + bitmap.len());
        assert_eq!(usize::from(storage[39]), 3 + bitmap.len());
        assert_eq!(storage[42], control | 1);
        assert_eq!(&storage[43..43 + bitmap.len()], bitmap);
        assert_eq!(storage[length - 3..length], [42, 1, 7]);
        // Back to nobody: the frame is as it was.
        assert_eq!(write_tim(&mut storage, length, aids(&[])), Some(47));
        assert_eq!(storage[42..47], [1, 0, 42, 1, 7]);
        assert!(storage[47..].iter().all(|octet| *octet == 0));
    }
    // No room: nothing moves.
    let mut full = beacon();
    let before = full;
    assert_eq!(write_tim(&mut full, 44, aids(&[1, 2007])), None);
    assert_eq!(full, before);
}

#[test]
fn tim_updates_refuse_hostile_lengths_and_truncated_frames_without_moving_bytes() {
    for length in [0, 35, 37, 38, 39, 40, 43, 45, usize::MAX] {
        let mut storage = beacon();
        let before = storage;
        assert_eq!(write_tim(&mut storage, length, aids(&[])), None);
        assert_eq!(storage, before);
    }
}

#[test]
fn template_edits_insert_count_and_remove_elements_after_the_tim() {
    use super::{
        BeaconTemplateError, insert_after_tim, remove_elements, write_channel_switch_count,
    };
    let mut bytes = [0; AP_BEACON_CAPACITY];
    let len = write_ht_beacon(
        &TEST_ADVERTISEMENT,
        &mut bytes,
        Eui48::new([0x02, 0, 0, 0, 0, 1]),
        &Ssid::new(b"ap").unwrap(),
        crate::channel::Channel::from_ghz2_4_channel(Ghz2_4Channel::mhz20(6).unwrap()),
        crate::tsf::TimeUnits::new(100),
        2,
        seq(1),
        BssSecurityElements::OPEN,
        ApBssProtection::default(),
    )
    .unwrap();
    let original = bytes;
    let (tim, _, _) = dtim(&bytes[..len]).unwrap();
    let after_tim = tim + 2 + usize::from(bytes[tim + 1]);

    // A Channel Switch Announcement: mode, new channel, count.
    let announcement = [37, 3, 1, 11, 5];
    let inserted = insert_after_tim(&mut bytes, len, &announcement).unwrap();
    assert_eq!(inserted, len + announcement.len());
    assert_eq!(&bytes[after_tim..after_tim + 5], &announcement);
    assert_eq!(&bytes[after_tim + 5..inserted], &original[after_tim..len]);

    write_channel_switch_count(&mut bytes, inserted, 2).unwrap();
    assert_eq!(bytes[after_tim + 4], 2);

    let removed = remove_elements(
        &mut bytes,
        inserted,
        &[crate::element::ElementId::CHANNEL_SWITCH_ANNOUNCEMENT],
    )
    .unwrap();
    assert_eq!(removed, len);
    assert_eq!(bytes, original);
    assert_eq!(write_channel_switch_count(&mut bytes, removed, 2), None);

    // A full template and one without a TIM are refused unchanged.
    assert_eq!(
        insert_after_tim(&mut bytes[..len + 2], len, &announcement),
        Err(BeaconTemplateError::Full)
    );
    let mut no_tim = [0_u8; 40];
    assert_eq!(
        insert_after_tim(&mut no_tim, 36, &announcement),
        Err(BeaconTemplateError::Malformed)
    );
}

/// A template of `elements` after the fixed fields.
fn template(elements: &[&[u8]]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 36];
    for element in elements {
        frame.extend_from_slice(element);
    }
    frame
}

/// The protection fields are an ERP element of one octet and an HT Operation
/// of 22; a beacon that has the DSSS element needs the first.
#[test]
fn protection_is_written_to_elements_of_their_lengths_alone() {
    let protection = crate::protection::ApBssProtection::default();
    let mut ht = [0_u8; 24];
    ht[..2].copy_from_slice(&[61, 22]);
    let mut long_ht = [0_u8; 25];
    long_ht[..2].copy_from_slice(&[61, 23]);
    let missing = Err(crate::beacon::ApBeaconProtectionError::MissingProtectionElement);
    for (elements, result) in [
        (&[&ht[..]][..], Ok(())),
        (&[&[3, 1, 6], &ht[..]], missing),
        (&[&[3, 1, 6], &[42, 1, 0], &ht[..]], Ok(())),
        (&[&[3, 1, 6], &[42, 2, 0, 0], &ht[..]], missing),
        (&[&long_ht[..]], missing),
    ] {
        assert_eq!(
            update_bss_protection(&mut template(elements), protection),
            result
        );
    }
}
