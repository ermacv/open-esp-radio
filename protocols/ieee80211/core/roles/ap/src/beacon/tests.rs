use oer_protocols_ieee80211_wire::{
    ap::profile::{LegacyRates, WmmParameters},
    beacon::dtim,
    channel::ChannelWidth,
    extensions::wmm::WmmAcParameters,
    ht::HtLocalCapabilities,
};

use super::*;

/// An advertisement of one-stream HT with the ordinary legacy rates.
pub(crate) const ADVERTISEMENT: Advertisement = match Advertisement::new(
    LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    ),
    HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x0c, 0x10]),
        0x03,
        0xff,
        0x01,
    ),
    match WmmParameters::new(
        4,
        oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
        [WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_bounded::bits::U8::constant::<3>(),
            ecw_min: oer_portable_bounded::bits::U8::constant::<4>(),
            ecw_max: oer_portable_bounded::bits::U8::constant::<10>(),
            txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(0),
        }; 4],
    ) {
        Some(value) => value,
        None => panic!("the WMM parameters fit their fields"),
    },
    oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0x21, 0x04]),
) {
    Some(value) => value,
    None => panic!("the advertisement leaves Privacy to the security mode"),
};

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// Write the template of a 100 TU, DTIM 2 WPA2 BSS on `channel`.
fn write(beacon: &mut ApBeacon, channel: Channel) {
    beacon
        .write(&ApBeaconTemplate {
            advertisement: &ADVERTISEMENT,
            access_point: Eui48::new([2; 6]),
            ssid: &Ssid::new(b"ap").unwrap(),
            channel,
            interval: TimeUnits::new(100),
            dtim_period: 2,
            security: ApSecurityPolicy::Wpa2Personal,
        })
        .unwrap();
}

fn beacon() -> ApBeacon {
    let mut beacon = ApBeacon::blank();
    write(
        &mut beacon,
        Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(),
    );
    beacon
}

fn aids(values: &[u16]) -> impl Iterator<Item = AssociationId> + Clone {
    values
        .iter()
        .map(|value| AssociationId::new(*value).unwrap())
}

const NOBODY: &[u16] = &[];

#[test]
fn a_blank_place_makes_no_beacon_and_a_refused_template_leaves_it_blank() {
    let make = |place: &mut ApBeacon| {
        place
            .frame(
                at(0),
                SequenceNumber::ZERO,
                aids(NOBODY),
                BufferedTraffic::Clear,
            )
            .is_some()
    };
    assert!(!make(&mut ApBeacon::blank()));
    let mut place = beacon();
    assert!(make(&mut place));
    assert_eq!(
        place.write(&ApBeaconTemplate {
            advertisement: &ADVERTISEMENT,
            access_point: Eui48::new([2; 6]),
            ssid: &Ssid::new(b"ap").unwrap(),
            channel: Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(),
            interval: TimeUnits::new(100),
            dtim_period: 0,
            security: ApSecurityPolicy::Open,
        }),
        Err(ApBeaconBuildError::InvalidDtimPeriod)
    );
    assert!(place.advertisement().is_empty());
    assert!(!make(&mut place));
}

#[test]
fn a_beacon_carries_its_number_who_waits_and_the_group_in_a_dtim_alone() {
    let mut beacon = beacon();
    assert_eq!(beacon.interval(), Duration::from_micros(102_400));
    for (tsf, count, group) in [
        (0, 1, BufferedTraffic::Clear),
        (102_400, 0, BufferedTraffic::Buffered),
        (204_800, 1, BufferedTraffic::Clear),
    ] {
        let frame = beacon
            .frame(
                at(tsf),
                SequenceNumber::new(4).unwrap(),
                aids(&[1, 9]),
                BufferedTraffic::Buffered,
            )
            .unwrap();
        assert_eq!(frame.group, group);
        let (offset, dtim_count, period) = dtim(frame.bytes).unwrap();
        assert_eq!((dtim_count, period), (count, 2));
        assert_eq!(frame.bytes[offset + 4], u8::from(count == 0));
        assert_eq!(frame.bytes[offset + 5..offset + 7], [0x02, 0x02]);
        assert_eq!(frame.bytes[22..24], [0x40, 0]);
        assert_eq!(frame.bytes[24..32], [0; 8]);
    }
    // Without group traffic a DTIM beacon announces none.
    let frame = beacon
        .frame(
            at(102_400),
            SequenceNumber::ZERO,
            aids(NOBODY),
            BufferedTraffic::Clear,
        )
        .unwrap();
    assert_eq!(frame.group, BufferedTraffic::Clear);
}

#[test]
fn an_announced_switch_counts_down_in_each_beacon_until_it_is_due() {
    use oer_protocols_ieee80211_wire::channel_switch::{
        ChannelSwitchMode, SecondaryChannelOffset, parse_channel_switch,
    };

    let mut beacon = beacon();
    let announced = |frame: &[u8]| parse_channel_switch(&frame[36..]).unwrap();
    let target = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
    let switch = ChannelSwitch::to(target, ChannelSwitchMode::Continue, 2);
    assert_eq!(
        beacon.announce_channel_switch(ChannelSwitch { count: 0, ..switch }),
        Err(ApChannelSwitchError::ZeroCount)
    );
    beacon.announce_channel_switch(switch).unwrap();
    // A probe response repeats the announcement.
    assert_eq!(announced(beacon.advertisement()), Some(switch));

    let sequence = SequenceNumber::new(4).unwrap();
    let mut counts = [0_u8; 2];
    for tbtt in 1..=2_u64 {
        assert_eq!(beacon.channel_switch_due(), None);
        // A wider TIM moves the announcement with the elements after it.
        let waiting: &[u16] = if tbtt == 2 { &[9] } else { &[] };
        let frame = beacon
            .frame(
                at(tbtt * 102_400),
                sequence,
                aids(waiting),
                BufferedTraffic::Clear,
            )
            .unwrap()
            .bytes;
        let carried = announced(frame).unwrap();
        assert_eq!(carried.secondary, SecondaryChannelOffset::Above);
        assert_eq!(
            carried.target(oer_protocols_ieee80211_wire::channel::Band::Ghz2_4),
            Ok(target)
        );
        counts[usize::try_from(tbtt).unwrap() - 1] = carried.count;
        assert!(dtim(frame).is_some());
    }
    assert_eq!(counts, [2, 1]);
    // No beacon goes out on the old channel once the switch is due.
    assert_eq!(
        beacon.channel_switch_due().map(|due| due.channel_number),
        Some(1)
    );
    let next = |beacon: &mut ApBeacon| {
        beacon
            .frame(
                at(3 * 102_400),
                sequence,
                aids(NOBODY),
                BufferedTraffic::Clear,
            )
            .map(|frame| frame.bytes.to_vec())
    };
    assert_eq!(next(&mut beacon), None);

    // Written again for the new channel, the template drops the
    // announcement.
    write(
        &mut beacon,
        Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap(),
    );
    assert_eq!(beacon.channel_switch(), None);
    let frame = next(&mut beacon).unwrap();
    assert_eq!(announced(&frame), None);
    // The DS Parameter Set names the new channel.
    let ds = frame[36..]
        .windows(3)
        .position(|window| window[0] == 3 && window[1] == 1)
        .unwrap();
    assert_eq!(frame[36 + ds + 2], 1);
}
