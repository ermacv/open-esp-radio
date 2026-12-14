//! phy register and hardware operations.

pub mod agc;

pub mod analog_i2c;

pub mod baseband;

pub mod clock;

/// The PHY's writes of `MODEM_SYSCON.WIFI_BB_CFG`: the word is the PHY's
/// (its `WIFI_ENABLE`, the MAC's baseband interface bit and the AGC update
/// mode), as at the vendor, whose every writer of it is a `phy_*` function.
pub(crate) mod wifi_baseband;

pub mod frequency;

pub mod i2c;

pub mod iq_estimator;

pub mod memory;

#[cfg(any(test, feature = "test-support"))]
pub mod devices;
pub mod pbus;

/// The PHY's own power, enable and reset fields, written off by the
/// take-down.
pub mod own_fields;

pub mod power_detector;

/// The radio's power, clock and reset words for a diagnostic record.
pub mod power_words;

pub mod prelude;

pub(crate) mod registration;

pub(crate) mod route;

pub mod rx_dco;

#[cfg(test)]
mod entry_tests;
#[cfg(test)]
mod observe_tests;
#[cfg(test)]
pub(crate) mod on_journal;

/// Owned physical register sets for PHY operations.
pub mod registers;
pub use registers::RadioPhyRegisters;

pub(crate) mod sequence;

/// `value` modulo four, a two-bit field's value: every residue is one of
/// its four constants. The PHY's one residue, of a ten-bit tone selector
/// and of a channel's bandwidth code.
pub(crate) const fn residue_of_four(value: u16) -> oer_portable_bounded::bits::U32<2> {
    match value % 4 {
        0 => oer_portable_bounded::bits::U32::constant::<0>(),
        1 => oer_portable_bounded::bits::U32::constant::<1>(),
        2 => oer_portable_bounded::bits::U32::constant::<2>(),
        _ => oer_portable_bounded::bits::U32::constant::<3>(),
    }
}
