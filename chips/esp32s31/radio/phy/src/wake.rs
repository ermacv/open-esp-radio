//! The retained wake's levels and the proof of its BBPLL calibration.
//!
//! The wake (`phy_wakeup_init`) runs inside three levels, each made from
//! the one it lies in, so that none starts out of order:
//! [`CalibrationMode`], then [`ForcedTxRx`] from it, then
//! [`SoftwareFrequency`] from that. The frequency level enables the BBPLL
//! calibration as a write of its own ([`SoftwareFrequency::enable_bbpll_calibration`]),
//! which answers [`BbpllCalibrating`]: a proof that borrows the level and
//! takes nothing down. The level's take-down disables the calibration
//! after the frequency returns to the hardware, the vendor's order.
//!
//! An operation the calibration must be on for takes the proof:
//!
//! ```compile_fail,E0308
//! use oer_chips_esp32s31_radio_phy::wake::{SoftwareFrequency, configure_i2c_master_registers};
//! fn outside<R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
//!     software: &mut SoftwareFrequency<'_, R>,
//! ) {
//!     configure_i2c_master_registers(software);
//! }
//! ```
//!
//! and a level is made only from the one it lies in:
//!
//! ```compile_fail,E0308
//! use oer_chips_esp32s31_radio_phy::{RomShortDelay, wake::{CalibrationMode, SoftwareFrequency}};
//! fn skip<R>(mode: &mut CalibrationMode<'_, R>) {
//!     let _ = SoftwareFrequency::within::<RomShortDelay, ()>(mode);
//! }
//! ```
//!
//! Which operations take the proof: those that go through the analog-I2C
//! master, whose control word holds the BBPLL calibration's mode
//! (`I2C_ANA_MST.ANA_CONF0.BBPLL_CAL_MODE`, the model's "shared analog-I2C
//! master control used by PHY register mode and BBPLL calibration"), and
//! those that program or wait for the frequency synthesizer. A plain MMIO
//! write of the baseband, the front end, the PBUS or the modem does not.
//! No source says which of them needs the mode on; the vendor runs them
//! all inside it.

use core::convert::Infallible;
use core::marker::PhantomData;

use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_chips_esp32s31_hal::types::{BasebandMode, PhyBbpllCalibration, PhyFrequencyControl};

use crate::executor::wait::PhyShortDelay;
use crate::scope::Level;

/// The baseband in the calibration mode (`phy_set_mode(calibration)`):
/// idle at its take-down. The wake's outermost level.
pub struct CalibrationMode<'r, R> {
    registers: &'r mut R,
}

impl<'r, R> CalibrationMode<'r, R> {
    /// The level over `registers`, not yet set up.
    pub(crate) fn over(registers: &'r mut R) -> Self {
        Self { registers }
    }
}

impl<R: SharedPhyAccess> Level for CalibrationMode<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Calibration,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Idle,
        );
        None
    }
}

/// The TX/RX forced off (`phy_force_txrx_off_new(1)`), released at its
/// take-down (`phy_force_txrx_off_new(0)`). Made from the calibration
/// mode's level, which it borrows.
pub struct ForcedTxRx<'r, 'k, D, K: ?Sized, R> {
    counter: &'k K,
    registers: &'r mut R,
    delay: PhantomData<D>,
}

impl<'r, 'k, D, K: ?Sized, R> ForcedTxRx<'r, 'k, D, K, R> {
    /// The level inside `mode`, its settles on `counter`, not yet set up.
    pub fn within(mode: &'r mut CalibrationMode<'_, R>, counter: &'k K) -> Self {
        Self {
            counter,
            registers: &mut *mode.registers,
            delay: PhantomData,
        }
    }
}

impl<D, K, R> Level for ForcedTxRx<'_, '_, D, K, R>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyAccess,
{
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        crate::analog::pbus::force_txrx::<D, _>(
            self.counter,
            self.registers,
            crate::analog::pbus::ForceTxRx::Hold,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        crate::analog::pbus::force_txrx::<D, _>(
            self.counter,
            self.registers,
            crate::analog::pbus::ForceTxRx::Release,
        );
        None
    }
}

