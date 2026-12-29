use super::*;
use oer_ip_espressif_fe_block::estimator::Accumulated;

/// The sum of I, the difference of I, the difference of Q and the sum of Q.
fn signal(words: [i32; 4]) -> SignalPowerSnapshot {
    let [sum_i, difference_i, difference_q, sum_q] = words.map(Accumulated::new);
    SignalPowerSnapshot {
        sum_i,
        difference_i,
        difference_q,
        sum_q,
    }
}

/// `phy_rxiq_get_mis`: each word shifted down by `exponent - 2`, the
/// gain's and the phase's ratios over the power, each halved with its
/// rounding.
#[test]
fn the_mismatch_is_the_vendor_s_ratio_of_the_shifted_words() {
    let snapshot = signal([0x12000, 0x5000, -0x3000, 0xe000]);
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<14>(), snapshot),
        IqStep {
            gain: 26,
            phase: 45
        }
    );
    let snapshot = signal([259 << 12, 2 << 12, 0, 253 << 12]);
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<14>(), snapshot),
        IqStep { gain: 3, phase: 2 }
    );
    // All words zero: the power is one.
    let zero = signal([0, 0, 0, 0]);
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
    let snapshot = signal([1, 2, 0, 0]);
    assert_eq!(
        rxiq_mismatch(BinaryWindow::constant::<2>(), snapshot),
        IqStep {
            gain: -25,
            phase: 26
        }
    );
}
