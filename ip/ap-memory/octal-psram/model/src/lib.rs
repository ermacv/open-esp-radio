//! The AP Memory octal PSRAM die's host model: its mode registers MR0 to
//! MR9, answering each command a port sends, as the die's facts say. It
//! names no chip: a chip's composition puts it behind the model of the
//! port the package wires it to.
//!
//! - A mode register write leaves its data word's two bytes in the
//!   register at its address and the one after it.
//! - A mode register read answers the first data word with those two
//!   registers, the first in the low byte.
//! - Any other command changes nothing and answers nothing.
//!
//! The command is told by its opcode, as the device builds it
//! (`oer-ip-ap-memory-octal-psram-block`'s `commands`).
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_psram/device/esp_psram_impl_ap_oct.c:156-232`
//! (a mode register read and write move the pair at an address, the
//! first register in the data's low byte).
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use core::cell::Cell;

use oer_ip_ap_memory_octal_psram_block::commands;
use oer_portable_bus_contracts_command_port::Dummy;

#[cfg(test)]
mod tests;

/// The die's mode registers MR0 to MR9.
pub const REGISTERS: usize = 10;

/// The die's command an opcode names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    ModeRegisterRead,
    ModeRegisterWrite,
}

impl Command {
    /// The command whose opcode is `opcode`, as the device builds it; none
    /// for a value that names no command the model answers.
    pub fn of(opcode: u16) -> Option<Self> {
        [
            (
                commands::mode_register_read(0, Dummy::None).opcode.value(),
                Self::ModeRegisterRead,
            ),
            (
                commands::mode_register_write(0, 0).opcode.value(),
                Self::ModeRegisterWrite,
            ),
        ]
        .into_iter()
        .find_map(|(value, command)| (value == opcode).then_some(command))
    }
}

/// The die: its mode registers.
pub struct Die {
    registers: [Cell<u8>; REGISTERS],
}

impl Die {
    /// The die with its mode registers holding `registers`.
    pub fn new(registers: [u8; REGISTERS]) -> Self {
        Self {
            registers: registers.map(Cell::new),
        }
    }

    /// The mode registers now.
    pub fn registers(&self) -> [u8; REGISTERS] {
        core::array::from_fn(|index| self.registers.get(index).map_or(0, Cell::get))
    }

    /// Runs the command `opcode` at `address` with the output word
    /// `output`, as a port sent them (each a field of the command's wire
    /// format): the first input word it answers, or `None` when it answers
    /// none.
    pub fn transact(&self, opcode: u16, address: u32, output: u32) -> Option<u32> {
        let first = usize::try_from(address).ok()?;
        let second = first.checked_add(1);
        let register = |index: Option<usize>| index.and_then(|index| self.registers.get(index));
        match Command::of(opcode)? {
            Command::ModeRegisterWrite => {
                let [low, high, ..] = output.to_le_bytes();
                if let Some(register) = register(Some(first)) {
                    register.set(low);
                }
                if let Some(register) = register(second) {
                    register.set(high);
                }
                None
            }
            Command::ModeRegisterRead => {
                let low = register(Some(first)).map_or(0, Cell::get);
                let high = register(second).map_or(0, Cell::get);
                Some(u32::from(u16::from_le_bytes([low, high])))
            }
        }
    }
}
