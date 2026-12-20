//! The regions the models and their readers know a block by, each made
//! from its PAC instance's one name: its name, base address and bytes, as
//! the HAL's test regions make theirs.

use oer_chips_esp32s31_pac::instances;
use oer_portable_address_space::{Address, Image};
use oer_tools_test_journal::Region;

/// The region of a PAC instance: its name, base address and bytes, made in
/// a const item.
macro_rules! region {
    ($instance:ident) => {
        match Address::<Image>::of_usize(instances::$instance::BASE) {
            Some(base) => {
                match Region::new(stringify!($instance), base, instances::$instance::SIZE) {
                    Some(region) => region,
                    None => panic!("an instance ends inside the 32-bit space"),
                }
            }
            None => panic!("an instance's base fits 32 bits"),
        }
    };
}

/// The analog I2C master's region.
pub const I2C_ANA_MST: Region = region!(i2c_ana_mst);

/// The master's command memory's region.
pub const I2C_ANA_MST_MEM: Region = region!(i2c_ana_mst_mem);
