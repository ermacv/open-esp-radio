const TEST_HT_CAPABILITIES: crate::ht::HtLocalCapabilities = crate::ht::HtLocalCapabilities::new(
    crate::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
    crate::ht::HtAmpduParameters::from_bytes([0x03]),
);

use super::*;
use crate::protection::HtProtectionMode;

#[test]
fn ht_operation_carries_the_current_protection_byte() {
    let channel = crate::channel::Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap();
    let element = ht_operation_ie(
        channel,
        HtOperationProtection {
            mode: HtProtectionMode::NonHtMixed,
            non_greenfield_present: true,
        },
    );
    assert_eq!(element[4], 0x07);
    assert_eq!(
        crate::protection::HtProtectionInformation::from_bytes([element[4]]).mode(),
        HtProtectionMode::NonHtMixed
    );
}

#[test]
fn ht20_records_are_complete_and_bounded() {
    let channel = crate::channel::Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap();
    let capability = ht_capability_ie(TEST_HT_CAPABILITIES, channel);
    assert_eq!(&capability[..2], &[45, 26]);
    assert_eq!(u16::from_le_bytes([capability[2], capability[3]]), 0x102c);
    assert_eq!(capability[5], 0xff);
    assert_eq!(capability[17], 0x01);
    assert_eq!(capability[18], 0);
    assert_eq!(
        ht_operation_ie(channel, HtOperationProtection::default())[..4],
        [61, 22, 6, 0]
    );
    assert_eq!(
        ht_peer_capabilities(&capability),
        Some(HtPeerCapabilities {
            capability_info: HtCapabilityInfo::from_bytes([0x2c, 0x10]),
            ampdu_parameters: HtAmpduParameters::from_bytes([0x03]),
            rx_ht_duplicate_mcs32: false,
        })
    );
    let mut empty = [0_u8; 28];
    empty[..2].copy_from_slice(&[45, 26]);
    assert_eq!(ht_peer_capabilities(&empty), None);
}

#[test]
fn ht40_records_keep_width_geometry_and_peer_facts_coherent() {
    let above = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz40Above).unwrap();
    let below = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz40Below).unwrap();
    let capability = ht_capability_ie(TEST_HT_CAPABILITIES, above);
    assert_eq!(u16::from_le_bytes([capability[2], capability[3]]), 0x106e);
    assert_eq!(
        ht_operation_ie(above, HtOperationProtection::default())[..4],
        [61, 22, 6, 0x05]
    );
    assert_eq!(
        ht_operation_ie(below, HtOperationProtection::default())[..4],
        [61, 22, 6, 0x07]
    );
    let peer = ht_peer_capabilities(&capability).unwrap();
    assert!(peer.supports_40_mhz());
    assert!(peer.supports_short_guard_interval(ChannelWidth::Mhz40Above));
    assert!(!peer.supports_ht_duplicate_mcs32());
    assert_eq!(capability[HtDuplicateMcs32::CAPABILITY_IE_BYTE], 0);
    assert_eq!(capability[17], 0x01);
}

#[test]
fn named_codes_build_a_disabled_sm_power_save_and_the_longest_aggregate() {
    let info = HtCapabilityInfo::from_bytes([0; 2])
        .with_sm_power_save(HtCapabilityInfo::SM_POWER_SAVE_DISABLED)
        .with_short_gi20(true)
        .with_short_gi40(true)
        .to_bytes();
    let [ampdu] = HtAmpduParameters::from_bytes([0])
        .with_exponent(HtAmpduParameters::EXPONENT_65535_OCTETS)
        .with_spacing(MinimumMpduStartSpacing::Us4)
        .to_bytes();
    let below = crate::channel::Channel::ghz2_4(13, ChannelWidth::Mhz40Below).unwrap();
    let capability = ht_capability_ie(
        HtLocalCapabilities::new(
            HtCapabilityInfo::from_bytes(info),
            HtAmpduParameters::from_bytes([ampdu]),
        ),
        below,
    );
    // Width, both short guard intervals and SM power save disabled.
    assert_eq!(u16::from_le_bytes([capability[2], capability[3]]), 0x006e);
    let peer = ht_peer_capabilities(&capability).unwrap();
    assert_eq!(peer.ampdu_parameters().max_ampdu_length().get(), 65_535);
    assert_eq!(
        peer.ampdu_parameters().spacing(),
        MinimumMpduStartSpacing::Us4
    );
    assert!(peer.supports_short_guard_interval(ChannelWidth::Mhz40Below));
}

