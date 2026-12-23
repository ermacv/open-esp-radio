//! The AP Memory octal PSRAM die, as a package, a module or a board
//! carries it beside the SoC: its mode registers and its commands, the
//! register model's type `AP_OCT_PSRAM` (its facts, `../facts/`, rendered by this
//! crate's recipe), and its operations over a command port. It names no
//! chip: the driver that joins it to a chip's blocks is the chip's.
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

#[cfg(test)]
extern crate std;

use oer_portable_bus_contracts_command_port::{CommandPort, Dummy, Input, OctalDdr};
use oer_portable_values_bounded::Index;

include!(concat!(env!("OUT_DIR"), "/device.rs"));

#[cfg(test)]
mod tests;

/// Read the mode register pair at `address`: the register, then the one
/// after it. `dummy` is the read latency's cycles at the clock the caller
/// chose.
///
/// # Errors
///
/// The transaction's wait ran out.
pub fn read_pair<P: CommandPort<Mode = OctalDdr>>(
    port: &mut P,
    address: Address,
    dummy: Dummy,
    wait: P::Wait,
) -> Result<[u8; 2], P::Exhausted> {
    let ended = port.transact(
        &commands::mode_register_read(u32::from(address.get()), dummy),
        wait,
    )?;
    let [low, high, ..] = ended.word(Index::constant::<0>()).to_le_bytes();
    Ok([low, high])
}

/// Write the mode register pair at `address`: the register from the first
/// byte, the one after it from the second.
///
/// # Errors
///
/// The transaction's wait ran out.
pub fn write_pair<P: CommandPort<Mode = OctalDdr>>(
    port: &mut P,
    address: Address,
    pair: [u8; 2],
    wait: P::Wait,
) -> Result<(), P::Exhausted> {
    port.transact(
        &commands::mode_register_write(
            u32::from(address.get()),
            u32::from(u16::from_le_bytes(pair)),
        ),
        wait,
    )
    .map(|_| ())
}

/// The bytes the density MR2 names.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:471-475`.
pub const fn density_bytes(density: registers::mr2::Density) -> u32 {
    const MIB: u32 = 1024 * 1024;
    match density {
        registers::mr2::Density::Mib4 => 4 * MIB,
        registers::mr2::Density::Mib8 => 8 * MIB,
        registers::mr2::Density::Mib16 => 16 * MIB,
        registers::mr2::Density::Mib32 => 32 * MIB,
        registers::mr2::Density::Mib64 => 64 * MIB,
    }
}

/// The density MR2's code names, if the type names one.
pub fn density(code: u8) -> Option<registers::mr2::Density> {
    [
        registers::mr2::Density::Mib4,
        registers::mr2::Density::Mib8,
        registers::mr2::Density::Mib16,
        registers::mr2::Density::Mib32,
        registers::mr2::Density::Mib64,
    ]
    .into_iter()
    .find(|density| density.code().get() == code)
}
