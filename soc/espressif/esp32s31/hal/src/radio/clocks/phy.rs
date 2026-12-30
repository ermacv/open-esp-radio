//! The holds of the PHY's modules, each a guard over the clocks: whoever has the PHY's registers makes its loans of
//! them with the proofs that these give.

use super::{Held, RadioClocks, WithCalibration, WithCoexistence, WithPhy};
use crate::power::clock::ModemClockModule;
use crate::radio::places::RadioPlaces;

/// The radio's clocks with the PHY's module held (`PERIPH_PHY_MODULE`). Letting it go leaves the module held, for RF
/// closes and opens inside the PHY's life; [`Self::release`] switches it off.
pub struct PhyHeld<'c, P: RadioPlaces> {
    clocks: &'c mut RadioClocks<P>,
}

/// The calibration's module held beside it (`PERIPH_PHY_CALIBRATION_MODULE`), for as long as this lives.
#[must_use = "letting the guard go releases the calibration module's clocks"]
pub struct CalibrationHeld<'c, P: RadioPlaces> {
    clocks: &'c mut RadioClocks<P>,
}

/// The coexistence's module held beside it (`PERIPH_COEX_MODULE`), for as long as this lives.
#[must_use = "letting the guard go releases the coexistence module's clocks"]
pub struct CoexistenceHeld<'c, P: RadioPlaces> {
    clocks: &'c mut RadioClocks<P>,
}

impl<P: RadioPlaces> RadioClocks<P> {
    /// The PHY's module held. Where nobody holds it this switches on the dependencies that no other module holds, and
    /// the modem's power state where nobody holds any; where it is held it writes nothing.
    pub fn hold_phy(&mut self) -> PhyHeld<'_, P> {
        if !self.holds(ModemClockModule::Phy) {
            self.acquire(ModemClockModule::Phy);
        }
        PhyHeld { clocks: self }
    }
}

impl<'c, P: RadioPlaces> PhyHeld<'c, P> {
    /// Release the module: only the dependencies that no other one holds are switched off.
    pub fn release(self) {
        self.clocks.release(ModemClockModule::Phy);
    }

    /// The proof, for a loan of registers.
    pub const fn proof(&self) -> Held<'_, WithPhy> {
        Held::by_its_guard()
    }

    /// The proof for the clocks' whole borrow, in which nobody releases the module any more.
    pub fn into_proof(self) -> Held<'c, WithPhy> {
        Held::by_its_guard()
    }

    /// Hold the calibration's module.
    pub fn calibrating(&mut self) -> CalibrationHeld<'_, P> {
        self.clocks.acquire(ModemClockModule::PhyCalibration);
        CalibrationHeld {
            clocks: self.clocks,
        }
    }

    /// Hold the coexistence's module.
    pub fn protecting(&mut self) -> CoexistenceHeld<'_, P> {
        self.clocks.acquire(ModemClockModule::Coexistence);
        CoexistenceHeld {
            clocks: self.clocks,
        }
    }
}

impl<P: RadioPlaces> CalibrationHeld<'_, P> {
    /// The proofs of both modules, for a loan of registers.
    pub const fn proofs(&self) -> (Held<'_, WithPhy>, Held<'_, WithCalibration>) {
        (Held::by_its_guard(), Held::by_its_guard())
    }
}

impl<P: RadioPlaces> CoexistenceHeld<'_, P> {
    /// The proofs of both modules, for a loan of registers.
    pub const fn proofs(&self) -> (Held<'_, WithPhy>, Held<'_, WithCoexistence>) {
        (Held::by_its_guard(), Held::by_its_guard())
    }
}

impl<P: RadioPlaces> Drop for CalibrationHeld<'_, P> {
    /// The module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocks.release(ModemClockModule::PhyCalibration);
    }
}

impl<P: RadioPlaces> Drop for CoexistenceHeld<'_, P> {
    /// The module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocks.release(ModemClockModule::Coexistence);
    }
}
