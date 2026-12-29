//! The radio's hardware: its clocks, the PHY's registers
//! and each protocol's MAC. Atoms and owners only; algorithms
//! and lifecycles belong to the crates of `soc/espressif/esp32s31/drivers/radio/`.

pub mod clocks;
pub mod ieee80211;
#[cfg(test)]
pub(crate) mod over_journal;
pub mod owner;
pub mod partitions;
pub mod phy;
pub mod places;
