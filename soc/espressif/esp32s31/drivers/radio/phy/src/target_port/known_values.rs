//! The values that a registration begins from, whatever the last one ended in.
//!
//! A take-down writes known values, and a wait of its own can run out: a field of the analog bus is read before it is
//! written, so a read that runs out leaves the field as it is; and a search that fails between
//! two writes leaves what its end alone writes. The vendor cannot come there, since its waits have no end. So a registration
//! writes these fields itself, each at every start and without a look at what stands there, before its first
//! calibration. They are the ones that are on, or missing, while a calibration of the next registration
//! measures (`journal_tests::behind_a_failure` finds them); one that is written before anything can
//! measure through it is not here.

use oer_ip_espressif_fe_block::pbus::PhyClockPair;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;

/// MEASURE: whether the registration writes none of them.
pub static TRIAL_SKIPS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

use crate::{
    analog::i2c::known_analog_values,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    wait::WaitTally,
};

/// Write them, the analog bus open and the front end clocked:
///
/// - the TX DC measurement's enable and start off: a search that fails leaves both on;
/// - the estimator off: the crystal's duty calibration leaves it on, as the vendor's does, up to the
///   receiver's DC offset;
/// - the transmit clocks off: a TX DC search that fails leaves them on;
/// - RF's close control at its closed value: a bus that is silent to the end takes no close;
/// - the TX IQ's loopback off: with it on, the next registration calibrates the transmit power through it, and every
///   frame has another gain. Each of 27 registrations of a board behind a loopback left on
///   had it, none of 53 behind one that was off
///   (SOURCE: HW_S31_TX_IQ_LOOPBACK_LEFT_ON_20261229);
/// - the RC calibration's output path and enable off: its start writes them on, which is no edge over a field that is on;
/// - the low byte of the SAR2's initial code: the registration writes the code where its high field
///   reads zero, so a wait that runs out between the two would leave the low byte out for good.
///
/// The vendor's registration writes none of them here: a stated difference of the pair
/// `cargo vendor-run pair open-i2c-xpd`.
///
/// # Errors
///
/// [`PhyFault`]: a write of the bus ran out; the writes after it did not run,
/// and the record keeps its byte.
pub fn known_values<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    if TRIAL_SKIPS.load(core::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    crate::hardware::clear_phy_tx_dc_measurement(registers);
    crate::calibration::estimator::disable(counter, registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
        .set_tx_clock_pair(PhyClockPair::Disabled);
    known_analog_values(counter, registers, record, WaitSite::ColdI2cConfiguration)
}
