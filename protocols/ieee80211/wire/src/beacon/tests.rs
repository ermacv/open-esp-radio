use std::{vec, vec::Vec};

use super::*;
use crate::{ap::profile::tests::TEST_ADVERTISEMENT, phy::LegacyRate};
use oer_portable_values_bounded::Index;

use crate::channel::{Channel, ChannelWidth, Ghz2_4Channel};
use crate::channel_switch::{ChannelSwitchMode, OperatingClass, parse_channel_switch};
use crate::ht::HtDuplicateMcs32;
use crate::protection::{ErpProtection, HtOperationProtection, HtProtectionMode};
use crate::rates::AdvertisedRate::{Basic, Other};
use crate::rates::SupportedRate;
use crate::scan::parse_management;
use crate::security::test_elements;
use crate::sequence::seq;
use crate::tsf::{Tbtt, TimeUnits};

mod golden;

const AP: [u8; 6] = [0x02, 0, 0, 0, 0, 1];

fn channel(width: ChannelWidth) -> ApChannel {
    let channel = Channel::from_ghz2_4_channel(Ghz2_4Channel::new(6, width).unwrap());
    ApChannel::new(channel, &TEST_ADVERTISEMENT).unwrap()
}

/// A 100 TU BSS on the 20 MHz channel 6 with `security`.
pub(crate) fn bss(security: &BssSecurityElements) -> ApBss<'static> {
    static SSID: std::sync::LazyLock<Ssid> =
        std::sync::LazyLock::new(|| Ssid::new(b"open-radio-ap").unwrap());
    ApBss {
        he: None,
        advertisement: &TEST_ADVERTISEMENT,
        access_point: Eui48::new(AP),
        ssid: &SSID,
        channel: channel(ChannelWidth::Mhz20),
        country: &crate::country::tests::TEST_COUNTRY,
        interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
        security: *security,
        protection: ApBssProtection::default(),
        switch: None,
    }
}

/// The beacon of `bss` at the target time of `number` with a DTIM period of two.
fn beacon_at(bss: &ApBss<'_>, number: u64, group: GroupTraffic, waiting: &[u8]) -> Vec<u8> {
    let dtim_period = DtimPeriod::new(2).unwrap();
    let mut places = ApWaiting::NONE;
    for place in waiting {
        places.mark(Index::new(usize::from(*place)).unwrap());
    }
    let mut output = [0xa5; AP_BEACON_CAPACITY];
    let count = dtim_period.count_at(tbtt(number));
    let tim = bss.tim(dtim_period, count);
    let length = bss.write_beacon(&mut output);
    assert_eq!(tim.count(), count);
    let length = tim.put(&mut output, length, group, &places).unwrap();
    assert!(output[length.get()..].iter().all(|octet| *octet == 0xa5));
    length.prefix(&output).to_vec()
}

/// The target time of `number`, the first one's being zero.
fn tbtt(number: u64) -> Tbtt {
    let interval = BeaconInterval::new(TimeUnits::new(1)).unwrap();
    Tbtt::last(interval, TsfInstant::from_micros(number * 1_024))
}

/// A beacon of `bss` that is no DTIM one, nothing waiting.
pub(crate) fn written(bss: &ApBss<'_>) -> Vec<u8> {
    beacon_at(bss, 1, GroupTraffic::Nothing, &[])
}

/// The elements of a beacon or a probe response.
fn elements(frame: &[u8]) -> Vec<&[u8]> {
    let mut rest = &frame[FIXED_LEN..];
    let mut elements = Vec::new();
    while !rest.is_empty() {
        let (element, after) = rest.split_at(2 + usize::from(rest[1]));
        elements.push(element);
        rest = after;
    }
    elements
}

/// The body of the one element `id`.
fn element(frame: &[u8], id: u8) -> Option<Vec<u8>> {
    let mut found = elements(frame)
        .into_iter()
        .filter(|element| element[0] == id);
    let element = found.next()?;
    assert!(found.next().is_none(), "one element {id}");
    Some(element[2..].to_vec())
}

