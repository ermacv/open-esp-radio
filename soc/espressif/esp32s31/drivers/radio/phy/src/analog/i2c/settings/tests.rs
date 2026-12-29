use super::*;
use crate::analog::i2c::FilterCodes;

/// The stage's 22 pairs, each byte written out: the first host's fixed but for the pair 17,
/// which is `phy_param[0x18e]`; the second's from the five filter bytes, here 0x22 (e9), 0x33
/// (ea), 0x20 (ed: six more and two less of it), 0x55 (ee: two more) and 0x26 (f0, once with
/// its bit 6).
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907. The comparison `wake` holds each to the
/// vendor's.
#[test]
fn the_stage_s_pairs_are_the_vendor_s_byte_by_byte() {
    use analog_i2c::{bbpll, bbtop, rfpll, sdm, txrf};
    #[rustfmt::skip]
    let pairs = [
        (txrf::tx_stage_capacitors::ADDRESS, 0x73, bbtop::rf_close_control::ADDRESS, 0x27),
        (txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba, bbtop::bluetooth_filter_capacitor_0::ADDRESS, 0x26),
        (txrf::byte_04_opaque::ADDRESS, 0x88, bbtop::bluetooth_filter_capacitor_1::ADDRESS, 0x26),
        (txrf::byte_0e_opaque::ADDRESS, 0xf4, bbtop::bluetooth_filter_capacitor_2::ADDRESS, 0x1e),
        (txrf::byte_09_opaque::ADDRESS, 0x02, bbtop::bluetooth_filter_capacitor_3::ADDRESS, 0x20),
        (txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd, bbtop::bluetooth_filter_capacitor_4::ADDRESS, 0x57),
        (txrf::byte_08_opaque::ADDRESS, 0xbf, bbtop::bluetooth_filter_capacitor_5::ADDRESS, 0x57),
        (txrf::byte_05_opaque::ADDRESS, 0x01, bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS, 0x26),
        (txrf::byte_06_opaque::ADDRESS, 0x11, bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS, 0x26),
        (txrf::byte_0c_opaque::ADDRESS, 0xa7, bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS, 0x66),
        (txrf::byte_0d_opaque::ADDRESS, 0x77, bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS, 0x26),
        (txrf::byte_0a_opaque::ADDRESS, 0x08, bbtop::wifi_filter_capacitor_0::ADDRESS, 0x22),
        (txrf::byte_0b_opaque::ADDRESS, 0x04, bbtop::wifi_filter_capacitor_1::ADDRESS, 0x22),
        (txrf::rc_configuration_1::ADDRESS, 0x81, bbtop::wifi_filter_capacitor_2::ADDRESS, 0x33),
        (txrf::byte_01_opaque::ADDRESS, 0x01, bbtop::wifi_filter_capacitor_3::ADDRESS, 0x33),
        (rfpll::restart_high::ADDRESS, 0x68, bbtop::wifi_tx_filter_capacitor_0::ADDRESS, 0x22),
        (rfpll::dcode_ckgen_reset::ADDRESS, 0xa8, bbtop::wifi_tx_filter_capacitor_1::ADDRESS, 0x22),
        (rfpll::charge_pump_calibration_enable::ADDRESS, 0x11, bbtop::wifi_tx_filter_capacitor_2::ADDRESS, 0x33),
        (rfpll::capacitor_search_enable::ADDRESS, 0x44, bbtop::wifi_tx_filter_capacitor_3::ADDRESS, 0x33),
        (rfpll::byte_0d_opaque::ADDRESS, 0x0a, sdm::low::ADDRESS, 0x00),
        (rfpll::byte_15_opaque::ADDRESS, 0x08, sdm::low::ADDRESS, 0x00),
        (bbpll::oc_ref_div::ADDRESS, 0x70, sdm::low::ADDRESS, 0x00),
    ];
    let profile = PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(FilterCodes::of([
            0x22, 0x33, 0x20, 0x55, 0x26,
        ])),
        crate::analog::i2c::ChargePumpByte::read(0x11),
    );
    let built: std::vec::Vec<_> = StageTwoPair::every()
        .map(|index| profile.initialization_stage_two_pair(index))
        .map(|pair| (pair.host_0.0, pair.host_0.1, pair.host_1.0, pair.host_1.1))
        .collect();
    assert_eq!(built, pairs);
}

