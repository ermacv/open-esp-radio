use super::*;

fn target_profile(
    maximum: i8,
    targets: [i8; PHY_TX_TARGET_POWER_COUNT],
) -> PhyTxTargetPowerProfile {
    PhyTxTargetPowerProfile::new(maximum, targets)
}

#[test]
fn target_profile_matches_every_recovered_rate_mapping_class() {
    let profile = target_profile(
        100,
        core::array::from_fn(|index| 8 + i8::try_from(index).unwrap() * 4),
    );
    assert_eq!(
        profile.pair(0, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 2,
            alternate: 2,
        }
    );
    assert_eq!(
        profile.pair(2, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 3,
            alternate: 3,
        }
    );
    assert_eq!(
        profile.pair(8, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 7,
            alternate: 7,
        }
    );
    assert_eq!(
        profile.pair(16, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 8,
            alternate: 16,
        }
    );
    assert_eq!(
        profile.pair(22, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 11,
            alternate: 19,
        }
    );
    assert_eq!(
        profile.pair(24, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 12,
            alternate: 12,
        }
    );
    assert_eq!(
        profile.pair(31, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 19,
            alternate: 19,
        }
    );
    assert_eq!(
        profile.pair(41, PhyChannelPowerCap::None),
        profile.pair(0, PhyChannelPowerCap::None)
    );
    assert_eq!(
        profile.pair(42, PhyChannelPowerCap::None),
        profile.pair(0, PhyChannelPowerCap::None)
    );
    assert_eq!(
        profile.pair(32, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair::ZERO
    );
    assert_eq!(
        profile.pair(40, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair::ZERO
    );
    assert_eq!(
        profile.pair(43, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair::ZERO
    );
}

#[test]
fn target_profile_is_bounded_by_the_calibrated_maximum_and_the_ceiling() {
    let mut targets = [0_i8; PHY_TX_TARGET_POWER_COUNT];
    targets[0] = 120;
    assert_eq!(
        target_profile(100, targets)
            .pair(0, PhyChannelPowerCap::None)
            .primary,
        25
    );
    assert_eq!(
        target_profile(80, targets)
            .pair(0, PhyChannelPowerCap::None)
            .primary,
        20
    );
    let ceiled = target_profile(100, targets).with_maximum_quarter_dbm(60);
    assert_eq!(ceiled.pair(0, PhyChannelPowerCap::None).primary, 15);
    targets[0] = -12;
    assert_eq!(
        target_profile(100, targets)
            .pair(0, PhyChannelPowerCap::None)
            .primary,
        -3
    );
}

#[test]
fn runtime_quarter_dbm_limit_matches_vendor_mac_power_code() {
    let targets = [80_i8; PHY_TX_TARGET_POWER_COUNT];
    let profile = target_profile(84, targets).with_maximum_quarter_dbm(20);
    assert_eq!(
        profile.pair(0, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 5,
            alternate: 5,
        }
    );
}

#[test]
fn a_profile_pairs_its_target_below_its_maximum() {
    let mut targets = [0; PHY_TX_TARGET_POWER_COUNT];
    targets[0] = 44;
    let profile = PhyTxTargetPowerProfile::new(80, targets);
    assert_eq!(
        profile.pair(0, PhyChannelPowerCap::None),
        PhyTxTargetPowerPair {
            primary: 11,
            alternate: 11,
        }
    );
}

#[test]
fn tx_cap_selection_uses_three_recovered_channel_bands() {
    let cap = [1, 2, 3, 4, 5, 6];
    let at = |frequency| crate::channel::tx_cap_value(frequency, cap);
    assert_eq!(CHANNEL_FREQUENCIES.map(at), [0xc1, 0xc3, 0xc5]);
    assert_eq!(at(CHANNEL_SIX), 0xc3);
}

#[test]
fn point_power_average_matches_rom_zero_floor() {
    assert_eq!(average_measured_power(-20, -20), 0);
    assert_eq!(average_measured_power(20, 24), 6);
}

/// `phy_tx_pwctrl_init_cal_new`'s accepted first point: Wi-Fi's 0 to 16
/// and Bluetooth's 0 to 22 shift nothing; past either end the shift is
/// the distance from the mode's centre (12, 10).
#[test]
fn a_first_point_within_its_mode_s_range_shifts_nothing() {
    let bluetooth = PhyTxPowerMode::Bluetooth;
    for (mode, first, shift) in [
        (PhyTxPowerMode::Wifi, -1, -13),
        (PhyTxPowerMode::Wifi, 0, 0),
        (PhyTxPowerMode::Wifi, 16, 0),
        (PhyTxPowerMode::Wifi, 17, 5),
        (bluetooth, -1, -11),
        (bluetooth, 0, 0),
        (bluetooth, 22, 0),
        (bluetooth, 23, 13),
    ] {
        assert_eq!(shift_of(mode, first), shift, "{mode:?} {first}");
    }
}

/// The shift is held within ±40.
#[test]
fn the_shift_is_held_within_forty() {
    for (first, shift) in [(52, 40), (53, 40), (-28, -40), (-29, -40)] {
        assert_eq!(shift_of(PhyTxPowerMode::Wifi, first), shift, "{first}");
    }
}

/// Every rate code: each element's target read through its slot, the
/// mapping written out by class, and every code past 42 zero.
#[test]
fn every_rate_reads_the_target_its_class_names() {
    let profile = target_profile(
        127,
        core::array::from_fn(|index| i8::try_from(index).unwrap() * 4),
    );
    let expected = |rate: u8| -> Option<(i8, i8)> {
        let index: i8 = match rate {
            0..=7 => i8::try_from((rate >> 1) & 1).unwrap(),
            8 | 12 => 5,
            9 | 13 => 4,
            10 | 14 => 3,
            11 | 15 => 2,
            16..=23 => i8::try_from((rate >> 1) & 7).unwrap() + 6,
            24..=31 => i8::try_from(rate).unwrap() - 14,
            41 | 42 => 0,
            _ => return None,
        };
        let alternate = if (6..=9).contains(&index) {
            index + 8
        } else {
            index
        };
        Some((index, alternate))
    };
    for rate in 0..=u8::MAX {
        let pair = profile.pair(rate, PhyChannelPowerCap::None);
        match expected(rate) {
            Some((primary, alternate)) => assert_eq!(
                pair,
                PhyTxTargetPowerPair { primary, alternate },
                "rate {rate}"
            ),
            None => assert_eq!(pair, PhyTxTargetPowerPair::ZERO, "rate {rate}"),
        }
    }
}

/// Channel 14's cap with its option on bounds every rate's target below
/// the application's maximum; no cap leaves the maximum alone; a maximum
/// below the cap stays the bound.
#[test]
fn the_channel_s_cap_bounds_every_target_under_the_maximum() {
    let targets = [0x50; PHY_TX_TARGET_POWER_COUNT];
    let profile = target_profile(0x54, targets);
    assert_eq!(profile.pair(0, PhyChannelPowerCap::None).primary, 0x50 >> 2);
    assert_eq!(
        profile.pair(0, PhyChannelPowerCap::Channel14Mic).primary,
        0x30 >> 2
    );
    let lower = target_profile(0x20, targets);
    assert_eq!(
        lower.pair(0, PhyChannelPowerCap::Channel14Mic).primary,
        0x20 >> 2
    );
}

/// The TX IQ reads the final attenuation as a signed byte: a byte the
/// points' wrapping sum left above 0x7f is negative there.
#[test]
fn the_iq_reads_the_final_attenuation_signed() {
    for (stored, read) in [
        (0x00, 0),
        (0x78, 0x78),
        (0x7f, 0x7f),
        (0x80, -128),
        (0xf0, -16),
    ] {
        let outcome = PhyTxPowerOutcome {
            final_attenuation: stored,
            ..PhyTxPowerOutcome::UNMEASURED
        };
        assert_eq!(outcome.iq_initial_attenuation(), read, "{stored:#x}");
    }
}