#[test]
fn builds_the_bounded_wpa2_ht20_beacon() {
    let beacon = written(&bss(&test_elements::WPA2_PERSONAL));
    assert_eq!(beacon[..2], [0x80, 0]);
    assert_eq!(beacon[4..10], [0xff; 6]);
    assert_eq!(beacon[10..16], AP);
    assert_eq!(beacon[16..22], AP);
    assert_eq!(beacon[22..24], [0; 2], "who lays it numbers it");
    assert_eq!(
        beacon[24..32],
        [0; 8],
        "the transmitter writes the Timestamp"
    );
    assert_eq!(beacon[32..34], [100, 0]);
    let ids: Vec<u8> = elements(&beacon).iter().map(|element| element[0]).collect();
    assert_eq!(ids, [0, 1, 3, 5, 7, 42, 50, 48, 59, 45, 61, 127, 221]);
    assert_eq!(element(&beacon, 127), Some(vec![0x04]));
    assert_eq!(
        element(&beacon, 7),
        Some(vec![b'X', b'Y', 4, 201, 81, 0, 1, 13, 20, 0])
    );
    assert_eq!(element(&beacon, 59), Some(vec![81, 81]));
    assert_eq!(element(&beacon, 3), Some(vec![6]));
    assert_eq!(element(&beacon, 42), Some(vec![0]));
    assert_eq!(
        element(&beacon, 48).as_deref(),
        Some(&test_elements::WPA2_PERSONAL_RSNE[2..])
    );
    assert_eq!(element(&beacon, 45).unwrap().len(), 26);
    assert_eq!(element(&beacon, 61).unwrap()[0], 6);
}

/// The DTIM Count counts down over the period from the TSF's zero, whose beacon is a DTIM one. The group's frames are announced where
/// it is zero, and behind it while what was announced has not all gone.
#[test]
fn the_access_point_s_tsf_drives_the_dtim_count_and_the_group_s_bit() {
    use GroupTraffic::{Going, Nothing, Waits};
    let bss = bss(&BssSecurityElements::OPEN);
    for (number, group, tim) in [
        (0, Waits, [0, 2, 1, 0]),
        (0, Going, [0, 2, 1, 0]),
        // No DTIM beacon: what waits for the next one is not said, what goes yet is.
        (1, Waits, [1, 2, 0, 0]),
        (1, Going, [1, 2, 1, 0]),
        (2, Waits, [0, 2, 1, 0]),
        (3, Waits, [1, 2, 0, 0]),
        (4, Nothing, [0, 2, 0, 0]),
    ] {
        let beacon = beacon_at(&bss, number, group, &[]);
        assert_eq!(element(&beacon, 5).unwrap(), tim, "at {number}");
    }
    // Over the longest period, from its first beacon to its DTIM one.
    let period = DtimPeriod::new(255).unwrap();
    let count = |number: u64| period.count_at(tbtt(number)).get();
    assert_eq!([0, 1, 254, 255, 256].map(count), [0, 254, 1, 0, 254]);
    assert_eq!(DtimPeriod::new(0), None);
    assert_eq!(BeaconInterval::new(TimeUnits::ZERO), None);
}

#[test]
fn the_tim_is_the_canonical_bitmap_of_who_waits_and_what_follows_it_stays() {
    let bss = bss(&BssSecurityElements::OPEN);
    let nobody = written(&bss);
    // (the places that wait, Bitmap Control, the Partial Virtual Bitmap): a
    // place's identifier is its number and one.
    for (waiting, control, bitmap) in [
        (&[][..], 0, &[0][..]),
        (&[0], 0, &[0x02]),
        (&[6, 7, 14], 0, &[0x80, 0x81]),
        // N1 is even: a bit in octet 1 keeps octet 0.
        (&[8], 0, &[0x00, 0x02]),
        (&[24], 2, &[0x00, 0x02]),
        (&[15, 39], 2, &[0x01, 0, 0, 0x01]),
        (&[254], 30, &[0x00, 0x80]),
        (&[255], 32, &[0x01]),
    ] {
        let beacon = beacon_at(&bss, 1, GroupTraffic::Nothing, waiting);
        let mut tim = vec![1, 2, control];
        tim.extend_from_slice(bitmap);
        assert_eq!(element(&beacon, 5), Some(tim), "{waiting:?}");
        let others = |frame: &[u8]| -> Vec<Vec<u8>> {
            elements(frame)
                .into_iter()
                .filter(|element| element[0] != 5)
                .map(<[u8]>::to_vec)
                .collect()
        };
        assert_eq!(others(&beacon), others(&nobody));
    }
}

