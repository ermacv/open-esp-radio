extern crate std;

use super::*;
use crate::element::{ElementId, ElementIdExtension};

fn aid(value: u16) -> crate::management::AidField {
    crate::management::AidField::from_bytes(value.to_le_bytes())
}

const BSSID: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];

fn beacon(tim: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; FIXED_BEACON_LENGTH];
    frame[..2].copy_from_slice(&BEACON_FRAME_CONTROL.to_bytes());
    frame[4..10].fill(0xff);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[24..32].copy_from_slice(&0x0102_0304_0506_0708_u64.to_le_bytes());
    frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
    frame[34..36].copy_from_slice(&0x0431_u16.to_le_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(tim);
    frame
}

#[test]
fn decodes_dtim_group_and_partial_virtual_bitmap_for_local_aid() {
    // AID 17 lives in byte two, bit one. Bitmap offset one is encoded as
    // two in bits 7:1 and therefore body bitmap byte zero names AID16..23.
    let frame = beacon(&[ElementId::TIM.value(), 4, 0, 3, 0x03, 0x02]);
    assert_eq!(
        parse_sta_beacon(&frame, Eui48::new(BSSID), aid(17), Band::Ghz2_4)
            .map(|beacon| beacon.observation),
        Ok(StaBeaconObservation {
            timestamp: crate::tsf::TsfInstant::from_micros(0x0102_0304_0506_0708),
            interval: crate::tsf::BeaconInterval::new(crate::tsf::TimeUnits::new(100)).unwrap(),
            capability_information: crate::management::CapabilityInformation::from_bytes([
                0x31, 0x04
            ]),
            tim: Some(StaTimObservation {
                dtim_count: 0,
                dtim_period: 3,
                unicast: BufferedTraffic::Buffered,
                group: BufferedTraffic::Buffered,
            }),
            operation: StaBeaconOperation::SILENT,
            primary: None,
            edca: None,
            channel_switch: None,
            color_change: None,
        })
    );
}

#[test]
fn carries_the_wmm_parameter_element_of_the_beacon() {
    let mut elements = std::vec![ElementId::TIM.value(), 4, 0, 3, 0, 0];
    let wmm = [
        221, 24, 0x00, 0x50, 0xf2, 0x02, 1, 1, 0x07, 0, 0x03, 0xa4, 0, 0, 0x27, 0xa4, 0, 0, 0x42,
        0x43, 94, 0, 0x62, 0x32, 47, 0,
    ];
    elements.extend_from_slice(&wmm);
    let observation = parse_sta_beacon(&beacon(&elements), Eui48::new(BSSID), aid(1), Band::Ghz2_4)
        .unwrap()
        .observation;
    assert_eq!(
        observation.edca,
        crate::extensions::wmm::parse_wmm_parameter_element(&wmm)
    );
    assert_eq!(observation.edca.unwrap().parameter_set_count.get(), 7);

    // A WMM Information element is not a parameter set.
    let information = beacon(&[221, 7, 0x00, 0x50, 0xf2, 0x02, 0, 1, 0x07]);
    assert_eq!(
        parse_sta_beacon(&information, Eui48::new(BSSID), aid(1), Band::Ghz2_4)
            .unwrap()
            .observation
            .edca,
        None
    );
}

#[test]
fn rejects_foreign_or_structurally_incomplete_beacons() {
    let mut foreign = beacon(&[ElementId::TIM.value(), 4, 1, 3, 0, 0]);
    foreign[10] ^= 1;
    assert_eq!(
        parse_sta_beacon(&foreign, Eui48::new(BSSID), aid(1), Band::Ghz2_4),
        Err(StaBeaconError::ForeignBssid)
    );

    let malformed = beacon(&[ElementId::TIM.value(), 5, 1, 3, 0, 0]);
    assert_eq!(
        parse_sta_beacon(&malformed, Eui48::new(BSSID), aid(1), Band::Ghz2_4),
        Err(StaBeaconError::MalformedInformationElement)
    );
}