#[test]
fn current_vendor_profile_keeps_pair_count_dynamic_values_and_initial_rate_class() {
    let profile = PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(FilterCodes::of([
            0x22, 0x33, 0x3e, 0x55, 0x66,
        ])),
        crate::analog::i2c::ChargePumpByte::read(0x11),
    );
    assert_eq!(
        profile.initialization_stage_two_pair(StageTwoPair::constant::<0>()),
        ParallelPair {
            host_0: (analog_i2c::txrf::tx_stage_capacitors::ADDRESS, 0x73),
            host_1: (analog_i2c::bbtop::rf_close_control::ADDRESS, 0x27)
        }
    );
    assert_eq!(
        profile
            .initialization_stage_two_pair(StageTwoPair::constant::<11>())
            .host_0,
        (analog_i2c::txrf::byte_0a_opaque::ADDRESS, 0x08)
    );
    assert_eq!(
        profile
            .initialization_stage_two_pair(StageTwoPair::constant::<17>())
            .host_0
            .1,
        0x11
    );
    assert_eq!(
        profile
            .initialization_stage_two_pair(StageTwoPair::constant::<1>())
            .host_1
            .1,
        0x3c
    );
    // Pair 9 carries F0 with bit 6 set; pairs 7, 8 and 10 F0 as it is.
    let clear_bit_6 = PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(FilterCodes::of([
            0x22, 0x33, 0x3e, 0x55, 0x26,
        ])),
        crate::analog::i2c::ChargePumpByte::read(0x11),
    );
    let second = |pair| clear_bit_6.initialization_stage_two_pair(pair).host_1.1;
    assert_eq!(second(StageTwoPair::constant::<9>()), 0x66);
    assert_eq!(second(StageTwoPair::constant::<7>()), 0x26);
    assert_eq!(second(StageTwoPair::constant::<8>()), 0x26);
    assert_eq!(second(StageTwoPair::constant::<10>()), 0x26);
    assert_eq!(
        profile.initialization_stage_two_pair(StageTwoPair::constant::<21>()),
        ParallelPair {
            host_0: (analog_i2c::bbpll::oc_ref_div::ADDRESS, 0x70),
            host_1: (analog_i2c::sdm::low::ADDRESS, 0)
        }
    );
}

/// The parameters by the vendor's offsets: 0x18e, then 0xe9, 0xea, 0xed, 0xee and 0xf0.
fn inputs(p_18e: u8, e9: u8, ea: u8, ed: u8, ee: u8, f0: u8) -> PhyRfInitParameterSnapshot {
    PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(FilterCodes::of([e9, ea, ed, ee, f0])),
        crate::analog::i2c::ChargePumpByte::read(p_18e),
    )
}

/// The bytes of the entries the inputs give, slots 20 and 24 to 41.
fn derived_bytes(inputs: PhyRfInitParameterSnapshot) -> std::vec::Vec<u8> {
    Index::every()
        .filter(|slot| slot.get() == 20 || (24..=41).contains(&slot.get()))
        .map(|slot| inputs.command_memory_entry(slot).1)
        .collect()
}

