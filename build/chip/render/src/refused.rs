//! The registers in which a hart keeps the instructions of the accesses that the bus refused
//! ([`RefusedAccess`]), as the constants of whoever reads them.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::RefusedAccess;

/// `STATUS`, `BUS_ERROR`, `HELD`, `LOADS` and `STORES`. The number of the status register is the
/// chip's alone, for a host reads none.
pub fn rust(refused: &RefusedAccess) -> String {
    let row = |name: &str, what: &str, numbers: &[u16]| {
        let list: Vec<String> = numbers
            .iter()
            .map(|number| format!("{number:#x}"))
            .collect();
        format!(
            "/// The registers of the refused {what}, the first refused first.\n\
             pub const {name}: [u16; {}] = [{}];\n",
            numbers.len(),
            list.join(", ")
        )
    };
    let status = format!(
        "/// The register that says what refused the last access.\n\
         #[cfg(target_arch = \"riscv32\")]\n\
         pub const STATUS: u16 = {:#x};\n\
         /// Its bit of the bus.\n\
         pub const BUS_ERROR: u32 = 1 << {};\n\
         /// A register holds an instruction's address, whose own bit is zero.\n\
         pub const HELD: u32 = 1 << {};\n",
        refused.status, refused.bus_error, refused.held
    );
    let loads = row("LOADS", "loads", &refused.loads);
    let stores = row("STORES", "stores", &refused.stores);
    [status, loads, stores].concat()
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn each_register_and_each_bit_of_the_table_is_a_constant() {
        let text = rust(&RefusedAccess {
            status: 0x7c0,
            bus_error: 3,
            held: 1,
            loads: vec![0xbc1],
            stores: vec![0xbc3, 0xbc2],
        });
        for line in [
            "pub const STATUS: u16 = 0x7c0;",
            "pub const BUS_ERROR: u32 = 1 << 3;",
            "pub const HELD: u32 = 1 << 1;",
            "pub const LOADS: [u16; 1] = [0xbc1];",
            "pub const STORES: [u16; 2] = [0xbc3, 0xbc2];",
        ] {
            assert!(text.contains(line), "{line}");
        }
    }
}
