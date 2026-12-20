//! The ESP32-S31 target port of the PHY's procedures.
//!
//! This module composes the PHY's procedures over the target's registers.
//! RX/TX calibration runs as plain functions; a procedure is `async` only
//! where it waits on the timer (the registration, the wake, the channel's
//! switch). Applications inject the timer and an optional observer.

use crate::wait::{Kind, delay};
use oer_portable_clock::Timer;

mod baseband;
pub(crate) mod bluetooth;
pub mod calibration;
pub(crate) mod channel;
pub(crate) mod pass;
mod registration;
mod rf_init;
pub(crate) mod tracking;

use crate::{channel::ChannelRequest, fault::PhyFault, state::PhyState};

mod owner;
pub use owner::{
    PhyPlace, Registered, RfClosed, RfOpen, close, measure_temperature, register, select_channel,
    switch_channel, track, wake,
};
mod domain;
pub use domain::register_state;
pub use registration::PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT;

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
    /// The request programmed: a guard whose end withdraws it.
    type Protected<'a>
    where
        Self: 'a;

    /// Program the request; it stays while the guard lives.
    fn protect(&mut self) -> Self::Protected<'_>;
}

impl<'o> PhyGrantProtectPort for oer_chips_esp32s31_hal::radio::coex::PhyGrantProtect<'o> {
    type Protected<'a>
        = oer_chips_esp32s31_hal::radio::coex::ChipPhyGrantProtected<'a, 'o>
    where
        Self: 'a;

    fn protect(&mut self) -> Self::Protected<'_> {
        oer_chips_esp32s31_hal::radio::coex::PhyGrantProtect::protect(self)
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

/// The polls of the MAC's idle state after its stop, at least 1 µs apart,
/// each pause a [`Kind::Completion`] wait on the timer. Ours: no source
/// names the vendor's bound of this wait.
///
/// The poll's longest length: 20 µs of stop settle, then 100 000 periods
/// of at least 1 µs each, so at least 100 ms before the polls run out, and
/// longer by each period's wake (the timer's interrupt, the executor's
/// turn, and what the levels above take meanwhile), which this site does
/// not bound. The longest stretch it holds its level off is one run
/// between two waits: one read of the MAC's state and its compare; the
/// last one adds the 5 µs idle settle (spun), `select` and the restart.
const MAC_IDLE_POLLS: u32 = 100_000;
const MAC_CHANNEL_SETTLE_US: u64 = 20;
const MAC_CHANNEL_IDLE_SETTLE_US: u64 = 5;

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
    fn tx_sar_wait(&mut self, _elapsed_micros: u64, _observations: u16, _ready: crate::wait::Seen) {
    }
    /// Emitted only after the sensor child commits its observed temperature.
    fn temperature_completed(&mut self, _outcome: crate::PhyTemperatureOutcome) {}
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyObserver;

impl PhyObserver for NoopPhyObserver {}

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
    T: Timer + oer_portable_settle::SettleCounter + crate::wait::WaitTally,
    C: MacChannelSwitch,
>(
    timer: &T,
    channel: &mut C,
    state: &mut PhyState,
    select: impl AsyncFnOnce(&mut C, &mut PhyState) -> Result<(), PhyFault>,
) -> Result<(), PhyFault> {
    const IDLE: crate::record::WaitSite = crate::record::WaitSite::ChannelMacIdle;
    channel.request_mac_stop();
    delay::<_>(
        timer,
        Kind::Settle,
        MAC_CHANNEL_SETTLE_US,
        state.record_mut(),
        IDLE,
    )
    .await?;
    for _ in 0..MAC_IDLE_POLLS {
        if channel.mac_active_state() == 0 {
            delay::<_>(
                timer,
                Kind::Settle,
                MAC_CHANNEL_IDLE_SETTLE_US,
                state.record_mut(),
                IDLE,
            )
            .await?;
            select(channel, state).await?;
            channel.restart_mac();
            return Ok(());
        }
        delay::<_>(timer, Kind::Completion, 1, state.record_mut(), IDLE).await?;
    }
    state
        .record_mut()
        .exhausted(IDLE, crate::record::Transaction::MacIdle);
    Err(PhyFault)
}

/// Select a PHY channel with the same finite target contract used by cold
/// registration, through a temporary borrow of the complete HAL owner.
///
/// The raw state is not a registration proof, so this entry stays inside the
/// crate; callers select channels through the concurrent domain.
pub(crate) fn select_phy_channel_with_hal<P, O: PhyObserver>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyFault> {
    channel::channel::<_, _, _>(
        timer,
        channel,
        observer,
        state,
        crate::analog::pbus::ForceTxRxDepth::Outermost,
        request,
    )
}

/// Stop, retune and restart through a temporary borrow of the HAL owner.
pub(crate) async fn switch_phy_channel_with_hal_and_mac_restart<P, O: PhyObserver>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyFault> {
    with_mac_stopped::<_, _>(timer, channel, state, async |channel, state| {
        select_phy_channel_with_hal::<_, _>(timer, state, request, channel, observer)
    })
    .await
}
