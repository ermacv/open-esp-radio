use oer_protocols_ieee80211_wire::beacon::TimVirtualBitmap;
use oer_protocols_ieee80211_wire::element::ElementId;
use oer_protocols_ieee80211_wire::management::AssociationId;

use oer_protocols_ieee80211_wire::{
    ap::profile::{LegacyRates, WmmParameters},
    extensions::wmm::WmmAcParameters,
    ht::HtLocalCapabilities,
};

use super::*;

/// An advertisement of one-stream HT with the ordinary legacy rates.
const ADVERTISEMENT: Advertisement = match Advertisement::new(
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

fn publication_beacon(storage: &mut [u8; AP_BEACON_CAPACITY]) -> ApBeacon<'_> {
    ApBeacon::new(
        storage,
        &ADVERTISEMENT,
        [2; 6],
        &Ssid::new(b"ap").unwrap(),
        Channel::ghz2_4(
            6,
            oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
        )
        .unwrap(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::ZERO,
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap()
}

#[test]
fn only_a_delivered_dtim_beacon_releases_its_group_prefix() {
    for outcome in [
        ApBeaconTxOutcome::Delivered,
        ApBeaconTxOutcome::NotDelivered,
        ApBeaconTxOutcome::Indeterminate,
        ApBeaconTxOutcome::Withdrawn,
        ApBeaconTxOutcome::Unsent,
    ] {
        let mut storage = [0; AP_BEACON_CAPACITY];
        let mut beacon = publication_beacon(&mut storage);
        let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
        let publication = beacon
            .prepare(at(102_400), SequenceNumber::ZERO, 3, bitmap.partial())
            .unwrap();
        let (frame, context) = publication.into_parts();
        let (offset, count, _) = dtim(frame).unwrap();
        assert_eq!(count, 0);
        assert_eq!(frame[offset + 4] & 1, 1);
        let release = context
            .complete(outcome)
            .map(|grant| grant.into_frame_count().get());
        assert_eq!(
            release,
            (outcome == ApBeaconTxOutcome::Delivered).then_some(3)
        );
    }
}

#[test]
fn later_buffered_frames_and_tim_phases_do_not_change_a_published_prefix() {
    let mut storage = [0; AP_BEACON_CAPACITY];
    let mut beacon = publication_beacon(&mut storage);
    let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    let first = beacon
        .prepare(at(102_400), SequenceNumber::ZERO, 2, bitmap.partial())
        .unwrap();
    let (first_frame, first_context) = first.into_parts();
    let (offset, count, _) = dtim(first_frame).unwrap();
    assert_eq!(count, 0);
    assert_eq!(first_frame[offset + 4] & 1, 1);

    // Three new group frames arrive after the copied MPDU entered TX. The
    // template now describes a non-DTIM beacon while its old context lives.
    let later = beacon
        .prepare(
            at(204_800),
            SequenceNumber::new(1).unwrap(),
            5,
            bitmap.partial(),
        )
        .unwrap();
    let (later_frame, later_context) = later.into_parts();
    let (offset, count, _) = dtim(later_frame).unwrap();
    assert_eq!(count, 1);
    assert_eq!(later_frame[offset + 4] & 1, 0);
    assert!(
        later_context
            .complete(ApBeaconTxOutcome::Delivered)
            .is_none()
    );
    let release = first_context
        .complete(ApBeaconTxOutcome::Delivered)
        .unwrap();
    assert_eq!(release.into_frame_count().get(), 2);
}

#[test]
fn empty_dtim_never_grants_a_group_release() {
    let mut storage = [0; AP_BEACON_CAPACITY];
    let mut beacon = publication_beacon(&mut storage);
    let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    let (frame, context) = beacon
        .prepare(at(102_400), SequenceNumber::ZERO, 0, bitmap.partial())
        .unwrap()
        .into_parts();
    let (offset, count, _) = dtim(frame).unwrap();
    assert_eq!(count, 0);
    assert_eq!(frame[offset + 4] & 1, 0);
    assert!(context.complete(ApBeaconTxOutcome::Delivered).is_none());
}

#[test]
fn static_storage_owns_beacon_dtim_and_next_deadline() {
    let mut storage = [0; AP_BEACON_CAPACITY];
    let ssid = Ssid::new(b"ap").unwrap();
    let mut beacon = ApBeacon::new(
        &mut storage,
        &ADVERTISEMENT,
        [2; 6],
        &ssid,
        Channel::ghz2_4(
            6,
            oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
        )
        .unwrap(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::new(3).unwrap(),
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap();
    assert!(beacon.publication_due(at(102_400)));
    assert_eq!(beacon.next_publication(), None);
    let mut bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    bitmap
        .set(
            AssociationId::new(1).unwrap(),
            oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic::Buffered,
        )
        .unwrap();
    let frame = beacon
        .prepare(
            at(102_400),
            SequenceNumber::new(4).unwrap(),
            2,
            bitmap.partial(),
        )
        .unwrap();
    let frame = frame.frame();
    let (offset, count, period) = dtim(frame).unwrap();
    assert_eq!((count, period), (0, 2));
    assert_eq!(frame[offset + 4] & 1, 1);
    assert_eq!(frame[offset + 5], 0x02);
    assert_eq!(&frame[22..24], &0x0040_u16.to_le_bytes());
    assert_eq!(beacon.next_publication(), Some(at(204_800)));
    assert!(!beacon.publication_due(at(204_799)));
    assert!(beacon.publication_due(at(204_800)));
    assert!(beacon.publication_due(at(204_801)));
    assert_eq!(
        beacon.publication_lateness(at(204_800)),
        (0, Duration::from_micros(0))
    );
    assert_eq!(
        beacon.publication_lateness(at(204_801)),
        (0, Duration::from_micros(1))
    );
    assert_eq!(
        beacon.publication_lateness(at(307_200)),
        (1, Duration::from_micros(102_400))
    );
    assert_eq!(
        beacon.publication_lateness(at(307_201)),
        (1, Duration::from_micros(102_401))
    );
}

#[test]
fn late_publication_does_not_move_the_absolute_tbtt_schedule() {
    let mut storage = [0; AP_BEACON_CAPACITY];
    let ssid = Ssid::new(b"ap").unwrap();
    let mut beacon = ApBeacon::new(
        &mut storage,
        &ADVERTISEMENT,
        [2; 6],
        &ssid,
        Channel::ghz2_4(
            6,
            oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
        )
        .unwrap(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::new(3).unwrap(),
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap();

    let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    assert!(
        beacon
            .prepare(
                at(102_400),
                SequenceNumber::new(4).unwrap(),
                0,
                bitmap.partial(),
            )
            .unwrap()
            .into_parts()
            .1
            .complete(ApBeaconTxOutcome::Unsent)
            .is_none(),
    );
    assert_eq!(beacon.next_publication(), Some(at(204_800)));
    assert_eq!(
        beacon.publication_lateness(at(204_900)),
        (0, Duration::from_micros(100))
    );

    assert!(
        beacon
            .prepare(
                at(204_900),
                SequenceNumber::new(5).unwrap(),
                0,
                bitmap.partial(),
            )
            .unwrap()
            .into_parts()
            .1
            .complete(ApBeaconTxOutcome::Unsent)
            .is_none(),
    );
    assert_eq!(beacon.next_publication(), Some(at(307_200)));
}

#[test]
fn the_tbtt_schedule_survives_the_u32_microsecond_boundary() {
    // About 71.6 minutes after boot the executor clock passes 2^32 µs; the
    // schedule keeps counting on the u64 axis instead of a wrapping tick.
    let mut storage = [0; AP_BEACON_CAPACITY];
    let ssid = Ssid::new(b"ap").unwrap();
    let mut beacon = ApBeacon::new(
        &mut storage,
        &ADVERTISEMENT,
        [2; 6],
        &ssid,
        Channel::ghz2_4(
            6,
            oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
        )
        .unwrap(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::new(3).unwrap(),
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap();
    let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    let first = (1_u64 << 32) - 50_000;
    assert!(
        beacon
            .prepare(
                at(first),
                SequenceNumber::new(4).unwrap(),
                0,
                bitmap.partial(),
            )
            .unwrap()
            .into_parts()
            .1
            .complete(ApBeaconTxOutcome::Unsent)
            .is_none(),
    );
    let next = first + 102_400;
    assert!(next > 1 << 32);
    assert_eq!(beacon.next_publication(), Some(at(next)));
    assert!(!beacon.publication_due(at(1 << 32)));
    assert!(beacon.publication_due(at(next)));
    assert_eq!(
        beacon.publication_lateness(at(next + 5)),
        (0, Duration::from_micros(5))
    );
}

#[test]
fn an_announced_switch_counts_down_in_each_beacon_until_it_is_due() {
    use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
    use oer_protocols_ieee80211_wire::channel_switch::{
        ChannelSwitchMode, SecondaryChannelOffset, parse_channel_switch,
    };

    let mut storage = [0; AP_BEACON_CAPACITY];
    let ssid = Ssid::new(b"ap").unwrap();
    let mut beacon = ApBeacon::new(
        &mut storage,
        &ADVERTISEMENT,
        [2; 6],
        &ssid,
        Channel::ghz2_4(
            6,
            oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
        )
        .unwrap(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::new(3).unwrap(),
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap();
    let bitmap = TimVirtualBitmap::<2>::try_new().unwrap();
    let announced = |frame: &[u8]| parse_channel_switch(&frame[36..]).unwrap();
    let target = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
    let switch = ChannelSwitch::to(target, ChannelSwitchMode::Continue, 2);
    assert_eq!(
        beacon.announce_channel_switch(ChannelSwitch { count: 0, ..switch }),
        Err(ApChannelSwitchError::ZeroCount)
    );
    beacon.announce_channel_switch(switch).unwrap();
    // A probe response repeats the announcement.
    assert_eq!(announced(beacon.advertisement().unwrap()), Some(switch));

    let sequence = SequenceNumber::new(4).unwrap();
    let mut counts = [0_u8; 2];
    for tbtt in 1..=2_u64 {
        assert_eq!(beacon.channel_switch_due(), None);
        // A wider TIM moves the announcement with the elements after it.
        let mut wide = TimVirtualBitmap::<2>::try_new().unwrap();
        wide.set(
            AssociationId::new(9).unwrap(),
            if tbtt == 2 {
                oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic::Buffered
            } else {
                oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic::Clear
            },
        )
        .unwrap();
        let frame = beacon
            .prepare(at(tbtt * 102_400), sequence, 0, wide.partial())
            .unwrap();
        let frame = frame.frame();
        let carried = announced(frame).unwrap();
        assert_eq!(carried.secondary, SecondaryChannelOffset::Above);
        assert_eq!(
            carried.target(oer_protocols_ieee80211_wire::channel::Band::Ghz2_4),
            Ok(target)
        );
        counts[tbtt as usize - 1] = carried.count;
        assert!(dtim(frame).is_some());
    }
    assert_eq!(counts, [2, 1]);
    // No beacon goes out on the old channel once the switch is due.
    assert_eq!(
        beacon.channel_switch_due().map(|due| due.channel_number),
        Some(1)
    );
    assert!(beacon.publication_due(at(3 * 102_400)));
    assert!(
        beacon
            .prepare(at(3 * 102_400), sequence, 0, bitmap.partial())
            .is_none()
    );

    // Written again for the new channel, the template drops the
    // announcement and keeps its schedule.
    beacon
        .rewrite(
            &ADVERTISEMENT,
            [2; 6],
            &ssid,
            Channel::ghz2_4(
                1,
                oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz40Above,
            )
            .unwrap(),
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
            2,
            sequence,
            ApSecurityPolicy::Wpa2Personal,
        )
        .unwrap();
    assert_eq!(beacon.channel_switch(), None);
    assert_eq!(beacon.next_publication(), Some(at(3 * 102_400)));
    let frame = beacon
        .prepare(at(3 * 102_400), sequence, 0, bitmap.partial())
        .unwrap();
    let frame = frame.frame();
    assert_eq!(announced(frame), None);
    // The DS Parameter Set names the new channel.
    let ds = frame[36..]
        .windows(3)
        .position(|window| window[0] == 3 && window[1] == 1)
        .unwrap();
    assert_eq!(frame[36 + ds + 2], 1);
}

#[test]
fn initialized_template_refuses_lengths_outside_its_storage() {
    for length in [AP_BEACON_CAPACITY + 1, usize::MAX] {
        let mut storage = [0; AP_BEACON_CAPACITY];
        assert_eq!(
            ApBeacon::from_initialized(
                &mut storage,
                length,
                oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100)
            )
            .err(),
            Some(ApBeaconLengthError {
                length,
                capacity: AP_BEACON_CAPACITY
            })
        );
    }
    for length in [0, AP_BEACON_CAPACITY] {
        let mut storage = [0; AP_BEACON_CAPACITY];
        let beacon = ApBeacon::from_initialized(
            &mut storage,
            length,
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(u16::MAX),
        )
        .unwrap();
        assert_eq!(beacon.advertisement().unwrap().len(), length);
        assert_eq!(beacon.interval().as_micros(), u64::from(u16::MAX) * 1024);
    }
}

#[test]
fn a_truncated_channel_switch_count_is_refused_without_writing_outside_the_template() {
    let mut storage = [0; AP_BEACON_CAPACITY];
    storage[AP_BEACON_CAPACITY - 2] = ElementId::CHANNEL_SWITCH_ANNOUNCEMENT.value();
    storage[AP_BEACON_CAPACITY - 1] = 3;
    let mut beacon = ApBeacon::from_initialized(
        &mut storage,
        AP_BEACON_CAPACITY,
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
    )
    .unwrap();
    // Skip well-formed zero-length elements until the final truncated one.
    assert_eq!(beacon.write_channel_switch_count(2), None);
    assert_eq!(
        beacon.remove_channel_switch_elements(),
        Err(ApChannelSwitchError::MalformedTemplate)
    );
}

/// A refused template returns the storage it was given, to be built on
/// again.
#[test]
fn a_refused_beacon_returns_its_storage() {
    let mut storage = [0_u8; AP_BEACON_CAPACITY];
    let place: *const [u8; AP_BEACON_CAPACITY] = &raw const storage;
    let channel = Channel::ghz2_4(
        6,
        oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
    )
    .unwrap();
    let Err(refused) = ApBeacon::new(
        &mut storage,
        &ADVERTISEMENT,
        [2; 6],
        &Ssid::new(b"ap").unwrap(),
        channel,
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        0,
        SequenceNumber::ZERO,
        ApSecurityPolicy::Wpa2Personal,
    ) else {
        panic!("a DTIM period of 0 is refused");
    };
    assert_eq!(refused.error, ApBeaconBuildError::InvalidDtimPeriod);
    assert!(core::ptr::eq(refused.storage, place), "the same storage");
    assert!(
        publication_beacon(refused.storage).advertisement().is_ok(),
        "built again"
    );
}