#[test]
fn a_wpa3_beacon_carries_its_rsne_and_rsnxe_to_the_scan_record() {
    let beacon = written(&bss(&test_elements::WPA3_PERSONAL));
    assert_ne!(beacon[34] & 0x10, 0);
    let record = parse_management(&beacon, crate::channel::Band::Ghz2_4).unwrap();
    assert!(record.privacy());
    assert_eq!(record.rsn_ie_bytes(), test_elements::WPA3_PERSONAL_RSNE);
    assert_eq!(record.rsnxe_bytes(), test_elements::SAE_H2E_RSNXE);
}

/// A management frame of another subtype with a beacon's body is no scan
/// record.
#[test]
fn only_a_beacon_or_a_probe_response_is_a_scan_record() {
    let mut frame = written(&bss(&test_elements::WPA3_PERSONAL));
    assert!(parse_management(&frame, crate::channel::Band::Ghz2_4).is_some());
    // Probe Response, subtype 5.
    frame[0] = 0x50;
    assert!(parse_management(&frame, crate::channel::Band::Ghz2_4).is_some());
    // Probe Request, subtype 4.
    frame[0] = 0x40;
    assert!(parse_management(&frame, crate::channel::Band::Ghz2_4).is_none());
}

#[test]
fn ht40_beacon_advertises_the_validated_secondary_channel() {
    let beacon = written(&ApBss {
        channel: channel(ChannelWidth::Mhz40Above),
        ..bss(&test_elements::WPA2_PERSONAL)
    });
    let capability = element(&beacon, 45).unwrap();
    assert_eq!(capability[..2], [0x6e, 0x10]);
    assert_eq!(
        capability[HtDuplicateMcs32::CAPABILITY_IE_BYTE - 2] & HtDuplicateMcs32::CAPABILITY_IE_MASK,
        0,
        "the AP must not advertise unqualified local MCS32 reception"
    );
    assert_eq!(
        capability[15], 0x01,
        "the AP must advertise only the implemented equal MCS0..MCS7 sets"
    );
    assert_eq!(element(&beacon, 61).unwrap()[..2], [6, 0x05]);
}

#[test]
fn the_erp_and_ht_operation_elements_carry_the_protection() {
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
    let plain = bss(&BssSecurityElements::OPEN);
    let beacon = written(&ApBss {
        protection,
        ..plain
    });
    assert_eq!(element(&beacon, 42), Some(vec![0x07]));
    assert_eq!(element(&beacon, 61).unwrap()[2], 0x07);
    let changed = written(&plain)
        .iter()
        .zip(&beacon)
        .filter(|(before, after)| before != after)
        .count();
    assert_eq!(changed, 2, "nothing else says it");
}

/// The test advertisement with the OFDM rates a 5 GHz BSS carries: 6, 12
/// and 24 Mbit/s basic.
const OFDM_ADVERTISEMENT: Advertisement = Advertisement::new(
    LegacyRates::new(
        [
            Basic(SupportedRate::Ofdm6M),
            Other(SupportedRate::Ofdm9M),
            Basic(SupportedRate::Ofdm12M),
            Other(SupportedRate::Ofdm18M),
            Basic(SupportedRate::Ofdm24M),
            Other(SupportedRate::Ofdm36M),
            Other(SupportedRate::Ofdm48M),
            Other(SupportedRate::Ofdm54M),
        ],
        [
            Basic(SupportedRate::Ofdm6M),
            Basic(SupportedRate::Ofdm12M),
            Basic(SupportedRate::Ofdm24M),
            Other(SupportedRate::Ofdm54M),
        ],
    ),
    TEST_ADVERTISEMENT.ht,
    TEST_ADVERTISEMENT.wmm,
    crate::management::CapabilityInformation::from_bytes([0x01, 0x00]),
)
.unwrap();

