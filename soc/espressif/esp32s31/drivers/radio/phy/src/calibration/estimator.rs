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

use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
#[cfg(test)]
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::{
    system::owner::SharedPhyAccess,
    types::{PhyEstimatorMeasurement, PhyEstimatorStart},
};

use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{
        Polled, WaitTally,
        poll::{poll_ended, poll_started},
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateRequest {
    pub control: u16,
    pub mode: PhyDcIqEstimateMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqAccumulatorSnapshot {
    pub i: i32,
    pub q: i32,
    pub power: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimate {
    pub i: i32,
    pub q: i32,
    pub power: i32,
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
    Start(PhyEstimatorStart),
    Measurement(PhyEstimatorMeasurement),
}

pub(crate) fn configure_target(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    control: u16,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::configure(registers, control);
}

pub(crate) fn set_enable_target(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    enable: PhyDcIqEnable,
) {
    match enable {
        PhyDcIqEnable::Start(start) => {
            oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::set_start_enabled(
                registers, start,
            );
        }
        PhyDcIqEnable::Measurement(measurement) => {
            oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::set_measurement_enabled(
                registers,
                measurement,
            );
        }
    }
}

pub(crate) fn read_accumulators_target(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
) -> PhyDcIqAccumulatorSnapshot {
    let snapshot =
        oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::read_dc_iq_accumulators(
            registers,
        );
    PhyDcIqAccumulatorSnapshot {
        i: snapshot.i,
        q: snapshot.q,
        power: snapshot.power,
    }
}

/// The readiness poll's samples, each a read of the ready status: the
/// first at once after the measurement's enable, each later one after
/// [`READINESS_HOLD_MICROS`]. A poll that never sees ready spins
/// `READINESS_SAMPLES` × (the hold and a read), about 10 ms: the longest
/// stretch of every procedure over the estimator.
///
/// The count is ours. SOURCE: rev0 ROM `phy_iq_est_enable` (0x2f82_89d4)
/// spins on the ready bit with no bound and no delay between its reads.
pub(crate) const READINESS_SAMPLES: u32 = 10_000;
/// The hold after a sample that is not ready.
pub(crate) const READINESS_HOLD_MICROS: u64 = 1;
const READINESS_HOLD: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<READINESS_HOLD_MICROS>();
/// The vendor's delay after the start's enable and after the
/// measurement's disable. SOURCE: rev0 ROM `phy_iq_est_enable` and
/// `phy_iq_est_disable`, `ets_delay_us(1)` each.
pub(crate) const ENABLE_SETTLE_MICROS: u64 = 1;
const ENABLE_SETTLE: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<ENABLE_SETTLE_MICROS>();

/// The longest [`dc_iq`] spins: its two enable settles and a poll that
/// never sees ready, every sample with its hold.
#[cfg(test)]
pub(crate) const DC_IQ_BOUND: Duration = Duration::from_micros(
    2 * ENABLE_SETTLE_MICROS + READINESS_SAMPLES as u64 * READINESS_HOLD_MICROS,
);

/// What the readiness poll saw: ready or not, and how many samples that
/// were not ready showed the activity indication, counted with the
/// vendor's wrap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Readiness {
    pub(crate) ready: crate::wait::Seen,
    pub(crate) activity_edges: u16,
}

/// The estimator's readiness poll, the one every procedure over the
/// estimator takes: [`READINESS_SAMPLES`] reads at most, a hold of
/// [`READINESS_HOLD_MICROS`] after each that is not ready, tallied as one
/// poll of [`Polled::DcIqReadiness`].
pub(crate) fn await_ready<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) -> Readiness {
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let mut readiness = Readiness {
        ready: crate::wait::Seen::NotReady,
        activity_edges: 0,
    };
    for _ in 0..READINESS_SAMPLES {
        reads = reads.saturating_add(1);
        use oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::{
            EstimatorReadiness, sample_readiness,
        };
        let sample = sample_readiness(registers);
        if sample == EstimatorReadiness::Ready {
            readiness.ready = crate::wait::Seen::Ready;
            break;
        }
        if sample == EstimatorReadiness::Active {
            // SOURCE: rev0 ROM `phy_iq_est_enable` counts the indication
            // in a halfword that wraps.
            readiness.activity_edges = readiness.activity_edges.wrapping_add(1);
        }
        crate::wait::short_settle(counter, READINESS_HOLD);
    }
    poll_ended(
        counter,
        Polled::DcIqReadiness,
        started,
        reads,
        readiness.ready,
    );
    readiness
}

/// The estimator's start, as the vendor's `phy_iq_est_enable` begins it:
/// the control word, the start's enable, its 1 µs, the measurement's
/// enable. The readiness poll ([`await_ready`]) follows.
pub(crate) fn enable<K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    control: u16,
) {
    configure_target(registers, control);
    set_enable_target(registers, PhyDcIqEnable::Start(PhyEstimatorStart::Enabled));
    crate::wait::short_settle(counter, ENABLE_SETTLE);
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
    );
}

/// The vendor's `phy_iq_est_disable`, whole: the measurement's disable,
/// its 1 µs, the start's disable.
pub(crate) fn disable<K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) {
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
    );
    crate::wait::short_settle(counter, ENABLE_SETTLE);
    set_enable_target(registers, PhyDcIqEnable::Start(PhyEstimatorStart::Disabled));
}

/// One DC/IQ estimate, whole: rev0 ROM `phy_dc_iq_est`. The estimator's
/// start ([`enable`]), the readiness poll ([`await_ready`]), the three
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
    enable::<K>(counter, registers, request.control);
    let readiness = await_ready::<K>(counter, registers);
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

/// Exact stateless translation of rev0 ROM `phy_linear_to_db`.
///
/// The lookup table is the sixteen-byte image at ROM address `0x2f84_832c`.
/// Shift counts retain RISC-V's low-five-bit behavior.
pub fn phy_linear_to_db(value: i32, scale: u8) -> i32 {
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
    i32::from(result.cast_signed())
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
    snapshot: PhyDcIqAccumulatorSnapshot,
) -> PhyDcIqEstimate {
    let shift = match request.mode {
        PhyDcIqEstimateMode::Radio => 6,
        PhyDcIqEstimateMode::Baseband => 4,
    };
    // The ROM divides by the control plus one, with `div`.
    let divisor = i32::from(request.control).wrapping_add(1);
    let i = crate::division::divide_i32(snapshot.i >> shift, divisor);
    let q = crate::division::divide_i32(snapshot.q >> shift, divisor);
    let squares = i.wrapping_mul(i).wrapping_add(q.wrapping_mul(q));
    let squares = match request.mode {
        PhyDcIqEstimateMode::Radio => squares,
        PhyDcIqEstimateMode::Baseband => squares >> 4,
    };
    let linear = crate::division::divide_i32(snapshot.power, divisor)
        .wrapping_shl(3)
        .wrapping_sub(squares);
    let linear = if linear < 0 { 0 } else { linear };
    let power = phy_linear_to_db(linear, 0).wrapping_add(8) >> 4;
    PhyDcIqEstimate { i, q, power }
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < READINESS_HOLD_MICROS {
    panic!("the spun limit holds the estimator poll's hold");
};

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < ENABLE_SETTLE_MICROS {
    panic!("the spun limit holds the estimator's enable settle");
};

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < ENABLE_SETTLE_MICROS {
    panic!("the spun limit holds the estimator's disable settle");
};

#[cfg(test)]
mod tests;
