//! The eFuse's identity, the measured supply and the regulators' distance, over host
//! memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::{
    efuse::{rd_mac_sys5, rd_sys_part1_data4 as part},
    instances,
};

use oer_portable_values_bounded::bits::U32;

use super::{
    CoreFuseRegisters, EfuseRegisters, FactoryIdentity, Interface, MeasuredSupply,
    SupplyFuseRegisters,
};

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
fn the_codes_distance_is_none_on_a_chip_of_calibration_version_zero() {
    // The version's minor and major, and the distance's five bits.
    let read = |minor: u32, major: u32, burnt: u32| {
        let mut words = memory(instances::efuse::SIZE, 0);
        words[0x5c / 4] = minor << 26 | major << 29;
        words[rd_mac_sys5::OFFSET / 4] = burnt << 7;
        CoreFuseRegisters::host(&mut words)
            .expect("host memory holds the block")
            .code_distance()
            .map(|distance| distance.codes())
    };
    // s31-a, s31-b and s31-c.
    assert_eq!(read(0, 0, 0), None);
    assert_eq!(read(1, 0, 22), Some(-6));
    assert_eq!(read(1, 0, 21), Some(-5));
    // The version alone says whether there is one.
    assert_eq!(read(0, 0, 22), None);
    assert_eq!(read(0, 1, 5), Some(5));
}

#[test]
fn a_supply_is_given_as_it_is_burnt_and_is_none_where_nothing_is() {
    let word = |reference: u32, multiplier: u32| {
        let mut words = memory(instances::efuse::SIZE, 0);
        words[part::OFFSET / 4] = U32::<{ part::SPI_LDO_1V_DREF_WIDTH }>::new(reference)
            .unwrap()
            .place::<{ part::SPI_LDO_1V_DREF_START }>(0)
            | U32::<{ part::SPI_LDO_1V_MUL_WIDTH }>::new(multiplier)
                .unwrap()
                .place::<{ part::SPI_LDO_1V_MUL_START }>(0);
        SupplyFuseRegisters::host(&mut words)
            .expect("host memory holds the block")
            .measured()
    };
    assert_eq!(word(0, 0), None);
    for (reference, multiplier) in [(7, 4), (7, 0), (0, 4)] {
        assert_eq!(
            word(reference, multiplier),
            Some(MeasuredSupply {
                reference: U32::new(reference).unwrap(),
                multiplier: U32::new(multiplier).unwrap(),
            })
        );
    }
}

#[test]
fn the_bias_code_is_given_of_a_block_of_version_one_to_four_alone() {
    // The version's minor and major, and the code's byte.
    let read = |minor: u32, major: u32, code: u32| {
        let mut words = memory(instances::efuse::SIZE, 0);
        words[0x5c / 4] = minor << 26 | major << 29;
        words[0x60 / 4] = code << 8;
        CoreFuseRegisters::host(&mut words)
            .expect("host memory holds the block")
            .bias_code()
            .map(|code| code.get())
    };
    // s31-a, s31-b and s31-c.
    assert_eq!(read(0, 0, 0), None);
    assert_eq!(read(1, 0, 75), Some(75));
    assert_eq!(read(1, 0, 79), Some(79));
    // The vendor's versions end at 4.
    assert_eq!(read(4, 0, 79), Some(79));
    assert_eq!(read(5, 0, 79), None);
    assert_eq!(read(1, 1, 79), None);
    // A version without a code.
    assert_eq!(read(1, 0, 0), None);
}
