//! What the chip's maker wrote into its eFuse, as the root gives it: the words and their reading
//! are the block's page (`ip/efuse`).

pub use oer_soc_espressif_esp32s31_ip_efuse_block::{
    AddressFuseRegisters, CoreFuseRegisters, MeasuredSupply, SupplyFuseRegisters,
};
