use super::{
    BssObservation, ScanCompleteness, ScanObservation, ScanRoom, ScanTable, best_matching_ssid,
};
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    channel::{Channel, ChannelWidth},
    ht::{HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN},
    scan::{
        EXTENDED_RATES_CAPACITY, HE_CAPABILITY_IE_CAPACITY, HE_OPERATION_IE_CAPACITY,
        RSN_IE_CAPACITY, RSNXE_CAPACITY, ScanFrame, ScanRecord, ScanRecordError, WMM_IE_CAPACITY,
        he_default_packet_extension_duration, he_extended_range_single_user_disabled,
        parse_management,
    },
};

/// An empty table of `N` networks.
pub(crate) fn empty<const N: usize>() -> ScanTable<'static, N> {
    ScanTable::new(std::boxed::Box::leak(std::boxed::Box::new(ScanRoom::EMPTY)))
}

/// A channel of 2.4 GHz.
fn channel(number: u8, width: ChannelWidth) -> Channel {
    Channel::ghz2_4(number, width).unwrap()
}

#[test]
fn a_zero_bssid_cannot_enter_the_scan_table() {
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert!(parse_management(&frame).is_none());
    let mut table = empty::<1>();
    assert_eq!(
        table.observe_management(&frame, 1, Some(-40), None),
        ScanObservation::Ignored
    );
    assert_eq!(table.summary().records, 0);
}

#[test]
fn vacant_scan_slots_never_appear_as_observations() {
    let mut table = empty::<2>();
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(table.records().count(), 0);
    for index in 0..2 {
        frame[21] = index as u8 + 1;
        assert_eq!(
            table.observe_management(&frame, 6, Some(-40), None),
            ScanObservation::Inserted { index }
        );
    }
    assert_eq!(table.records().count(), 2);
    assert!(best_matching_ssid(table.observations(), b"test").is_some());
    table.clear();
    assert_eq!(table.records().count(), 0);
    assert!(best_matching_ssid(table.observations(), b"test").is_none());
    assert_eq!(
        table.observe_management(&frame, 6, Some(-40), None),
        ScanObservation::Inserted { index: 0 }
    );
    assert_eq!(table.records().count(), 1);
    assert_eq!(
        table.records().next().unwrap().bssid.get(),
        Eui48::new([2, 0, 0, 0, 0, 2])
    );
}

#[test]
fn a_connects_scan_keeps_its_table_for_its_network_however_crowded_the_air() {
    let beacon = |bssid: u8, ssid: &[u8]| {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, bssid]);
        frame.extend_from_slice(&[0, ssid.len() as u8]);
        frame.extend_from_slice(ssid);
        frame
    };
    let mut table = empty::<2>();
    // Other networks heard first do not take the table's cells.
    for bssid in 1..=4 {
        assert_eq!(
            table.observe_network(&beacon(bssid, b"other"), 1, Some(-30), None, b"lab"),
            ScanObservation::Ignored
        );
    }
    assert_eq!(
        table.observe_network(&beacon(9, b"lab"), 13, Some(-60), None, b"lab"),
        ScanObservation::Inserted { index: 0 }
    );
    // A held BSS is updated by its hidden beacon, keeping the SSID it had.
    assert_eq!(
        table.observe_network(&beacon(9, b""), 13, Some(-58), None, b"lab"),
        ScanObservation::Updated { index: 0 }
    );
    assert!(best_matching_ssid(table.observations(), b"lab").is_some());
    assert_eq!(table.summary().completeness, ScanCompleteness::Complete);
    // Without the network, the same air fills the table and loses it.
    let mut crowded = empty::<2>();
    for bssid in 1..=4 {
        let _ = crowded.observe_management(&beacon(bssid, b"other"), 1, Some(-30), None);
    }
    assert_eq!(
        crowded.observe_management(&beacon(9, b"lab"), 13, Some(-60), None),
        ScanObservation::Dropped
    );
    assert!(best_matching_ssid(crowded.observations(), b"lab").is_none());
}

