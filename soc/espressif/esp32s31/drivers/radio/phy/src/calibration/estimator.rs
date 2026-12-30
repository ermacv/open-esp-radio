//! Event-driven ESP32-S31 DC/IQ estimator.
//!
//! Primary references in `esp32s31_rev0_rom.elf`:
//!
//! - `phy_iq_est_enable` at `0x2f82_89d4`, size `0xb4`;
//! - `phy_iq_est_disable` at `0x2f82_8a88`, size `0x2c`;
//! - `phy_dc_iq_est` at `0x2f82_8ab4`, size `0x84`;
//! - `phy_linear_to_db` at `0x2f82_6542`, size `0x7c`.
//!
//! ROM spins on a hardware-ready bit and implements both one-microsecond
//! intervals with synchronous `ets_delay_us`. This module retains the exact
//! register ordering and arithmetic as caller-driven actions. It can advance
//! only from externally delivered readiness/timer completions.

use oer_ip_espressif_fe_block::estimator::{Accumulated, DcIqAccumulatorSnapshot};
use oer_ip_espressif_fe_block::registers::estimator_control::EstimatorEnable as PhyEstimatorEnable;
use oer_ip_espressif_fe_block::registers::estimator_control::MeasurementStart as PhyEstimatorMeasurement;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_values_bounded::{Index, bits::U16};
use oer_soc_espressif_esp32s31_hal::radio::owner::SharedPhyAccess;

use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{
        Polled, WaitTally,
        poll::{BoundedPoll, Holds},
    },
};

const LINEAR_TO_DB_FRACTION: [u8; 16] =
    [0, 4, 8, 12, 16, 19, 22, 25, 28, 31, 34, 36, 39, 41, 44, 46];

/// The estimate's scaling, the vendor's mode argument: the radio's (mode
/// 0: the accumulators shifted by 6, the squares whole) or the baseband
/// search's (mode 1: shifted by 4, the squares divided by 16).
///
/// SOURCE: rev0 ROM `phy_get_dc_iq_est`, its two branches on the mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqEstimateMode {
    Radio,
    Baseband,
}

/// How long the estimator gathers: the fifteen bits of its control.
///
/// SOURCE(esp32s31): rev0 ROM `phy_iq_est_enable` keeps the low fifteen bits of its argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window(U16<15>);

impl Window {
    /// The window `BITS`, checked where it is built.
    pub const fn constant<const BITS: u16>() -> Self {
        Self(U16::constant::<BITS>())
    }

    /// What a DC offset's sums are divided by.
    ///
    /// SOURCE(esp32s31): rev0 ROM `phy_dc_iq_est` divides by its window plus one.
    const fn divisor(self) -> i32 {
        (self.0.get() as i32).wrapping_add(1)
    }
}

/// A window of a power of two, which a signal's four words are scaled by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BinaryWindow(Index<15>);

impl BinaryWindow {
    /// The window of two to the power `EXPONENT`: from 2, below which the words' shift has no
    /// place, to 14, the control's highest bit.
    pub const fn constant<const EXPONENT: usize>() -> Self {
        const {
            if EXPONENT < 2 {
                panic!("the words are shifted by the exponent less two");
            }
        }
        Self(Index::constant::<EXPONENT>())
    }

    /// The estimator's window.
    ///
    /// SOURCE(esp32s31): rev0 ROM `phy_rxiq_get_mis` and `phy_get_rx_sig_pwr` pass one shifted
    /// left by the exponent.
    pub(crate) const fn window(self) -> Window {
        // At most 1 << 14: the fifteen bits hold it.
        Window(U16::<15>::field::<0>(
            1_u16.wrapping_shl(self.0.to_u8() as u32),
        ))
    }

