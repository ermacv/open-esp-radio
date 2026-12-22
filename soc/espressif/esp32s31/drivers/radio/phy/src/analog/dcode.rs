//! Rust-owned ESP32-S31 PHY D-code calibration.
//!
//! The required root is ROM `phy_dcode_cal_init` at `0x2f82_b8da`, size
//! 128 bytes. It visits Wi-Fi channels 1, 5, 10 and 14 through the
//! frequency-table switch path, resets four CKGEN fields through PHY-I2C,
//! reads two six-bit D-code values a channel, and stores the resulting eight
//! bytes through the global `phy_param` pointer.
//!
//! [`dcode`] is that root, whole: a plain function lent the registers and the
//! record, over [`crate::analog::rfpll::set_table_frequency`] and
//! [`reset_ckgen`]. The four-byte ROM table and eight output bytes are
//! Rust-owned values; no ROM RAM or callback table is required. The parent
//! publishes the eight codes into the state.

mod procedure;
pub use procedure::dcode;
pub(crate) use procedure::reset_ckgen;
#[cfg(test)]
pub(crate) use procedure::{DCODE_BOUND, RESET_CKGEN_BOUND};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcodeOutcome {
    pub codes: [u8; 8],
}

#[cfg(test)]
mod journal_tests;
