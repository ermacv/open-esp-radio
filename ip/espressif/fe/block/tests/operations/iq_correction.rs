//! The correction of I and Q, each operation against the generated accessors with literal values on a
//! second journal, over memory of no bits and of every bit set.

use oer_ip_espressif_fe_block::registers::dictionaries::IqCoefficientSource;
use oer_ip_espressif_fe_block::{iq_correction::IqCorrection, registers::Baseband};

use super::on_journal::{Devices, Placed, quiet, same};

/// `operation` and `expected` on the front end's settings make the same accesses over memory of no
/// bits and of every bit set.
fn same_on_baseband(
    operation: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
    expected: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
) {
    for fill in [0, u32::MAX] {
        same(
            quiet,
            fill,
            |hardware| operation(&mut hardware.baseband),
            |hardware| expected(&mut hardware.baseband),
        );
    }
}

#[test]
fn a_correction_is_its_gain_then_its_phase_each_one_fresh_read_of_its_field() {
    // SOURCE(esp32s31): ROM_REV0_PHY_IQ_CORRECTION: TX saturates, RX keeps the
    // low bits, each its own read. The bounds of a correction are narrower than either.
    same_on_baseband(
        |bb| {
            bb.set_tx_iq_correction(IqCorrection::new(-31, 63));
            bb.set_tx_iq_correction(IqCorrection::new(0x15, -0x0a));
            bb.set_rx_iq_correction(IqCorrection::new(-1, -63));
        },
        |bb| {
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_gain_coefficient_saturated(-31);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_phase_coefficient_saturated(63);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_gain_coefficient_saturated(0x15);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_phase_coefficient_saturated(-0x0a);
            });
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_gain_coefficient_low_bits(-1);
            });
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_phase_coefficient_low_bits(-63);
            });
        },
    );
}

#[test]
fn the_tx_iq_correction_mode_is_entered_low_and_left_high() {
    // SOURCE(esp32s31): ROM_REV0_PHY_IQ_CORRECTION.
    same_on_baseband(
        |bb| {
            bb.begin_tx_iq_correction();
            bb.end_tx_iq_correction();
        },
        |bb| {
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_enable();
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_coefficient_source(IqCoefficientSource::Register);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
        },
    );
}

#[test]
fn the_rx_iq_calibration_mode_sets_its_low_bit_and_clears_its_high_bit() {
    // SOURCE(esp32s31): libphy `phy_rfcal_rxiq`, two fresh reads.
    same_on_baseband(
        |bb| {
            bb.configure_rx_iq_calibration_mode();
        },
        |bb| {
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_enable();
            });
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_coefficient_source(IqCoefficientSource::Register);
            });
        },
    );
}

#[test]
fn the_iq_correction_enables_both_modes_of_both_directions() {
    same_on_baseband(
        |bb| {
            bb.enable_iq_corrections();
        },
        |bb| {
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_enable()
                    .set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_enable()
                    .set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
        },
    );
}

#[test]
fn the_root_correction_s_begin_and_end_alternate_the_modes() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RX_CAL: the low modes up, then the high ones
    // down; at the end the high ones up, then the receive low down.
    same_on_baseband(
        |bb| {
            bb.begin_rxiq_root_correction();
            bb.end_rxiq_root_correction();
        },
        |bb| {
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_enable();
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_enable();
            });
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_coefficient_source(IqCoefficientSource::Register);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_coefficient_source(IqCoefficientSource::Register);
            });
            bb.modify_iq_correction_control(|w| {
                w.set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            bb.modify_iq_correction_aux(|w| {
                w.set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            bb.modify_iq_correction_control(|w| {
                w.clear_rx_iq_correction_enable();
            });
        },
    );
}
