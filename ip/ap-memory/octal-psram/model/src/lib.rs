//! The AP Memory octal PSRAM die's host model: its mode registers MR0 to
//! MR9 and its memory, answering each command a port sends, as the die's facts say. It
//! names no chip: a chip's composition puts it behind the model of the
//! port the package wires it to.
//!
//! - A mode register write leaves its data word's two bytes in the
//!   register at its address and the one after it.
//! - A mode register read answers the first data word with those two
//!   registers, the first in the low byte.
//! - A synchronous write leaves the words sent in the memory from its
//!   address on; a synchronous read answers the words there, zero where
//!   nothing was written.
//! - MR6's half sleep puts the die to sleep: it takes no command and answers none until its chip
//!   select is held low ([`Die::chip_select_held_low`]). Its registers and its memory keep what they
//!   hold, but for MR6, which the sleep's end leaves at 0. What a real die does with a command that comes to it asleep is not
//!   known.
//! - Any other command changes nothing and answers nothing.
//!
//! The command is told by its opcode, as the device builds it
//! (`oer-ip-ap-memory-octal-psram-block`'s `commands` and its mapped
//! access).
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_psram/device/esp_psram_impl_ap_oct.c:156-232`
//! (a mode register read and write move the pair at an address, the
//! first register in the data's low byte).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::BTreeMap;
use core::cell::{Cell, RefCell};

use oer_ip_ap_memory_octal_psram_block::{commands, mapped, registers::mr6};
use oer_portable_bus_contracts_command_port::{Dummy, INPUT_WORDS, MappedWrite, OUTPUT_WORDS};

#[cfg(test)]
mod tests;

/// The die's mode registers MR0 to MR9.
pub const REGISTERS: usize = 10;

/// The die's command an opcode names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    ModeRegisterRead,
    ModeRegisterWrite,
    SyncRead,
    SyncWrite,
}

impl Command {
    /// The command whose opcode is `opcode`, as the device builds it; none
    /// for a value that names no command the model answers.
    pub fn of(opcode: u16) -> Option<Self> {
        let access = mapped::access(Dummy::None, Dummy::None);
        let write = match access.write {
            MappedWrite::Command(command) => Some((command.opcode.value(), Self::SyncWrite)),
            MappedWrite::None => None,
        };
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
        .chain([(access.read.opcode.value(), Self::SyncRead)])
        .chain(write)
        .find_map(|(value, command)| (value == opcode).then_some(command))
    }
}

/// The die: its mode registers, and its memory by the words written.
pub struct Die {
    memory: RefCell<BTreeMap<u32, u32>>,
    registers: [Cell<u8>; REGISTERS],
    asleep: Cell<bool>,
}

impl Die {
    /// The die with its mode registers holding `registers`.
    pub fn new(registers: [u8; REGISTERS]) -> Self {
        Self {
            memory: RefCell::new(BTreeMap::new()),
            registers: registers.map(Cell::new),
            asleep: Cell::new(false),
        }
    }

    /// Whether the die is in half sleep.
    pub fn is_asleep(&self) -> bool {
        self.asleep.get()
    }

    /// The die's chip select is held low with nothing sent: it wakes.
    pub fn chip_select_held_low(&self) {
        if self.asleep.replace(false)
            && let Some(mr6) = self.registers.get(usize::from(mr6::ADDRESS.get()))
        {
            mr6.set(0);
        }
    }

    /// The mode registers now.
    pub fn registers(&self) -> [u8; REGISTERS] {
        core::array::from_fn(|index| self.registers.get(index).map_or(0, Cell::get))
    }

    /// Runs the command `opcode` at `address` with the output words
    /// `output`, as a port sent them (each a field of the command's wire
    /// format): the input words it answers, or `None` when it answers
    /// none.
    pub fn transact(
        &self,
        opcode: u16,
        address: u32,
        output: &[u32; OUTPUT_WORDS],
    ) -> Option<[u32; INPUT_WORDS]> {
        if self.asleep.get() {
            return None;
        }
        let [word, ..] = *output;
        let first = usize::try_from(address).ok()?;
        let second = first.checked_add(1);
        let register = |index: Option<usize>| index.and_then(|index| self.registers.get(index));
        match Command::of(opcode)? {
            Command::ModeRegisterWrite => {
                let [low, high, ..] = word.to_le_bytes();
                if let Some(register) = register(Some(first)) {
                    register.set(low);
                }
                if let Some(register) = register(second) {
                    register.set(high);
                }
                let told = mr6::HALF_SLEEP.extract(low) == mr6::HalfSleep::Enter.code().get();
                if first == usize::from(mr6::ADDRESS.get()) && told {
                    self.asleep.set(true);
                }
                None
            }
            Command::ModeRegisterRead => {
                let low = register(Some(first)).map_or(0, Cell::get);
                let high = register(second).map_or(0, Cell::get);
                let mut answer = [0; INPUT_WORDS];
                if let Some(first) = answer.first_mut() {
                    *first = u32::from(u16::from_le_bytes([low, high]));
                }
                Some(answer)
            }
            Command::SyncWrite => {
                let mut memory = self.memory.borrow_mut();
                for (at, word) in (address..).step_by(4).zip(output) {
                    memory.insert(at, *word);
                }
                None
            }
            Command::SyncRead => {
                let memory = self.memory.borrow();
                let mut answer = [0; INPUT_WORDS];
                for (at, word) in (address..).step_by(4).zip(&mut answer) {
                    *word = memory.get(&at).copied().unwrap_or(0);
                }
                Some(answer)
            }
        }
    }
}
