use super::*;

const REQUEST: PhyDcIqEstimateRequest = PhyDcIqEstimateRequest {
    window: Window::constant::<0x0fa0>(),
    mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
};

#[test]
fn linear_to_db_matches_rom_table_boundaries() {
    // The table's sixteen bytes, each read at its own index: the scale of three shifts nothing,
    // and a value under sixteen has no exponent.
    // SOURCE: the ROM's image at 0x2f84_832c, as `phy_linear_to_db` reads it.
    for (value, fraction) in [0, 4, 8, 12, 16, 19, 22, 25, 28, 31, 34, 36, 39, 41, 44, 46]
        .into_iter()
        .enumerate()
    {
        let value = i32::try_from(value).expect("under sixteen");
        assert_eq!(phy_linear_to_db(value, 3).get(), fraction, "{value}");
    }
    assert_eq!(phy_linear_to_db(0, 0).get(), 0);
    assert_eq!(phy_linear_to_db(1, 0).get(), 28);
    assert_eq!(phy_linear_to_db(2, 0).get(), 48);
    assert_eq!(phy_linear_to_db(3, 0).get(), 76);
    assert_eq!(phy_linear_to_db(1, 3).get(), 4);
    // A negative value counts the leading zeros of its unsigned word:
    // none, so the exponent 28 and the fraction of the low nibble 15.
    assert_eq!(phy_linear_to_db(-1, 3).get(), 28 * 48 + 46);
}

/// No estimate reaches the 100 that the ROM's `phy_rxdc_est_min` holds for "none yet", nor does any
/// lie between what the least of a search may be and that, so [`LeastPower`]'s second variant
/// answers each of its comparisons as the ROM's numbers do.
///
/// [`LeastPower`]: crate::rx::dc_offset::LeastPower
#[test]
fn no_power_reaches_the_rom_s_hundred() {
    // The answer grows with the place of the highest bit, then with the four bits from it on.
    let greatest = (0..32_u32)
        .flat_map(|top| {
            (0..16_u32).map(move |low| (1 << top) | low.wrapping_shl(top.saturating_sub(4)))
        })
        .chain([0, u32::MAX])
        .map(|value| {
            phy_linear_to_db(value.cast_signed(), 0).max(phy_linear_to_db(value.cast_signed(), 3))
        })
        .max()
        .map(SixteenthDb::whole);
    assert_eq!(greatest, Some(WholeDb::new(87)));
}

#[test]
fn accumulator_transform_matches_reachable_mode_zero_equations() {
    assert_eq!(
        calculate_dc_iq_estimate(
            REQUEST,
            DcIqAccumulatorSnapshot {
                i: Accumulated::new(4001 * 64 * 2),
                q: Accumulated::new(-(4001 * 64 * 3)),
                power: Accumulated::new(4001 * 32),
            },
        ),
        PhyDcIqEstimate {
            i: DcOffset::new(2),
            q: DcOffset::new(-3),
            power: WholeDb::new(24),
        }
    );
}
