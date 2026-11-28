//! The PHY's one owner: its state's place, the handle of the filled place
//! and the views of RF.
//!
//! Its owner makes the place of the PHY's state ([`PhyPlace`]) from the one
//! right the radio's split hands out ([`PhyStateRight`]) and memory of its
//! own, and fills it at once: [`PhyPlace::fill`] gives the handle
//! ([`PhyHandle`]). The handle stays with the owner for good. A
//! registration is lent the handle, from any state, and gives the first
//! view of RF, [`RfOpen`], which borrows the handle; on a handle already
//! touched it first takes the PHY down, as the take-down does, so a second
//! registration of one handle is a take-down and a registration. Each next view is made only by the operation
//! that took the one before: the close takes `RfOpen` and gives
//! [`RfClosed`]; the wake takes `RfClosed` and gives `RfOpen`; the channel
//! and a tracking pass take `RfOpen` and give it back. No view is made from
//! a stored state, none is `Copy` nor `Clone`, and a failure gives none: the
//! handle is the owner's again, and its two calls are the take-down or a
//! registration, which takes the PHY down first.
//!
//! The right is also the authority to hold the PHY's and its calibration's
//! modem clocks and to borrow the PHY's registers from the radio: the
//! handle keeps it for its life. The radio's accounting keeps which modules
//! are held, so a hold of a held module and a release of one not held
//! change nothing, and neither can refuse.
//!
//! Every right, place, handle and view carries the PHY's brand `P`, so a
//! view of one PHY cannot serve another's handle.
//!
//! The handle's place keeps, beside the state and the right, one fact the
//! take-down reads: whether the hardware was touched since the fill (a
//! registration began). The take-down, from any state of RF, a failure's,
//! an operation let go or a healthy one, makes the close's edges, ends the
//! calibrations' restore obligations and the grant-protect request,
//! releases TSENS and the PHY's and calibration's modules, and empties the
//! place; from a place never touched it writes nothing. It takes the
//! handle by value, so no view of it can be alive.
//!
//! ```compile_fail,E0277
//! fn requires_clone<T: Clone>() {}
//! requires_clone::<oer_chips_esp32s31_radio_phy::owner::RfOpen<'static, 'static, oer_chips_esp32s31_hal::radio::domain::ChipPhy>>();
//! ```
//!
//! One right makes one place: a second place needs a second right, and the
//! right moves into the first.
//!
//! ```compile_fail,E0382
//! use core::mem::MaybeUninit;
//! use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};
//! use oer_chips_esp32s31_radio_phy::owner::PhyPlace;
//! fn two(right: PhyStateRight<ChipPhy>) {
//!     let (mut first, mut second) = (MaybeUninit::uninit(), MaybeUninit::uninit());
//!     let _first = PhyPlace::new(right, &mut first);
//!     let _second = PhyPlace::new(right, &mut second);
//! }
//! ```
//!
//! The handle gives no state and no view of itself: the state is read
//! through a view.
//!
//! ```compile_fail,E0599
//! use oer_chips_esp32s31_hal::radio::domain::ChipPhy;
//! use oer_chips_esp32s31_radio_phy::owner::PhyHandle;
//! fn read(handle: &PhyHandle<'_, ChipPhy>) {
//!     let _state = handle.state();
//! }
//! ```
//!
//! The reunion's right comes only from an empty place: a filled one, a
//! handle, gives none.
//!
//! ```compile_fail,E0599
//! use oer_chips_esp32s31_hal::radio::domain::ChipPhy;
//! use oer_chips_esp32s31_radio_phy::owner::PhyHandle;
//! fn reunite_filled(handle: PhyHandle<'_, ChipPhy>) {
//!     let _right = handle.into_right();
//! }
//! ```
//!
//! The handle let go loses the place: Rust has no type that cannot be
//! dropped, and `#[must_use]` only warns.

use core::mem::MaybeUninit;

use oer_portable_memory::Occupied;
use oer_portable_time::{Duration, Instant};

pub use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};

use crate::{PhyConfig, PhyState};

