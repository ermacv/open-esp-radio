//! The PHY's one owner: RF's life as two guards over one core.
//!
//! The PHY's parts rest in one place in its owner's frame: the radio's
//! domain, the one right the radio's split hands out ([`PhyStateRight`]),
//! the analog bus, the PHY's state and the timer. A registration borrows
//! the place and gives the guard that RF is open, [`RfOpen`]; the close
//! takes it and gives [`RfClosed`], the wake the reverse; the channel and a
//! tracking pass take `RfOpen` and give it back. Both guards hold one core,
//! the place's borrow, whose destructor is the PHY's take-down. So the
//! borrow is the proof that the PHY is down: while a guard lives the place
//! is borrowed and a second registration does not compile; when the guard
//! ends, its take-down has run. The core is made before the registration's
//! first write, so every way out of the PHY's life (a failure, an
//! operation let go, the guard let go at the owner's end) takes the PHY
//! down once, in the reverse of its set-up, and no path of failure is
//! written. A transition moves the core and takes nothing down; a failed
//! transition drops it. While a guard lives the radio's domain and the
//! right are reached only through it, so the reunion, which takes the
//! right back, does not compile then.
//!
//! The guards are the owner's alone: none is `Copy` nor `Clone`, and only
//! the operations make them.
//!
//! ```compile_fail,E0277
//! use oer_chips_esp32s31_radio_phy::owner::{Parts, RfOpen};
//! fn requires_clone<T: Clone>() {}
//! fn check<S: Parts>() {
//!     requires_clone::<RfOpen<'static, S>>();
//! }
//! ```
//!
//! A guard is never forgotten (`mem::forget`): its destructor is the PHY's
//! stop.

use oer_portable_time::{Duration, Instant};

pub use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};

use crate::PhyState;

/// What a core holds and how it stops: the target's parts of the PHY, or a
/// test's.
pub trait Parts {
    /// The proof that the PHY module's clock is on: the open state's.
    type ClockOn;
    /// The take-down: no wait but the bounded settles of its writes, and
    /// no refusal.
    fn stop(&mut self);
    /// The registered state.
    fn state(&self) -> &PhyState;
    /// The registered state, for an operation of this crate.
    fn state_mut(&mut self) -> &mut PhyState;
}

/// The core of RF's guards: the borrow of the place the registration took,
/// one word, whose destructor is the PHY's take-down. Made only by this
/// crate.
pub(crate) struct Core<'p, S: Parts> {
    parts: &'p mut S,
}

impl<'p, S: Parts> Core<'p, S> {
    /// The core over the place `parts`, made before the registration's
    /// first write.
    pub(crate) const fn new(parts: &'p mut S) -> Self {
        Self { parts }
    }

    /// The parts, for an operation of this crate.
    pub(crate) fn parts(&mut self) -> &mut S {
        self.parts
    }
}

impl<S: Parts> Drop for Core<'_, S> {
    fn drop(&mut self) {
        self.parts.stop();
    }
}

/// The guard that RF is open: made by a registration's and a wake's end,
/// and given back by the channel and a tracking pass, with the PHY module's
/// clocks held. Letting it go takes the PHY down.
///
/// Two words on the target: the place's borrow and the channel tuned last
/// (four bytes); the proof of the clock is empty.
///
/// ```compile_fail,E0423
/// use oer_chips_esp32s31_radio_phy::owner::{Parts, RfOpen};
/// fn forge<S: Parts>(parts: &mut S) -> RfOpen<'_, S> {
///     RfOpen(parts)
/// }
/// ```
#[must_use = "letting the guard go takes the PHY down"]
pub struct RfOpen<'p, S: Parts>(
    pub(crate) Core<'p, S>,
    pub(crate) crate::channel::ChannelRequest,
    pub(crate) S::ClockOn,
);

/// The guard that RF is closed while the registration stays: made by a
/// close's end, with the PHY module's clocks released: it holds no proof
/// of the clock, so nothing lends the PHY's registers through it. Letting
/// it go takes the PHY down. Two words: the place's borrow and the
/// channel.
#[must_use = "letting the guard go takes the PHY down"]
pub struct RfClosed<'p, S: Parts>(
    pub(crate) Core<'p, S>,
    pub(crate) crate::channel::ChannelRequest,
);

macro_rules! registered_guard {
    ($guard:ident) => {
        impl<S: Parts> $guard<'_, S> {
            /// The registered state.
            pub fn state(&self) -> &PhyState {
                self.0.parts.state()
            }

            /// The channel tuned last: the registration's channel step's,
            /// then each channel selection's. The guard is its one holder.
            pub const fn channel(&self) -> crate::channel::ChannelRequest {
                self.1
            }

            /// The cap the tuned channel puts on every rate's target.
            pub fn channel_power_cap(&self) -> crate::PhyChannelPowerCap {
                self.state().channel_power_cap(self.1)
            }

            /// The registered state's calibration results now: a diagnostic
            /// report, made once a call.
            pub fn calibration_snapshot(&self) -> crate::PhyCalibrationSnapshot {
                self.state().calibration_snapshot(self.1)
            }
        }
    };
}