#[test]
fn peer_mcs32_is_still_parsed_without_local_advertisement() {
    let channel = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz40Above).unwrap();
    let local = ht_capability_ie(TEST_HT_CAPABILITIES, channel);
    let mut peer_record = local;
    HtDuplicateMcs32::new().advertise_receive_only(&mut peer_record);

    assert_eq!(local[HtDuplicateMcs32::CAPABILITY_IE_BYTE], 0);
    assert_eq!(local[17], 0x01);
    let peer = ht_peer_capabilities(&peer_record).unwrap();
    assert!(peer.supports_ht_duplicate_mcs32());
    assert_eq!(peer.ht_duplicate_mcs32(), Some(HtDuplicateMcs32::new()));

    let mut malformed_ht20 = ht_capability_ie(
        TEST_HT_CAPABILITIES,
        crate::channel::Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap(),
    );
    HtDuplicateMcs32::new().advertise_receive_only(&mut malformed_ht20);
    let malformed_peer = ht_peer_capabilities(&malformed_ht20).unwrap();
    assert!(!malformed_peer.supports_ht_duplicate_mcs32());
    assert_eq!(malformed_peer.ht_duplicate_mcs32(), None);
}

#[test]
fn peer_specific_capability_uses_vendor_ampdu_negotiation() {
    let channel = crate::channel::Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap();
    let mut peer_record = ht_capability_ie(TEST_HT_CAPABILITIES, channel);
    peer_record[4] = 0x17;
    let peer = ht_peer_capabilities(&peer_record).unwrap();

    assert_eq!(ht_capability_ie(TEST_HT_CAPABILITIES, channel)[4], 0x03);
    assert_eq!(
        ht_capability_ie_for_peer(TEST_HT_CAPABILITIES, channel, Some(peer))[4],
        0x17
    );

    peer_record[4] = 0x15;
    let stricter_exponent = ht_peer_capabilities(&peer_record).unwrap();
    assert_eq!(
        ht_capability_ie_for_peer(TEST_HT_CAPABILITIES, channel, Some(stricter_exponent))[4],
        0x15
    );

    // A local spacing larger than the peer's is kept: 8 us over 4 us.
    let spaced = crate::ht::HtLocalCapabilities::new(
        crate::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        crate::ht::HtAmpduParameters::from_bytes([0x1b]),
    );
    assert_eq!(
        ht_capability_ie_for_peer(spaced, channel, Some(peer))[4],
        0x1b
    );
}

/// The width is the channel's, whatever the profile says; the short guard interval is the profile's, that of 40 MHz
/// on a channel of 40 alone.
#[test]
fn a_local_profile_says_its_guard_intervals_and_no_width() {
    for width in [
        ChannelWidth::Mhz20,
        ChannelWidth::Mhz40Above,
        ChannelWidth::Mhz40Below,
    ] {
        let channel = crate::channel::Channel::ghz2_4(6, width).unwrap();
        let wide = width != ChannelWidth::Mhz20;
        for says_wide in [false, true] {
            for (short20, short40) in [(false, false), (true, false), (false, true), (true, true)] {
                let info = HtCapabilityInfo::from_bytes([0x0c, 0x10])
                    .with_width40(says_wide)
                    .with_short_gi20(short20)
                    .with_short_gi40(short40);
                let profile = HtLocalCapabilities::new(info, HtAmpduParameters::from_bytes([0x03]));
                let element = ht_capability_ie(profile, channel);
                let said = HtCapabilityInfo::from_bytes([element[2], element[3]]);
                assert_eq!(
                    (said.width40(), said.short_gi20(), said.short_gi40()),
                    (wide, short20, short40 && wide)
                );
            }
        }
    }
}

fn ht_peer_capabilities_never_panics(count: usize) {
    let above = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz40Above).unwrap();
    let twenty = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let mut mcs32 = ht_capability_ie(TEST_HT_CAPABILITIES, above);
    HtDuplicateMcs32::new().advertise_receive_only(&mut mcs32);
    let mut stream = std::vec![0, 2, b'a', b'p', 1, 1, 0x82];
    stream.extend_from_slice(&ht_capability_ie(TEST_HT_CAPABILITIES, twenty));
    stream.extend_from_slice(&ht_operation_ie(twenty, HtOperationProtection::default()));
    let seeds: [&[u8]; 3] = [
        &mcs32,
        &ht_capability_ie(TEST_HT_CAPABILITIES, twenty),
        &stream,
    ];
    crate::fuzz::inputs(&seeds, count, 96, |bytes| {
        if let Some(peer) = ht_peer_capabilities(bytes) {
            let _ = peer.supports_40_mhz();
            let _ = peer.supports_greenfield();
            let _ = peer.supports_short_guard_interval(ChannelWidth::Mhz20);
            let _ = peer.supports_short_guard_interval(ChannelWidth::Mhz40Below);
            let _ = peer.ampdu_parameters();
            let _ = peer.ht_duplicate_mcs32();
            let _ = ht_capability_ie_for_peer(TEST_HT_CAPABILITIES, above, Some(peer));
        }
    });
}

