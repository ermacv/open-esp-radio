//! Coexistence as the radio domain holds it.
//!
//! The priority of a coexistence event is the family's vendor table
//! ([`CoexPtiTable::VENDOR`]), which no code changes; every protocol
//! programs its own MAC PTI fields from it. A PTI value does not report RF
//! admission or grant revocation: the hardware arbitrates by priority and
//! gives the CPU no grant acknowledgement.
//!
//! Timer 5 carries the PHY grant-protect request ([`PhyGrantProtect`]); no
//! other coexistence timer is programmed. Each client's coexistence state is
//! one affine value ([`participation`]).

use oer_portable_mmio::{Fixed, Placement};

use crate::radio::modem::{
    CoexGrantTimerRegisters,
    values::{CoexTimerClientValue, CoexTimerPtiValue},
};

/// The event priority table every Espressif chip
/// shares; the domain keeps one table as shared state.
pub use oer_chips_family_radio_coex::{COEX_EVENT_COUNT, CoexEventId, CoexPti, CoexPtiTable};

pub(crate) mod participation;
pub mod timer_bank;

/// The vendor PHY grant-protect event.
pub(crate) const PHY_GRANT_PROTECT_EVENT: CoexEventId = match CoexEventId::new(48) {
    Some(event) => event,
    None => panic!("event 48 is a coexistence event"),
};

/// The grant-protect request's priority: the vendor table's for event 48,
/// checked against timer 5's field at compile time.
const PHY_GRANT_PROTECT_PTI: CoexTimerPtiValue = match CoexTimerPtiValue::new(
    CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT).value() as u32,
) {
    Some(pti) => pti,
    None => panic!("the grant-protect priority fits timer 5's field"),
};

/// The PHY grant-protect request's place: timer 5 of one radio owner.
///
/// This is the pinned archive's `phy_acquire_grant_protect` /
/// `phy_release_grant_protect` pair: `coex_core_request(2, 48, 0, 0)` and
/// `coex_core_release(2, 48)` on timer 5. The request is a guard
/// ([`PhyGrantProtected`]) that borrows the place, so it cannot nest, as
/// the vendor event has no nesting. It is a priority request to the
/// hardware arbiter, never a grant acknowledgement: it does not prove that
/// any other radio stopped.
pub struct PhyGrantProtect<
    'owner,
    P: Placement = Fixed<{ oer_chips_esp32s31_pac::instances::coex::BASE }>,
> {
    timers: CoexGrantTimerRegisters<'owner, P>,
}

impl<'owner, P: Placement> PhyGrantProtect<'owner, P> {
    pub(crate) fn new(timers: CoexGrantTimerRegisters<'owner, P>) -> Self {
        Self { timers }
    }

    /// Program the request: timer 5 receives the request-kind client field,
    /// the event-48 priority and zero primary and secondary targets, then is
    /// enabled. The guard's end withdraws it.
    ///
    /// Zero timing arguments convert to zero tick images for every clock
    /// selection, so no clock sample is taken.
    pub fn protect(&mut self) -> PhyGrantProtected<'_, 'owner, P> {
        let client = CoexTimerClientValue::from(
            oer_chips_esp32s31_pac::coex::configuration::Parameter1::PhyGrantProtect,
        );
        self.timers.configure(client, PHY_GRANT_PROTECT_PTI);
        self.timers.set_primary_target(0);
        self.timers.set_secondary_target(0);
        self.timers.enable();
        PhyGrantProtected { request: self }
    }
}

/// The chip's grant-protect request programmed.
pub type ChipPhyGrantProtected<'r, 'owner> =
    PhyGrantProtected<'r, 'owner, Fixed<{ oer_chips_esp32s31_pac::instances::coex::BASE }>>;

/// The PHY grant-protect request programmed: its end disables timer 5.
pub struct PhyGrantProtected<'r, 'owner, P: Placement> {
    request: &'r mut PhyGrantProtect<'owner, P>,
}

impl<P: Placement> Drop for PhyGrantProtected<'_, '_, P> {
    fn drop(&mut self) {
        self.request.timers.disable();
    }
}

#[cfg(test)]
mod tests;
