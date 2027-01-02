#![no_std]
#![forbid(unsafe_code)]

//! The command memory beside the analog I2C master (`I2C_ANA_MST_MEM`): forty-five slots, each a byte of an
//! analog block's register, which the hardware writes by itself when its time comes. Two atoms store them;
//! which command stands in which slot, and when the hardware sends it, is their user's.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

use registers::{CommandMemory, command_memory};

#[cfg(test)]
mod tests;

/// A slot of the memory.
pub type Slot = Index<{ command_memory::COUNT }>;

/// One command: the analog block's code, its register and the byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    pub block: u8,
    pub register: u8,
    pub value: u8,
}

/// Store every slot, in slot order, with the command that `entry` gives for it. The commands are the user's.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
pub fn load<P: Placement>(memory: &mut CommandMemory<P>, entry: impl Fn(Slot) -> Command) {
    for slot in Index::every() {
        store(memory, slot, entry(slot));
    }
}

/// Store one slot: its block, register and byte in one write.
pub fn store<P: Placement>(memory: &mut CommandMemory<P>, slot: Slot, command: Command) {
    memory.write_command_memory(slot, |w| {
        w.set_block(command.block)
            .set_register(command.register)
            .set_data(command.value);
    });
}
