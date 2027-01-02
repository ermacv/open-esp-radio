use super::{Overriding, ScanObservation, ScanRoom, ScanTable};
use crate::security::SaeMethods;
use crate::security::StaSecurityPolicy;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, refusing, software};
use oer_protocols_ieee80211_wire::{
    channel::{Band, Channel, ChannelWidth},
    ht::{HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN},
    scan::{
        EXTENDED_RATES_CAPACITY, ElementList, HE_CAPABILITY_IE_CAPACITY, HE_OPERATION_IE_CAPACITY,
        RSN_IE_CAPACITY, RSNXE_CAPACITY, ScanFrame, ScanRecord, ScanRecordError, WMM_IE_CAPACITY,
        he_default_packet_extension_duration, he_extended_range_single_user_disabled,
        parse_management,
    },
    tsf::{BeaconInterval, TimeUnits},
};

/// What the station of these tests takes.
const POLICY: StaSecurityPolicy = StaSecurityPolicy::Wpa2AndWpa3(SaeMethods::Either);

/// An empty table of `N` networks.
pub(crate) fn empty<const N: usize>() -> ScanTable<'static, N> {
    ScanTable::new(std::boxed::Box::leak(std::boxed::Box::new(ScanRoom::EMPTY)))
}

/// A channel of 2.4 GHz.
fn channel(number: u8, width: ChannelWidth) -> Channel {
    Channel::ghz2_4(number, width).unwrap()
}

/// The same at 20 MHz.
fn twenty(number: u8) -> Channel {
    channel(number, ChannelWidth::Mhz20)
}

/// The interval of the tests' beacons.
pub(crate) const INTERVAL: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();

/// Whether a network of this name is in the table.
fn holds<const N: usize>(table: &ScanTable<'_, N>, ssid: &[u8]) -> bool {
    let mut heard = table.observations();
    heard.any(|observation| observation.record.ssid_bytes() == ssid)
}

#[test]
fn a_zero_bssid_cannot_enter_the_scan_table() {
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[32] = 100;
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert!(parse_management(&frame, Band::Ghz2_4).is_none());
    let mut table = empty::<1>();
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-40)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Ignored
    );
    assert_eq!(table.records().count(), 0);
}

