//! The estimator of the receiver's I and Q: its run, its readiness and its accumulators.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::{U16, U32};

use crate::registers::{
    Estimator,
    estimator_control::{EstimatorEnable, MeasurementStart},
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

/// What an accumulator of the estimator holds: a signed sum over its window, in no unit that is
/// known.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Accumulated(i32);

impl Accumulated {
    /// The sum `sum`.
    pub const fn new(sum: i32) -> Self {
        Self(sum)
    }

    /// The sum of an accumulator's word.
    const fn of(word: u32) -> Self {
        Self(word.cast_signed())
    }

    /// The sum as a number, for a calculation.
    pub const fn get(self) -> i32 {
        self.0
    }
}

/// Three signed accumulators consumed by `phy_dc_iq_est`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DcIqAccumulatorSnapshot {
    pub i: Accumulated,
    pub q: Accumulated,
    pub power: Accumulated,
}

/// The four signed products that a measurement accumulates, by the order of their words: `first` is
/// `CORRELATION_0`. The power and the mismatch are made of their sums and differences.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR_PARTS_20261229.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Correlations {
    pub first: Accumulated,
    pub second: Accumulated,
    pub third: Accumulated,
    pub fourth: Accumulated,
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

    /// Switch the estimator on or off through one fresh RMW.
    pub fn set_estimator_enabled(&mut self, enable: EstimatorEnable) {
        self.modify_estimator_control(|w| {
            w.set_estimator_enable(enable);
        });
    }

    /// Start or stop the measurement through one fresh RMW; the estimator is on.
    pub fn set_measurement_started(&mut self, measurement: MeasurementStart) {
        self.modify_estimator_control(|w| {
            w.set_measurement_start(measurement);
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
        let i = Accumulated::of(self.read_dc_i_accumulator().value());
        let q = Accumulated::of(self.read_dc_q_accumulator().value());
        let power = Accumulated::of(self.read_power_accumulator().value());
        DcIqAccumulatorSnapshot { i, q, power }
    }

    /// Read the signed total-power accumulator exactly once.
    pub fn read_total_power(&self) -> Accumulated {
        Accumulated::of(self.read_power_accumulator().value())
    }

    /// Read the four products in complete `phy_rxiq_get_mis`'s order: the first, the fourth, the third,
    /// the second.
    pub fn read_rxiq_mismatch(&self) -> Correlations {
        let first = Accumulated::of(self.read_correlation_0().value());
        let fourth = Accumulated::of(self.read_correlation_3().value());
        let third = Accumulated::of(self.read_correlation_2().value());
        let second = Accumulated::of(self.read_correlation_1().value());
        Correlations {
            first,
            second,
            third,
            fourth,
        }
    }

    /// Read the four products in complete `phy_get_rx_sig_pwr`'s order: the first, the fourth, the
    /// second, the third.
    pub fn read_signal_power(&self) -> Correlations {
        let first = Accumulated::of(self.read_correlation_0().value());
        let fourth = Accumulated::of(self.read_correlation_3().value());
        let second = Accumulated::of(self.read_correlation_1().value());
        let third = Accumulated::of(self.read_correlation_2().value());
        Correlations {
            first,
            second,
            third,
            fourth,
        }
    }

    /// Sample the opaque indication pair once; its nonzero predicate is not busy.
    ///
    /// The bounded 100-sample policy remains in the upper PHY transition.
    pub fn sample_activity(&self) -> bool {
        self.read_word_08d0_opaque().bits_20_21_opaque().get() != 0
    }
}
