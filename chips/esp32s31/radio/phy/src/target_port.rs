//! Complete ESP32-S31 target port for the recovered PHY transitions.
//!
//! This module owns the target-side composition of the individual PHY state
//! machines. Runtime RX/TX calibration executes synchronously after physical
//! admission; asynchronous time remains available to longer registration,
//! tracking and lifecycle edges. Applications inject timing capabilities and
//! an optional observer; they must not reconstruct the recovered hardware
//! contract.

use crate::executor::wait::{Kind, PhyShortDelay, delay};
use oer_portable_clock::Timer;

use core::marker::PhantomData;

mod baseband;
pub(crate) mod bluetooth;
pub mod calibration;
pub(crate) mod channel;
pub(crate) mod pass;
mod registration;
mod rf_init;
pub(crate) mod tracking;

use crate::{channel::ChannelRequest, state::PhyState, target_executor::PhyTargetPortError};

mod owner;
pub use owner::{
    ChannelFailure, CloseFailure, PhyPlace, Registered, RegistrationFailure, RfClosed, RfOpen,
    TrackingFailure, WakeFailure, close, measure_temperature, register, select_channel,
    switch_channel, track, wake,
};
mod domain;
pub use domain::register_state;
pub use registration::{
    PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT, PhyRegisterFailed, PhyRegisterFailure,
};

mod radio_lifecycle;
pub use radio_lifecycle::{
    execute_rf_close_with_hal, execute_rf_wake_with_hal, observe_temperature_with_hal,
};
#[cfg(test)]
mod journal_tests;

use oer_chips_esp32s31_hal::system::owner::{PhyInitializationAccess, SharedPhyAccess};

/// The maintaining owner's PHY grant-protect request.
///
/// Periodic tracking brackets its RFPLL correction and each calibration
/// branch with this request, where the pinned archive calls
/// `phy_acquire_grant_protect` and `phy_release_grant_protect`. The request
/// raises the PHY's coexistence priority; it is never an ownership proof.
pub trait PhyGrantProtectPort {
    /// Program (`true`) or withdraw (`false`) the request.
    ///
    /// # Errors
    ///
    /// The request is not in the opposite state; nothing is written.
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError>;
}

impl PhyGrantProtectPort for oer_chips_esp32s31_hal::radio::coex::PhyGrantProtect<'_> {
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError> {
        if enabled {
            self.acquire()
        } else {
            self.release()
        }
        .map_err(|_| PhyTargetPortError::HardwareInvariant)
    }
}

impl<G: PhyGrantProtectPort + ?Sized> PhyGrantProtectPort for &mut G {
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError> {
        (**self).set_grant_protect(enabled)
    }
}

/// The polls of the MAC's idle state after its stop, 1 µs apart: 100 ms
/// at most. Ours: no source names the vendor's bound of this wait.
const MAC_IDLE_POLLS: u32 = 100_000;
const MAC_CHANNEL_SETTLE_US: u64 = 20;
const MAC_CHANNEL_IDLE_SETTLE_US: u64 = 5;

/// Optional, synchronous target observations which cannot affect PHY state.
///
/// Production integrations normally use [`NoopPhyTargetObserver`]. Diagnostic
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

pub trait PhyTargetObserver {
    /// One completed or expired readiness wait, measured after the 2-us settle.
    fn tx_sar_wait(&mut self, _elapsed_micros: u64, _observations: u16, _ready: bool) {}
    /// Emitted only after the sensor child commits its observed temperature.
    fn temperature_completed(&mut self, _outcome: crate::PhyTemperatureOutcome) {}
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyTargetObserver;

impl PhyTargetObserver for NoopPhyTargetObserver {}

/// How a tracking pass failed: its child's error, the record keeping its
/// site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPhyParamTrackingError {
    /// A child's hardware step, or the grant's request.
    Step(PhyTargetPortError),
    /// The calibration tracking.
    Calibration(crate::tracking::calibration::PhyCalibrationTrackingFailure),
}

impl From<PhyTargetPortError> for TargetPhyParamTrackingError {
    fn from(error: PhyTargetPortError) -> Self {
        Self::Step(error)
    }
}

impl oer_portable_diagnostics::DiagnosticPath for TargetPhyParamTrackingError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        match self {
            Self::Step(error) => {
                path.name("Step");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
            Self::Calibration(error) => {
                path.name("Calibration");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
        }
    }
}