/// The PHY's one place: the right the radio's split handed out and the
/// memory it names. Only an empty place exists as a value; a filled one is
/// inside its [`PhyHandle`].
#[must_use = "the place is the owner's to fill, or its right for the reunion"]
pub struct PhyPlace<'s, P> {
    memory: &'s mut MaybeUninit<PhyState>,
    right: PhyStateRight<P>,
}

impl<'s, P> PhyPlace<'s, P> {
    /// The place, from the split's one right and the owner's memory.
    pub const fn new(right: PhyStateRight<P>, memory: &'s mut MaybeUninit<PhyState>) -> Self {
        Self { memory, right }
    }

    /// The right back, for the radio's reunion. The memory is the owner's
    /// again.
    pub fn into_right(self) -> PhyStateRight<P> {
        let Self { memory: _, right } = self;
        right
    }

    /// Fill the place with a state nothing has registered: the handle,
    /// not touched. This writes no register and cannot refuse.
    pub fn fill(self) -> PhyHandle<'s, P> {
        let Self { memory, right } = self;
        PhyHandle {
            state: Occupied::fill(memory, PhyState::new(PhyConfig::esp32s31_default())),
            right,
            hardware: Hardware::Untouched,
        }
    }
}

/// Whether the hardware was touched since the fill: what the take-down
/// reads to know whether it has edges to make.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hardware {
    /// No registration began: no register was written.
    Untouched,
    /// A registration began: the take-down makes its edges.
    Touched,
}

/// The handle of the PHY's filled place, with the right to it: made once by
/// the fill and held by the owner; an operation is lent it through a view.
///
/// ```compile_fail,E0277
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<oer_chips_esp32s31_radio_phy::owner::PhyHandle<'static, oer_chips_esp32s31_hal::radio::domain::ChipPhy>>();
/// ```
#[must_use = "the place stays filled until the take-down empties it"]
pub struct PhyHandle<'s, P> {
    state: Occupied<'s, PhyState>,
    right: PhyStateRight<P>,
    hardware: Hardware,
}

impl<'s, P> PhyHandle<'s, P> {
    /// Leave the handle as the fill left it: where it was touched, take the
    /// hardware down (`hardware`, lent the right), then a new state, not
    /// touched; where it was not, nothing. The take-down's body, which a
    /// registration runs first.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) fn renew(
        &mut self,
        hardware: impl FnOnce(&mut PhyStateRight<P>) -> TakeDownWrites,
    ) -> TakeDownWrites {
        match self.hardware {
            Hardware::Untouched => TakeDownWrites::NOTHING,
            Hardware::Touched => {
                let writes = hardware(&mut self.right);
                // The new state is moved into the place, as the fill's
                // first one is.
                *self.state = PhyState::new(PhyConfig::esp32s31_default());
                self.hardware = Hardware::Untouched;
                writes
            }
        }
    }

    /// The place, emptied: the take-down's last step.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) fn into_place(self) -> PhyPlace<'s, P> {
        let Self {
            state,
            right,
            hardware: _,
        } = self;
        let (_state, memory) = state.vacate();
        PhyPlace { memory, right }
    }

    /// What the take-down reads.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) const fn hardware(&self) -> Hardware {
        self.hardware
    }

    /// A registration begins: the hardware is touched from here on.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) fn touch(&mut self) {
        self.hardware = Hardware::Touched;
    }

    /// The state and the right apart, for an operation of this crate.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) fn parts(&mut self) -> (&mut PhyState, &mut PhyStateRight<P>) {
        (&mut self.state, &mut self.right)
    }

    /// The right, for an operation of this crate.
    #[cfg(any(target_arch = "riscv32", test))]
    pub(crate) fn right_mut(&mut self) -> &mut PhyStateRight<P> {
        &mut self.right
    }
}

/// The view that RF is open: made by a registration's and a wake's end,
/// and given back by the channel and a tracking pass, with the PHY module's
/// clocks held. It borrows the handle.
#[must_use = "RF stays open until a close takes this view or the take-down"]
pub struct RfOpen<'h, 's, P> {
    handle: &'h mut PhyHandle<'s, P>,
}

/// The view that RF is closed while the registration stays: made by a
/// close's end, with the PHY module's clocks released. It borrows the
/// handle.
#[must_use = "RF stays closed until a wake takes this view or the take-down"]
pub struct RfClosed<'h, 's, P> {
    handle: &'h mut PhyHandle<'s, P>,
}