/// The frequency under software control (`phy_dis_hw_set_freq`). Made
/// from the forced TX/RX's level, which it borrows. Its take-down gives
/// the frequency back to the hardware (`phy_en_hw_set_freq`), then
/// disables the BBPLL calibration (`phy_bbpll_cal(0)`), whether or not
/// the body enabled it.
pub struct SoftwareFrequency<'r, R> {
    registers: &'r mut R,
}

impl<'r, R> SoftwareFrequency<'r, R> {
    /// The level inside `forced`, not yet set up.
    pub fn within<D, K: ?Sized>(forced: &'r mut ForcedTxRx<'_, '_, D, K, R>) -> Self {
        Self {
            registers: &mut *forced.registers,
        }
    }

    /// The registers, for what the level's body writes outside the BBPLL
    /// calibration.
    pub(crate) fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<R: SharedPhyAccess> SoftwareFrequency<'_, R> {
    /// `phy_bbpll_cal(1)`: the BBPLL calibration enabled, a write inside
    /// the level; the proof that it is, which borrows the level and takes
    /// nothing down: the level's take-down disables it.
    pub fn enable_bbpll_calibration(&mut self) -> BbpllCalibrating<'_, R> {
        oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Enabled,
        );
        BbpllCalibrating {
            registers: &mut *self.registers,
        }
    }
}

impl<R: SharedPhyAccess> Level for SoftwareFrequency<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_hardware_control(
            self.registers,
            PhyFrequencyControl::Software,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        // VENDOR_ORDER: the frequency back to the hardware (step 32), then
        // the BBPLL calibration disabled (step 33), though the calibration
        // was enabled after the frequency left the hardware, so the two
        // brackets cross and this level ends both. `cargo vendor-run wake`
        // against `phy_wakeup_init` (BLOB_LIBPHY_PHY_WAKEUP_INIT) holds the
        // order. Not known: whether the hardware needs it; the two writes
        // look independent (a field of the front end's frequency control, a
        // field of the analog-I2C master's control word).
        oer_chips_esp32s31_hal::radio::phy::frequency::set_hardware_control(
            self.registers,
            PhyFrequencyControl::Hardware,
        );
        oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Disabled,
        );
        None
    }
}

/// The proof that the BBPLL calibration is enabled, inside the frequency
/// level it borrows. It takes nothing down.
pub struct BbpllCalibrating<'l, R> {
    registers: &'l mut R,
}

impl<R> BbpllCalibrating<'_, R> {
    /// The registers, for what the body writes beside the calibration.
    pub(crate) fn registers(&mut self) -> &mut R {
        self.registers
    }
}

/// `phy_i2c_clk_sel`, inside the calibration: the analog-I2C master's
/// clock selection.
pub fn configure_i2c_clock<R: SharedPhyAccess>(calibrating: &mut BbpllCalibrating<'_, R>) {
    oer_chips_esp32s31_hal::radio::phy::i2c::configure_clock_selection(calibrating.registers);
}

/// `phy_i2cmst_reg_init`, inside the calibration: the analog-I2C
/// master's register mode, in the control word the calibration's mode
/// shares.
pub fn configure_i2c_master_registers<R: SharedPhyAccess>(
    calibrating: &mut BbpllCalibrating<'_, R>,
) {
    oer_chips_esp32s31_hal::radio::phy::i2c::configure_master_registers(calibrating.registers);
}

/// `phy_freq_chan_en_sw` inside the calibration: the synthesizer switched
/// to the channel `index`, a settle of one microsecond, the switch
/// cleared.
pub(crate) fn restore_channel_frequency<D: PhyShortDelay, R: SharedPhyAccess>(
    calibrating: &mut BbpllCalibrating<'_, R>,
    counter: &(impl oer_portable_settle::SettleCounter + ?Sized),
    index: u8,
) {
    oer_chips_esp32s31_hal::radio::phy::frequency::start_channel_switch(
        calibrating.registers,
        index,
    );
    D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
    oer_chips_esp32s31_hal::radio::phy::frequency::clear_channel_switch(calibrating.registers);
}

