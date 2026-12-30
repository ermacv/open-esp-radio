//! The radio's hardware: its clocks, its places and its partitions, which
//! the PHY's driver and each protocol's make their registers of. Atoms and owners only; algorithms
//! and lifecycles belong to the crates of `soc/espressif/esp32s31/drivers/radio/`.

pub mod clocks;
#[cfg(any(test, feature = "test-support"))]
pub mod hooked;
#[cfg(test)]
pub(crate) mod over_journal;
pub mod partitions;
pub mod places;
