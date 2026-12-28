//! phy register and hardware operations.

use oer_ip_espressif_fe_block::registers as fe;

use crate::system::owner::{SharedPhyAccess, SharedPhyContext};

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

/// The PHY's own power, enable and reset fields, written off by the
/// take-down.
pub mod own_fields;

pub mod power_detector;

/// The radio's power, clock and reset words for a diagnostic record.
pub mod power_words;

pub mod prelude;

pub(crate) mod registration;

pub(crate) mod route;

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

/// The placement of the front end of the PHY that `R` lends.
type FrontEnd<R> =
    <<R as crate::system::owner::sealed::SharedPhyAccess>::Placement as registers::PhyPlacement>::Fe;

/// The parallel bus to the RF circuits, lent.
pub fn pbus<R: SharedPhyAccess + ?Sized>(registers: &mut R) -> &mut fe::Pbus<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_pbus
}

/// The memory of the tables that PBUS plays, lent.
pub fn pbus_memory<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::PbusMemory<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_memory
}

/// The estimator of the receiver's I and Q, lent.
pub fn estimator<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Estimator<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_iq_estimator_oracle
}

/// The digital correction of the receiver's DC offset, lent.
pub fn receive_dc_offset<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::ReceiveDcOffset<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_rx_dco_oracle
}

/// The front end's own clocks, with the base index of its tables, lent.
pub fn front_end_clocks<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Clocks<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_clock_oracle.fe
}

/// The Wi-Fi baseband's enable as it stands.
///
/// SOURCE: ROM_REV0_PHY_PBUS: complete `phy_pbus_force_mode` loads `MODEM_SYSCON.WIFI_BB_CFG` and
/// branches on `WIFI_ENABLE` (bit 1): the vendor's own read of the bit (Blobray
/// `register-accesses`, the rev0 ROM).
pub fn wifi_baseband(registers: &impl SharedPhyContext) -> crate::types::PhyWifiEnable {
    crate::phy_blocks(registers)
        .modem_syscon_radio
        .read()
        .wifi_enable()
}

/// `value` modulo four, a two-bit field's value: every residue is one of
/// its four constants. The PHY's one residue, of a ten-bit tone selector
/// and of a channel's bandwidth code.
pub(crate) const fn residue_of_four(value: u16) -> oer_portable_values_bounded::bits::U32<2> {
    match value % 4 {
        0 => oer_portable_values_bounded::bits::U32::constant::<0>(),
        1 => oer_portable_values_bounded::bits::U32::constant::<1>(),
        2 => oer_portable_values_bounded::bits::U32::constant::<2>(),
        _ => oer_portable_values_bounded::bits::U32::constant::<3>(),
    }
}
