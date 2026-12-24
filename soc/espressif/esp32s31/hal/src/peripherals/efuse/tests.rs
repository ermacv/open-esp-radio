//! The eFuse identity over host memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::{efuse::rd_sys_part1_data4 as part, instances};

use oer_portable_values_bounded::bits::U32;

use super::{EfuseRegisters, FactoryIdentity, Interface, MeasuredSupply, SupplyFuseRegisters};

/// Host memory of `bytes` bytes, each word `fill`.
fn memory(bytes: usize, fill: u32) -> Vec<u32> {
    vec![fill; bytes.div_ceil(4)]
}

#[test]
fn the_identity_derives_each_interface_address_from_the_factory_mac() {
    let mut words = memory(instances::efuse::SIZE, 0x0011_2033);
    let identity = FactoryIdentity::read(
        EfuseRegisters::host(&mut words).expect("host memory holds the block"),
    );
    let base = identity.base_mac();
    assert_eq!(base, [0x20, 0x33, 0x00, 0x11, 0x20, 0x33]);
    assert_eq!(identity.mac_extension(), 0x0011);
    assert_eq!(identity.address(Interface::Station), base);
    assert_eq!(
        identity.address(Interface::AccessPoint),
        [0x22, 0x33, 0x00, 0x11, 0x20, 0x33]
    );
}

#[test]
fn a_supply_is_measured_where_neither_code_is_zero() {
    let word = |reference: u32, multiplier: u32| {
        let mut words = memory(instances::efuse::SIZE, 0);
        words[usize::try_from(part::OFFSET).unwrap() / 4] =
            U32::<{ part::SPI_LDO_1V_DREF_WIDTH }>::new(reference)
                .unwrap()
                .place::<{ part::SPI_LDO_1V_DREF_START }>(0)
                | U32::<{ part::SPI_LDO_1V_MUL_WIDTH }>::new(multiplier)
                    .unwrap()
                    .place::<{ part::SPI_LDO_1V_MUL_START }>(0);
        SupplyFuseRegisters::host(&mut words)
            .expect("host memory holds the block")
            .measured()
    };
    assert_eq!(
        word(7, 4),
        Some(MeasuredSupply {
            reference: U32::constant::<7>(),
            multiplier: U32::constant::<4>(),
        })
    );
    for (reference, multiplier) in [(0, 0), (7, 0), (0, 4)] {
        assert_eq!(word(reference, multiplier), None);
    }
}
