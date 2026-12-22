//! The radio's hardware: the shared domain and modem, the PHY's registers,
//! coexistence and each protocol's MAC. Atoms and owners only; algorithms
//! and lifecycles belong to the crates of `soc/espressif/esp32s31/drivers/radio/`.

pub mod coex;
pub mod domain;
pub mod ieee80211;
pub mod modem;
pub mod phy;