#[test]
fn the_derived_entries_take_their_inputs_the_filters_saturated() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`): the
    // high filter is parameter ED plus six and the low filter ED less
    // two, each kept within 2..=0x3c; the auxiliary is EE plus two; the
    // first Bluetooth high byte is F0 with bit 6 set.
    assert_eq!(
        derived_bytes(inputs(0x11, 0x22, 0x33, 0x3e, 0x55, 0x66)),
        [
            0x11, 0x22, 0x22, 0x33, 0x33, 0x22, 0x22, 0x33, 0x33, 0x3c, 0x3c, 0x3c, 0x3e, 0x57,
            0x57, 0x66, 0x66, 0x66, 0x66,
        ]
    );
    assert_eq!(
        derived_bytes(inputs(0x01, 0x02, 0x03, 0x00, 0xff, 0x22)),
        [
            0x01, 0x02, 0x02, 0x03, 0x03, 0x02, 0x02, 0x03, 0x03, 0x06, 0x06, 0x02, 0x00, 0x01,
            0x01, 0x22, 0x22, 0x62, 0x22,
        ]
    ); // ED above 0x3e: both filters held at 0x3c.
    assert_eq!(
        derived_bytes(inputs(0x11, 0x22, 0x33, 0x40, 0x55, 0x66)),
        [
            0x11, 0x22, 0x22, 0x33, 0x33, 0x22, 0x22, 0x33, 0x33, 0x3c, 0x3c, 0x3c, 0x40, 0x57,
            0x57, 0x66, 0x66, 0x66, 0x66,
        ]
    );
}

/// Every slot of the command memory, its byte and its value, the inputs
/// of `the_derived_entries_take_their_inputs_the_filters_saturated`.
#[test]
fn the_command_memory_holds_the_vendor_s_bytes_in_the_vendor_s_order() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
    let expected = [
        (bbtop::rf_close_control::ADDRESS, 0x07),
        (txrf::byte_01_opaque::ADDRESS, 0x01),
        (txrf::tx_stage_capacitors::ADDRESS, 0x73),
        (txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba),
        (txrf::byte_04_opaque::ADDRESS, 0x88),
        (txrf::byte_05_opaque::ADDRESS, 0x01),
        (txrf::byte_06_opaque::ADDRESS, 0x11),
        (txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd),
        (txrf::byte_08_opaque::ADDRESS, 0xbf),
        (txrf::byte_09_opaque::ADDRESS, 0x02),
        (txrf::byte_0a_opaque::ADDRESS, 0x08),
        (txrf::byte_0b_opaque::ADDRESS, 0x04),
        (txrf::byte_0c_opaque::ADDRESS, 0xa7),
        (txrf::byte_0d_opaque::ADDRESS, 0x77),
        (txrf::byte_0e_opaque::ADDRESS, 0xf4),
        (txrf::rc_configuration_1::ADDRESS, 0x81),
        (rfpll::restart_high::ADDRESS, 0x68),
        (rfpll::dcode_ckgen_reset::ADDRESS, 0xa8),
        (rfpll::capacitor_search_enable::ADDRESS, 0x44),
        (rfpll::byte_0d_opaque::ADDRESS, 0x0a),
        (rfpll::charge_pump_calibration_enable::ADDRESS, 0x11),
        (rfpll::byte_15_opaque::ADDRESS, 0x08),
        (bbpll::oc_ref_div::ADDRESS, 0x70),
        (bbtop::rf_close_control::ADDRESS, 0x27),
        (bbtop::wifi_filter_capacitor_0::ADDRESS, 0x22),
        (bbtop::wifi_filter_capacitor_1::ADDRESS, 0x22),
        (bbtop::wifi_filter_capacitor_2::ADDRESS, 0x33),
        (bbtop::wifi_filter_capacitor_3::ADDRESS, 0x33),
        (bbtop::wifi_tx_filter_capacitor_0::ADDRESS, 0x22),
        (bbtop::wifi_tx_filter_capacitor_1::ADDRESS, 0x22),
        (bbtop::wifi_tx_filter_capacitor_2::ADDRESS, 0x33),
        (bbtop::wifi_tx_filter_capacitor_3::ADDRESS, 0x33),
        (bbtop::bluetooth_filter_capacitor_0::ADDRESS, 0x3c),
        (bbtop::bluetooth_filter_capacitor_1::ADDRESS, 0x3c),
        (bbtop::bluetooth_filter_capacitor_2::ADDRESS, 0x3c),
        (bbtop::bluetooth_filter_capacitor_3::ADDRESS, 0x3e),
        (bbtop::bluetooth_filter_capacitor_4::ADDRESS, 0x57),
        (bbtop::bluetooth_filter_capacitor_5::ADDRESS, 0x57),
        (bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS, 0x66),
        (bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS, 0x66),
        (bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS, 0x66),
        (bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS, 0x66),
        (sdm::low::ADDRESS, 0x00),
        (bias::i2c_bias_dreg_1p6::ADDRESS, 0xaf),
        (bias::i2c_bias_dreg_1p1_pvt::ADDRESS, 0x7f),
    ];
    let inputs = inputs(0x11, 0x22, 0x33, 0x3e, 0x55, 0x66);
    let entries: std::vec::Vec<_> = Index::every()
        .map(|slot| inputs.command_memory_entry(slot))
        .collect();
    assert_eq!(entries, expected);
}