/// Two networks are heard again and again in a full table, each by turns, and a third beside them:
/// each keeps its position and what it said last, in whichever cell that lies.
#[test]
fn a_network_heard_again_keeps_its_position_whatever_cell_it_is_in() {
    let beacon = |bssid: u8, interval: u8| {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, bssid]);
        frame[32] = interval;
        frame.extend_from_slice(&[0, 1, b'0' + bssid]);
        frame
    };
    let mut table = empty::<2>();
    for (index, bssid) in [1, 2].into_iter().enumerate() {
        let heard = table.observe_management(&beacon(bssid, 0), 1, None, None);
        assert_eq!(heard, ScanObservation::Inserted { index });
    }
    let mut last = [0, 0];
    for (interval, bssid) in (1..).zip([1, 1, 2, 1, 3, 2, 2, 3, 1]) {
        let heard = table.observe_management(&beacon(bssid, interval), 1, None, None);
        match usize::from(bssid - 1) {
            2 => assert_eq!(heard, ScanObservation::Dropped),
            index => {
                assert_eq!(heard, ScanObservation::Updated { index });
                last[index] = interval;
            }
        }
        let kept = table.records().map(|record| {
            let units = record.beacon_interval;
            (record.bssid.get(), record.ssid_bytes().to_vec(), units)
        });
        let expected = [1, 2].map(|bssid| {
            (
                Eui48::new([2, 0, 0, 0, 0, bssid]),
                std::vec![b'0' + bssid],
                oer_protocols_ieee80211_wire::tsf::TimeUnits::new(
                    last[usize::from(bssid) - 1].into(),
                ),
            )
        });
        assert!(kept.eq(expected), "after {interval}");
    }
}

#[test]
fn get_returns_the_record_an_observation_names() {
    let mut table = empty::<2>();
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert!(table.get(0).is_none());
    let ScanObservation::Inserted { index } = table.observe_management(&frame, 6, Some(-40), None)
    else {
        panic!("the first observation is inserted");
    };
    frame[21] = 2;
    let ScanObservation::Inserted { index: second } =
        table.observe_management(&frame, 6, Some(-50), None)
    else {
        panic!("a second BSSID is inserted");
    };
    assert_eq!(
        table.get(index).unwrap().bssid.get(),
        Eui48::new([2, 0, 0, 0, 0, 1])
    );
    assert_eq!(table.observations().nth(second).unwrap().rssi, Some(-50));
    assert!(table.get(2).is_none());
    assert!(table.get(usize::MAX).is_none());
    table.clear();
    assert!(table.get(index).is_none());
}

#[test]
fn a_group_bssid_cannot_enter_the_scan_table() {
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[3, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert!(parse_management(&frame).is_none());
    frame[16] = 2;
    assert_eq!(
        parse_management(&frame).unwrap().bssid.get(),
        Eui48::new([2, 2, 3, 4, 5, 6])
    );
}

#[test]
fn a_record_keeps_the_time_of_its_latest_observation() {
    let mut table = empty::<1>();
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    table.observe_management(&frame, 1, Some(-70), Some(Instant::from_micros(1_000)));
    assert_eq!(
        table.observations().next().unwrap().received_at,
        Some(Instant::from_micros(1_000))
    );
    table.observe_management(&frame, 1, Some(-60), Some(Instant::from_micros(2_500)));
    assert_eq!(
        table.observations().next().unwrap().received_at,
        Some(Instant::from_micros(2_500))
    );
    // The record's TSF comes from the latest frame, so does its reception
    // time, even when the receiver has none for it.
    table.observe_management(&frame, 1, Some(-60), None);
    assert_eq!(table.observations().next().unwrap().received_at, None);
}

#[test]
fn extracts_default_pe_duration_from_complete_he_operation_ie() {
    assert_eq!(
        he_default_packet_extension_duration(&[255, 4, 36, 0b1010_1100, 0, 0]),
        Some(oer_protocols_ieee80211_wire::he::DefaultPeDuration::Us16)
    );
    assert_eq!(
        he_default_packet_extension_duration(&[255, 4, 35, 4, 0, 0]),
        None
    );
    assert_eq!(he_default_packet_extension_duration(&[255, 1, 36]), None);
}

#[test]
fn extracts_ersu_argument_from_complete_he_operation_ie() {
    assert_eq!(
        he_extended_range_single_user_disabled(&[255, 4, 36, 0, 0, 1]),
        Some(true)
    );
    assert_eq!(
        he_extended_range_single_user_disabled(&[255, 4, 36, 0, 0, 0]),
        Some(false)
    );
    assert_eq!(
        he_extended_range_single_user_disabled(&[255, 2, 36, 0]),
        None
    );
}

#[test]
fn parses_beacon_into_owned_bounded_record() {
    let mut frame = [0_u8; 64];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[24..32].copy_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
    frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
    frame[34] = 0x10;
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    frame[42..45].copy_from_slice(&[3, 1, 11]);
    frame[45..47].copy_from_slice(&[48, 0]);
    let record = parse_management(&frame[..47]).unwrap();
    assert_eq!(record.ssid_bytes(), b"test");
    assert_eq!(
        record.bssid,
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 2, 3, 4, 5, 6]))
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(record.ds_channel, Some(11));
    assert_eq!(record.timestamp.as_micros(), 0x0123_4567_89ab_cdef);
    assert_eq!(
        record.beacon_interval,
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100)
    );
    assert!(record.privacy());
    assert!(record.rsn());
}