macro_rules! registered_view {
    ($view:ident) => {
        impl<'h, 's, P> $view<'h, 's, P> {
            /// The view of `handle`, at an operation's end.
            #[cfg(any(target_arch = "riscv32", test))]
            pub(crate) fn of(handle: &'h mut PhyHandle<'s, P>) -> Self {
                Self { handle }
            }

            /// The handle, for the operation that takes this view.
            #[cfg(any(target_arch = "riscv32", test))]
            pub(crate) fn into_handle(self) -> &'h mut PhyHandle<'s, P> {
                self.handle
            }

            /// The registered state.
            pub fn state(&self) -> &PhyState {
                &self.handle.state
            }

            /// Capture the registered state's current calibration as a cache
            /// for a later cold registration: the final-state handoff.
            pub fn calibration_cache(
                &self,
                identity: crate::PhyCalibrationIdentity,
            ) -> crate::PhyCalibrationCache {
                self.state().calibration_cache(identity)
            }

            /// Select the calibration tracking's thermal threshold for the
            /// next passes of this registration.
            pub fn set_calibration_threshold(&mut self, threshold: crate::CalibrationThreshold) {
                self.handle.state.set_calibration_threshold(threshold);
            }
        }
    };
}

registered_view!(RfOpen);
registered_view!(RfClosed);

impl<'s> RfOpen<'_, 's, ChipPhy> {
    /// The PHY's registers, lent from `radio` by the handle's right for one
    /// borrow: a probe's reading of what the hardware holds.
    pub fn hardware<'a>(
        &'a mut self,
        radio: &'a mut oer_chips_esp32s31_hal::radio::domain::RadioDomain,
    ) -> oer_chips_esp32s31_hal::radio::domain::PhyHardware<'a> {
        radio.phy_hardware(&mut self.handle.right)
    }
}

/// What the take-down's bounded analog writes did: its diagnostic beside
/// the emptied place, or beside a registration that took a touched handle
/// down first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TakeDownWrites {
    /// The close's write of the RF close control.
    pub close_control: Written,
    /// The Bluetooth TX-power control's restore.
    pub bluetooth_restore: Written,
}

impl TakeDownWrites {
    /// A handle never touched: no write was needed.
    pub const NOTHING: Self = Self {
        close_control: Written::NotNeeded,
        bluetooth_restore: Written::NotNeeded,
    };
}

/// A bounded analog write of the take-down: made, or missed its bound and
/// recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Written {
    /// Not needed from the state the take-down found.
    NotNeeded,
    /// Made.
    Made,
    /// Its bound passed: the take-down went on.
    Missed,
}

/// The writes that give back what the restore slot owed: the HAL's atoms
/// on the target, a record in a test.
#[cfg(any(target_arch = "riscv32", test))]
pub(crate) trait WriteBackPort {
    type Error;
    fn txdc(&mut self, fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxDcPwdetFields);
    fn txiq(&mut self, fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxIqToneControlFields);
    fn rx_dco(&mut self, field: oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField);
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
/// asked): register fields as they were saved, the newest RX-DCO capture
/// first; the Bluetooth TX-power control's low byte to both low registers
/// and its high field into each high register as it reads, every register
/// attempted (one whose read missed has no byte to merge and is not
/// written). The answer is the analog writes' outcome.
#[cfg(any(target_arch = "riscv32", test))]
pub(crate) fn write_back(
    port: &mut impl WriteBackPort,
    owed: oer_chips_esp32s31_hal::radio::domain::Owed,
) -> Written {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister as Register;
    match owed {
        Owed::Nothing => Written::NotNeeded,
        Owed::TxDcPwdet(fields) => {
            port.txdc(fields);
            Written::NotNeeded
        }
        Owed::TxIqToneControl(fields) => {
            port.txiq(fields);
            Written::NotNeeded
        }
        Owed::RxDcoControl(newest, older) => {
            port.rx_dco(newest);
            if let Some(older) = older {
                port.rx_dco(older);
            }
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
#[cfg(any(target_arch = "riscv32", test))]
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