    /// A signal's sum on the window's scale: shifted down by the exponent less two.
    pub(crate) const fn scaled(self, sum: Accumulated) -> i32 {
        sum.get()
            .wrapping_shr((self.0.to_u8() as u32).wrapping_sub(2))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateRequest {
    pub window: Window,
    pub mode: PhyDcIqEstimateMode,
}

/// A measured DC offset, or how much of one is let be: the estimator's unit, the mean of its
/// samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct DcOffset(i32);

impl DcOffset {
    pub const fn new(offset: i32) -> Self {
        Self(offset)
    }

    pub const fn get(self) -> i32 {
        self.0
    }

    /// The offset without its sign, the ROM's `phy_abs_temp`.
    pub(crate) const fn size(self) -> Self {
        Self(self.0.wrapping_abs())
    }

    /// The offset from `reference`.
    pub(crate) const fn from(self, reference: Self) -> Self {
        Self(self.0.wrapping_sub(reference.0))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimate {
    pub i: DcOffset,
    pub q: DcOffset,
    pub power: WholeDb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateOutcome {
    pub request: PhyDcIqEstimateRequest,
    pub estimate: PhyDcIqEstimate,
    /// Rust-owned replacement for the diagnostic halfword that ROM mutates
    /// through `phy_param_rom + 0x1ac`.
    pub readiness_activity_edges: u16,
}

/// One of the estimator's two enable writes, with the HAL's name of what it
/// writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqEnable {
    Estimator(PhyEstimatorEnable),
    Measurement(PhyEstimatorMeasurement),
}

pub(crate) fn set_enable_target(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::radio::owner::SharedPhyAccess,
    enable: PhyDcIqEnable,
) {
    match enable {
        PhyDcIqEnable::Estimator(enable) => {
            oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers)
                .set_estimator_enabled(enable);
        }
        PhyDcIqEnable::Measurement(measurement) => {
            oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers)
                .set_measurement_started(measurement);
        }
    }
}

pub(crate) fn read_accumulators_target(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::radio::owner::SharedPhyAccess,
) -> DcIqAccumulatorSnapshot {
    oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers).read_dc_iq_accumulators()
}

/// The readiness poll, each sample a read of the ready status: the
/// first at once after the measurement's enable, a microsecond held after each
/// that is not ready. A poll that never sees ready spins about 10 ms, the longest
/// stretch of every procedure over the estimator.
///
/// The count is ours. SOURCE: rev0 ROM `phy_iq_est_enable` (0x2f82_89d4)
/// spins on the ready bit with no bound and no delay between its reads.
pub(crate) const READINESS_POLL: BoundedPoll =
    BoundedPoll::constant::<10_000>(crate::wait::SETTLE_ONE_MICRO, Holds::After);
/// The vendor's delay after the start's enable and after the
/// measurement's disable. SOURCE: rev0 ROM `phy_iq_est_enable` and
/// `phy_iq_est_disable`, `ets_delay_us(1)` each.
pub(crate) const ENABLE_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<1>();

/// What the readiness poll saw: ready or not, and how many samples that
/// were not ready showed the activity indication, counted with the
/// vendor's wrap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readiness {
    pub ready: crate::wait::Seen,
    pub activity_edges: u16,
}

/// The estimator's readiness poll: [`READINESS_POLL`], tallied as one poll of
/// [`Polled::DcIqReadiness`].
fn await_ready<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) -> Readiness {
    use oer_ip_espressif_fe_block::estimator::EstimatorReadiness;
    let mut activity_edges = 0_u16;
    let Ok(sampled) = READINESS_POLL.tallied(counter, Polled::DcIqReadiness, || {
        let sample =
            oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers).sample_readiness();
        if sample == EstimatorReadiness::Active {
            // SOURCE: rev0 ROM `phy_iq_est_enable` counts the indication
            // in a halfword that wraps.
            activity_edges = activity_edges.wrapping_add(1);
        }
        Ok::<_, core::convert::Infallible>((sample == EstimatorReadiness::Ready).then_some(()))
    });
    Readiness {
        ready: sampled.seen(),
        activity_edges,
    }
}

/// The estimator's start, as the vendor's `phy_iq_est_enable` begins it:
/// its window, the start's enable, its 1 µs, the measurement's
/// enable; then the readiness poll ([`READINESS_POLL`]), where the vendor's has no
/// end and holds nothing (the pair `iq-est-enable` says so).
pub fn start_estimate<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    window: Window,
) -> Readiness {
    oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers).configure(window.0);
    set_enable_target(
        registers,
        PhyDcIqEnable::Estimator(PhyEstimatorEnable::Enabled),
    );
    crate::wait::short_settle(counter, ENABLE_SETTLE);
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Started),
    );
    await_ready::<K>(counter, registers)
}

/// The vendor's `phy_iq_est_disable`, whole: the measurement's disable,
/// its 1 µs, the start's disable.
pub(crate) fn disable<K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) {
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Stopped),
    );
    crate::wait::short_settle(counter, ENABLE_SETTLE);
    set_enable_target(
        registers,
        PhyDcIqEnable::Estimator(PhyEstimatorEnable::Disabled),
    );
}

/// One DC/IQ estimate, whole: rev0 ROM `phy_dc_iq_est`. The estimator's
/// start and its readiness poll ([`start_estimate`]), the three
/// accumulators when it is ready, then the disable ([`disable`]), which
/// runs after a poll that ran out too.
///
/// # Errors
///
/// [`PhyFault`]: the poll never saw ready; the estimator
/// is disabled and the record keeps `site`.
pub(crate) fn dc_iq<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyDcIqEstimateRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyDcIqEstimateOutcome, PhyFault> {
    let readiness = start_estimate::<K>(counter, registers, request.window);
    let accumulators =
        (readiness.ready == crate::wait::Seen::Ready).then(|| read_accumulators_target(registers));
    disable::<K>(counter, registers);
    match accumulators {
        Some(accumulators) => Ok(PhyDcIqEstimateOutcome {
            request,
            estimate: calculate_dc_iq_estimate(request, accumulators),
            readiness_activity_edges: readiness.activity_edges,
        }),
        None => {
            record.exhausted(site, Transaction::EstimatorReady);
            Err(PhyFault)
        }
    }
}

/// A power against another, in sixteenths of a decibel: 48 for each doubling, the scale of the
/// ROM's `phy_linear_to_db` and `phy_get_power_db`, whatever their names say.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SixteenthDb(i16);

