use super::*;

/// A ceiling above every target.
const UNCAPPED: QuarterDbm = QuarterDbm::new(i8::MAX);

fn target_profile(
    maximum: i8,
    targets: [i8; PHY_TX_TARGET_POWER_COUNT],
) -> PhyTxTargetPowerProfile {
    PhyTxTargetPowerProfile::new(maximum, targets)
}

/// The MAC table's entry `AT`.
fn entry<const AT: usize>() -> TxPowerEntry {
    Index::<TX_POWER_ENTRY_COUNT>::constant::<AT>().read(&TxPowerEntry::every())
}

#[test]
fn target_profile_matches_every_recovered_rate_mapping_class() {
    let profile = target_profile(
        100,
        core::array::from_fn(|index| 8 + i8::try_from(index).unwrap() * 4),
    );
    assert_eq!(
        profile.pair(entry::<0>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(2),
            alternate: TxPowerIndex::new(2),
        }
    );
    assert_eq!(
        profile.pair(entry::<2>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(3),
            alternate: TxPowerIndex::new(3),
        }
    );
    assert_eq!(
        profile.pair(entry::<8>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(7),
            alternate: TxPowerIndex::new(7),
        }
    );
    assert_eq!(
        profile.pair(entry::<16>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(8),
            alternate: TxPowerIndex::new(16),
        }
    );
    assert_eq!(
        profile.pair(entry::<22>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(11),
            alternate: TxPowerIndex::new(19),
        }
    );
    assert_eq!(
        profile.pair(entry::<24>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(12),
            alternate: TxPowerIndex::new(12),
        }
    );
}

#[test]
fn target_profile_is_bounded_by_the_calibrated_maximum_and_the_ceiling() {
    let mut targets = [0_i8; PHY_TX_TARGET_POWER_COUNT];
    targets[0] = 120;
    assert_eq!(
        target_profile(100, targets)
            .pair(entry::<0>(), UNCAPPED)
            .primary
            .get(),
        25
    );
    assert_eq!(
        target_profile(80, targets)
            .pair(entry::<0>(), UNCAPPED)
            .primary
            .get(),
        20
    );
    let ceiled = target_profile(100, targets).with_maximum(QuarterDbm::new(60));
    assert_eq!(ceiled.pair(entry::<0>(), UNCAPPED).primary.get(), 15);
    targets[0] = -12;
    assert_eq!(
        target_profile(100, targets)
            .pair(entry::<0>(), UNCAPPED)
            .primary
            .get(),
        -3
    );
}

#[test]
fn runtime_quarter_dbm_limit_matches_vendor_mac_power_code() {
    let targets = [80_i8; PHY_TX_TARGET_POWER_COUNT];
    let profile = target_profile(84, targets).with_maximum(QuarterDbm::new(20));
    assert_eq!(
        profile.pair(entry::<0>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(5),
            alternate: TxPowerIndex::new(5),
        }
    );
}

#[test]
fn a_profile_pairs_its_target_below_its_maximum() {
    let mut targets = [0; PHY_TX_TARGET_POWER_COUNT];
    targets[0] = 44;
    let profile = PhyTxTargetPowerProfile::new(80, targets);
    assert_eq!(
        profile.pair(entry::<0>(), UNCAPPED),
        TxPowerPair {
            primary: TxPowerIndex::new(11),
            alternate: TxPowerIndex::new(11),
        }
    );
}

#[test]
fn tx_cap_selection_uses_three_recovered_channel_bands() {
    let cap = crate::tx::calibration::TxCapacitances::of([1, 2, 3, 4, 5, 6]);
    let at = |frequency| cap.at(frequency).command().get();
    assert_eq!(CHANNEL_FREQUENCIES.map(at), [0xc1, 0xc3, 0xc5]);
    assert_eq!(at(CHANNEL_SIX), 0xc3);
}

#[test]
fn point_power_average_matches_rom_zero_floor() {
    assert_eq!(
        average_measured_power(SixteenthDb::new(-20), SixteenthDb::new(-20)),
        QuarterDb::new(0)
    );
    assert_eq!(
        average_measured_power(SixteenthDb::new(20), SixteenthDb::new(24)),
        QuarterDb::new(6)
    );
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
        assert_eq!(
            shift_of(mode, CurvePoint::new(first)).get(),
            shift,
            "{mode:?} {first}"
        );
    }
}