#[test]
fn decodes_erp_ht_and_he_protection_fields() {
    let mut elements = std::vec![ElementId::ERP.value(), 1, 0x07];
    let mut ht_operation = [0_u8; 24];
    ht_operation[..3].copy_from_slice(&[ElementId::HT_OPERATION.value(), 22, 6]);
    ht_operation[4] = 0x05;
    elements.extend_from_slice(&ht_operation);
    // HE Operation with TXOP Duration RTS Threshold 64 (bits 13:4).
    elements.extend_from_slice(&[
        ElementId::EXTENSION.value(),
        7,
        ElementIdExtension::HE_OPERATION.value(),
        0x00,
        0x04,
        0,
        5,
        0xfd,
        0xff,
    ]);
    let frame = beacon(&elements);
    let parsed = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4).unwrap();
    assert_eq!(
        parsed.observation.operation,
        StaBeaconOperation {
            ht: HtOperationSaid::Operates {
                width: ChannelWidth::Mhz20,
                protection: HtProtectionMode::Nonmember,
            },
            he: HeOperationSaid::Operates {
                txop_rts: TxopRtsSaid::At(crate::he::HeTxopDurationRtsThreshold::new(64).unwrap(),),
                color: names(5, false, false),
            },
            class: OperatingClassSaid::Nothing,
        }
    );
    assert!(
        parsed
            .erp
            .unwrap()
            .information()
            .eq([crate::protection::ErpInformation::from_bytes([0x07])])
    );

    // The codes that name no time: 1023 ends the rule, and 0 says nothing.
    for (field, said) in [(1023_u16, TxopRtsSaid::Off), (0, TxopRtsSaid::Unchanged)] {
        let [low, high] = (field << 4).to_le_bytes();
        let element = [
            ElementId::EXTENSION.value(),
            7,
            ElementIdExtension::HE_OPERATION.value(),
            low,
            high,
            0,
            5,
            0xfd,
            0xff,
        ];
        let observation =
            parse_sta_beacon(&beacon(&element), Eui48::new(BSSID), aid(1), Band::Ghz2_4)
                .unwrap()
                .observation;
        assert_eq!(
            observation.operation,
            StaBeaconOperation {
                he: HeOperationSaid::Operates {
                    txop_rts: said,
                    color: names(5, false, false),
                },
                ..StaBeaconOperation::SILENT
            }
        );
    }
}

fn names(color: u8, partial: bool, disabled: bool) -> crate::he::BssColorInformation {
    let color = oer_portable_values_bounded::bits::U8::new(color).unwrap();
    crate::he::BssColorInformation::from_bytes([0])
        .with_color(color)
        .with_partial(partial)
        .with_disabled(disabled)
}

/// A beacon names its network's color with its two bits, and one whose HE Operation is not whole, or that has
/// none, says nothing of it.
#[test]
fn a_beacon_names_its_network_s_color() {
    let said = |octets: &[u8]| {
        let mut element = std::vec![
            ElementId::EXTENSION.value(),
            u8::try_from(octets.len() + 1).unwrap(),
            ElementIdExtension::HE_OPERATION.value(),
        ];
        element.extend_from_slice(octets);
        let frame = beacon(&element);
        let parsed = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4);
        match parsed.unwrap().observation.operation.he {
            HeOperationSaid::Operates { color, .. } => Some(color),
            HeOperationSaid::Nothing => None,
        }
    };
    let of = |color| said(&[0, 0, 0, color, 0xfd, 0xff]);
    assert_eq!(of(0x05), Some(names(5, false, false)));
    assert_eq!(of(0x40 | 0x3f), Some(names(63, true, false)));
    assert_eq!(of(0x80 | 0x05), Some(names(5, false, true)));
    assert_eq!(said(&[0, 0, 0, 5, 0xfd]), None);
    assert_eq!(StaBeaconOperation::SILENT.he, HeOperationSaid::Nothing);
}

/// A beacon names the operating class that its BSS is in, before those that it could be in.
#[test]
fn a_beacon_names_its_operating_class() {
    let class = |elements: &[u8]| {
        let frame = beacon(elements);
        let parsed = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4);
        parsed.unwrap().observation.operation.class
    };
    assert_eq!(
        class(&[59, 3, 83, 81, 84]),
        OperatingClassSaid::Operates(crate::channel_switch::OperatingClass::GHZ2_4_MHZ40_ABOVE)
    );
    assert_eq!(class(&[59, 0]), OperatingClassSaid::Nothing);
    assert_eq!(class(&[]), OperatingClassSaid::Nothing);
}

/// The BSS is 40 MHz wide where it names its second channel and lets its stations send on both
/// (IEEE Std 802.11-2024, 9.4.2.54 and 11.15.4.2).
#[test]
fn a_beacons_width_is_of_its_second_channel_and_its_width_bit() {
    for (information, width) in [
        (0b000, ChannelWidth::Mhz20),
        (0b001, ChannelWidth::Mhz20),
        (0b100, ChannelWidth::Mhz20),
        (0b101, ChannelWidth::Mhz40Above),
        (0b111, ChannelWidth::Mhz40Below),
        // 2 is reserved.
        (0b110, ChannelWidth::Mhz20),
    ] {
        let mut element = [0_u8; 24];
        element[..4].copy_from_slice(&[ElementId::HT_OPERATION.value(), 22, 6, information]);
        let observation =
            parse_sta_beacon(&beacon(&element), Eui48::new(BSSID), aid(1), Band::Ghz2_4)
                .unwrap()
                .observation;
        assert_eq!(
            observation.operation.ht,
            HtOperationSaid::Operates {
                width,
                protection: HtProtectionMode::None,
            }
        );
    }
}