impl SixteenthDb {
    pub const fn new(sixteenths: i16) -> Self {
        Self(sixteenths)
    }

    pub const fn get(self) -> i16 {
        self.0
    }

    /// In quarters, rounded down, as `phy_get_power_atten` takes it (+0x5c, `srai 2`).
    pub const fn quarters(self) -> QuarterDb {
        QuarterDb(self.0 >> 2)
    }

    /// In whole decibels, rounded to the nearest, as `phy_dc_iq_est` takes it.
    pub const fn whole(self) -> WholeDb {
        WholeDb(self.0.wrapping_add(8) >> 4)
    }
}

/// A power against another, in quarters of a decibel: the step of the tone's attenuation. A
/// measure of the detector, and no power at the antenna.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct QuarterDb(i16);

impl QuarterDb {
    pub const fn new(quarters: i16) -> Self {
        Self(quarters)
    }

    pub const fn get(self) -> i16 {
        self.0
    }

    /// How far it lies above `other`, on the same scale; the vendor's halfword.
    pub const fn above(self, other: Self) -> Self {
        Self(self.0.wrapping_sub(other.0))
    }
}

/// A power against another, in whole decibels.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct WholeDb(i16);

impl WholeDb {
    pub const fn new(decibels: i16) -> Self {
        Self(decibels)
    }

    /// The decibels, for a record that leaves the chip.
    pub const fn get(self) -> i16 {
        self.0
    }
}

/// Exact stateless translation of rev0 ROM `phy_linear_to_db`, which answers sixteenths of a
/// decibel.
///
/// The lookup table is the sixteen-byte image at ROM address `0x2f84_832c`.
/// Shift counts retain RISC-V's low-five-bit behavior.
pub fn phy_linear_to_db(value: i32, scale: u8) -> SixteenthDb {
    // The ROM's shifts keep RISC-V's low five bits of the count, as
    // `wrapping_shl` and `wrapping_shr` do; the counts' subtractions are
    // the ROM's byte arithmetic, and neither wraps on its branch.
    let scaled = if scale <= 2 {
        value.wrapping_shl(u32::from(3_u8.wrapping_sub(scale)))
    } else {
        value.wrapping_shr(u32::from(scale.wrapping_sub(3)))
    };
    // The ROM's byte store of 28 less the count of leading zeros.
    let exponent = i32::from(crate::calibration::math::low_i8(
        28_i32.wrapping_sub_unsigned(scaled.leading_zeros()),
    ));
    let (exponent, fraction) = if exponent > 0 {
        (
            exponent,
            scaled.wrapping_shr(exponent.wrapping_sub(1).cast_unsigned()),
        )
    } else {
        (0, scaled)
    };
    let result = crate::calibration::math::low_u16(exponent)
        .wrapping_mul(48)
        .wrapping_add(u16::from(fraction_of(fraction)));
    SixteenthDb(result.cast_signed())
}

/// The table's entry for the low four bits of `value`: every nibble names
/// one of its sixteen.
const fn fraction_of(value: i32) -> u8 {
    let [
        f0,
        f1,
        f2,
        f3,
        f4,
        f5,
        f6,
        f7,
        f8,
        f9,
        f10,
        f11,
        f12,
        f13,
        f14,
        f15,
    ] = LINEAR_TO_DB_FRACTION;
    match value & 0x0f {
        0 => f0,
        1 => f1,
        2 => f2,
        3 => f3,
        4 => f4,
        5 => f5,
        6 => f6,
        7 => f7,
        8 => f8,
        9 => f9,
        10 => f10,
        11 => f11,
        12 => f12,
        13 => f13,
        14 => f14,
        _ => f15,
    }
}

/// Convert the three exact accumulator words read after the ready edge.
pub fn calculate_dc_iq_estimate(
    request: PhyDcIqEstimateRequest,
    snapshot: DcIqAccumulatorSnapshot,
) -> PhyDcIqEstimate {
    let shift = match request.mode {
        PhyDcIqEstimateMode::Radio => 6,
        PhyDcIqEstimateMode::Baseband => 4,
    };
    let divisor = request.window.divisor();
    let i = crate::division::divide_i32(snapshot.i.get() >> shift, divisor);
    let q = crate::division::divide_i32(snapshot.q.get() >> shift, divisor);
    let squares = i.wrapping_mul(i).wrapping_add(q.wrapping_mul(q));
    let squares = match request.mode {
        PhyDcIqEstimateMode::Radio => squares,
        PhyDcIqEstimateMode::Baseband => squares >> 4,
    };
    let linear = crate::division::divide_i32(snapshot.power.get(), divisor)
        .wrapping_shl(3)
        .wrapping_sub(squares);
    let linear = if linear < 0 { 0 } else { linear };
    let power = phy_linear_to_db(linear, 0).whole();
    PhyDcIqEstimate {
        i: DcOffset(i),
        q: DcOffset(q),
        power,
    }
}

#[cfg(test)]
mod tests;