/// The MAC's side of a channel switch: its stop, its state and its restart.
pub(crate) trait MacChannelSwitch {
    /// Ask the MAC to stop for the switch.
    fn request_mac_stop(&mut self);
    /// The MAC's activity; zero once it is idle.
    fn mac_active_state(&mut self) -> u8;
    /// Restart the MAC after the switch; the MAC's status word.
    fn restart_mac(&mut self) -> u8;
}

impl<P> MacChannelSwitch
    for oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>
{
    fn request_mac_stop(&mut self) {
        Self::request_mac_stop(self);
    }

    fn mac_active_state(&mut self) -> u8 {
        Self::mac_active_state(self)
    }

    fn restart_mac(&mut self) -> u8 {
        Self::restart_mac(self)
    }
}

/// A channel switch with the MAC stopped around it: the stop, the wait for
/// the MAC's idle state, `select` (the channel's writes) and then the MAC's
/// one restart. A failed `select` returns before the restart.
///
/// # Errors
///
/// A wait refused, the MAC not idle within its polls, or `select`'s error.
pub(crate) async fn with_mac_stopped<
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    C: MacChannelSwitch,
    E: From<PhyTargetPortError>,
>(
    timer: &T,
    channel: &mut C,
    select: impl AsyncFnOnce(&mut C) -> Result<(), E>,
) -> Result<(), E> {
    let waited = |refused| E::from(PhyTargetPortError::from(refused));
    channel.request_mac_stop();
    delay::<D, _>(timer, Kind::Settle, MAC_CHANNEL_SETTLE_US)
        .await
        .map_err(waited)?;
    for _ in 0..MAC_IDLE_POLLS {
        if channel.mac_active_state() == 0 {
            delay::<D, _>(timer, Kind::Settle, MAC_CHANNEL_IDLE_SETTLE_US)
                .await
                .map_err(waited)?;
            select(channel).await?;
            channel.restart_mac();
            return Ok(());
        }
        delay::<D, _>(timer, Kind::Completion, 1)
            .await
            .map_err(waited)?;
    }
    Err(E::from(PhyTargetPortError::HardwareEdgeTimedOut))
}

/// Why a channel's selection or switch did not complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelError {
    /// The channel's procedure (`phy_chip_set_chan`): its fault, the record
    /// keeping its site.
    Channel(crate::channel::PhyChipChannelFailure),
    /// The MAC's stop around a switch: a wait refused, or the MAC not idle
    /// within its polls.
    Mac(PhyTargetPortError),
}

impl From<PhyTargetPortError> for ChannelError {
    fn from(error: PhyTargetPortError) -> Self {
        Self::Mac(error)
    }
}

/// The leaf completer of the target ports, waiting on their timer.
struct TargetCompleter<'t, D, T> {
    timer: &'t T,
    short: PhantomData<D>,
}

impl<'t, D, T> TargetCompleter<'t, D, T> {
    const fn new(timer: &'t T) -> Self {
        Self {
            timer,
            short: PhantomData,
        }
    }
}

impl<
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
> TargetCompleter<'_, D, T>
{
    async fn select_channel_hal<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        request: ChannelRequest,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), ChannelError> {
        channel::channel::<D, _, _, _>(
            self.timer,
            channel,
            observer,
            state,
            crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST,
            request,
        )
        .map_err(ChannelError::Channel)
    }

    async fn switch_channel_hal_with_mac_restart<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        request: ChannelRequest,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), ChannelError> {
        with_mac_stopped::<D, _, _, _>(self.timer, channel, async |channel| {
            self.select_channel_hal(state, request, channel, observer)
                .await
        })
        .await
    }
}

/// Select a PHY channel with the same finite target contract used by cold
/// registration, through a temporary borrow of the complete HAL owner.
///
/// The raw state is not a registration proof, so this entry stays inside the
/// crate; callers select channels through the concurrent domain.
pub(crate) async fn select_phy_channel_with_hal<D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), ChannelError> {
    TargetCompleter::<D, _>::new(timer)
        .select_channel_hal(state, request, channel, observer)
        .await
}

/// Stop, retune and restart through a temporary borrow of the HAL owner.
pub(crate) async fn switch_phy_channel_with_hal_and_mac_restart<
    D: PhyShortDelay,
    P,
    O: PhyTargetObserver,
>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), ChannelError> {
    TargetCompleter::<D, _>::new(timer)
        .switch_channel_hal_with_mac_restart(state, request, channel, observer)
        .await
}
