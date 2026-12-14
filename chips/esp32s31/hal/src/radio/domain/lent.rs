//! The PHY's registers and books, lent from the radio domain for the length
//! of one operation. A loan is a borrow: letting it go gives nothing back,
//! because nothing left the domain.
use super::{CoexPtiTable, PhyRouteState, RadioDomain, SharedRadioState};
use crate::radio::coex::{PHY_GRANT_PROTECT_EVENT, PhyGrantProtect};
use crate::radio::modem::ownership::CoexistenceBlocks as _;
use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};

/// The PHY's registers and its route state (its registration epoch), lent
/// from the domain.
///
/// ```compile_fail,E0499
/// use oer_chips_esp32s31_hal::radio::domain::{PhyClockOn, PhyModule};
/// fn kept(module: &mut PhyModule<'_>, on: &PhyClockOn) {
///     let phy = module.hardware(on);
///     let _also = module.hardware(on);
///     drop(phy);
/// }
/// ```
///
/// Only the PHY's module lends them, so a restore obligation a loan makes is
/// one the PHY's take-down ends.
pub struct PhyHardware<
    'a,
    P: crate::radio::phy::registers::RadioPlacement = crate::radio::phy::registers::ChipPlacement,
> {
    pub(crate) registers: &'a mut crate::radio::phy::RadioPhyRegisters<P>,
    pub(crate) restore: &'a mut PhyRouteState,
    pub(crate) bus: &'a mut crate::radio::phy::registers::AnalogBus<P>,
}

impl<P: crate::radio::phy::registers::RadioPlacement> PhyHardware<'_, P> {
    /// The same loan, for a shorter borrow.
    pub fn reborrow(&mut self) -> PhyHardware<'_, P> {
        PhyHardware {
            registers: self.registers,
            restore: self.restore,
            bus: self.bus,
        }
    }
}

/// The PHY's registers with the coexistence grant-protect request, lent
/// from the domain.
pub struct PhyLoan<'a, P: RadioPlacement = ChipPlacement> {
    hardware: PhyHardware<'a, P>,
    grant_timer: &'a mut oer_chips_esp32s31_pac::coex::PhyGrantProtectTimer<P::Coex>,
    grant_protected: &'a mut bool,
}

impl<'a, P: RadioPlacement> PhyLoan<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// The registers beside the grant-protect request.
    pub fn hardware_and_grant(
        &mut self,
    ) -> (&mut PhyHardware<'a, P>, PhyGrantProtect<'_, P::Coex>) {
        let pti = CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT);
        (
            &mut self.hardware,
            PhyGrantProtect::new(
                crate::radio::modem::CoexGrantTimerRegisters::new(self.grant_timer),
                pti,
                self.grant_protected,
            ),
        )
    }
}

impl<P: RadioPlacement> RadioDomain<P> {
    /// The PHY's registers and route state: lent by the PHY's module
    /// against its clock's proof, or at rest to the holder of the right.
    pub(super) fn phy_hardware<'a>(
        &'a mut self,
        bus: &'a mut crate::radio::phy::registers::AnalogBus<P>,
    ) -> PhyHardware<'a, P> {
        let state = &mut self.state;
        PhyHardware {
            registers: state.registers.radio_phy_mut(),
            restore: &mut state.phy,
            bus,
        }
    }

    /// The PHY's registers with the grant-protect request: lent by the
    /// PHY's module against its clock's proof.
    pub(super) fn phy_loan<'a>(
        &'a mut self,
        bus: &'a mut crate::radio::phy::registers::AnalogBus<P>,
    ) -> PhyLoan<'a, P> {
        let SharedRadioState {
            registers,
            phy,
            phy_grant_protected,
            ..
        } = &mut self.state;
        PhyLoan {
            hardware: PhyHardware {
                registers: &mut registers.radio_phy,
                restore: phy,
                bus,
            },
            grant_timer: registers.coexistence.grant_timer(),
            grant_protected: phy_grant_protected,
        }
    }
}
