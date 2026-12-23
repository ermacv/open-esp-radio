//! One received signal's power: rev0 ROM `phy_get_rx_sig_pwr` at
//! `0x2f82_9ea2`, size `0x76`, in `esp32s31_rev0_rom.elf`, as one plain
//! procedure.
//!
//! The ROM enables both PHY clocks, disables a previous IQ estimator
//! session, starts a new one through `phy_iq_est_enable` and returns the
//! squared magnitude of two signed sums of the four signal words.

use oer_soc_espressif_esp32s31_hal::types::PhyClockPair;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhySignalPowerAccumulatorSnapshot {
    /// PAC `SIGNAL_POWER_SUM_I`.
    pub sum_i: i32,
    /// PAC `SIGNAL_POWER_DIFFERENCE_I`.
    pub difference_i: i32,
    /// PAC `SIGNAL_POWER_DIFFERENCE_Q`.
    pub difference_q: i32,
    /// PAC `SIGNAL_POWER_SUM_Q`.
    pub sum_q: i32,
}

/// Exact control halfword passed by ROM to `phy_iq_est_enable`.
///
/// Both the low-five-bit shift behavior and the following `u16` truncation
/// are explicit. The reachable crystal-duty request is `shift = 12`, which
/// yields `0x1000`.
pub const fn signal_power_estimator_control(shift: u8) -> u16 {
    oer_portable_values_bounded::bits::U16::<16>::field_u32::<0>(
        1_u32.wrapping_shl((shift as u32) & 0x1f),
    )
    .get()
}

/// The power of the four signal words at the estimator's `shift`.
fn power(shift: u8, snapshot: PhySignalPowerAccumulatorSnapshot) -> i64 {
    let shift = u32::from(shift.wrapping_sub(2)) & 0x1f;
    let sum = (snapshot.sum_i >> shift).wrapping_add(snapshot.sum_q >> shift);
    let difference = (snapshot.difference_i >> shift).wrapping_sub(snapshot.difference_q >> shift);
    let sum = i64::from(sum);
    let difference = i64::from(difference);
    sum.wrapping_mul(sum)
        .wrapping_add(difference.wrapping_mul(difference))
}

/// The longest [`signal_power`] spins: the previous session's disable
/// settle, the start's enable settle, and a poll that never sees ready
/// followed by the disable's settle.
#[cfg(test)]
pub(crate) const SIGNAL_POWER_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        3 * crate::calibration::estimator::ENABLE_SETTLE_MICROS
            + crate::calibration::estimator::READINESS_SAMPLES as u64
                * crate::calibration::estimator::READINESS_HOLD_MICROS,
    );

/// One received signal's power, whole: rev0 ROM `phy_get_rx_sig_pwr`.
/// Both PHY clocks on, the previous session's disable, the estimator's
/// start with `1 << shift`, the readiness poll, then the four signal words.
/// A ready estimate leaves the estimator enabled, as the vendor's does:
/// the next measurement begins with the disable.
///
/// # Errors
///
/// [`PhyFault`]: the poll never saw ready; the estimator
/// is disabled and the record keeps `site`.
pub(crate) fn signal_power<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    shift: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<i64, crate::fault::PhyFault> {
    use crate::calibration::estimator::{await_ready, disable, enable};
    use oer_soc_espressif_esp32s31_hal::radio::phy::{iq_estimator, pbus};
    pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
    pbus::configure_rx_clock(registers, PhyClockPair::Enabled);
    disable::<K>(counter, registers);
    enable::<K>(counter, registers, signal_power_estimator_control(shift));
    if await_ready::<K>(counter, registers).ready == crate::wait::Seen::NotReady {
        disable::<K>(counter, registers);
        record.exhausted(site, crate::record::Transaction::EstimatorReady);
        return Err(crate::fault::PhyFault);
    }
    let words = iq_estimator::read_signal_power(registers);
    Ok(power(
        shift,
        PhySignalPowerAccumulatorSnapshot {
            sum_i: words.sum_i,
            difference_i: words.difference_i,
            difference_q: words.difference_q,
            sum_q: words.sum_q,
        },
    ))
}