/// `phy_freq_i2c_num_addr`'s registers, the synthesizer's, inside the
/// calibration.
pub(crate) fn configure_frequency_registers<R: SharedPhyAccess>(
    calibrating: &mut BbpllCalibrating<'_, R>,
) {
    oer_chips_esp32s31_hal::radio::phy::frequency::initialize_registers(calibrating.registers);
}

/// Whether the synthesizer reads ready, inside the calibration.
pub(crate) fn frequency_ready<R: SharedPhyAccess>(
    calibrating: &mut BbpllCalibrating<'_, R>,
) -> bool {
    oer_chips_esp32s31_hal::radio::phy::frequency::sample_frequency_ready(calibrating.registers)
}

/// The bus's transactions of the wake, each inside the calibration, each
/// a fault of its own wait that the record keeps at `site`.
pub(crate) mod bus {
    use oer_chips_esp32s31_hal::radio::phy::i2c::{PhyAdcRate, PhyI2cConfigurationOperation};
    use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;
    use oer_portable_settle::SettleCounter;

    use super::BbpllCalibrating;
    use crate::analog::i2c::PhyRfInitParameterSnapshot;
    use crate::executor::wait::{PhyShortDelay, WaitTally};
    use crate::fault::PhyFault;
    use crate::record::{PhyRecord, WaitSite};

    /// `phy_i2c_init1`'s bias registers.
    pub(crate) fn bias_registers<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess>(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::i2c::i2c_configuration(
            counter,
            calibrating.registers,
            PhyI2cConfigurationOperation::BiasRegisters,
            record,
            WaitSite::WakeI2cConfiguration,
        )
    }

    /// `phy_open_i2c_xpd_new(false)`: the power and the SDM's poll; a poll
    /// that never sees the SDM stable goes on, the record keeping it.
    pub(crate) fn open_i2c_power<
        D: PhyShortDelay,
        K: SettleCounter + WaitTally + ?Sized,
        R: SharedPhyAccess,
    >(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::i2c::open_i2c_power::<D, K>(
            counter,
            calibrating.registers,
            record,
            WaitSite::WakeOpenI2c,
        )
        .map(|_| ())
    }

    /// `phy_set_adc_rate(high)`.
    pub(crate) fn adc_rate_high<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess>(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::i2c::adc_rate(
            counter,
            calibrating.registers,
            PhyAdcRate::High,
            record,
            WaitSite::WakeI2cConfiguration,
        )
    }

    /// `phy_i2c_init2`'s parallel pairs.
    pub(crate) fn stage_two<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess>(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        parameter: PhyRfInitParameterSnapshot,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::i2c::configure_i2c_initialization_stage_two(
            counter,
            calibrating.registers,
            parameter,
            record,
            WaitSite::WakeI2cStageTwo,
        )
    }

    /// The retained wake's frequency publication.
    pub(crate) fn retained_frequency<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess>(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::frequency::frequency_i2c(
            counter,
            calibrating.registers,
            crate::analog::frequency::PhyFrequencyI2cRequest::retained_wake(),
            record,
            WaitSite::WakeFrequencyI2c,
        )
        .map(|_| ())
    }

    /// The TX capacitance's byte `value`, one bus write.
    pub(crate) fn tx_capacitance<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess>(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        value: u8,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::i2c::write_byte(
            counter,
            calibrating.registers,
            routed_byte!(crate::channel::TX_CAP_ADDRESS),
            value,
            record,
            WaitSite::WakeTxCap,
        )
    }

    /// `phy_reset_ckgen`'s fields.
    pub(crate) fn reset_clock_generator<
        K: SettleCounter + WaitTally + ?Sized,
        R: SharedPhyAccess,
    >(
        calibrating: &mut BbpllCalibrating<'_, R>,
        counter: &K,
        record: &mut PhyRecord,
    ) -> Result<(), PhyFault> {
        crate::analog::dcode::reset_ckgen(
            counter,
            calibrating.registers,
            record,
            WaitSite::WakeClockGenerator,
        )
    }
}
