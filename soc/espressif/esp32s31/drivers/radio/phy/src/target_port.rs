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
    execute_rf_close_with_hal, execute_rf_wake_with_hal, observe_temperature_with_hal,
};
#[cfg(test)]
mod journal_tests;

use oer_soc_espressif_esp32s31_hal::system::owner::{PhyInitializationAccess, SharedPhyAccess};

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

impl<'o, P: oer_soc_espressif_esp32s31_hal::radio::phy::registers::RadioPlacement>
    PhyGrantProtectPort for oer_soc_espressif_esp32s31_hal::radio::coex::PhyGrantProtect<'o, P>
{
    type Protected<'a>
        = oer_soc_espressif_esp32s31_hal::radio::coex::PhyGrantProtected<'a, 'o, P>
    where
        Self: 'a;

    fn protect(&mut self) -> Self::Protected<'_> {
        oer_soc_espressif_esp32s31_hal::radio::coex::PhyGrantProtect::protect(self)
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
    /// MEASURE, not for main: the registration ended well, its calibration's clocks still held;
    /// the lent function reads an analog byte.
    fn registration_ended(&mut self, _analog: impl FnMut(u8, u8) -> Option<u8>) {}
}

impl<O: PhyObserver> PhyObserver for &mut O {
    fn tx_sar_wait(
        &mut self,
        elapsed: crate::wait::PollSpan,
        observations: u32,
        ready: crate::wait::Seen,
    ) {
        (**self).tx_sar_wait(elapsed, observations, ready);
    }
    fn temperature_completed(&mut self, outcome: crate::PhyTemperatureOutcome) {
        (**self).temperature_completed(outcome);
    }
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyObserver;

impl PhyObserver for NoopPhyObserver {}
