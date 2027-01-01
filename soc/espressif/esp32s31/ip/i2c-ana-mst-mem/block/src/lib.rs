#![no_std]
#![forbid(unsafe_code)]

//! What this chip has beside its analog I2C master (the unit `ip/espressif/i2c-ana-mst`): the memory of the commands
//! that the hardware sends by itself (`I2C_ANA_MST_MEM`), and the routes to the analog blocks,
//! with the fields there of a driver that names no register model: the [`brownout`]'s threshold and the [`bias`]
//! reference's.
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

/// The registers of the 480 MHz PLL's block, unrouted, for a diagnostic record of what a
/// way off and back leaves in them.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c::bbpll;

/// The brownout detector's threshold, unrouted: the detector's driver routes it and writes a level placed on it.
pub mod brownout {
    /// The threshold's field (`I2C_BOD_THRESHOLD`, ULP_BOD's byte 5, bits 2..0); its values are the [`Level`]s.
    pub use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD as THRESHOLD;
    /// The supply voltage below which the detector trips: the threshold's
    /// named levels.
    pub use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod::i2c_bod_threshold::I2cBodThreshold as Level;
}

/// The fields of the LP system's bias reference (the ULP bandgap), which lie in the analog
/// register space beside the detector's threshold, unrouted: the driver of the reference
/// routes them as the detector's does.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_OCODE; HW_S31_BIAS_REFERENCE_20261225 ([`CODE`](bias::CODE)).
pub mod bias {
    use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod;

    /// The code that the reference's own calibration came to.
    pub use ulp_bod::bias_reference_code::CODE;
    /// The external code.
    pub use ulp_bod::bias_reference_external_code::EXT_CODE;
    /// The bandgap's part of the calibration ended.
    pub use ulp_bod::bias_reference_flags::BG_O_DONE_FLAG;
    /// The calibration ended.
    pub use ulp_bod::bias_reference_flags::O_DONE_FLAG;
    /// The calibration's reset, active low.
    pub use ulp_bod::bias_reference_reset::IR_RESETB;
    /// The external code drives the reference.
    pub use ulp_bod::i2c_bod_threshold::IR_FORCE_CODE;
}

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
