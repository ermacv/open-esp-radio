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

/// A small power, so that the gain's and the phase's quotients both
/// depend on the exact divisor: power 5; the gain −1 536 / 5 = −307, its
/// byte −51, halved −25; the phase 4 096 / 5 = 819, its byte 51, halved 26.
#[test]
fn a_small_power_divides_both_ratios_by_itself() {
    let snapshot = PhyRxIqMismatchSnapshot {
        sum_i: 1,
        difference_i: 2,
        difference_q: 0,
        sum_q: 0,
    };
    assert_eq!(rxiq_mismatch(2, snapshot), [-25, 26]);
}

/// `phy_get_iq_value`: the gain the six-bit signed field at bit 7, the
/// phase the seven-bit signed field at bit 0, the bits above ignored.
#[test]
fn the_loopback_word_decodes_as_the_vendor_s_two_signed_fields() {
    assert_eq!(decode_txiq_coefficient((5 << 7) | 7), [5, 7]);
    // 0x3b is -5, 0x45 is -59.
    assert_eq!(decode_txiq_coefficient((0x3b << 7) | 0x45), [-5, -59]);
    // The extremes: 0x20 is -32, 0x40 is -64; 0x1f and 0x3f the top.
    assert_eq!(decode_txiq_coefficient((0x20 << 7) | 0x40), [-32, -64]);
    assert_eq!(decode_txiq_coefficient((0x1f << 7) | 0x3f), [31, 63]);
    // Bits 13 to 15 are not the word's.
    assert_eq!(decode_txiq_coefficient(0xe000 | (5 << 7) | 7), [5, 7]);
}
