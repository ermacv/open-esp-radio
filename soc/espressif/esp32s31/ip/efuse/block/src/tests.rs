//! The eFuse's address, the measured supply and the regulators' distance, over host
//! memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::{
    efuse::{
        CoreFuses, Efuse, SupplyFuses, rd_mac_sys0, rd_mac_sys1, rd_mac_sys3, rd_mac_sys4,
        rd_mac_sys5, rd_sys_part1_data4 as part,
    },
    instances,
};

use oer_portable_values_bounded::bits::U32;

use super::{AddressFuseRegisters, CoreFuseRegisters, MeasuredSupply, SupplyFuseRegisters};

/// Host memory of `bytes` bytes, each word `fill`.
fn memory(bytes: usize, fill: u32) -> Vec<u32> {
    vec![fill; bytes.div_ceil(4)]
}

/// The address starts with the high byte of the second word's low half and ends with the low
/// byte of the first; the second word's high half is no part of it.
#[test]
fn the_factory_address_s_octets_lie_from_the_second_word_down() {
    let mut words = memory(instances::efuse::SIZE, u32::MAX);
    words[rd_mac_sys0::OFFSET / 4] = 0x3344_5566;
    words[rd_mac_sys1::OFFSET / 4] = 0x0718_1122;
    let fuses =
        AddressFuseRegisters::new(Efuse::host(&mut words).expect("host memory holds the block"));
    assert_eq!(
        fuses.factory_address(),
        [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]
    );
}

#[test]
fn the_codes_distance_is_none_on_a_chip_of_calibration_version_zero() {
    // The version's minor and major, and the distance's five bits.
    let read = |minor: u32, major: u32, burnt: u32| {
        let mut words = memory(instances::efuse::SIZE, 0);
        words[rd_mac_sys3::OFFSET / 4] = minor << rd_mac_sys3::BLK_VERSION_MINOR_START
            | major << rd_mac_sys3::BLK_VERSION_MAJOR_START;
        words[rd_mac_sys5::OFFSET / 4] = burnt << rd_mac_sys5::LP_HP_DBIAS_VOL_GAP_START;
        CoreFuseRegisters::new(CoreFuses::host(&mut words).expect("host memory holds the block"))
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
        SupplyFuseRegisters::new(
            SupplyFuses::host(&mut words).expect("host memory holds the block"),
        )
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
        words[rd_mac_sys3::OFFSET / 4] = minor << rd_mac_sys3::BLK_VERSION_MINOR_START
            | major << rd_mac_sys3::BLK_VERSION_MAJOR_START;
        words[rd_mac_sys4::OFFSET / 4] = code << rd_mac_sys4::OCODE_START;
        CoreFuseRegisters::new(CoreFuses::host(&mut words).expect("host memory holds the block"))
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