/// `rich_frame(8)` with the Order bit set and an HT Control field after the
/// MAC header, as an HT or HE access point may send it.
fn ht_control_beacon() -> std::vec::Vec<u8> {
    let mut frame = rich_frame(8);
    frame[1] |= 0x80;
    frame.splice(24..24, [0x0d, 0xf0, 0xad, 0x0b]);
    frame
}

#[test]
fn a_beacon_with_ht_control_parses_its_fixed_fields_after_it() {
    let plain = parse_management(&rich_frame(8)).unwrap();
    let record = parse_management(&ht_control_beacon()).unwrap();
    assert_eq!(record.ssid_bytes(), b"test");
    assert_eq!(
        record.beacon_interval,
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100)
    );
    assert_eq!(record.timestamp.as_micros(), 0x0123_4567_89ab_cdef);
    assert_eq!(
        record.capability_info,
        oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0x11, 0x00])
    );
    assert!(
        record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Complete
    );
    assert_eq!(record, plain);
}

#[test]
fn a_beacon_whose_ht_control_leaves_no_fixed_fields_is_ignored() {
    let mut frame = ht_control_beacon();
    // The header with its HT Control field and eleven of the twelve fixed
    // bytes.
    frame.truncate(24 + 4 + 11);
    assert!(parse_management(&frame).is_none());
}

#[test]
fn a_management_frame_of_another_protocol_version_is_ignored() {
    let mut frame = rich_frame(8);
    frame[0] |= 0x01;
    assert!(parse_management(&frame).is_none());
}

fn erp_beacon(information: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 40];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..40].copy_from_slice(&[0, 2, b'a', b'p']);
    for information in information {
        frame.extend_from_slice(&[42, 1, *information]);
    }
    frame
}

fn erp_of(frame: &[u8]) -> oer_protocols_ieee80211_wire::protection::ErpProtection {
    crate::association::erp_protection(ScanFrame::parse(frame).unwrap().erp_elements())
}

#[test]
fn retains_erp_use_protection_without_confusing_the_element_header() {
    let frame = erp_beacon(&[0x03]);
    let scan = ScanFrame::parse(&frame).unwrap();
    assert!(scan.erp_elements().unwrap().information().eq([0x03]));
}

#[test]
fn every_erp_element_of_a_frame_counts_in_either_order_and_without_a_limit() {
    use oer_protocols_ieee80211_wire::protection::ErpProtection;
    // Use Protection asserted first or last: it counts either way.
    assert_eq!(
        erp_of(&erp_beacon(&[0x02, 0x00])),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(false)
        )
    );
    assert_eq!(
        erp_of(&erp_beacon(&[0x00, 0x02])),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(false)
        )
    );
    // Five clear elements ask for nothing; there is no storage threshold.
    let five_clear = erp_beacon(&[0; 5]);
    assert_eq!(
        ScanFrame::parse(&five_clear)
            .unwrap()
            .erp_elements()
            .unwrap()
            .information()
            .count(),
        5
    );
    assert_eq!(erp_of(&five_clear), ErpProtection::NONE);
    // Many elements: a bit asserted late among them still counts.
    let mut many = [0_u8; 200];
    many[180] = 0x04;
    many[199] = 0x02;
    assert_eq!(
        erp_of(&erp_beacon(&many)),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true)
        )
    );
    // No element asks for nothing.
    assert_eq!(erp_of(&erp_beacon(&[])), ErpProtection::NONE);
}

