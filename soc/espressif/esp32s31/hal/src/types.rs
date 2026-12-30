//! Value-only hardware contracts exposed above the PAC boundary.
//!
//! The defining register domains remain in the restricted PAC. No peripheral
//! owner, register block, raw accessor, or generic MMIO capability is
//! re-exported.

/// What the MAC's cold start takes of the modem's power block.
pub use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;