#[test]
fn ht_peer_capabilities_never_panics_on_received_bytes() {
    ht_peer_capabilities_never_panics(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn ht_peer_capabilities_never_panics_on_received_bytes_full() {
    ht_peer_capabilities_never_panics(crate::fuzz::FULL);
}

#[test]
fn a_zero_receive_mcs_bitmap_is_refused() {
    let channel = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let mut record = ht_capability_ie(TEST_HT_CAPABILITIES, channel);
    assert!(ht_peer_capabilities(&record).is_some());
    record[5] = 0;
    assert_eq!(ht_peer_capabilities(&record), None);
}

#[test]
fn a_truncated_element_ends_the_stream_and_a_shorter_one_does_not() {
    let channel = crate::channel::Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let record = ht_capability_ie(TEST_HT_CAPABILITIES, channel);
    assert_eq!(ht_peer_capabilities(&record[..27]), None);
    // A later element follows a shorter one with the same ID.
    let mut stream = std::vec![45, 1, 0];
    stream.extend_from_slice(&record);
    assert!(ht_peer_capabilities(&stream).is_some());
}

#[test]
fn ampdu_parameters_name_the_maximum_length_and_spacing() {
    let lengths: [u32; 4] = [8_191, 16_383, 32_767, 65_535];
    for (exponent, length) in lengths.into_iter().enumerate() {
        let parameters = HtAmpduParameters::from_bytes([exponent as u8 | 6 << 2]);
        assert_eq!(parameters.max_ampdu_length().get(), length);
        assert_eq!(parameters.spacing(), MinimumMpduStartSpacing::Us8);
    }
}

/// A peer's HT capabilities answer from their own bits: HT-Greenfield,
/// the 20 MHz short guard interval, and the 40 MHz one only with 40 MHz.
#[test]
fn a_peer_s_ht_capability_bits_each_answer_alone() {
    let peer = |info: [u8; 2]| {
        let mut element = [0_u8; HT_CAPABILITY_IE_LEN];
        element[..4].copy_from_slice(&[45, 26, info[0], info[1]]);
        element[5] = 0xff;
        ht_peer_capabilities(&element).unwrap()
    };
    // Bit 1 40 MHz, bit 4 Greenfield, bit 5 SGI 20, bit 6 SGI 40.
    assert!(peer([0x10, 0]).supports_greenfield());
    assert!(!peer([0x00, 0]).supports_greenfield());
    assert!(peer([0x20, 0]).supports_short_guard_interval(ChannelWidth::Mhz20));
    assert!(!peer([0x00, 0]).supports_short_guard_interval(ChannelWidth::Mhz20));
    assert!(peer([0x42, 0]).supports_short_guard_interval(ChannelWidth::Mhz40Above));
    assert!(!peer([0x40, 0]).supports_short_guard_interval(ChannelWidth::Mhz40Above));
    assert!(!peer([0x02, 0]).supports_short_guard_interval(ChannelWidth::Mhz40Below));
}

/// The two bits of 40 MHz beside others are said in the 2.4 GHz band alone.
#[test]
fn the_bits_of_the_2_4_ghz_band_are_not_said_at_5_ghz() {
    let info = HtCapabilityInfo::from_bytes([0; 2])
        .with_dsss_cck_40(true)
        .with_forty_mhz_intolerant(true);
    let says = |channel| {
        let element = ht_capability_ie(
            HtLocalCapabilities::new(info, HtAmpduParameters::from_bytes([3])),
            channel,
        );
        let info = HtCapabilityInfo::from_bytes([element[2], element[3]]);
        (info.dsss_cck_40(), info.forty_mhz_intolerant())
    };
    let twenty = ChannelWidth::Mhz20;
    assert_eq!(says(Channel::ghz2_4(6, twenty).unwrap()), (true, true));
    assert_eq!(says(Channel::ghz5(36, twenty).unwrap()), (false, false));
}

/// An HT station of a BSS has each of its basic MCSs; one that no station of ours can name is not had,
/// and a reserved bit says nothing.
#[test]
fn a_basic_mcs_set_is_within_what_a_station_has() {
    let set = |bits: &[usize]| {
        let mut operation = [0; HT_OPERATION_IE_LEN];
        operation[..2].copy_from_slice(&[61, 22]);
        for bit in bits {
            operation[8 + bit / 8] |= 1 << (bit % 8);
        }
        BasicHtMcsSet::of(&operation)
    };
    let one_stream = |mcs: HtMcs| mcs.index() <= 7;
    assert!(set(&[]).is_within(|_| false));
    assert!(set(&[0, 7]).is_within(one_stream));
    assert!(!set(&[0, 7]).is_within(|mcs| mcs.index() < 7));
    for other in [8, 31, 32, 33, 76] {
        assert!(!set(&[0, other]).is_within(one_stream), "{other}");
    }
    assert!(set(&[31]).is_within(|_| true));
    assert!(!set(&[32]).is_within(|_| true));
    assert!(set(&[0, 77, 79]).is_within(one_stream));
}