#[test]
fn damaged_erp_elements_fail_closed() {
    use oer_protocols_ieee80211_wire::protection::{ErpElementsError, ErpProtection};
    // An ERP element of another length is refused, not taken as absent.
    let mut odd = erp_beacon(&[]);
    odd.extend_from_slice(&[42, 2, 0x02, 0x02]);
    assert_eq!(
        ScanFrame::parse(&odd).unwrap().erp_elements(),
        Err(ErpElementsError::ErpLength)
    );
    assert_eq!(
        erp_of(&odd),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true)
        )
    );
    // So is an element whose Length runs past the frame.
    let mut overrun = erp_beacon(&[0x00]);
    overrun.extend_from_slice(&[221, 9, 0]);
    assert_eq!(
        ScanFrame::parse(&overrun).unwrap().erp_elements(),
        Err(ErpElementsError::MalformedElements)
    );
    assert_eq!(
        erp_of(&overrun),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true)
        )
    );
}

#[test]
fn a_damaged_frame_keeps_the_record_but_fails_its_erp_closed_until_a_sound_one() {
    use oer_protocols_ieee80211_wire::protection::ErpProtection;
    let mut table = empty::<1>();
    let erp = |table: &ScanTable<'_, 1>| table.observations().next().unwrap().erp;
    // A sound frame: Use Protection clear.
    let sound = erp_beacon(&[0x00]);
    assert!(matches!(
        table.observe_management(&sound, 6, Some(-50), None),
        ScanObservation::Inserted { index: 0 }
    ));
    assert_eq!(erp(&table), ErpProtection::NONE);
    // The same BSS, the same signal, an element whose Length runs past the
    // frame: the complete record stays, the ERP decision fails closed, and
    // the change is no duplicate.
    let mut damaged = erp_beacon(&[0x00]);
    damaged.extend_from_slice(&[221, 9, 0]);
    assert_eq!(
        table.observe_management(&damaged, 6, Some(-50), None),
        ScanObservation::Updated { index: 0 }
    );
    let kept = table.observations().next().unwrap();
    assert!(
        kept.record.information_elements
            == oer_protocols_ieee80211_wire::scan::ElementList::Complete
    );
    assert_eq!(kept.record.ssid_bytes(), b"ap");
    assert_eq!(
        erp(&table),
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true)
        )
    );
    // Repeating the damaged frame changes nothing.
    assert_eq!(
        table.observe_management(&damaged, 6, Some(-50), None),
        ScanObservation::Duplicate { index: 0 }
    );
    // The next sound frame lifts the requirement again.
    assert_eq!(
        table.observe_management(&sound, 6, Some(-50), None),
        ScanObservation::Updated { index: 0 }
    );
    assert_eq!(erp(&table), ErpProtection::NONE);
}

#[test]
fn the_scan_table_keeps_the_stations_erp_decision() {
    let mut table = empty::<1>();
    let frame = erp_beacon(&[0, 0, 0, 0, 0, 0x02]);
    assert!(matches!(
        table.observe_management(&frame, 6, None, None),
        ScanObservation::Inserted { .. }
    ));
    assert_eq!(
        table.observations().next().unwrap().erp,
        oer_protocols_ieee80211_wire::protection::ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(false)
        )
    );
}

#[test]
fn ht40_geometry_requires_matching_capability_and_operation() {
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
        )
        .unwrap(),
    );
    let mut capability = [0; HT_CAPABILITY_IE_LEN];
    capability[0..4].copy_from_slice(&[45, 26, 0x02, 0]);
    let mut operation = [0; HT_OPERATION_IE_LEN];
    operation[0..4].copy_from_slice(&[61, 22, 6, 0x05]);
    record.set_ht_capability_ie(Some(capability));
    record.set_ht_operation_ie(Some(operation));
    assert_eq!(
        record.wide_channel(channel(6, ChannelWidth::Mhz20)),
        Some(channel(6, ChannelWidth::Mhz40Above))
    );
    // The operation must name the channel the station takes the BSS to be on.
    assert_eq!(record.wide_channel(channel(7, ChannelWidth::Mhz20)), None);

    operation[3] = 0x07;
    record.set_ht_operation_ie(Some(operation));
    assert_eq!(
        record.wide_channel(channel(6, ChannelWidth::Mhz20)),
        Some(channel(6, ChannelWidth::Mhz40Below))
    );
    capability[2] = 0;
    record.set_ht_capability_ie(Some(capability));
    assert_eq!(record.wide_channel(channel(6, ChannelWidth::Mhz20)), None);
}

