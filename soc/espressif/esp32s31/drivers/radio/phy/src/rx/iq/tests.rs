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
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<14>(), snapshot),
        IqStep {
            gain: 26,
            phase: 45
        }
    );
    let snapshot = PhyRxIqMismatchSnapshot {
        sum_i: 259 << 12,
        difference_i: 2 << 12,
        difference_q: 0,
        sum_q: 253 << 12,
    };
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<14>(), snapshot),
        IqStep { gain: 3, phase: 2 }
    );
    // All words zero: the power is one.
    let zero = PhyRxIqMismatchSnapshot {
        sum_i: 0,
        difference_i: 0,
        difference_q: 0,
        sum_q: 0,
    };
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<14>(), zero),
        IqStep { gain: 0, phase: 0 }
    );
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
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<2>(), snapshot),
        IqStep {
            gain: -25,
            phase: 26
        }
    );
}