#[test]
fn vacant_scan_slots_never_appear_as_observations() {
    let mut table = empty::<2>();
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[32] = 100;
    frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(table.records().count(), 0);
    for last in 1..=2 {
        frame[21] = last;
        assert_eq!(
            table
                .observe_management(
                    &frame,
                    twenty(6),
                    Some(Dbm::new(-40)),
                    POLICY,
                    &mut software()
                )
                .done(),
            ScanObservation::Inserted
        );
    }
    assert_eq!(table.records().count(), 2);
    assert!(holds(&table, b"test"));
    table.clear();
    assert_eq!(table.records().count(), 0);
    assert!(!holds(&table, b"test"));
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(6),
                Some(Dbm::new(-40)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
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
        frame[32] = 100;
        frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, bssid]);
        frame.extend_from_slice(&[0, ssid.len() as u8]);
        frame.extend_from_slice(ssid);
        frame
    };
    let mut table = empty::<2>();
    // Other networks heard first do not take the table's cells.
    for bssid in 1..=4 {
        assert_eq!(
            table
                .observe_network(
                    &beacon(bssid, b"other"),
                    twenty(1),
                    Some(Dbm::new(-30)),
                    (b"lab", POLICY),
                    &mut software()
                )
                .done(),
            ScanObservation::Ignored
        );
    }
    assert_eq!(
        table
            .observe_network(
                &beacon(9, b"lab"),
                twenty(13),
                Some(Dbm::new(-60)),
                (b"lab", POLICY),
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
    );
    // A held BSS is updated by its hidden beacon, keeping the SSID it had.
    assert_eq!(
        table
            .observe_network(
                &beacon(9, b""),
                twenty(13),
                Some(Dbm::new(-58)),
                (b"lab", POLICY),
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert!(holds(&table, b"lab"));
    // Without the network, the same air fills the table and loses it.
    let mut crowded = empty::<2>();
    for bssid in 1..=4 {
        let _ = crowded
            .observe_management(
                &beacon(bssid, b"other"),
                twenty(1),
                Some(Dbm::new(-30)),
                POLICY,
                &mut software(),
            )
            .done();
    }
    assert_eq!(
        crowded
            .observe_management(
                &beacon(9, b"lab"),
                twenty(13),
                Some(Dbm::new(-60)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Dropped
    );
    assert!(!holds(&crowded, b"lab"));
}

/// Two networks are heard again and again in a full table, each by turns, and a third beside them:
/// each keeps its position and what it said last, in whichever cell that lies.
#[test]
fn a_network_heard_again_keeps_its_position_whatever_cell_it_is_in() {
    let beacon = |bssid: u8, interval: u8| {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[32] = 100;
        frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, bssid]);
        frame[32] = interval;
        frame.extend_from_slice(&[0, 1, b'0' + bssid]);
        frame
    };
    let mut table = empty::<2>();
    for bssid in [1, 2] {
        let heard = table
            .observe_management(
                &beacon(bssid, 100),
                twenty(1),
                None,
                POLICY,
                &mut software(),
            )
            .done();
        assert_eq!(heard, ScanObservation::Inserted);
    }
    let mut last = [100, 100];
    for (interval, bssid) in (1..).zip([1, 1, 2, 1, 3, 2, 2, 3, 1]) {
        let heard = table
            .observe_management(
                &beacon(bssid, interval),
                twenty(1),
                None,
                POLICY,
                &mut software(),
            )
            .done();
        match usize::from(bssid - 1) {
            2 => assert_eq!(heard, ScanObservation::Dropped),
            index => {
                assert_eq!(heard, ScanObservation::Updated);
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
                BeaconInterval::new(TimeUnits::new(last[usize::from(bssid) - 1].into())).unwrap(),
            )
        });
        assert!(kept.eq(expected), "after {interval}");
    }
}

#[test]
fn a_group_bssid_cannot_enter_the_scan_table() {
    let mut frame = [0_u8; 42];
    frame[0] = 0x80;
    frame[32] = 100;
    frame[16..22].copy_from_slice(&[3, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert!(parse_management(&frame, Band::Ghz2_4).is_none());
    frame[16] = 2;
    assert_eq!(
        parse_management(&frame, Band::Ghz2_4).unwrap().bssid.get(),
        Eui48::new([2, 2, 3, 4, 5, 6])
    );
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
    frame[32] = 100;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[24..32].copy_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
    frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
    frame[34] = 0x10;
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    frame[42..45].copy_from_slice(&[3, 1, 11]);
    frame[45..47].copy_from_slice(&[48, 0]);
    let record = parse_management(&frame[..47], Band::Ghz2_4).unwrap();
    assert_eq!(record.ssid_bytes(), b"test");
    assert_eq!(
        record.bssid,
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 2, 3, 4, 5, 6]))
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(record.ds_channel, Some(Ok(twenty(11))));
    assert_eq!(record.beacon_interval, INTERVAL);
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
    let plain = parse_management(&rich_frame(8), Band::Ghz2_4).unwrap();
    let record = parse_management(&ht_control_beacon(), Band::Ghz2_4).unwrap();
    assert_eq!(record.ssid_bytes(), b"test");
    assert_eq!(record.beacon_interval, INTERVAL);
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
    assert!(parse_management(&frame, Band::Ghz2_4).is_none());
}

#[test]
fn a_management_frame_of_another_protocol_version_is_ignored() {
    let mut frame = rich_frame(8);
    frame[0] |= 0x01;
    assert!(parse_management(&frame, Band::Ghz2_4).is_none());
}

fn erp_beacon(information: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 40];
    frame[0] = 0x80;
    frame[32] = 100;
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
    assert!(
        scan.erp_elements()
            .unwrap()
            .information()
            .eq([oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03])])
    );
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
        table
            .observe_management(
                &sound,
                twenty(6),
                Some(Dbm::new(-50)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
    ));
    assert_eq!(erp(&table), ErpProtection::NONE);
    // The same BSS, the same signal, an element whose Length runs past the
    // frame: the complete record stays, the ERP decision fails closed, and
    // the change is no duplicate.
    let mut damaged = erp_beacon(&[0x00]);
    damaged.extend_from_slice(&[221, 9, 0]);
    assert_eq!(
        table
            .observe_management(
                &damaged,
                twenty(6),
                Some(Dbm::new(-50)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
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
        table
            .observe_management(
                &damaged,
                twenty(6),
                Some(Dbm::new(-50)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Duplicate
    );
    // The next sound frame lifts the requirement again.
    assert_eq!(
        table
            .observe_management(
                &sound,
                twenty(6),
                Some(Dbm::new(-50)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert_eq!(erp(&table), ErpProtection::NONE);
}

#[test]
fn the_scan_table_keeps_the_stations_erp_decision() {
    let mut table = empty::<1>();
    let frame = erp_beacon(&[0, 0, 0, 0, 0, 0x02]);
    assert!(matches!(
        table
            .observe_management(&frame, twenty(6), None, POLICY, &mut software())
            .done(),
        ScanObservation::Inserted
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
        INTERVAL,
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
        INTERVAL,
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
    frame[32] = 100;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-70)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
    );
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-30)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert_eq!(
        table.observations().next().unwrap().rssi,
        Some(Dbm::new(-30))
    );
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-60)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert_eq!(
        table.observations().next().unwrap().rssi,
        Some(Dbm::new(-60))
    );
    assert_eq!(table.records().count(), 1);
}

#[test]
fn weaker_latest_beacon_replaces_stale_ht_protection() {
    let mut table = empty::<1>();
    let mut frame = [0_u8; 69];
    frame[0] = 0x80;
    frame[32] = 100;
    frame[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    frame[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    frame[42..45].copy_from_slice(&[3, 1, 11]);
    frame[45..69].copy_from_slice(&[
        61, 22, 11, 0x07, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);

    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(11),
                Some(Dbm::new(-30)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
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
        table
            .observe_management(
                &frame,
                twenty(11),
                Some(Dbm::new(-60)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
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
    assert_eq!(
        table.observations().next().unwrap().rssi,
        Some(Dbm::new(-60))
    );
}

#[test]
fn latest_hidden_beacon_preserves_probe_response_ssid() {
    let mut table = empty::<1>();
    let mut probe = [0_u8; 42];
    probe[0] = 0x50;
    probe[32] = 100;
    probe[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    probe[36..42].copy_from_slice(&[0, 4, b't', b'e', b's', b't']);
    assert_eq!(
        table
            .observe_management(
                &probe,
                twenty(1),
                Some(Dbm::new(-40)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
    );

    let mut beacon = [0_u8; 38];
    beacon[0] = 0x80;
    beacon[32] = 100;
    beacon[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    beacon[36..38].copy_from_slice(&[0, 0]);
    assert_eq!(
        table
            .observe_management(
                &beacon,
                twenty(1),
                Some(Dbm::new(-55)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert_eq!(table.records().next().unwrap().ssid_bytes(), b"test");
    assert_eq!(
        table.observations().next().unwrap().rssi,
        Some(Dbm::new(-55))
    );

    // A network that names itself anew has the new name.
    let mut renamed = probe;
    renamed[38..42].copy_from_slice(b"next");
    assert_eq!(
        table
            .observe_management(
                &renamed,
                twenty(1),
                Some(Dbm::new(-55)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Updated
    );
    assert_eq!(table.records().next().unwrap().ssid_bytes(), b"next");
}

/// A BSS is on the primary channel that its frame names in the band where it was heard, and on the
/// receiver's where it names none, whatever width that has. One that names no channel of the band is
/// nowhere, and a beacon interval of zero is no BSS's.
#[test]
fn a_bss_is_on_a_channel_of_the_band_where_it_was_heard() {
    let named = |number: Option<u8>| {
        let mut frame = erp_beacon(&[]);
        if let Some(number) = number {
            frame.extend_from_slice(&[3, 1, number]);
        }
        frame
    };
    let wide = Channel::ghz5(36, ChannelWidth::Mhz40Above).unwrap();
    let ghz5 = |number| Channel::ghz5(number, ChannelWidth::Mhz20).unwrap();
    for (names, heard_on, is_on) in [
        (None, twenty(6), Some(twenty(6))),
        (Some(7), twenty(6), Some(twenty(7))),
        (None, wide, Some(ghz5(36))),
        (Some(40), wide, Some(ghz5(40))),
        (Some(15), twenty(6), None),
        (Some(0), twenty(6), None),
        (Some(6), wide, None),
    ] {
        let mut table = empty::<1>();
        let heard = table
            .observe_management(&named(names), heard_on, None, POLICY, &mut software())
            .done();
        assert_eq!(heard == ScanObservation::Inserted, is_on.is_some());
        let on = table.observations().next().map(|heard| heard.channel);
        assert_eq!(on, is_on, "{names:?} on {heard_on:?}");
    }
    let mut none = named(None);
    none[32] = 0;
    assert!(ScanFrame::parse(&none).is_none());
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
    beacon[32] = 100;
    beacon[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    beacon[34] = 0x10;
    beacon[36..47].copy_from_slice(&[0, 4, b't', b'e', b's', b't', 3, 1, 11, 48, 0]);
    let mut hidden = std::vec![0_u8; 38];
    hidden[0] = 0x80;
    hidden[32] = 100;
    hidden[16..22].copy_from_slice(&[2, 2, 3, 4, 5, 6]);
    std::vec![
        rich_frame(8),
        rich_frame(5),
        ht_control_beacon(),
        beacon,
        hidden,
        of_a_set(&[
            &element(0, b"home"),
            &alliance(0x29, &parameters(8, 0xc0)),
            &profiles(&[
                (1, b"guest", &[]),
                (3, b"things", &[&element(48, &parameters(8, 0xc0))])
            ]),
        ]),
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
        if let Some(record) = parse_management(frame, Band::Ghz2_4) {
            read_record(&record);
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
        let level = (rssi % 7 != 0).then_some(Dbm::new(rssi));
        if table
            .observe_management(frame, twenty(1), level, POLICY, &mut software())
            .done()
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
    let record = parse_management(&rich_frame(8), Band::Ghz2_4).unwrap();
    assert!(
        record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Complete
    );
    assert_eq!(record.ds_channel, Some(Ok(twenty(6))));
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
            .eq([oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x02])])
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
    let record = parse_management(&frame, Band::Ghz2_4).unwrap();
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
        INTERVAL,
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
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-40)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Inserted
    );
    frame[21] = 7;
    assert_eq!(
        table
            .observe_management(
                &frame,
                twenty(1),
                Some(Dbm::new(-40)),
                POLICY,
                &mut software()
            )
            .done(),
        ScanObservation::Dropped
    );
    assert_eq!(table.records().count(), 1);
    assert_eq!(table.records().count(), 1);
    table.clear();
}

/// The RSN parameters of one AKM over CCMP, with its capabilities.
fn parameters(akm: u8, capabilities: u8) -> [u8; 20] {
    [
        1,
        0,
        0,
        0x0f,
        0xac,
        4,
        1,
        0,
        0,
        0x0f,
        0xac,
        4,
        1,
        0,
        0,
        0x0f,
        0xac,
        akm,
        capabilities,
        0,
    ]
}

/// The element of the Wi-Fi Alliance's type `kind` that says `said`.
fn alliance(kind: u8, said: &[u8]) -> std::vec::Vec<u8> {
    let length = u8::try_from(said.len() + 4).unwrap();
    [&[0xdd, length, 0x50, 0x6f, 0x9a, kind], said].concat()
}

/// The first element that the station's policy takes is the record's, and what the record would have
/// had stands where none is.
#[test]
fn an_overriding_element_is_taken_as_the_policy_has_it() {
    use StaSecurityPolicy::{Wpa2, Wpa2AndWpa3, Wpa3};
    use oer_protocols_ieee80211_wire::security::overriding::RsnVariant;
    let own = [&[48, 20][..], &parameters(2, 0)].concat();
    let sae = alliance(0x29, &parameters(8, 0xc0));
    // The AKM is one that no station of ours has.
    let unknown = alliance(0x2a, &parameters(24, 0xc0));
    let second = alliance(0x2a, &parameters(8, 0xc0));
    let extended = alliance(0x2b, &[0x20]);
    let long = alliance(0x2a, &[1; 70]);
    let heard = |elements: &[&[u8]], policy| {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[16] = 2;
        frame[32] = 100;
        frame[34] = 0x10;
        frame.extend(elements.concat());
        let mut table = empty::<1>();
        let observed = table
            .observe_management(&frame, twenty(1), None, policy, &mut software())
            .done();
        assert_eq!(observed, ScanObservation::Inserted);
        let observation = *table.observations().next().unwrap();
        (
            match observation.overriding {
                Overriding::Nothing => None,
                Overriding::By { taken, .. } => Some(taken),
            },
            observation.record.rsn_ie_bytes()[19],
            observation.record.rsnxe_bytes().len(),
        )
    };
    let (rsne, first, two) = (
        Some(RsnVariant::Rsne),
        Some(RsnVariant::RsneOverride),
        Some(RsnVariant::RsneOverride2),
    );
    // None overrides: nothing is kept beside the record.
    assert_eq!(
        heard(&[&own], Wpa2AndWpa3(SaeMethods::Either)),
        (None, 2, 0)
    );
    let compatible: &[&[u8]] = &[&own, &sae, &extended];
    assert_eq!(
        heard(compatible, Wpa2AndWpa3(SaeMethods::Either)),
        (first, 8, 3)
    );
    assert_eq!(heard(compatible, Wpa3(SaeMethods::Either)), (first, 8, 3));
    assert_eq!(heard(compatible, Wpa2), (rsne, 2, 3));
    assert_eq!(
        heard(&[&sae, &second, &own], Wpa3(SaeMethods::Either)),
        (two, 8, 0)
    );
    // One that no station of ours takes, that has no room or is there twice gives way to the next.
    assert_eq!(
        heard(&[&own, &sae, &unknown], Wpa3(SaeMethods::Either)),
        (first, 8, 0)
    );
    assert_eq!(
        heard(&[&own, &sae, &long], Wpa3(SaeMethods::Either)),
        (first, 8, 0)
    );
    assert_eq!(
        heard(&[&own, &sae, &sae], Wpa2AndWpa3(SaeMethods::Either)),
        (rsne, 2, 0)
    );
}

/// An access point whose overriding elements were not digested is not taken for one without them: it does not
/// enter the table, and one that is there stays as it was heard.
#[test]
fn a_stop_at_the_digest_leaves_the_table_as_it_was() {
    let beacon = |elements: &[&[u8]]| {
        let mut frame = std::vec![0_u8; 36];
        (frame[0], frame[16], frame[32], frame[34]) = (0x80, 2, 100, 0x10);
        frame.extend(elements.concat());
        frame
    };
    let own = [&[48, 20][..], &parameters(2, 0)].concat();
    let frame = beacon(&[&own, &alliance(0x29, &parameters(8, 0xc0))]);
    let mut table = empty::<1>();
    let policy = StaSecurityPolicy::Wpa2AndWpa3(SaeMethods::Either);
    assert!(
        table
            .observe_management(&frame, twenty(1), None, policy, &mut refusing(0))
            .is_err()
    );
    assert_eq!(table.observations().count(), 0);
    let observed = table
        .observe_management(&frame, twenty(1), None, policy, &mut software())
        .done();
    assert_eq!(observed, ScanObservation::Inserted);
    let heard = *table.observations().next().unwrap();
    let louder = Some(Dbm::new(-40));
    assert!(
        table
            .observe_management(&frame, twenty(1), louder, policy, &mut refusing(0))
            .is_err()
    );
    assert_eq!(*table.observations().next().unwrap(), heard);
    // One without them needs no engine.
    let plain =
        table.observe_management(&beacon(&[&own]), twenty(1), None, policy, &mut refusing(0));
    assert_eq!(plain, Ok(ScanObservation::Updated));
}

/// An element.
fn element(id: u8, body: &[u8]) -> std::vec::Vec<u8> {
    [&[id, u8::try_from(body.len()).unwrap()], body].concat()
}

/// A beacon of 02:..:10 with `elements`.
fn of_a_set(elements: &[&[u8]]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 36];
    (frame[0], frame[16], frame[21], frame[32], frame[34]) = (0x80, 2, 0x10, 100, 0x10);
    frame.extend(elements.concat());
    frame
}

/// A network of a set: its index, its name and its elements.
type Member<'a> = (u8, &'a [u8], &'a [&'a [u8]]);

/// The networks of a set of four, each its index, its name and what it says itself: one that says nothing is open.
fn profiles(of: &[Member<'_>]) -> std::vec::Vec<u8> {
    let each = of.iter().flat_map(|(index, ssid, says)| {
        let privacy = if says.is_empty() { 0 } else { 0x10 };
        let first = [
            element(83, &[0x01 | privacy, 0]),
            element(0, ssid),
            element(85, &[*index]),
        ];
        element(0, &[first.concat(), says.concat()].concat())
    });
    element(
        71,
        &[&[2][..], &each.collect::<std::vec::Vec<u8>>()].concat(),
    )
}

/// The last octet of each BSSID of the table, with its name.
fn heard<const N: usize>(table: &ScanTable<'_, N>) -> std::vec::Vec<(u8, std::vec::Vec<u8>)> {
    let record =
        |record: &ScanRecord| (record.bssid.get().octets()[5], record.ssid_bytes().to_vec());
    table.records().map(record).collect()
}

#[test]
fn a_beacon_of_a_set_puts_each_of_its_networks_into_the_table() {
    let (rates, psk) = (element(1, &[0x82]), element(48, &parameters(2, 0)));
    let sae = element(48, &parameters(8, 0xc0));
    let set = profiles(&[(1, b"guest", &[]), (3, b"things", &[&sae])]);
    let frame = of_a_set(&[&element(0, b"home"), &rates, &psk, &set]);
    let mut table = empty::<4>();
    let mut observe = |frame: &[u8]| {
        let observed = table.observe_management(frame, twenty(1), None, POLICY, &mut software());
        observed.done()
    };
    assert_eq!(observe(&frame), ScanObservation::Inserted);
    assert_eq!(observe(&frame), ScanObservation::Duplicate);
    let names = [
        (0x10, b"home".to_vec()),
        (0x11, b"guest".to_vec()),
        (0x13, b"things".to_vec()),
    ];
    // One of them changed.
    let set = profiles(&[(1, b"guests", &[]), (3, b"things", &[&sae])]);
    let changed = of_a_set(&[&element(0, b"home"), &rates, &psk, &set]);
    assert_eq!(heard(&table), names);
    let observed = table.observe_management(&changed, twenty(1), None, POLICY, &mut software());
    assert_eq!(observed.done(), ScanObservation::Updated);
    assert!(holds(&table, b"guests") && !holds(&table, b"guest"));
    let records: std::vec::Vec<&ScanRecord> = table.records().collect();
    for (record, (akm, index)) in records.iter().zip([(2, 0), (2, 1), (8, 3)]) {
        let set = record.set().unwrap();
        assert_eq!(record.supported_rates_bytes(), [0x82]);
        assert_eq!((record.rsn_ie_bytes()[19], set.index()), (akm, index));
        assert_eq!(set.transmitting(), records[0].bssid);
        assert_eq!(record.is_told_by_another(), index != 0);
        // The capability is the frame's, or the profile's.
        assert_eq!(record.privacy(), index != 1);
    }
}

#[test]
fn the_most_that_one_of_a_frame_s_networks_came_to_is_told() {
    let frame = of_a_set(&[
        &element(0, b"home"),
        &profiles(&[(1, b"guest", &[]), (2, b"more", &[])]),
    ]);
    let mut table = empty::<2>();
    let observed = table.observe_management(&frame, twenty(1), None, POLICY, &mut software());
    assert_eq!(observed.done(), ScanObservation::Dropped);
    assert_eq!(table.records().count(), 2);
}

#[test]
fn a_connects_scan_takes_its_network_by_whichever_frame_tells_of_it() {
    let frame = of_a_set(&[&element(0, b"home"), &profiles(&[(1, b"guest", &[])])]);
    for (name, came) in [
        (&b"guest"[..], ScanObservation::Inserted),
        (b"home", ScanObservation::Inserted),
        (b"things", ScanObservation::Ignored),
    ] {
        let mut table = empty::<2>();
        let wanted = (name, POLICY);
        let observed = table.observe_network(&frame, twenty(1), None, wanted, &mut software());
        assert_eq!(observed.done(), came);
        // And no other of the frame's.
        assert_eq!(
            table.records().count(),
            usize::from(came == ScanObservation::Inserted)
        );
        assert!(table.records().all(|record| record.ssid_bytes() == name));
    }
}

/// A profile without an element of a vendor's has all of the frame's (IEEE Std 802.11-2024, 11.1.3.8.4), and so the
/// overriding elements of the network that sends it, over an RSN element of its own. One with any has its own alone.
#[test]
fn a_network_of_a_set_inherits_the_overriding_elements_with_the_vendor_s_others() {
    use oer_protocols_ieee80211_wire::security::overriding::RsnVariant;
    let psk = element(48, &parameters(2, 0));
    let sae = alliance(0x29, &parameters(8, 0xc0));
    let other = element(221, &[1, 2, 3, 4]);
    let frame = of_a_set(&[
        &element(0, b"home"),
        &psk,
        &sae,
        &profiles(&[(1, b"guest", &[&psk]), (2, b"apart", &[&psk, &other])]),
    ]);
    let mut table = empty::<3>();
    let observed = table.observe_management(&frame, twenty(1), None, POLICY, &mut software());
    assert_eq!(observed.done(), ScanObservation::Inserted);
    let taken = table.observations().map(|heard| match heard.overriding {
        Overriding::Nothing => (None, heard.record.rsn_ie_bytes()[19]),
        Overriding::By { taken, .. } => (Some(taken), heard.record.rsn_ie_bytes()[19]),
    });
    let over = (Some(RsnVariant::RsneOverride), 8);
    assert_eq!(taken.collect::<std::vec::Vec<_>>(), [over, over, (None, 2)]);
}

#[test]
fn a_network_of_a_frame_that_was_cut_short_may_miss_what_it_inherits() {
    let whole = of_a_set(&[&element(0, b"home"), &profiles(&[(1, b"guest", &[])])]);
    let cut = [&whole[..], &[48, 20, 1]].concat();
    for (frame, elements) in [
        (whole, ElementList::Complete),
        (cut, ElementList::Truncated),
    ] {
        let mut table = empty::<2>();
        let observed = table.observe_management(&frame, twenty(1), None, POLICY, &mut software());
        assert_eq!(observed.done(), ScanObservation::Inserted);
        assert!(
            table
                .records()
                .all(|record| record.information_elements == elements)
        );
    }
}
