//! The estimator of the receiver's I and Q: its run, its readiness and its accumulators.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::{U16, U32};

use crate::registers::{
    Estimator,
    estimator_control::{MeasurementEnable, StartEnable},
};

/// Estimator readiness, and while READY is clear the separately sampled
/// opaque indication pair (FE +0x8d0[21:20]); RX saturation is inferred
/// from a nonzero pair, which is not an estimator-busy predicate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstimatorReadiness {
    /// READY is set; the pair is not sampled.
    Ready,
    /// READY is clear and the pair is zero.
    Quiet,
    /// READY is clear and the pair is nonzero.
    Active,
}

/// Three signed accumulators consumed by `phy_dc_iq_est`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DcIqAccumulatorSnapshot {
    pub i: i32,
    pub q: i32,
    pub power: i32,
}

/// Four signed signal-power words consumed by IQ mismatch calculations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SignalPowerSnapshot {
    pub sum_i: i32,
    pub difference_i: i32,
    pub difference_q: i32,
    pub sum_q: i32,
}

impl<P: Placement> Estimator<P> {
    /// Publish the complete rev0 ROM estimator configuration prefix.
    ///
    /// Complete `phy_iq_est_enable` performs three separate fresh-read RMW
    /// operations in this order. Bit 15 of its argument is discarded by the ROM
    /// shift and mask, as the fifteen-bit window keeps it. The diagnostic halfword's write, the delays
    /// and the readiness loop are the caller's.
    pub fn configure(&mut self, window: U16<15>) {
        // SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR, S31_ESP_PACS_SVD.
        self.modify_estimator_config(|w| {
            w.set_bits_26_27_opaque(U32::constant::<0x1>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR, S31_ESP_PACS_SVD.
        self.modify_estimator_control(|w| {
            w.set_bits_19_20_opaque(U32::constant::<0x2>());
        });
        self.modify_estimator_control(|w| {
            w.set_estimator_control_low_bits(window.get());
        });
    }

    /// Set or clear the first estimator-enable phase through one fresh RMW.
    pub fn set_start_enabled(&mut self, start: StartEnable) {
        self.modify_estimator_control(|w| {
            w.set_start_enable(start);
        });
    }

    /// Set or clear the second estimator-enable phase through one fresh RMW.
    pub fn set_measurement_enabled(&mut self, measurement: MeasurementEnable) {
        self.modify_estimator_control(|w| {
            w.set_measurement_enable(measurement);
        });
    }

    /// Sample readiness, and sample activity only while readiness is clear.
    ///
    /// Complete ROM `phy_iq_est_enable` returns immediately from a ready
    /// observation. Its activity read belongs only to the not-ready branch.
    pub fn sample_readiness(&self) -> EstimatorReadiness {
        if self.read_estimator_ready_status().ready() {
            EstimatorReadiness::Ready
        } else if self.sample_activity() {
            EstimatorReadiness::Active
        } else {
            EstimatorReadiness::Quiet
        }
    }

    /// Read I, Q and power accumulators in complete `phy_dc_iq_est` order.
    pub fn read_dc_iq_accumulators(&self) -> DcIqAccumulatorSnapshot {
        let i = self.read_dc_i_accumulator().value().cast_signed();
        let q = self.read_dc_q_accumulator().value().cast_signed();
        let power = self.read_power_accumulator().value().cast_signed();
        DcIqAccumulatorSnapshot { i, q, power }
    }

    /// Read the signed total-power accumulator exactly once.
    pub fn read_total_power(&self) -> i32 {
        self.read_power_accumulator().value().cast_signed()
    }

    /// Read signal words in complete `phy_rxiq_get_mis` physical order.
    ///
    /// The returned semantic order is sum-I, difference-I, difference-Q,
    /// sum-Q. The hardware reads remain sum-I, sum-Q, difference-Q,
    /// difference-I as proved by the complete rev0 ROM body.
    pub fn read_rxiq_mismatch(&self) -> SignalPowerSnapshot {
        let sum_i = self.read_signal_power_sum_i().value().cast_signed();
        let sum_q = self.read_signal_power_sum_q().value().cast_signed();
        let difference_q = self.read_signal_power_difference_q().value().cast_signed();
        let difference_i = self.read_signal_power_difference_i().value().cast_signed();
        SignalPowerSnapshot {
            sum_i,
            difference_i,
            difference_q,
            sum_q,
        }
    }

    /// Read signal words in complete `phy_get_rx_sig_pwr` physical order.
    ///
    /// Hardware reads remain sum-I, sum-Q, difference-I, difference-Q. The
    /// returned common semantic order is sum-I, difference-I, difference-Q,
    /// sum-Q.
    pub fn read_signal_power(&self) -> SignalPowerSnapshot {
        let sum_i = self.read_signal_power_sum_i().value().cast_signed();
        let sum_q = self.read_signal_power_sum_q().value().cast_signed();
        let difference_i = self.read_signal_power_difference_i().value().cast_signed();
        let difference_q = self.read_signal_power_difference_q().value().cast_signed();
        SignalPowerSnapshot {
            sum_i,
            difference_i,
            difference_q,
            sum_q,
        }
    }

    /// Sample the opaque indication pair once; its nonzero predicate is not busy.
    ///
    /// The bounded 100-sample policy remains in the upper PHY transition.
    pub fn sample_activity(&self) -> bool {
        self.read_word_08d0_opaque().bits_20_21_opaque().get() != 0
    }
}
