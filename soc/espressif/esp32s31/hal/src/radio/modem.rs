//! Shared modem clocks, resets, power and channel-disjoint event routing.
#![forbid(unsafe_code)]
mod clock_device;
pub mod ownership;
pub(crate) mod power_state;
pub mod shared_clock;
pub mod values;
pub use clock_device::ModemClockDevice;
pub use ownership::SharedRadioRegisters;