/// The band carries the advertisement's rates, and one of them is basic: the lowest is the BSS's own.
/// Which channels there are is the country's to say.
#[test]
fn a_channel_belongs_to_an_advertisement_of_its_band() {
    let ghz5 = Channel::ghz5(36, ChannelWidth::Mhz40Above).unwrap();
    assert_eq!(ApChannel::new(ghz5, &TEST_ADVERTISEMENT), None);
    let of = ApChannel::new(ghz5, &OFDM_ADVERTISEMENT).unwrap();
    assert_eq!((of.get(), of.rate()), (ghz5, LegacyRate::Ofdm6M));
    let six = Basic(SupportedRate::Ofdm6M);
    // One DSSS rate among the extended ones is enough.
    for rate in [
        Basic(SupportedRate::Dsss1M),
        Other(SupportedRate::Dsss2M),
        Other(SupportedRate::Cck5M5),
        Basic(SupportedRate::Cck11M),
    ] {
        let mut advertisement = OFDM_ADVERTISEMENT;
        advertisement.legacy_rates = LegacyRates::new([six; 8], [six, six, six, rate]);
        assert_eq!(ApChannel::new(ghz5, &advertisement), None, "{rate:?}");
    }
    for number in [1, 13, 14] {
        let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
        let rate = |advertisement: &_| ApChannel::new(channel, advertisement).map(ApChannel::rate);
        assert_eq!(rate(&TEST_ADVERTISEMENT), Some(LegacyRate::Dsss1M));
        assert_eq!(rate(&OFDM_ADVERTISEMENT), Some(LegacyRate::Ofdm6M));
        // The lowest may be an extended one; no basic one is no channel.
        let mut advertisement = OFDM_ADVERTISEMENT;
        advertisement.legacy_rates = LegacyRates::new(
            [Basic(SupportedRate::Ofdm24M); 8],
            [
                Other(SupportedRate::Ofdm6M),
                Basic(SupportedRate::Ofdm12M),
                Basic(SupportedRate::Ofdm12M),
                Basic(SupportedRate::Ofdm12M),
            ],
        );
        assert_eq!(rate(&advertisement), Some(LegacyRate::Ofdm12M));
        advertisement.legacy_rates = LegacyRates::new(
            [Other(SupportedRate::Ofdm6M); 8],
            [Other(SupportedRate::Ofdm12M); 4],
        );
        assert_eq!(rate(&advertisement), None);
    }
}

#[test]
fn a_5_ghz_beacon_carries_no_dsss_parameter_set_and_no_erp() {
    let ghz5 = Channel::ghz5(36, ChannelWidth::Mhz40Above).unwrap();
    let beacon = written(&ApBss {
        advertisement: &OFDM_ADVERTISEMENT,
        channel: ApChannel::new(ghz5, &OFDM_ADVERTISEMENT).unwrap(),
        ..bss(&test_elements::WPA2_PERSONAL)
    });
    assert_eq!(element(&beacon, 3), None);
    assert_eq!(element(&beacon, 42), None);
    // The HT Operation names channel 36 with its secondary above.
    let operation = element(&beacon, 61).unwrap();
    assert_eq!((operation[0], operation[1] & 0x03), (36, 1));
}

#[test]
fn a_probe_response_is_the_beacon_without_its_tim_to_one_peer_with_the_tsf() {
    const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
    let switch = ChannelSwitch::to(
        Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap(),
        ChannelSwitchMode::Continue,
        3,
    );
    for security in [
        BssSecurityElements::OPEN,
        test_elements::WPA2_PERSONAL,
        test_elements::WPA3_PERSONAL,
    ] {
        for switch in [None, Some(switch)] {
            let bss = ApBss {
                switch,
                ..bss(&security)
            };
            let beacon = beacon_at(&bss, 0, GroupTraffic::Nothing, &[3]);
            let mut output = [0; AP_PROBE_RESPONSE_CAPACITY];
            let length = bss.write_probe_response(
                &mut output,
                Eui48::new(PEER),
                seq(7),
                TsfInstant::from_micros(12345),
            );
            let response = length.prefix(&output);
            assert_eq!(response[..4], [0x50, 0, 0, 0]);
            assert_eq!(response[4..10], PEER);
            assert_eq!(response[10..22], beacon[10..22]);
            assert_eq!(response[22..24], [0x70, 0]);
            assert_eq!(response[24..32], 12345_u64.to_le_bytes());
            assert_eq!(response[32..36], beacon[32..36]);
            let expected: Vec<&[u8]> = elements(&beacon)
                .into_iter()
                .filter(|element| element[0] != 5)
                .collect();
            assert_eq!(elements(response), expected);
            assert_eq!(parse_channel_switch(&response[36..]), Ok(switch));
        }
    }
}

