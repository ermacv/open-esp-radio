//! The radio's hardware: the shared domain and modem, the PHY's registers
//! and each protocol's MAC. Atoms and owners only; algorithms
//! and lifecycles belong to the crates of `soc/espressif/esp32s31/drivers/radio/`.

pub mod domain;
pub mod ieee80211;
pub mod modem;
#[cfg(test)]
pub(crate) mod over_journal;
pub mod owner;
pub mod partitions;
pub mod phy;
pub mod places;