#[test]
fn a_beacon_hands_every_erp_element_over_unchosen() {
    // Neither the last nor the first wins: every value, in frame order.
    for order in [[0x02, 0x00], [0x00, 0x02]] {
        let elements = [
            ElementId::ERP.value(),
            1,
            order[0],
            ElementId::ERP.value(),
            1,
            order[1],
        ];
        let frame = beacon(&elements);
        let parsed = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4).unwrap();
        assert!(
            parsed
                .erp
                .unwrap()
                .information()
                .eq(order.map(|octet| crate::protection::ErpInformation::from_bytes([octet])))
        );
    }
    // A damaged ERP element spoils the ERP view, not the beacon.
    let frame = beacon(&[
        ElementId::TIM.value(),
        4,
        0,
        3,
        0,
        0,
        ElementId::ERP.value(),
        2,
        0x02,
        0x02,
    ]);
    let parsed = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4).unwrap();
    assert_eq!(
        parsed.erp,
        Err(crate::protection::ErpElementsError::ErpLength)
    );
    assert!(parsed.observation.tim.is_some());
}

#[test]
fn a_beacon_carries_its_bss_s_channel_switch_announcement() {
    use crate::channel_switch::{ChannelSwitch, ChannelSwitchMode, SecondaryChannelOffset};

    let frame = beacon(&[37, 3, 1, 11, 4, 62, 1, 3]);
    assert_eq!(
        parse_sta_beacon(&frame, Eui48::new(BSSID), aid(17), Band::Ghz2_4)
            .map(|beacon| beacon.observation.channel_switch),
        Ok(Some(Ok(ChannelSwitch {
            mode: ChannelSwitchMode::StopTransmitting,
            channel_number: 11,
            count: 4,
            operating_class: None,
            secondary: SecondaryChannelOffset::Below,
        })))
    );
    // A reserved switch mode spoils the announcement, not the beacon: its
    // traffic indication still counts.
    let observation = parse_sta_beacon(
        &beacon(&[ElementId::TIM.value(), 4, 0, 3, 0, 0, 37, 3, 7, 11, 4]),
        Eui48::new(BSSID),
        aid(17),
        Band::Ghz2_4,
    )
    .unwrap()
    .observation;
    assert_eq!(
        observation.channel_switch,
        Some(Err(crate::channel_switch::ChannelSwitchError::Malformed))
    );
    assert!(observation.tim.is_some());
}

fn parse_sta_beacon_never_panics(count: usize) {
    let mut protection = std::vec![ElementId::ERP.value(), 1, 0x07];
    let mut ht_operation = [0_u8; 24];
    ht_operation[..3].copy_from_slice(&[ElementId::HT_OPERATION.value(), 22, 6]);
    ht_operation[4] = 0x05;
    protection.extend_from_slice(&ht_operation);
    protection.extend_from_slice(&[
        ElementId::EXTENSION.value(),
        7,
        ElementIdExtension::HE_OPERATION.value(),
        0x00,
        0x04,
        0,
        5,
        0xfd,
        0xff,
    ]);
    let seeds = [
        beacon(&[ElementId::TIM.value(), 4, 0, 3, 0x03, 0x02]),
        beacon(&[ElementId::TIM.value(), 6, 1, 3, 0xfe, 0, 0, 0xff]),
        beacon(&protection),
        beacon(&[37, 3, 1, 11, 4, 62, 1, 3]),
        beacon(&[ElementId::TIM.value(), 4, 0, 3, 0, 0, 37, 3, 7, 11, 4]),
        beacon(&[60, 4, 0, 117, 40, 2]),
    ];
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(std::vec::Vec::as_slice).collect();
    let mut round = 0_usize;
    crate::fuzz::inputs(&seeds, count, 160, |mpdu| {
        round = round.wrapping_add(1);
        let association_id = [0, 1, 17, 2007, 0x3fff, 0xffff][round % 6];
        let Ok(beacon) =
            parse_sta_beacon(mpdu, Eui48::new(BSSID), aid(association_id), Band::Ghz2_4)
        else {
            return;
        };
        if let Ok(erp) = beacon.erp {
            let _ = erp.information().count();
        }
        if let Some(Ok(announcement)) = beacon.observation.channel_switch {
            let _ = announcement.target(crate::channel::Band::Ghz2_4);
            let _ = announcement.target(crate::channel::Band::Ghz5);
        }
    });
}

