//! The PHY's registers and books, lent from the radio domain for the length
//! of one operation. A loan is a borrow: letting it go gives nothing back,
//! because nothing left the domain.
use super::{PhyRouteState, RadioDomain, SharedRadioState};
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
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     let mut calibrating = clocked.calibrating();
///     let mut hardware = calibrating.hardware();
///     let (mut receiver, agc) = baseband_receiver_agc(&mut hardware);
///     receiver.update(agc);
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     let (mut receiver, agc) = baseband_receiver_agc(&mut clocked.hardware());
///     receiver.update(agc);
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
    pub(crate) clocks: C,
}

/// A loan that says nothing of the calibration module's clocks.
pub struct WithoutCalibration(());

/// The calibration module's clocks are held: the loan of its guard keeps one for its length.
pub struct WithCalibration(());

impl WithCalibration {
    /// The proof of a loan over a journal, whose clocks are taken as held.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) const fn held() -> Self {
        Self(())
    }
}

impl<'a, P: crate::radio::phy::registers::RadioPlacement> PhyHardware<'a, P> {
    /// The same loan, for a shorter borrow.
    pub fn reborrow(&mut self) -> PhyHardware<'_, P> {
        PhyHardware {
            registers: self.registers,
            restore: self.restore,
            bus: self.bus,
            clocks: WithoutCalibration(()),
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
            clocks: WithCalibration(()),
        }
    }
}

/// The coexistence module's clocks are held: its guard's loan keeps one for its length.
pub struct WithCoexistence(());

/// The PHY's registers with its request to the coexistence's arbiter, lent
/// from the domain by the guard that holds the arbiter's clock
/// ([`Protecting`](super::Protecting)). A timer of the block takes no write behind a closed clock,
/// and the PHY's module does not hold it, so no other loan has the request:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::domain::Clocked;
/// fn requested(clocked: &mut Clocked<'_, '_>) {
///     let _loan = clocked.loan();
/// }
/// ```
pub struct PhyLoan<'a, P: RadioPlacement = ChipPlacement> {
    hardware: PhyHardware<'a, P>,
    grant_timer: &'a mut oer_ip_espressif_coex_block::registers::GrantProtect<P::Coex>,
    clock: WithCoexistence,
}

impl<'a, P: RadioPlacement> PhyLoan<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// The registers beside the timer of the request.
    pub fn hardware_and_grant(
        &mut self,
    ) -> (
        &mut PhyHardware<'a, P>,
        oer_ip_espressif_coex_block::grant_protect::Clocked<'_, P::Coex>,
    ) {
        (&mut self.hardware, self.grant_timer.clocked(&self.clock))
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
            clocks: WithoutCalibration(()),
        }
    }

    /// The PHY's registers with its request to the arbiter: lent by the
    /// guard that holds the coexistence module's clocks beside the PHY's.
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
                clocks: WithoutCalibration(()),
            },
            grant_timer: registers.coexistence.grant_timer(),
            clock: WithCoexistence(()),
        }
    }
}