/// The shift is held within ±40.
#[test]
fn the_shift_is_held_within_forty() {
    for (first, shift) in [(52, 40), (53, 40), (-28, -40), (-29, -40)] {
        assert_eq!(
            shift_of(PhyTxPowerMode::Wifi, CurvePoint::new(first)).get(),
            shift,
            "{first}"
        );
    }
}

/// Every entry of the MAC's table: its two targets, the mapping written out
/// by class.
#[test]
fn every_entry_reads_the_targets_its_class_names() {
    let profile = target_profile(
        127,
        core::array::from_fn(|index| i8::try_from(index).unwrap() * 4),
    );
    // The non-HT rates of codes 0 to 7 (4 is no rate's), then 8 to 15, then
    // MCS 0 to 7, whose alternates lie apart, then MCS 8 and 9.
    let expected = [
        [0, 0, 1, 1, 0, 0, 1, 1].map(|slot| (slot, slot)).as_slice(),
        [5, 4, 3, 2, 5, 4, 3, 2].map(|slot| (slot, slot)).as_slice(),
        [6, 6, 7, 7, 8, 8, 9, 9]
            .map(|slot| (slot, slot + 8))
            .as_slice(),
        [(10, 10), (11, 11)].as_slice(),
    ]
    .concat();
    assert_eq!(expected.len(), TX_POWER_ENTRY_COUNT);
    for (entry, (primary, alternate)) in TxPowerEntry::every().into_iter().zip(expected) {
        assert_eq!(
            profile.pair(entry, UNCAPPED),
            TxPowerPair {
                primary: TxPowerIndex::new(primary),
                alternate: TxPowerIndex::new(alternate)
            },
            "{entry:?}"
        );
    }
}

/// Channel 14's cap with its option on bounds every rate's target below
/// the application's maximum; no cap leaves the maximum alone; a maximum
/// below the cap stays the bound.
#[test]
fn the_channel_s_cap_bounds_every_target_under_the_maximum() {
    let targets = [0x50; PHY_TX_TARGET_POWER_COUNT];
    let profile = target_profile(0x54, targets);
    assert_eq!(
        profile.pair(entry::<0>(), UNCAPPED).primary.get(),
        0x50 >> 2
    );
    assert_eq!(
        profile.pair(entry::<0>(), CHANNEL_14_CAP).primary.get(),
        0x30 >> 2
    );
    let lower = target_profile(0x20, targets);
    assert_eq!(
        lower.pair(entry::<0>(), CHANNEL_14_CAP).primary.get(),
        0x20 >> 2
    );
}

/// The powers of HE-MCS 0 to 9 are those that the vendor's station said of itself, in whole dBm; under a
/// ceiling none is above it, and each is the power whose index the frames of that HE-MCS go by.
#[test]
fn the_powers_of_he_are_the_targets_of_its_frames() {
    let profile = PhyTxTargetPowerProfile::PRODUCTION;
    let whole = |ceiling| {
        profile
            .he(QuarterDbm::new(ceiling))
            .map(|power| power.dbm().get())
    };
    // SOURCE: complete `libnet80211[ieee80211_he.o]::ieee80211_add_ulmu_pwrcap`, by the differences in a
    // captured request of the vendor's station: 0, 0, 0, 1, 1, 2, 2, 4 and 5.
    assert_eq!(whole(i8::MAX), [20, 20, 20, 20, 19, 19, 18, 18, 16, 15]);
    assert_eq!(whole(70), [17, 17, 17, 17, 17, 17, 17, 17, 16, 15]);
    for ceiling in [i8::MAX, 70, 41, -44] {
        let ceiling = QuarterDbm::new(ceiling);
        let frames = Index::<10>::array().map(|mcs| {
            profile
                .pair(TxPowerEntry::of_mcs(mcs), ceiling)
                .primary
                .get()
        });
        assert_eq!(profile.he(ceiling).map(|power| power.dbm().get()), frames);
    }
}
