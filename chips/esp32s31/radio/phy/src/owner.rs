//! The PHY's one owner: RF's life as two guards over one core.
//!
//! The PHY's parts rest in its owner's frame: the one right the radio's
//! split hands out ([`PhyStateRight`]) and the memory of its state. A
//! registration borrows them with the radio's domain and gives the guard
//! that RF is open, [`RfOpen`]; the close takes it and gives [`RfClosed`],
//! the wake the reverse; the channel and a tracking pass take `RfOpen` and
//! give it back. Both guards hold one core whose destructor is the PHY's
//! take-down. The core is made before the registration's first write, so
//! every way out of the PHY's life (a failure, an operation let go, the
//! guard let go at the owner's end) takes the PHY down once, in the reverse
//! of its set-up, and no path of failure is written. A transition moves the
//! core and takes nothing down. While a guard lives the radio's domain and
//! the right are reached only through it, so the reunion, which takes the
//! right back, does not compile then.
//!
//! The guards are the owner's alone: none is `Copy` nor `Clone`, and only
//! the operations make them.
//!
//! ```compile_fail,E0277
//! use oer_chips_esp32s31_radio_phy::owner::{Parts, RfOpen};
//! fn requires_clone<T: Clone>() {}
//! fn check<S: Parts>() {
//!     requires_clone::<RfOpen<S>>();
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

/// The core of RF's guards: the parts the registration borrowed, whose
/// destructor is the PHY's take-down. Made only by this crate.
pub(crate) struct Core<S: Parts> {
    parts: S,
}

impl<S: Parts> Core<S> {
    /// The core over `parts`, made before the registration's first write.
    pub(crate) const fn new(parts: S) -> Self {
        Self { parts }
    }

    /// The parts, for an operation of this crate.
    pub(crate) fn parts(&mut self) -> &mut S {
        &mut self.parts
    }
}

impl<S: Parts> Drop for Core<S> {
    fn drop(&mut self) {
        self.parts.stop();
    }
}

/// The guard that RF is open: made by a registration's and a wake's end,
/// and given back by the channel and a tracking pass, with the PHY module's
/// clocks held. Letting it go takes the PHY down.
///
/// ```compile_fail,E0423
/// use oer_chips_esp32s31_radio_phy::owner::{Parts, RfOpen};
/// fn forge<S: Parts>(parts: S) -> RfOpen<S> {
///     RfOpen(parts)
/// }
/// ```
#[must_use = "letting the guard go takes the PHY down"]
pub struct RfOpen<S: Parts>(
    pub(crate) Core<S>,
    pub(crate) crate::channel::ChannelRequest,
    pub(crate) S::ClockOn,
);

/// The guard that RF is closed while the registration stays: made by a
/// close's end, with the PHY module's clocks released: it holds no proof
/// of the clock, so nothing lends the PHY's registers through it. Letting
/// it go takes the PHY down.
#[must_use = "letting the guard go takes the PHY down"]
pub struct RfClosed<S: Parts>(
    pub(crate) Core<S>,
    pub(crate) crate::channel::ChannelRequest,
);

macro_rules! registered_guard {
    ($guard:ident) => {
        impl<S: Parts> $guard<S> {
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

            /// Select the calibration tracking's thermal threshold for the
            /// next passes of this registration.
            pub fn set_calibration_threshold(&mut self, threshold: crate::CalibrationThreshold) {
                self.0
                    .parts
                    .state_mut()
                    .set_calibration_threshold(threshold);
            }
        }
    };
}

registered_guard!(RfOpen);
registered_guard!(RfClosed);

impl<S: Parts> RfOpen<S> {
    /// The parts with the proof that the module's clock is on.
    pub(crate) fn parts_and_clock(&mut self) -> (&mut S, &S::ClockOn) {
        (self.0.parts(), &self.2)
    }

    /// A channel tuned by `tune` over the parts: the guard holds `request`
    /// from its success on, and the channel it held before on a failure.
    pub(crate) async fn tune<E>(
        &mut self,
        request: crate::channel::ChannelRequest,
        tune: impl AsyncFnOnce(&mut S, &S::ClockOn, crate::channel::ChannelRequest) -> Result<(), E>,
    ) -> Result<(), E> {
        tune(self.0.parts(), &self.2, request).await?;
        self.1 = request;
        Ok(())
    }

    /// RF closed by `close` over the parts and the clock's proof, which it
    /// gives back to the module on its success: the core and the channel
    /// move to the closed guard; a failure drops the core, which takes the
    /// PHY down.
    pub(crate) fn close_with<E>(
        self,
        close: impl FnOnce(&mut S, S::ClockOn) -> Result<(), E>,
    ) -> Result<RfClosed<S>, E> {
        let RfOpen(mut core, channel, on) = self;
        close(core.parts(), on)?;
        Ok(RfClosed(core, channel))
    }
}

impl<S: Parts> RfClosed<S> {
    /// RF woken by `wake` over the parts on the channel the guard holds:
    /// the core and the channel move to the open guard; a failure drops
    /// the core, which takes the PHY down.
    pub(crate) async fn wake_with<E>(
        mut self,
        wake: impl AsyncFnOnce(&mut S, crate::channel::ChannelRequest) -> Result<S::ClockOn, E>,
    ) -> Result<RfOpen<S>, E> {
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

/// The writes that give back what the restore slot owed: the HAL's atoms
/// on the target, a record in a test.
pub(crate) trait WriteBackPort {
    type Error;
    fn txdc(&mut self, fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxDcPwdetFields);
    fn read(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    ) -> Result<u8, Self::Error>;
    fn write(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), Self::Error>;
}

/// Write back what the restore slot owed (the take-down's step after it
/// asked): register fields as they were saved; the Bluetooth TX-power control's low byte to both low registers
/// and its high field into each high register as it reads, every register
/// attempted (one whose read missed has no byte to merge and is not
/// written). The answer is the analog writes' outcome.
pub(crate) fn write_back(
    port: &mut impl WriteBackPort,
    owed: oer_chips_esp32s31_hal::radio::domain::Owed,
) -> oer_chips_esp32s31_hal::radio::domain::Written {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::domain::Written;
    use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister as Register;
    match owed {
        Owed::Nothing => Written::NotNeeded,
        Owed::TxDcPwdet(fields) => {
            port.txdc(fields);
            Written::NotNeeded
        }
        Owed::BluetoothTxPowerControl { low, high } => {
            let written = [
                port.write(Register::Low0, low),
                port.write(Register::Low1, low),
                high_into(port, Register::High0, high),
                high_into(port, Register::High1, high),
            ];
            if written.iter().all(Result::is_ok) {
                Written::Made
            } else {
                Written::Missed
            }
        }
    }
}

/// Write `high` into `register`'s field, keeping its other lanes as read.
fn high_into<P: WriteBackPort>(
    port: &mut P,
    register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    high: oer_chips_esp32s31_hal::radio::phy::i2c::Placed,
) -> Result<(), P::Error> {
    let byte = port.read(register)?;
    port.write(register, high.apply(byte))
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
