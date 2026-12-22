//! The radio's clocks and power: the modem clock accounting, the platform
//! clocks it holds, and sleep.

pub(crate) mod clock;
pub(crate) mod platform;
pub mod sleep;
#[cfg(test)]
pub(crate) mod test_gates;
pub use platform::ChipClockWords;
