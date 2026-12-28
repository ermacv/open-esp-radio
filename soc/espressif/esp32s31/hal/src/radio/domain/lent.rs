//! The PHY's registers and books, lent from the radio domain for the length
//! of one operation. A loan is a borrow: letting it go gives nothing back,
//! because nothing left the domain.
use super::{PhyRouteState, RadioDomain, SharedRadioState};
use crate::radio::coex::PhyGrantProtect;
use crate::radio::modem::ownership::CoexistenceBlocks as _;
use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};

/// The PHY's registers and its route state (its registration epoch), lent
/// from the domain.
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_hal::radio::domain::Clocked;
/// fn kept(clocked: &mut Clocked<'_, '_>) {
///     let phy = clocked.hardware();
///     let _also = clocked.hardware();
///     drop(phy);
/// }
/// ```
///
/// Only the PHY's module lends them, so a restore obligation a loan makes is
/// one the PHY's take-down ends.
///
/// `C` says whether the calibration module's clocks are held for the length of
/// the loan: [`Calibrating`](super::Calibrating) alone lends it
/// [`WithCalibration`]. The baseband's receive block (`WIFI_BB` from `+0x1000` on) answers no
/// load without one of them, `WifiApb`, which the PHY's module does not hold:
/// the hart stands at it until the watchdog
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so the operations that reach it are
/// asked of such a loan
/// ([`CalibrationAccess`](crate::system::owner::CalibrationAccess)):
///
/// ```
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     agc::update_baseband_registers(&mut clocked.calibrating().hardware());
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     agc::update_baseband_registers(&mut clocked.hardware());
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::agc};
/// fn optimized(clocked: &mut Clocked<'_, '_>) {
///     agc::enable_rx_11b_optimization(&mut clocked.hardware());
/// }
/// ```
pub struct PhyHardware<
    'a,
    P: crate::radio::phy::registers::RadioPlacement = crate::radio::phy::registers::ChipPlacement,
    C = WithoutCalibration,
> {
    pub(crate) registers: &'a mut crate::radio::phy::RadioPhyRegisters<P>,
    pub(crate) restore: &'a mut PhyRouteState,
    pub(crate) bus:
        &'a mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam>,
    pub(crate) clocks: core::marker::PhantomData<C>,
}

/// A loan that says nothing of the calibration module's clocks.
pub enum WithoutCalibration {}

/// A loan for whose length the calibration module's clocks are held.
pub enum WithCalibration {}

impl<'a, P: crate::radio::phy::registers::RadioPlacement> PhyHardware<'a, P> {
    /// The same loan, for a shorter borrow.
    pub fn reborrow(&mut self) -> PhyHardware<'_, P> {
        PhyHardware {
            registers: self.registers,
            restore: self.restore,
            bus: self.bus,
            clocks: core::marker::PhantomData,
        }
    }

    /// The loan of the calibration's guard, which holds its module's clocks.
    pub(super) fn with_calibration(self) -> PhyHardware<'a, P, WithCalibration> {
        let Self {
            registers,
            restore,
            bus,
            clocks: _,
        } = self;
        PhyHardware {
            registers,
            restore,
            bus,
            clocks: core::marker::PhantomData,
        }
    }
}

/// The PHY's registers with the coexistence grant-protect request, lent
/// from the domain.
pub struct PhyLoan<'a, P: RadioPlacement = ChipPlacement> {
    hardware: PhyHardware<'a, P>,
    grant_timer: &'a mut oer_soc_espressif_esp32s31_pac::coex::PhyGrantProtectTimer<P::Coex>,
}

impl<'a, P: RadioPlacement> PhyLoan<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// The registers beside the grant-protect request.
    pub fn hardware_and_grant(&mut self) -> (&mut PhyHardware<'a, P>, PhyGrantProtect<'_, P>) {
        (
            &mut self.hardware,
            PhyGrantProtect::new(crate::radio::modem::CoexGrantTimerRegisters::new(
                self.grant_timer,
            )),
        )
    }
}

impl<P: RadioPlacement> RadioDomain<P> {
    /// The PHY's registers and route state: lent by the PHY's module
    /// while its clocks are held, or at rest to the holder of the right.
    pub(super) fn phy_hardware<'a>(
        &'a mut self,
        bus: &'a mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam>,
    ) -> PhyHardware<'a, P> {
        let state = &mut self.state;
        PhyHardware {
            registers: state.registers.radio_phy_mut(),
            restore: &mut state.phy,
            bus,
            clocks: core::marker::PhantomData,
        }
    }

    /// The PHY's registers with the grant-protect request: lent by the
    /// PHY's module while its clocks are held.
    pub(super) fn phy_loan<'a>(
        &'a mut self,
        bus: &'a mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam>,
    ) -> PhyLoan<'a, P> {
        let SharedRadioState { registers, phy, .. } = &mut self.state;
        PhyLoan {
            hardware: PhyHardware {
                registers: &mut registers.radio_phy,
                restore: phy,
                bus,
                clocks: core::marker::PhantomData,
            },
            grant_timer: registers.coexistence.grant_timer(),
        }
    }
}
