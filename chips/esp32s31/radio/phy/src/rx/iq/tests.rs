use super::*;

/// `phy_rxiq_get_mis`: each word shifted down by `exponent - 2`, the
/// gain's and the phase's ratios over the power, each halved with its
/// rounding.
#[test]
fn the_mismatch_is_the_vendor_s_ratio_of_the_shifted_words() {
    let snapshot = PhyRxIqMismatchSnapshot {
        sum_i: 0x12000,
        difference_i: 0x5000,
        difference_q: -0x3000,
        sum_q: 0xe000,
    };
    assert_eq!(rxiq_mismatch(14, snapshot), [26, 45]);
    let snapshot = PhyRxIqMismatchSnapshot {
        sum_i: 259 << 12,
        difference_i: 2 << 12,
        difference_q: 0,
        sum_q: 253 << 12,
    };
    assert_eq!(rxiq_mismatch(14, snapshot), [3, 2]);
    // All words zero: the power is one.
    let zero = PhyRxIqMismatchSnapshot {
        sum_i: 0,
        difference_i: 0,
        difference_q: 0,
        sum_q: 0,
    };
    assert_eq!(rxiq_mismatch(14, zero), [0, 0]);
}

/// `phy_get_txiq_set`: the coefficient's six-bit gain kept, its seven-bit
/// phase moved by the channel's distance from 0x985, the second D-code's
/// change, and the temperature's change (a third of it against the sign
/// below 20, beyond it three of its sign less its half, with the first
/// D-code's change), bounded to ±60.
#[test]
fn the_adjusted_tx_coefficient_follows_channel_temperature_and_d_codes() {
    let at = |coefficient: u16,
              current_channel: u16,
              current_temperature: u16,
              calibration_dcode: [u8; 2],
              observed: [u8; 2]| {
        adjusted_txiq_coefficient(
            PhyRxIqAdjustedTxParameters {
                coefficient,
                current_channel,
                current_temperature,
                calibration_temperature: 90,
                calibration_dcode,
            },
            observed,
        )
    };
    let coefficient = (5 << 7) | 7;
    for (temperature, phase) in [
        // 7 + (21 - 18) * 3, and -10 / 3.
        (100, 13),
        // 10 / -3 = 3 the other way.
        (80, 19),
        // 19: still a third, -6.
        (109, 10),
        // 20: (20 / 20) * 3 - 10, and (12 - 14) of the first D-code.
        (110, 7),
        // 30: 3 - 15 - 2.
        (120, 2),
    ] {
        assert_eq!(
            at(coefficient, 6, temperature, [12, 18], [14, 21]),
            [5, phase],
            "{temperature}"
        );
    }
    // The second D-code's high part: 8 is 8 * 3 low and (8 >> 3) * 9
    // high, 7 + 24 + 9.
    assert_eq!(at(coefficient, 6, 90, [0, 0], [0, 8]), [5, 40]);
    // Channel one: (0x985 - 2412) / 5 = 5 more.
    assert_eq!(at(coefficient, 1, 90, [0, 0], [0, 0]), [5, 12]);
    // The signed fields: 0x3b is -5, 0x45 is -59.
    assert_eq!(at((0x3b << 7) | 0x45, 6, 90, [0, 0], [0, 0]), [-5, -59]);
    // The bounds: 58 + 120 + 45 and -59 - 120 - 45.
    assert_eq!(at((5 << 7) | 0x3a, 6, 90, [0, 0], [0, 40]), [5, 60]);
    assert_eq!(at((5 << 7) | 0x45, 6, 90, [0, 40], [0, 0]), [5, -60]);
}
