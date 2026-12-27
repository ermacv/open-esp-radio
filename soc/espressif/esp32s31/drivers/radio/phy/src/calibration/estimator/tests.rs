use super::*;

const REQUEST: PhyDcIqEstimateRequest = PhyDcIqEstimateRequest {
    control: 0x0fa0,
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
        assert_eq!(phy_linear_to_db(value, 3), fraction, "{value}");
    }
    assert_eq!(phy_linear_to_db(0, 0), 0);
    assert_eq!(phy_linear_to_db(1, 0), 28);
    assert_eq!(phy_linear_to_db(2, 0), 48);
    assert_eq!(phy_linear_to_db(3, 0), 76);
    assert_eq!(phy_linear_to_db(1, 3), 4);
    // A negative value counts the leading zeros of its unsigned word:
    // none, so the exponent 28 and the fraction of the low nibble 15.
    assert_eq!(phy_linear_to_db(-1, 3), 28 * 48 + 46);
}

#[test]
fn accumulator_transform_matches_reachable_mode_zero_equations() {
    assert_eq!(
        calculate_dc_iq_estimate(
            REQUEST,
            PhyDcIqAccumulatorSnapshot {
                i: 4001 * 64 * 2,
                q: -(4001 * 64 * 3),
                power: 4001 * 32,
            },
        ),
        PhyDcIqEstimate {
            i: 2,
            q: -3,
            power: 24,
        }
    );
}