#[test]
fn parse_sta_beacon_never_panics_on_received_bytes() {
    parse_sta_beacon_never_panics(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn parse_sta_beacon_never_panics_on_received_bytes_full() {
    parse_sta_beacon_never_panics(crate::fuzz::FULL);
}

#[test]
fn the_highest_association_id_reads_the_last_bit_of_its_octet() {
    // AID 2007 is bit seven of octet 250; a bitmap offset of 250 (encoded
    // 250 in bits 7:1) makes it the first bitmap octet.
    let frame = beacon(&[ElementId::TIM.value(), 4, 1, 3, 250, 0x80]);
    let tim = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(2007), Band::Ghz2_4)
        .unwrap()
        .observation
        .tim
        .unwrap();
    assert_eq!(tim.unicast, BufferedTraffic::Buffered);
    assert_eq!(tim.group, BufferedTraffic::Clear);
    // A TIM without a bitmap octet, or with DTIM period zero, is malformed.
    for tim in [
        &[ElementId::TIM.value(), 3, 0, 3, 0][..],
        &[ElementId::TIM.value(), 4, 0, 0, 0, 0],
    ] {
        assert_eq!(
            parse_sta_beacon(&beacon(tim), Eui48::new(BSSID), aid(1), Band::Ghz2_4),
            Err(StaBeaconError::MalformedTim)
        );
    }
    // A lone trailing octet cannot be an element header.
    let mut frame = beacon(&[]);
    frame.push(ElementId::TIM.value());
    assert_eq!(
        parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4),
        Err(StaBeaconError::MalformedInformationElement)
    );
    assert_eq!(
        parse_sta_beacon(
            &frame[..FIXED_BEACON_LENGTH - 1],
            Eui48::new(BSSID),
            aid(1),
            Band::Ghz2_4
        ),
        Err(StaBeaconError::Truncated)
    );
}

/// An HT Operation of another length and another extension element carry no
/// protection.
#[test]
fn protection_comes_from_the_elements_that_carry_it() {
    let mut ht_operation = [0_u8; 25];
    ht_operation[..2].copy_from_slice(&[ElementId::HT_OPERATION.value(), 23]);
    ht_operation[4] = 0x05;
    let capabilities = [255, 7, 35, 0x00, 0x04, 0, 5, 0xfd, 0xff];
    for elements in [&ht_operation[..], &capabilities] {
        let observation =
            parse_sta_beacon(&beacon(elements), Eui48::new(BSSID), aid(1), Band::Ghz2_4)
                .unwrap()
                .observation;
        assert_eq!(observation.operation, StaBeaconOperation::SILENT);
    }
}

/// The primary channel is the HT Operation element's where the beacon has one, else the DSSS Parameter
/// Set's, in whichever order they come; a number that the band has not is told as such.
#[test]
fn a_beacon_names_its_primary_channel() {
    let named = |elements: &[&[u8]], band| {
        parse_sta_beacon(&beacon(&elements.concat()), Eui48::new(BSSID), aid(1), band)
            .unwrap()
            .observation
            .primary
            .map(|primary| primary.map(Channel::number).ok())
    };
    let dsss = [3, 1, 6];
    let mut ht = [0; 24];
    ht[..3].copy_from_slice(&[61, 22, 11]);
    for (elements, primary) in [
        (&[][..], None),
        (&[&dsss[..]], Some(Some(6))),
        (&[&dsss, &ht], Some(Some(11))),
        (&[&ht, &dsss], Some(Some(11))),
        (&[&[3, 1, 36]], Some(None)),
    ] {
        assert_eq!(named(elements, Band::Ghz2_4), primary, "{elements:?}");
    }
    assert_eq!(named(&[&[3, 1, 36]], Band::Ghz5), Some(Some(36)));
}

/// The count and the color of a BSS that goes to another one, beside what it says of the present one.
#[test]
fn a_beacon_announces_another_color() {
    let mut elements = std::vec![255, 7, 36, 0, 0, 0, 0x80 | 5, 0xfc, 0xff];
    elements.extend_from_slice(&[255, 3, 42, 2, 41]);
    let frame = beacon(&elements);
    let observation = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(1), Band::Ghz2_4)
        .unwrap()
        .observation;
    let change = observation.color_change.unwrap();
    assert_eq!(change.color().get(), 41);
    assert_eq!(
        change.ends_in(observation.interval),
        oer_portable_time_values::Duration::from_micros(204_800)
    );
    assert!(matches!(
        observation.operation.he,
        HeOperationSaid::Operates { color, .. } if color == names(5, false, true)
    ));
}