/// The elements go in the order of their frame's table (IEEE Std
/// 802.11-2024, 9.3.3.2, Table 9-62, and 9.3.3.10, Table 9-69), the
/// vendor's own last, whatever the band, the security and the announcement.
#[test]
fn the_elements_go_in_the_order_of_their_frames_table() {
    // The SSID, the rates, the DSSS Parameter Set, the TIM, the Country, the Channel
    // Switch Announcement with its Secondary Channel Offset, the ERP, the
    // Extended Supported Rates, the RSNE, the Extended Channel Switch
    // Announcement, the Supported Operating Classes, the HT Capabilities and Operation, the Extended
    // Capabilities, the RSNXE, WMM.
    const ORDER: [u8; 17] = [
        0, 1, 3, 5, 7, 37, 62, 42, 50, 48, 60, 59, 45, 61, 127, 244, 221,
    ];
    let to = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
    let plain = ChannelSwitch::to(to, ChannelSwitchMode::Continue, 3);
    let extended = ChannelSwitch::extended_to(to, ChannelSwitchMode::Continue, 3);
    let ghz5 = ApBss {
        advertisement: &OFDM_ADVERTISEMENT,
        channel: ApChannel::new(
            Channel::ghz5(36, ChannelWidth::Mhz20).unwrap(),
            &OFDM_ADVERTISEMENT,
        )
        .unwrap(),
        ..bss(&test_elements::WPA3_PERSONAL)
    };
    for (bss, switch, absent) in [
        (bss(&test_elements::WPA3_PERSONAL), Some(plain), &[60][..]),
        (
            bss(&test_elements::WPA3_PERSONAL),
            Some(extended),
            &[37, 62],
        ),
        (
            bss(&BssSecurityElements::OPEN),
            None,
            &[37, 62, 48, 60, 244],
        ),
        (ghz5, Some(extended), &[3, 37, 62, 42]),
    ] {
        let bss = ApBss { switch, ..bss };
        let ids = |frame: &[u8]| -> Vec<u8> {
            elements(frame).iter().map(|element| element[0]).collect()
        };
        let expected = |also: &[u8]| -> Vec<u8> {
            let there = |id: &u8| !absent.contains(id) && !also.contains(id);
            ORDER.into_iter().filter(there).collect()
        };
        assert_eq!(ids(&written(&bss)), expected(&[]));
        let mut output = [0; AP_PROBE_RESPONSE_CAPACITY];
        let length = bss.write_probe_response(
            &mut output,
            Eui48::new([2, 0, 0, 0, 0, 2]),
            seq(7),
            TsfInstant::EPOCH,
        );
        assert_eq!(ids(length.prefix(&output)), expected(&[5]));
    }
}

/// The class is that of the channel that the network is on: a move that is announced changes nothing
/// of it, and the beacons behind the move say the new one.
#[test]
fn the_class_goes_with_the_channel() {
    let class = |bss: &ApBss<'_>| OperatingClass::new(element(&written(bss), 59).unwrap()[0]);
    let before = ApBss {
        switch: Some(ChannelSwitch::to(
            channel(ChannelWidth::Mhz40Above).get(),
            ChannelSwitchMode::Continue,
            3,
        )),
        ..bss(&BssSecurityElements::OPEN)
    };
    assert_eq!(class(&before), OperatingClass::GHZ2_4_MHZ20);
    for (width, expected) in [
        (ChannelWidth::Mhz40Above, OperatingClass::GHZ2_4_MHZ40_ABOVE),
        (ChannelWidth::Mhz40Below, OperatingClass::GHZ2_4_MHZ40_BELOW),
    ] {
        let behind = ApBss {
            channel: channel(width),
            ..bss(&BssSecurityElements::OPEN)
        };
        assert_eq!(class(&behind), expected);
    }
}

