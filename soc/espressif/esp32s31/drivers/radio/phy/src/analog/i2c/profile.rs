//! S31 retained-wake profile. SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907.
use super::{Address, PhyRfInitParameterSnapshot, analog_i2c};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::ParallelPair;

// SOURCE: BLOB_LIBPHY_PHY_SET_RATE_CLASS; opaque-blobray-phy.md, TXRF.
// Existing vendor initialization 0x08 selects class 1 with all other bits 0.
const TXRF_INITIAL_RATE_CLASS: u8 = analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS
    .place(analog_i2c::txrf::byte_0a_opaque::PhySetRateClass::ArgumentAtLeast8.code())
    .apply(0);

const PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT: usize = 22;

/// A pair of the retained-wake stage two, in the vendor's order.
pub(crate) type StageTwoPair =
    oer_portable_values_bounded::Index<PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT>;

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
            i32::from(self.filter_dcap().auxiliary_36.get()).saturating_add(6),
            0x3c,
            2,
        );
        let low_filter = saturate_phy_i2c_value(
            i32::from(self.filter_dcap().auxiliary_36.get()).saturating_sub(2),
            0x3c,
            2,
        );
        let auxiliary = self.filter_dcap().auxiliary_40.get().wrapping_add(2);
        let filter = self.filter_dcap();
        let f0_bit_6 = placed!(
            analog_i2c::bbtop::bluetooth_tx_power_high_0::BIT_6_OPAQUE,
            1
        )
        .apply(filter.auxiliary_32.get());
        let (e9, ea, f0) = (
            filter.primary_20.get(),
            filter.primary_40.get(),
            filter.auxiliary_32.get(),
        );
        let second_values: [u8; PHY_I2C_INITIALIZATION_STAGE_TWO_PAIR_COUNT] = [
            0x27,
            high_filter,
            high_filter,
            low_filter,
            filter.auxiliary_36.get(),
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
        *StageTwoPair::constant::<17>().slot(&mut first_values) = self.charge_pump().get();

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
            (txrf::tx_capacitor_low::ADDRESS, 0x73, bbtop::rf_close_control::ADDRESS, 0x27),
            (txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba, bbtop::byte_14_opaque::ADDRESS, 0x26),
            (txrf::byte_04_opaque::ADDRESS, 0x88, bbtop::byte_15_opaque::ADDRESS, 0x26),
            (txrf::byte_0e_opaque::ADDRESS, 0xf4, bbtop::byte_16_opaque::ADDRESS, 0x1e),
            (txrf::byte_09_opaque::ADDRESS, 0x02, bbtop::byte_17_opaque::ADDRESS, 0x20),
            (txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd, bbtop::byte_18_opaque::ADDRESS, 0x57),
            (txrf::byte_08_opaque::ADDRESS, 0xbf, bbtop::byte_19_opaque::ADDRESS, 0x57),
            (txrf::byte_05_opaque::ADDRESS, 0x01, bbtop::byte_1c_opaque::ADDRESS, 0x26),
            (txrf::byte_06_opaque::ADDRESS, 0x11, bbtop::byte_1d_opaque::ADDRESS, 0x26),
            (txrf::byte_0c_opaque::ADDRESS, 0xa7, bbtop::bluetooth_tx_power_high_0::ADDRESS, 0x66),
            (txrf::byte_0d_opaque::ADDRESS, 0x77, bbtop::bluetooth_tx_power_high_1::ADDRESS, 0x26),
            (txrf::byte_0a_opaque::ADDRESS, 0x08, bbtop::byte_04_opaque::ADDRESS, 0x22),
            (txrf::byte_0b_opaque::ADDRESS, 0x04, bbtop::byte_05_opaque::ADDRESS, 0x22),
            (txrf::rc_configuration_1::ADDRESS, 0x81, bbtop::byte_06_opaque::ADDRESS, 0x33),
            (txrf::byte_01_opaque::ADDRESS, 0x01, bbtop::byte_07_opaque::ADDRESS, 0x33),
            (rfpll::restart_high::ADDRESS, 0x68, bbtop::byte_0c_opaque::ADDRESS, 0x22),
            (rfpll::dcode_ckgen_reset::ADDRESS, 0xa8, bbtop::byte_0d_opaque::ADDRESS, 0x22),
            (rfpll::charge_pump_calibration_enable::ADDRESS, 0x11, bbtop::byte_0e_opaque::ADDRESS, 0x33),
            (rfpll::capacitor_search_enable::ADDRESS, 0x44, bbtop::byte_0f_opaque::ADDRESS, 0x33),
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
}