registered_guard!(RfOpen);
registered_guard!(RfClosed);

impl<'p, S: Parts> RfOpen<'p, S> {
    /// The parts with the proof that the module's clock is on.
    pub(crate) fn parts_and_clock(&mut self) -> (&mut S, &S::ClockOn) {
        (self.0.parts(), &self.2)
    }

    /// A channel tuned by `tune` over the parts: the guard comes back
    /// holding `request`; a failure drops the core, which takes the PHY
    /// down, so no guard outlives a channel the hardware does not hold.
    pub(crate) async fn tune<E>(
        mut self,
        request: crate::channel::ChannelRequest,
        tune: impl AsyncFnOnce(&mut S, &S::ClockOn, crate::channel::ChannelRequest) -> Result<(), E>,
    ) -> Result<Self, E> {
        tune(self.0.parts(), &self.2, request).await?;
        self.1 = request;
        Ok(self)
    }

    /// A channel tuned by `tune` over the parts, which does not wait: as
    /// [`Self::tune`].
    pub(crate) fn tune_with<E>(
        mut self,
        request: crate::channel::ChannelRequest,
        tune: impl FnOnce(&mut S, &S::ClockOn, crate::channel::ChannelRequest) -> Result<(), E>,
    ) -> Result<Self, E> {
        tune(self.0.parts(), &self.2, request)?;
        self.1 = request;
        Ok(self)
    }

    /// RF closed by `close` over the parts and the clock's proof, which it
    /// gives back to the module on its success: the core and the channel
    /// move to the closed guard; a failure drops the core, which takes the
    /// PHY down.
    pub(crate) fn close_with<E>(
        self,
        close: impl FnOnce(&mut S, S::ClockOn) -> Result<(), E>,
    ) -> Result<RfClosed<'p, S>, E> {
        let RfOpen(mut core, channel, on) = self;
        close(core.parts(), on)?;
        Ok(RfClosed(core, channel))
    }
}

impl<'p, S: Parts> RfClosed<'p, S> {
    /// RF woken by `wake` over the parts on the channel the guard holds:
    /// the core and the channel move to the open guard; a failure drops
    /// the core, which takes the PHY down.
    pub(crate) async fn wake_with<E>(
        mut self,
        wake: impl AsyncFnOnce(&mut S, crate::channel::ChannelRequest) -> Result<S::ClockOn, E>,
    ) -> Result<RfOpen<'p, S>, E> {
        let on = wake(self.0.parts(), self.1).await?;
        let RfClosed(core, channel) = self;
        Ok(RfOpen(core, channel, on))
    }
}

/// The parts of a test's core: a count of its stops and a state.
#[cfg(test)]
pub(crate) struct Counted<'a> {
    pub(crate) stops: &'a core::cell::Cell<u8>,
    pub(crate) state: PhyState,
}

#[cfg(test)]
impl Parts for Counted<'_> {
    type ClockOn = ();
    fn stop(&mut self) {
        self.stops.set(self.stops.get().saturating_add(1));
    }
    fn state(&self) -> &PhyState {
        &self.state
    }
    fn state_mut(&mut self) -> &mut PhyState {
        &mut self.state
    }
}

/// The period of Wi-Fi's tracking.
///
/// SOURCE: ESP-IDF `components/esp_phy/src/phy_common.c` (the pinned
/// tree), `PHY_TRACK_PLL_PERIOD_IN_US`: 1 000 000 µs; the timer callback
/// and every enable ask whether more than the period has passed since the
/// last tracking.
pub const TRACKING_PERIOD: Duration = Duration::from_micros(1_000_000);

/// What the owner learns of tracking from the state and the time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tracking {
    /// A tracking pass is due now.
    Due,
    /// No pass is due before this instant.
    NotBefore(Instant),
}

/// Whether a tracking pass is due at `now`: at once after a registration,
/// whose state was never tracked, and otherwise once more than
/// [`TRACKING_PERIOD`] has passed since the last pass. The owner asks after
/// every registration and every wake, as the vendor asks at every enable.
pub const fn tracking_due(state: &PhyState, now: Instant) -> Tracking {
    let Some(last) = state.tracked_at() else {
        return Tracking::Due;
    };
    match last.checked_add(TRACKING_PERIOD) {
        Some(at) if now.as_micros() <= at.as_micros() => Tracking::NotBefore(at),
        Some(_) | None => Tracking::Due,
    }
}

#[cfg(test)]
mod tests;