#[test]
fn ht_short_guard_intervals_are_read_from_capability_info() {
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
        )
        .unwrap(),
    );
    let mut capability = [0; HT_CAPABILITY_IE_LEN];
    capability[0..4].copy_from_slice(&[45, 26, 1 << 5, 0]);
    record.set_ht_capability_ie(Some(capability));
    assert!(record.supports_ht_short_guard_interval_20mhz());
    assert!(!record.supports_ht_short_guard_interval_40mhz());

    capability[2] = 1 << 6;
    record.set_ht_capability_ie(Some(capability));
    assert!(!record.supports_ht_short_guard_interval_20mhz());
    assert!(record.supports_ht_short_guard_interval_40mhz());
}

#[test]
fn table_deduplicates_by_bssid_and_retains_latest_record() {
    let mut table = empty::<1>();
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(
        table.observe_management(&frame, 1, Some(-70), None),
        ScanObservation::Inserted { index: 0 }
    );
    assert_eq!(
        table.observe_management(&frame, 1, Some(-30), None),
        ScanObservation::Updated { index: 0 }
    );
    assert_eq!(table.observations().next().unwrap().rssi, Some(-30));
    assert_eq!(
        table.observe_management(&frame, 1, Some(-60), None),
        ScanObservation::Updated { index: 0 }
    );
    assert_eq!(table.observations().next().unwrap().rssi, Some(-60));
    assert_eq!(table.summary().records, 1);
    assert_eq!(table.summary().completeness, ScanCompleteness::Complete);
}

