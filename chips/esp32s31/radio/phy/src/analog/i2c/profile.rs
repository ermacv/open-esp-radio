//! S31 retained-wake profile. SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907.
use super::{Address, PhyRfInitParameterSnapshot, analog_i2c};
use oer_chips_esp32s31_hal::peripherals::analog_bus::ParallelPair;

// SOURCE: BLOB_LIBPHY_PHY_SET_RATE_CLASS; opaque-blobray-phy.md, TXRF.
// Existing vendor initialization 0x08 selects class 1 with all other bits 0.
const TXRF_INITIAL_RATE_CLASS: u8 = match analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS
    .place(analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS_ARGUMENT_AT_LEAST_8)
{
    Some(value) => value.apply(0),
    None => panic!("the named initial rate class fits the model field"),
};

const PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT: usize = 22;

/// A pair of the retained-wake stage two, in the vendor's order.
pub(crate) type StageTwoPair =
    oer_portable_bounded::Index<PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT>;

impl PhyRfInitParameterSnapshot {
    /// The retained-wake stage-two pair at `index`.
    pub(crate) fn initialization_stage_two_pair(self, index: StageTwoPair) -> ParallelPair {
        const FIRST_ADDRESSES: [Address; PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT] = [
            analog_i2c::txrf::tx_capacitor_low::ADDRESS,
            analog_i2c::txrf::wifi_tx_temperature_tracking_0::ADDRESS,
            analog_i2c::txrf::byte_04_opaque::ADDRESS,
            analog_i2c::txrf::byte_0e_opaque::ADDRESS,
            analog_i2c::txrf::byte_09_opaque::ADDRESS,
            analog_i2c::txrf::wifi_tx_temperature_tracking_1::ADDRESS,
            analog_i2c::txrf::byte_08_opaque::ADDRESS,
            analog_i2c::txrf::byte_05_opaque::ADDRESS,
            analog_i2c::txrf::byte_06_opaque::ADDRESS,
            analog_i2c::txrf::byte_0c_opaque::ADDRESS,
            analog_i2c::txrf::byte_0d_opaque::ADDRESS,
            analog_i2c::txrf::byte_0a_opaque::ADDRESS,
            analog_i2c::txrf::byte_0b_opaque::ADDRESS,
            analog_i2c::txrf::rc_configuration_1::ADDRESS,
            analog_i2c::txrf::byte_01_opaque::ADDRESS,
            analog_i2c::rfpll::restart_high::ADDRESS,
            analog_i2c::rfpll::dcode_ckgen_reset::ADDRESS,
            analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS,
            analog_i2c::rfpll::capacitor_search_enable::ADDRESS,
            analog_i2c::rfpll::byte_0d_opaque::ADDRESS,
            analog_i2c::rfpll::byte_15_opaque::ADDRESS,
            analog_i2c::bbpll::oc_ref_div::ADDRESS,
        ];
        const FIRST_FIXED_VALUES: [u8; PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT] = [
            0x73,
            0xba,
            0x88,
            0xf4,
            0x02,
            0xfd,
            0xbf,
            0x01,
            0x11,
            0xa7,
            0x77,
            TXRF_INITIAL_RATE_CLASS,
            0x04,
            0x81,
            0x01,
            0x68,
            0xa8,
            0,
            0x44,
            0x0a,
            0x08,
            0x70,
        ];
        const SECOND_ADDRESSES: [Address; PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT] = [
            analog_i2c::bbtop::rf_close_control::ADDRESS,
            analog_i2c::bbtop::byte_14_opaque::ADDRESS,
            analog_i2c::bbtop::byte_15_opaque::ADDRESS,
            analog_i2c::bbtop::byte_16_opaque::ADDRESS,
            analog_i2c::bbtop::byte_17_opaque::ADDRESS,
            analog_i2c::bbtop::byte_18_opaque::ADDRESS,
            analog_i2c::bbtop::byte_19_opaque::ADDRESS,
            analog_i2c::bbtop::byte_1c_opaque::ADDRESS,
            analog_i2c::bbtop::byte_1d_opaque::ADDRESS,
            analog_i2c::bbtop::bluetooth_tx_power_high_0::ADDRESS,
            analog_i2c::bbtop::bluetooth_tx_power_high_1::ADDRESS,
            analog_i2c::bbtop::byte_04_opaque::ADDRESS,
            analog_i2c::bbtop::byte_05_opaque::ADDRESS,
            analog_i2c::bbtop::byte_06_opaque::ADDRESS,
            analog_i2c::bbtop::byte_07_opaque::ADDRESS,
            analog_i2c::bbtop::byte_0c_opaque::ADDRESS,
            analog_i2c::bbtop::byte_0d_opaque::ADDRESS,
            analog_i2c::bbtop::byte_0e_opaque::ADDRESS,
            analog_i2c::bbtop::byte_0f_opaque::ADDRESS,
            analog_i2c::sdm::low::ADDRESS,
            analog_i2c::sdm::low::ADDRESS,
            analog_i2c::sdm::low::ADDRESS,
        ];

        let high_filter = saturate_phy_i2c_value(
            i32::from(self.filter_dcap().parameter_ed).saturating_add(6),
            0x3c,
            2,
        );
        let low_filter = saturate_phy_i2c_value(
            i32::from(self.filter_dcap().parameter_ed).saturating_sub(2),
            0x3c,
            2,
        );
        let auxiliary = self.filter_dcap().parameter_ee.wrapping_add(2);
        let filter = self.filter_dcap();
        let f0_bit_6 = placed!(
            analog_i2c::bbtop::bluetooth_tx_power_high_0::BIT_6_OPAQUE,
            1
        )
        .apply(filter.parameter_f0);
        let (e9, ea, f0) = (
            filter.parameter_e9,
            filter.parameter_ea,
            filter.parameter_f0,
        );
        let second_values: [u8; PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT] = [
            0x27,
            high_filter,
            high_filter,
            low_filter,
            filter.parameter_ed,
            auxiliary,
            auxiliary,
            f0,
            f0,
            f0_bit_6,
            f0,
            e9,
            e9,
            ea,
            ea,
            e9,
            e9,
            ea,
            ea,
            0,
            0,
            0,
        ];
        let mut first_values = FIRST_FIXED_VALUES;
        *StageTwoPair::constant::<17>().slot(&mut first_values) = self.parameter_18e();

        ParallelPair {
            host_0: (index.read(&FIRST_ADDRESSES), index.read(&first_values)),
            host_1: (index.read(&SECOND_ADDRESSES), index.read(&second_values)),
        }
    }
}

const fn saturate_phy_i2c_value(value: i32, upper: u8, lower: u8) -> u8 {
    if value < lower as i32 {
        lower
    } else if value > upper as i32 {
        upper
    } else {
        // Between the two byte bounds: its low byte is all of it.
        crate::calibration::math::low_u8(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analog::i2c::FilterDcapParameters;
    #[test]
    fn current_vendor_profile_keeps_pair_count_dynamic_values_and_initial_rate_class() {
        let profile = PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::with_filter_dcap(FilterDcapParameters::new(
                0x22, 0x33, 0x3e, 0x55, 0x66,
            )),
            0x11,
        );
        assert_eq!(
            profile.initialization_stage_two_pair(StageTwoPair::constant::<0>()),
            ParallelPair {
                host_0: (analog_i2c::txrf::tx_capacitor_low::ADDRESS, 0x73),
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
            crate::analog::i2c::RcCalibration::with_filter_dcap(FilterDcapParameters::new(
                0x22, 0x33, 0x3e, 0x55, 0x26,
            )),
            0x11,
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
}