/// The map of a TIM element: its Bitmap Control and what stands behind it.
fn map<'a>(body: &'a [u8]) -> Tim<'a> {
    Tim::read(body).expect("a map")
}

/// The bits of `all` that a map says.
fn said(tim: Tim<'_>, among: Among, all: u16) -> std::vec::Vec<u16> {
    let buffered = |bit: &u16| tim.says(*bit, among) == BufferedTraffic::Buffered;
    (0..all).filter(buffered).collect()
}

/// IEEE Std 802.11-2024, Annex L, examples 5 to 7.
#[test]
fn the_map_of_a_set_is_read_whichever_octets_it_leaves_out() {
    let of = |n| Among::Set(BssidSetSize::of_indicator(n).unwrap());
    let eight = map(&[0, 1, 0x01, 0x08, 0x10, 0x42, 0x01]);
    assert_eq!(said(eight, of(3), 64), [3, 12, 17, 22, 24]);
    assert_eq!(eight.group(), BufferedTraffic::Buffered);
    let sixteen = [3, 39];
    assert_eq!(
        said(map(&[0, 1, 0, 0x08, 0, 0, 0, 0x80]), of(4), 2008),
        sixteen
    );
    let short = map(&[0, 1, 0x02, 0x08, 0, 0x80]);
    assert_eq!(said(short, of(4), 2008), sixteen);
    // The same octets of a network alone: the first of them is the third of its map.
    assert_eq!(said(short, Among::Nobody, 2008), [19, 39]);
    // Nothing for anybody is one octet.
    assert_eq!(said(map(&[0, 1, 0, 0]), of(8), 2008), []);
}

/// Each map that an access point may make of some traffic, by both of its ways, says that traffic.
#[test]
fn a_map_of_a_set_says_what_was_put_into_it() {
    let mut rng = crate::fuzz::XorShift::new(763);
    for _ in 0..2_000 {
        let n = 1 + rng.below(8) as u8;
        let members = 1_usize << n;
        let mut whole = [0_u8; 251];
        let mut bits = std::vec::Vec::new();
        for _ in 0..rng.below(4) {
            bits.push(rng.below(members) as u16);
        }
        for _ in 0..=rng.below(4) {
            bits.push((members + rng.below(2008 - members)) as u16);
        }
        bits.sort_unstable();
        bits.dedup();
        for bit in &bits {
            whole[usize::from(bit / 8)] |= 1 << (bit % 8);
        }
        let among = Among::Set(BssidSetSize::of_indicator(n).unwrap());
        // N0, N1 and N2 of the clause (9.4.2.5.1).
        let first = members.div_ceil(8);
        let last = whole.iter().rposition(|octet| *octet != 0).unwrap();
        let zeros = whole[first..]
            .iter()
            .take_while(|octet| **octet == 0)
            .count();
        let left_out = zeros / 2 * 2;
        let all = [&[0, 1, 0][..], &whole[..=last]].concat();
        let short = [
            &[0, 1, (left_out as u8 / 2) << 1][..],
            &whole[..first],
            &whole[first + left_out..=last],
        ]
        .concat();
        for body in [all, short] {
            assert_eq!(said(map(&body), among, 2008), bits, "a set of 2^{n}");
        }
    }
}

/// Of two octets left out behind the first one: association identifier 5 is in the first, and 21 in one that is not there.
#[test]
fn a_beacon_with_a_set_has_the_map_of_one() {
    let short = [ElementId::TIM.value(), 5, 1, 3, 0x02, 0x20, 0x80];
    let unicast = |elements: &[u8], own| {
        let frame = beacon(elements);
        let beacon = parse_sta_beacon(&frame, Eui48::new(BSSID), aid(own), Band::Ghz2_4);
        beacon.unwrap().observation.tim.unwrap().unicast
    };
    let set = [ElementId::MULTIPLE_BSSID.value(), 1, 1];
    let among = [&short[..], &set].concat();
    use BufferedTraffic::{Buffered, Clear};
    assert_eq!(
        [5, 21, 31].map(|own| unicast(&among, own)),
        [Buffered, Clear, Buffered]
    );
    assert_eq!(
        [5, 21, 31].map(|own| unicast(&short, own)),
        [Clear, Buffered, Buffered]
    );
}