#[test]
fn weaker_latest_beacon_replaces_stale_ht_protection() {
    let mut table = empty::<1>();
    let mut frame = [0_u8; 69];
    frame[0] = 0x80;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    frame[42..45].copy_from_slice(&[3, 1, 11]);
    frame[45..69].copy_from_slice(&[
        61, 22, 11, 0x07, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);

    assert_eq!(
        table.observe_management(&frame, 11, Some(-30), None),
        ScanObservation::Inserted { index: 0 }
    );
    assert_eq!(
        table
            .records()
            .next()
            .unwrap()
            .ht_operation_ie_bytes()
            .unwrap()[4]
            & 0x03,
        1
    );

    frame[49] = 0;
    assert_eq!(
        table.observe_management(&frame, 11, Some(-60), None),
        ScanObservation::Updated { index: 0 }
    );
    assert_eq!(
        table
            .records()
            .next()
            .unwrap()
            .ht_operation_ie_bytes()
            .unwrap()[4]
            & 0x03,
        0
    );
    assert_eq!(table.observations().next().unwrap().rssi, Some(-60));
}

#[test]
fn latest_hidden_beacon_preserves_probe_response_ssid() {
    let mut table = empty::<1>();
    let mut probe = [0_u8; 42];
    probe[0] = 0x50;
    probe[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    probe[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(
        table.observe_management(&probe, 1, Some(-40), None),
        ScanObservation::Inserted { index: 0 }
    );

    let mut beacon = [0_u8; 38];
    beacon[0] = 0x80;
    beacon[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    beacon[36..38].copy_from_slice(&[0, 0]);
    assert_eq!(
        table.observe_management(&beacon, 1, Some(-55), None),
        ScanObservation::Updated { index: 0 }
    );
    assert_eq!(table.records().next().unwrap().ssid_bytes(), b"test");
    assert_eq!(table.observations().next().unwrap().rssi, Some(-55));
}

#[test]
fn strongest_exact_ssid_ignores_invalid_channel() {
    let mut records = [ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
        )
        .unwrap(),
    ); 3];
    let mut observations = [None; 3];
    for ((record, observation), (rssi, channel)) in records.iter_mut().zip(&mut observations).zip([
        (Some(-70), 1),
        (Some(-25), 6),
        (Some(-10), 0),
    ]) {
        record.set_ssid(b"test").unwrap();
        *observation = Some(BssObservation {
            record: *record,
            channel,
            erp: oer_protocols_ieee80211_wire::protection::ErpProtection::NONE,
            rssi,
            received_at: None,
        });
    }
    let observations = observations.map(Option::unwrap);
    assert_eq!(
        best_matching_ssid(&observations, b"test").unwrap().channel,
        6
    );
    // An unknown level ranks below every known one.
    let mut unknown = observations;
    unknown[1].rssi = None;
    unknown[0].rssi = Some(-90);
    assert_eq!(best_matching_ssid(&unknown, b"test").unwrap().channel, 1);
}

/// A beacon (or, with `subtype` 5, a probe response) carrying every element
/// `parse_management` retains.
fn rich_frame(subtype: u8) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 36];
    frame[0] = subtype << 4;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[24..32].copy_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
    frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
    frame[34] = 0x11;
    frame.extend_from_slice(&[0, 4, b't', b'e', b's', b't']);
    frame.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
    frame.extend_from_slice(&[3, 1, 6]);
    frame.extend_from_slice(&[42, 1, 0x02]);
    frame.extend_from_slice(&[50, 4, 0x30, 0x48, 0x60, 0x6c]);
    let mut ht_capability = [0_u8; 28];
    ht_capability[..6].copy_from_slice(&[45, 26, 0x6e, 0x10, 0x03, 0xff]);
    ht_capability[9] = 1;
    frame.extend_from_slice(&ht_capability);
    let mut ht_operation = [0_u8; 24];
    ht_operation[..5].copy_from_slice(&[61, 22, 6, 0x05, 0x01]);
    frame.extend_from_slice(&ht_operation);
    frame.extend_from_slice(&[
        48, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 2,
        0x80, 0,
    ]);
    frame.extend_from_slice(&[244, 1, 0x20]);
    frame.extend_from_slice(&[255, 7, 35, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
    frame.extend_from_slice(&[255, 7, 36, 0xf4, 0x3f, 0x01, 0x05, 0xfd, 0xff]);
    frame.extend_from_slice(&[
        221, 24, 0x00, 0x50, 0xf2, 0x02, 1, 1, 0x85, 0, 0x03, 0xa4, 0, 0, 0x27, 0xa4, 0, 0, 0x42,
        0x43, 94, 0, 0x72, 0x32, 47, 0,
    ]);
    frame.extend_from_slice(&[221, 6, 0x00, 0x50, 0xf2, 0x01, 1, 0]);
    frame
}

fn scan_seeds() -> std::vec::Vec<std::vec::Vec<u8>> {
    let mut beacon = std::vec![0_u8; 47];
    beacon[0] = 0x80;
    beacon[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    beacon[34] = 0x10;
    beacon[36..47].copy_from_slice(&[0, 4, b't', b'e', b's', b't', 3, 1, 11, 48, 0]);
    let mut hidden = std::vec![0_u8; 38];
    hidden[0] = 0x80;
    hidden[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    std::vec![
        rich_frame(8),
        rich_frame(5),
        ht_control_beacon(),
        beacon,
        hidden
    ]
}

/// Read every accessor of a parsed record.
fn read_record(record: &ScanRecord) {
    let _ = record.ssid_bytes();
    let _ = crate::security::matches_security(
        record,
        oer_protocols_ieee80211_wire::security::LinkProtection::Open,
    );
    let _ = crate::security::matches_security(
        record,
        oer_protocols_ieee80211_wire::security::LinkProtection::Ccmp,
    );
    let _ = record.supported_rates_bytes();
    let _ = record.extended_supported_rates_bytes();
    let _ = record.ht_capability_ie_bytes();
    let _ = record.ht_peer_capabilities();
    let _ = record.supports_ht_duplicate_mcs32();
    let _ = record.ht_operation_ie_bytes();
    let _ = record.supports_ht_short_guard_interval_20mhz();
    let _ = record.supports_ht_short_guard_interval_40mhz();
    let _ = record.wide_channel(channel(6, ChannelWidth::Mhz20));
    let _ = record.he_capability_ie_bytes();
    let _ = he_default_packet_extension_duration(record.he_operation_ie_bytes());
    let _ = he_extended_range_single_user_disabled(record.he_operation_ie_bytes());
    let _ = record.wmm_ie_bytes();
    let _ = record.wmm_parameters();
    let _ = oer_protocols_ieee80211_wire::security::rsn::RsnElement::parse(record.rsn_ie_bytes());
    let _ = record.rsnxe_bytes();
}

fn parse_management_never_panics(count: usize) {
    let seeds = scan_seeds();
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(std::vec::Vec::as_slice).collect();
    oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 320, |frame| {
        if let Some(record) = parse_management(frame) {
            read_record(&record);
            let observation = BssObservation {
                record,
                channel: record.ds_channel.unwrap_or(1),
                erp: oer_protocols_ieee80211_wire::protection::ErpProtection::NONE,
                rssi: None,
                received_at: None,
            };
            let _ = best_matching_ssid([&observation], b"test");
        }
    });
}

#[test]
fn parse_management_never_panics_on_received_bytes() {
    parse_management_never_panics(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn parse_management_never_panics_on_received_bytes_full() {
    parse_management_never_panics(oer_protocols_ieee80211_wire::fuzz::FULL);
}

fn observe_management_never_panics(count: usize) {
    let seeds = scan_seeds();
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(std::vec::Vec::as_slice).collect();
    let mut table = empty::<4>();
    let mut rssi = 0_i8;
    let mut observed = 0_u32;
    oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 320, |frame| {
        rssi = rssi.wrapping_sub(7);
        // Every seventh frame has no signal level.
        let level = (rssi % 7 != 0).then_some(rssi);
        if table.observe_management(frame, 1, level, Some(Instant::from_micros(1)))
            != ScanObservation::Ignored
        {
            observed += 1;
        }
        if observed.is_multiple_of(64) {
            table.clear();
        }
    });
    for record in table.records() {
        read_record(record);
    }
}

#[test]
fn observe_management_never_panics_on_received_bytes() {
    observe_management_never_panics(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn observe_management_never_panics_on_received_bytes_full() {
    observe_management_never_panics(oer_protocols_ieee80211_wire::fuzz::FULL);
}

fn he_operation_never_panics(count: usize) {
    let seeds: [&[u8]; 3] = [
        &[255, 4, 36, 0b1010_1100, 0, 0],
        &[255, 4, 36, 0, 0, 1],
        &[255, 7, 36, 0xf4, 0x3f, 0x01, 0x05, 0xfd, 0xff],
    ];
    oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 16, |element| {
        let _ = he_default_packet_extension_duration(element);
        let _ = he_extended_range_single_user_disabled(element);
    });
}

#[test]
fn he_operation_readers_never_panic_on_received_bytes() {
    he_operation_never_panics(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn he_operation_readers_never_panic_on_received_bytes_full() {
    he_operation_never_panics(oer_protocols_ieee80211_wire::fuzz::FULL);
}

#[test]
fn a_rich_frame_keeps_every_retained_element() {
    let record = parse_management(&rich_frame(8)).unwrap();
    assert!(
        record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Complete
    );
    assert_eq!(record.ds_channel, Some(6));
    assert_eq!(record.supported_rates_bytes().len(), 8);
    assert_eq!(
        record.extended_supported_rates_bytes(),
        &[0x30, 0x48, 0x60, 0x6c]
    );
    assert!(
        ScanFrame::parse(&rich_frame(8))
            .unwrap()
            .erp_elements()
            .unwrap()
            .information()
            .eq([0x02])
    );
    assert!(record.supports_ht_duplicate_mcs32());
    assert_eq!(
        record.wide_channel(channel(6, ChannelWidth::Mhz20)),
        Some(channel(6, ChannelWidth::Mhz40Above))
    );
    assert_eq!(record.rsn_ie_bytes().len(), 22);
    // Mixed WPA/WPA2 advertisements match no exact mode.
    assert!(!crate::security::matches_security(
        &record,
        oer_protocols_ieee80211_wire::security::LinkProtection::Ccmp
    ));
    assert_eq!(
        record.legacy_wpa,
        oer_protocols_ieee80211_wire::scan::ElementPresence::Present
    );
    assert_eq!(record.rsnxe_bytes(), &[244, 1, 0x20]);
    assert_eq!(record.he_capability_ie_bytes().len(), 9);
    assert_eq!(
        he_default_packet_extension_duration(record.he_operation_ie_bytes()),
        Some(oer_protocols_ieee80211_wire::he::DefaultPeDuration::Us16)
    );
    assert_eq!(
        he_extended_range_single_user_disabled(record.he_operation_ie_bytes()),
        Some(true)
    );
    assert!(record.wmm_parameters().is_some());
}

#[test]
fn an_oversized_element_marks_the_record_truncated_and_keeps_the_stored_one() {
    let mut frame = rich_frame(8);
    // A 30-byte RSNXE exceeds its 16-byte capacity.
    frame.extend_from_slice(&[244, 28]);
    frame.extend_from_slice(&[0; 28]);
    let record = parse_management(&frame).unwrap();
    assert!(
        record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Truncated
    );
    assert_eq!(record.rsnxe_bytes(), &[244, 1, 0x20]);
}

#[test]
fn a_setter_refuses_a_value_longer_than_its_buffer_and_keeps_the_record() {
    type Setter = fn(&mut ScanRecord, &[u8]) -> Result<(), ScanRecordError>;
    type Getter = fn(&ScanRecord) -> &[u8];
    let setters: [(Setter, Getter, usize); 8] = [
        (ScanRecord::set_ssid, ScanRecord::ssid_bytes, 32),
        (
            ScanRecord::set_supported_rates,
            ScanRecord::supported_rates_bytes,
            8,
        ),
        (
            ScanRecord::set_extended_supported_rates,
            ScanRecord::extended_supported_rates_bytes,
            EXTENDED_RATES_CAPACITY,
        ),
        (
            ScanRecord::set_he_capability_ie,
            ScanRecord::he_capability_ie_bytes,
            HE_CAPABILITY_IE_CAPACITY,
        ),
        (
            ScanRecord::set_he_operation_ie,
            ScanRecord::he_operation_ie_bytes,
            HE_OPERATION_IE_CAPACITY,
        ),
        (
            ScanRecord::set_wmm_ie,
            ScanRecord::wmm_ie_bytes,
            WMM_IE_CAPACITY,
        ),
        (
            ScanRecord::set_rsn_ie,
            ScanRecord::rsn_ie_bytes,
            RSN_IE_CAPACITY,
        ),
        (
            ScanRecord::set_rsnxe,
            ScanRecord::rsnxe_bytes,
            RSNXE_CAPACITY,
        ),
    ];
    let value = [0xa5_u8; 300];
    let empty = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
        )
        .unwrap(),
    );
    for (set, get, capacity) in setters {
        let mut record = empty;
        // A value that fills the buffer is held whole.
        assert_eq!(set(&mut record, &value[..capacity]), Ok(()));
        assert_eq!(get(&record), &value[..capacity]);
        let full = record;
        // One byte more, or more than a `u8` length, is refused, never
        // truncated, and the record keeps what it held.
        for length in [capacity + 1, 256, value.len()] {
            assert_eq!(
                set(&mut record, &value[..length]),
                Err(ScanRecordError::TooLong { length, capacity })
            );
            assert_eq!(record, full);
        }
        // A shorter value replaces the longer one whole.
        assert_eq!(set(&mut record, &value[..1]), Ok(()));
        assert_eq!(get(&record), &value[..1]);
        // An empty value leaves no byte of the earlier ones behind.
        assert_eq!(set(&mut record, &[]), Ok(()));
        assert_eq!(record, empty);
    }
}

#[test]
fn a_full_table_drops_a_new_bss_and_keeps_its_records() {
    let mut table = empty::<1>();
    let mut frame = rich_frame(8);
    assert_eq!(
        table.observe_management(&frame, 1, Some(-40), None),
        ScanObservation::Inserted { index: 0 }
    );
    frame[21] = 7;
    assert_eq!(
        table.observe_management(&frame, 1, Some(-40), None),
        ScanObservation::Dropped
    );
    assert_eq!(table.summary().records, 1);
    assert_eq!(table.summary().completeness, ScanCompleteness::Truncated);
    assert_eq!(table.records().count(), 1);
    table.clear();
    assert_eq!(table.summary().completeness, ScanCompleteness::Complete);
}