/// The capacity is the longest beacon's own length, every element at its type's bound: but the
/// country's and the classes', which 5 GHz has more of.
#[test]
fn the_longest_beacon_fills_its_capacity() {
    const RSNE: [u8; RSNE_CAPACITY] = [48; RSNE_CAPACITY];
    const RSNXE: [u8; RSNXE_CAPACITY] = [244; RSNXE_CAPACITY];
    const OVERRIDING: [u8; OVERRIDING_CAPACITY] = [221; OVERRIDING_CAPACITY];
    let ssid = Ssid::new(&[b'a'; MAX_SSID_LEN]).unwrap();
    let network = crate::he::tests::ADVERTISED.network(crate::he::BssColor::new(1).unwrap());
    let longest = ApBss {
        he: Some(&network),
        ssid: &ssid,
        country: &crate::country::tests::LONGEST_OF_2_4_GHZ,
        security: BssSecurityElements::new(&RSNE, &RSNXE)
            .unwrap()
            .overridden(&OVERRIDING)
            .unwrap(),
        switch: Some(ChannelSwitch::to(
            Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap(),
            ChannelSwitchMode::Continue,
            3,
        )),
        ..bss(&BssSecurityElements::OPEN)
    };
    let beacon = beacon_at(&longest, 0, GroupTraffic::Nothing, &[0, 255]);
    // At 2.4 GHz they are 36 triplets, and 4 classes of the 16.
    let country = longest.country.as_bytes().len();
    assert_eq!(country, (5 + 3 * 36_usize).next_multiple_of(2));
    let shorter = COUNTRY_ELEMENT_CAPACITY - country + 16 - 4;
    assert_eq!(beacon.len(), AP_BEACON_CAPACITY - shorter);
    // The two elements of HE go behind the RSNXE and before what is a vendor's.
    let he = [&RSNXE[..], network.elements(), &[221]].concat();
    assert!(beacon.windows(he.len()).any(|octets| octets == he));
    // An extended announcement is no longer.
    assert_eq!(
        ChannelSwitch {
            operating_class: Some(OperatingClass::GHZ2_4_MHZ20),
            ..longest.switch.unwrap()
        }
        .elements()
        .1
        .get(),
        6
    );
    static LONG: [u8; OVERRIDING_CAPACITY + 1] = [0; OVERRIDING_CAPACITY + 1];
    assert_eq!(BssSecurityElements::new(&LONG[..=RSNE_CAPACITY], &[]), None);
    assert_eq!(BssSecurityElements::OPEN.overridden(&LONG), None);
    assert_eq!(
        BssSecurityElements::new(&[], &LONG[..=RSNXE_CAPACITY]),
        None
    );
}

/// A TIM changes nothing of a beacon that it does not belong to, or whose place is too short for
/// it.
#[test]
fn a_tim_goes_into_its_own_beacon_alone() {
    let bss = bss(&BssSecurityElements::OPEN);
    let mut output = [0; AP_BEACON_CAPACITY];
    let period = DtimPeriod::new(1).unwrap();
    let count = period.count_at(Tbtt::FIRST);
    let tim = bss.tim(period, count);
    let length = bss.write_beacon(&mut output);
    let before = output;
    let put = |beacon: &mut [u8], length| {
        tim.put(beacon, length, GroupTraffic::Nothing, &ApWaiting::NONE)
    };
    assert_eq!(
        put(&mut output, Length::<AP_BEACON_CAPACITY>::new(20).unwrap()),
        None
    );
    assert_eq!(put(&mut output[..length.get() + 5], length), None);
    assert_eq!(output, before);
    assert_eq!(
        put(&mut output[..length.get() + 6], length).map(Length::get),
        Some(length.get() + 6)
    );
}
