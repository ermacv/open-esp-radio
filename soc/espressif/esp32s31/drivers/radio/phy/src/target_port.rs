//! The ESP32-S31 target port of the PHY's procedures.
//!
//! This module composes the PHY's procedures over the target's registers.
//! RX/TX calibration runs as plain functions; a procedure is `async` only
//! where it waits on the timer (the registration, the wake). Applications inject the timer and an optional observer.

use crate::wait::{Kind, delay};
use oer_portable_time_contracts_clock::Timer;

mod baseband;
pub(crate) mod bluetooth;
pub mod calibration;
pub(crate) mod channel;
pub(crate) mod pass;
mod registration;
mod rf_init;
pub(crate) mod tracking;

use crate::{fault::PhyFault, state::PhyState};

mod owner;
pub use owner::{Phy, PhyPlace, Rf, RfClosed, RfOpen, register};
mod domain;
pub use domain::register_state;

mod radio_lifecycle;
pub use radio_lifecycle::{
    execute_rf_close_with_hal, execute_rf_wake_with_hal, observe_temperature_with_hal, power_off_rf,
};
#[cfg(test)]
mod journal_tests;

use oer_soc_espressif_esp32s31_hal::system::owner::{CalibrationAccess, SharedPhyAccess};

/// The maintaining owner's PHY grant-protect request.
///
/// Periodic tracking brackets its RFPLL correction and each calibration
/// branch with this request, where the pinned archive calls
/// `phy_acquire_grant_protect` and `phy_release_grant_protect`. The request
/// raises the PHY's coexistence priority; it is never an ownership proof.
pub trait PhyGrantProtectPort {
    /// The request programmed: a guard whose end withdraws it.
    type Protected<'a>
    where
        Self: 'a;

    /// Program the request; it stays while the guard lives.
    fn protect(&mut self) -> Self::Protected<'_>;
}

/// The request's priority: event 48's in the vendor's table.
///
/// SOURCE(esp32s31): BLOB_LIBCOEX_PHY_GRANT_PROTECT.
const GRANT_PROTECT: oer_ip_espressif_coex_block::grant_protect::Priority = {
    use oer_soc_espressif_esp32s31_hal::radio::coex::{CoexEventId, CoexPtiTable};
    match CoexEventId::new(48) {
        Some(event) => CoexPtiTable::VENDOR.pti(event).index(),
        None => panic!("event 48 is a coexistence event"),
    }
};

/// The coexistence's arbiter, as the pass's guard lends it: the block's timer five, its clock held
/// ([`Protecting`](oer_soc_espressif_esp32s31_hal::radio::domain::Protecting)).
pub(crate) struct Arbiter<
    'c,
    P: oer_soc_espressif_esp32s31_hal::radio::phy::registers::RadioPlacement,
>(pub(crate) oer_ip_espressif_coex_block::grant_protect::Clocked<'c, P::Coex>);

impl<P: oer_soc_espressif_esp32s31_hal::radio::phy::registers::RadioPlacement> PhyGrantProtectPort
    for Arbiter<'_, P>
{
    type Protected<'a>
        = oer_ip_espressif_coex_block::grant_protect::Requested<'a, P::Coex>
    where
        Self: 'a;

    fn protect(&mut self) -> Self::Protected<'_> {
        self.0.request(GRANT_PROTECT)
    }
}

impl<G: PhyGrantProtectPort + ?Sized> PhyGrantProtectPort for &mut G {
    type Protected<'a>
        = G::Protected<'a>
    where
        Self: 'a;

    fn protect(&mut self) -> Self::Protected<'_> {
        (**self).protect()
    }
}

/// Optional, synchronous target observations which cannot affect PHY state.
///
/// Production integrations normally use [`NoopPhyObserver`]. Diagnostic
/// code can implement this trait to compare a completed Rust result with ROM or to
/// capture diagnostic MMIO without placing either dependency in this crate.
/// The observer, shared by the callbacks of one operation. A callback takes
/// it for its call; an observer method runs no callback, so nothing finds it
/// taken.
pub(crate) struct ObserverSlot<'o, O>(core::cell::Cell<Option<&'o mut O>>);

impl<'o, O> ObserverSlot<'o, O> {
    fn new(observer: &'o mut O) -> Self {
        Self(core::cell::Cell::new(Some(observer)))
    }

    fn with(&self, observe: impl FnOnce(&mut O)) {
        if let Some(observer) = self.0.take() {
            observe(&mut *observer);
            self.0.set(Some(observer));
        }
    }
}

pub trait PhyObserver {
    /// One completed or expired readiness wait, measured after the 2-us settle.
    fn tx_sar_wait(
        &mut self,
        _elapsed: crate::wait::PollSpan,
        _observations: u32,
        _ready: crate::wait::Seen,
    ) {
    }
    /// Emitted only after the sensor child commits its observed temperature.
    fn temperature_completed(&mut self, _outcome: crate::PhyTemperatureOutcome) {}
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyObserver;

impl PhyObserver for NoopPhyObserver {}
