#![no_std]
#![forbid(unsafe_code)]

//! What this chip has beside its analog I2C master (the unit `ip/espressif/i2c-ana-mst`): the memory of the commands
//! that the hardware sends by itself (`I2C_ANA_MST_MEM`), and the routes to the analog blocks.
//!
//! The master and the memory together are the HAL's bus (`peripherals::analog_bus`).
//!
//! An address is routed by construction: a [`Request`] is made in a const item by
//! [`routed`] or [`routed_field`], which refuse a block no host serves.

#[cfg(test)]
extern crate std;

use oer_portable_bus_byte_registers::ByteField;
use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::{Address, Field, Profile, Request, request},
    i2c_ana_mst_mem::{PhyI2cCommandRam, command_memory},
    instances,
};

/// The analog bus's master's place in the chip: its instance's base.
pub type Placed = At<instances::I2cAnaMst>;

/// The byte `address` as the normal profile routes it, when a host serves
/// its block: build it in a const item, which then refuses an unrouted block.
pub const fn routed(address: Address) -> Option<Request> {
    request(Profile::LibphyNormal, address)
}

/// `field` on its routed byte, when a host serves its block: build it in a
/// const item, which then refuses an unrouted block. The field keeps its
/// values: a field of a dictionary places that dictionary's values on the
/// routed byte as it does on its own.
pub const fn routed_field<V>(field: Field<V>) -> Option<ByteField<Request, V>> {
    match routed(field.address()) {
        Some(byte) => Some(field.with_address(byte)),
        None => None,
    }
}

/// `phy_i2c_master_cmd_mem_init`: every slot of the command memory, in slot
/// order, holds the entry `entry` gives for it. The entries are the user's.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
pub fn load_command_memory<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    entry: impl Fn(Index<{ command_memory::COUNT }>) -> (Address, u8),
) {
    for slot in Index::every() {
        let (address, value) = entry(slot);
        write_command_slot(command_ram, slot, address, value);
    }
}

/// One slot of the command memory: its block, register and byte in one
/// write.
pub fn write_command_slot<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    slot: Index<{ command_memory::COUNT }>,
    address: Address,
    value: u8,
) {
    command_ram.write_command_memory(slot, |w| {
        w.set_block(address.block())
            .set_register(address.index())
            .set_data(value);
    });
}

#[cfg(test)]
mod tests;
