//! One received signal's power: rev0 ROM `phy_get_rx_sig_pwr` at
//! `0x2f82_9ea2`, size `0x76`, in `esp32s31_rev0_rom.elf`, as one plain
//! procedure.
//!
//! The ROM enables both PHY clocks, disables a previous IQ estimator
//! session, starts a new one through `phy_iq_est_enable` and returns the
//! squared magnitude of two signed sums of the four signal words.

use crate::calibration::estimator::BinaryWindow;
use oer_ip_espressif_fe_block::pbus::PhyClockPair;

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

/// A received signal's linear power: a sum of two squares, on the scale of the estimator's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SignalPower(i64);

impl SignalPower {
    pub const fn new(power: i64) -> Self {
        Self(power)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

/// The power of the four signal words over `window`.
fn power(window: BinaryWindow, snapshot: PhySignalPowerAccumulatorSnapshot) -> SignalPower {
    let sum = (window.scaled(snapshot.sum_i)).wrapping_add(window.scaled(snapshot.sum_q));
    let difference =
        (window.scaled(snapshot.difference_i)).wrapping_sub(window.scaled(snapshot.difference_q));
    let sum = i64::from(sum);
    let difference = i64::from(difference);
    SignalPower(
        sum.wrapping_mul(sum)
            .wrapping_add(difference.wrapping_mul(difference)),
    )
}

/// One received signal's power, whole: rev0 ROM `phy_get_rx_sig_pwr`.
/// Both PHY clocks on, the previous session's disable, the estimator's
/// start with `window`, the readiness poll, then the four signal words.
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
    window: BinaryWindow,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<SignalPower, crate::fault::PhyFault> {
    use crate::calibration::estimator::{await_ready, disable, enable};
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
        .set_tx_clock_pair(PhyClockPair::Enabled);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
        .set_rx_clock_pair(PhyClockPair::Enabled);
    disable::<K>(counter, registers);
    enable::<K>(counter, registers, window.window());
    if await_ready::<K>(counter, registers).ready == crate::wait::Seen::NotReady {
        disable::<K>(counter, registers);
        record.exhausted(site, crate::record::Transaction::EstimatorReady);
        return Err(crate::fault::PhyFault);
    }
    let words =
        oer_soc_espressif_esp32s31_hal::radio::phy::estimator(registers).read_signal_power();
    Ok(power(
        window,
        PhySignalPowerAccumulatorSnapshot {
            sum_i: words.sum_i,
            difference_i: words.difference_i,
            difference_q: words.difference_q,
            sum_q: words.sum_q,
        },
    ))
}
