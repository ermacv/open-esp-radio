//! The BBPLL's calibration as a level: a mode in the control word of the analog I2C's master.

use core::convert::Infallible;

use oer_soc_espressif_esp32s31_hal::{system::owner::SharedPhyAccess, types::PhyBbpllCalibration};

use crate::scope::Level;

/// The BBPLL's calibration enabled, disabled at its take-down.
pub(super) struct BbpllCalibration<'r, R> {
    pub(super) registers: &'r mut R,
}

impl<R: SharedPhyAccess> Level for BbpllCalibration<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(self.registers)
            .set_bbpll_calibration(PhyBbpllCalibration::Enabled);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(self.registers)
            .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
        Ok(())
    }
}
