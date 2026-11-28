//! The radio's clocks and power: the modem clock accounting, the platform
//! clocks it holds, the radio's clients and sleep.

pub mod active_power;
pub(crate) mod clock;
pub(crate) mod platform;
pub(crate) mod radio;
pub mod sleep;
#[cfg(test)]
pub(crate) mod test_gates;
pub use platform::ChipClockWords;
