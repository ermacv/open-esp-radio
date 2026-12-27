//! The recovered PHY-I²C command tables: retained-wake initialization,
//! configuration operations, command-memory entries and Bluetooth TX-power
//! control over the generated analog-I²C vocabulary.
//!
//! Values that depend on the explicit PHY parameter snapshot are derived
//! here; the analog bus's whole transactions
//! ([`oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block`]) carry them.

#![forbid(unsafe_code)]

use super::{Address, analog_i2c};
use oer_portable_bus_byte_registers::FieldValue;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Request;

/// The byte `$address` as the analog bus routes it, built at compile time:
/// a byte of a block no host serves fails the build.
macro_rules! byte {
    ($address:expr) => {
        const {
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed($address) {
                Some(byte) => byte,
                None => panic!("a host serves the byte's block"),
            }
        }
    };
}
pub(super) use byte;

/// `$value` in `$field` on its routed byte, built at compile time: a field
/// of a block no host serves, or a value wider than its field, fails the
/// build.
macro_rules! field_value {
    ($field:expr, $value:expr) => {
        const {
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
                Some(field) => match field.place($value) {
                    Some(value) => value,
                    None => panic!("the constant fits its analog field"),
                },
                None => panic!("a host serves the field's block"),
            }
        }
    };
}
use analog_i2c::bbpll::rstb_div_adc::AdcRateConfiguration as AdcRate;
/// The BBPLL's ADC rate on its routed byte: its rates place without a refusal.
const ADC_RATE: oer_portable_bus_byte_registers::ByteField<Request, AdcRate> =
    match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(
        analog_i2c::bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION,
    ) {
        Some(field) => field,
        None => panic!("a host serves the BBPLL block"),
    };
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::i2c_ana_mst_mem::command_memory;

// SOURCE: BLOB_LIBPHY_PHY_SET_RATE_CLASS; opaque-blobray-phy.md, TXRF.
// Existing vendor initialization 0x08 selects class 1 with all other bits 0.
const TXRF_INITIAL_RATE_CLASS: u8 = analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS
    .place(analog_i2c::txrf::byte_0a_opaque::PhySetRateClass::ArgumentAtLeast8.code())
    .apply(0);

/// The Bluetooth TX-power high byte's bit 6 set, in place.
const BIT_6_SET: crate::radio::phy::i2c::Placed =
    match analog_i2c::bbtop::bluetooth_tx_power_high_0::BIT_6_OPAQUE.place(1) {
        Some(value) => value,
        None => panic!("one fits a bit"),
    };

/// Parameter facts needed to build the complete PHY-I²C command
/// memory. Offset-based names remain explicit because their electrical
/// meaning is not yet established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyI2cCommandMemoryInputs {
    parameter_18e: u8,
    parameter_e9: u8,
    parameter_ea: u8,
    parameter_ed: u8,
    parameter_ee: u8,
    parameter_f0: u8,
}

impl PhyI2cCommandMemoryInputs {
    pub const fn new(
        parameter_18e: u8,
        parameter_e9: u8,
        parameter_ea: u8,
        parameter_ed: u8,
        parameter_ee: u8,
        parameter_f0: u8,
    ) -> Self {
        Self {
            parameter_18e,
            parameter_e9,
            parameter_ea,
            parameter_ed,
            parameter_ee,
            parameter_f0,
        }
    }

    /// The command memory's entry of `slot`, in the order recovered from
    /// `libphy.a[phy_i2c.o]::phy_i2c_master_cmd_mem_init`: the vendor's
    /// fixed value, or one these inputs give. A slot is below the memory's
    /// count by its type, so the last arm is slot 44.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
    pub const fn command_memory_entry(
        self,
        slot: Index<{ command_memory::COUNT }>,
    ) -> (Address, u8) {
        use analog_i2c::{bbpll, bbtop, bias, rfpll, sdm, txrf};
        let Self {
            parameter_18e: p_18e,
            parameter_e9: p_e9,
            parameter_ea: p_ea,
            parameter_ed: p_ed,
            parameter_ee: p_ee,
            parameter_f0: p_f0,
        } = self;
        let (high_filter, low_filter) = filters(p_ed);
        let auxiliary = p_ee.wrapping_add(2);
        match slot.get() {
            0 => (bbtop::rf_close_control::ADDRESS, 0x07),
            1 => (txrf::byte_01_opaque::ADDRESS, 0x01),
            2 => (txrf::tx_capacitor_low::ADDRESS, 0x73),
            3 => (txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba),
            4 => (txrf::byte_04_opaque::ADDRESS, 0x88),
            5 => (txrf::byte_05_opaque::ADDRESS, 0x01),
            6 => (txrf::byte_06_opaque::ADDRESS, 0x11),
            7 => (txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd),
            8 => (txrf::byte_08_opaque::ADDRESS, 0xbf),
            9 => (txrf::byte_09_opaque::ADDRESS, 0x02),
            10 => (txrf::byte_0a_opaque::ADDRESS, TXRF_INITIAL_RATE_CLASS),
            11 => (txrf::byte_0b_opaque::ADDRESS, 0x04),
            12 => (txrf::byte_0c_opaque::ADDRESS, 0xa7),
            13 => (txrf::byte_0d_opaque::ADDRESS, 0x77),
            14 => (txrf::byte_0e_opaque::ADDRESS, 0xf4),
            15 => (txrf::rc_configuration_1::ADDRESS, 0x81),
            16 => (rfpll::restart_high::ADDRESS, 0x68),
            17 => (rfpll::dcode_ckgen_reset::ADDRESS, 0xa8),
            18 => (rfpll::capacitor_search_enable::ADDRESS, 0x44),
            19 => (rfpll::byte_0d_opaque::ADDRESS, 0x0a),
            20 => (rfpll::charge_pump_calibration_enable::ADDRESS, p_18e),
            21 => (rfpll::byte_15_opaque::ADDRESS, 0x08),
            22 => (bbpll::oc_ref_div::ADDRESS, 0x70),
            23 => (bbtop::rf_close_control::ADDRESS, 0x27),
            24 => (bbtop::byte_04_opaque::ADDRESS, p_e9),
            25 => (bbtop::byte_05_opaque::ADDRESS, p_e9),
            26 => (bbtop::byte_06_opaque::ADDRESS, p_ea),
            27 => (bbtop::byte_07_opaque::ADDRESS, p_ea),
            28 => (bbtop::byte_0c_opaque::ADDRESS, p_e9),
            29 => (bbtop::byte_0d_opaque::ADDRESS, p_e9),
            30 => (bbtop::byte_0e_opaque::ADDRESS, p_ea),
            31 => (bbtop::byte_0f_opaque::ADDRESS, p_ea),
            32 => (bbtop::byte_14_opaque::ADDRESS, high_filter),
            33 => (bbtop::byte_15_opaque::ADDRESS, high_filter),
            34 => (bbtop::byte_16_opaque::ADDRESS, low_filter),
            35 => (bbtop::byte_17_opaque::ADDRESS, p_ed),
            36 => (bbtop::byte_18_opaque::ADDRESS, auxiliary),
            37 => (bbtop::byte_19_opaque::ADDRESS, auxiliary),
            38 => (bbtop::byte_1c_opaque::ADDRESS, p_f0),
            39 => (bbtop::byte_1d_opaque::ADDRESS, p_f0),
            40 => (
                bbtop::bluetooth_tx_power_high_0::ADDRESS,
                BIT_6_SET.apply(p_f0),
            ),
            41 => (bbtop::bluetooth_tx_power_high_1::ADDRESS, p_f0),
            42 => (sdm::low::ADDRESS, 0x00),
            43 => (bias::i2c_bias_dreg_1p6::ADDRESS, 0xaf),
            _ => (bias::i2c_bias_dreg_1p1_pvt::ADDRESS, 0x7f),
        }
    }
}

/// The two filter bytes of a D-cap result: six above it and two below it, each held between
/// 2 and 0x3c. A sum past the byte's range is past 0x3c, and a difference below zero is below
/// 2, so the byte's own bounds change neither.
const fn filters(dcap: u8) -> (u8, u8) {
    const fn held(value: u8) -> u8 {
        match value {
            ..2 => 2,
            2..=0x3c => value,
            _ => 0x3c,
        }
    }
    (held(dcap.saturating_add(6)), held(dcap.saturating_sub(2)))
}

/// One of the two complete-ROM ADC-rate selections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyAdcRate {
    Low,
    High,
}

/// One step of a configuration operation on its routed byte: a byte read
/// whose value the vendor's leaf discards, a byte written whole, or a field
/// written with every other lane of its byte kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoutedCommand {
    Read(Request),
    Write(Request, u8),
    Modify(FieldValue<Request>),
}

const fn bias_register_command(index: u8) -> Option<(Request, u8)> {
    match index {
        0 => Some((byte!(analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS), 0xaf)),
        1 => Some((
            byte!(analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS),
            0x7f,
        )),
        _ => None,
    }
}

/// Parameter facts consumed by the complete filter-DCAP operation.
///
/// Offset-based names remain explicit because the electrical meaning of these
/// retained vendor parameters is not yet established. Analog-register
/// identities and value encodings stay in this module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFilterDcapInputs {
    parameter_e9: u8,
    parameter_ea: u8,
    parameter_ed: u8,
    parameter_ee: u8,
    parameter_f0: u8,
}

impl PhyFilterDcapInputs {
    pub const fn new(
        parameter_e9: u8,
        parameter_ea: u8,
        parameter_ed: u8,
        parameter_ee: u8,
        parameter_f0: u8,
    ) -> Self {
        Self {
            parameter_e9,
            parameter_ea,
            parameter_ed,
            parameter_ee,
            parameter_f0,
        }
    }

    const fn command(self, index: u8) -> Option<(Request, u8)> {
        let (high_filter, low_filter) = filters(self.parameter_ed);
        match index {
            0 => Some((
                byte!(analog_i2c::bbtop::byte_14_opaque::ADDRESS),
                high_filter,
            )),
            1 => Some((
                byte!(analog_i2c::bbtop::byte_15_opaque::ADDRESS),
                high_filter,
            )),
            2 => Some((
                byte!(analog_i2c::bbtop::byte_16_opaque::ADDRESS),
                low_filter,
            )),
            3 => Some((
                byte!(analog_i2c::bbtop::byte_17_opaque::ADDRESS),
                self.parameter_ed,
            )),
            4 => Some((
                byte!(analog_i2c::bbtop::byte_18_opaque::ADDRESS),
                self.parameter_ee,
            )),
            5 => Some((
                byte!(analog_i2c::bbtop::byte_19_opaque::ADDRESS),
                self.parameter_ee,
            )),
            6 => Some((
                byte!(analog_i2c::bbtop::byte_1c_opaque::ADDRESS),
                self.parameter_f0,
            )),
            7 => Some((
                byte!(analog_i2c::bbtop::byte_1d_opaque::ADDRESS),
                self.parameter_f0,
            )),
            8 => Some((
                byte!(analog_i2c::bbtop::bluetooth_tx_power_high_0::ADDRESS),
                BIT_6_SET.apply(self.parameter_f0),
            )),
            9 => Some((
                byte!(analog_i2c::bbtop::bluetooth_tx_power_high_1::ADDRESS),
                self.parameter_f0,
            )),
            10 => Some((
                byte!(analog_i2c::bbtop::byte_04_opaque::ADDRESS),
                self.parameter_e9,
            )),
            11 => Some((
                byte!(analog_i2c::bbtop::byte_05_opaque::ADDRESS),
                self.parameter_e9,
            )),
            12 => Some((
                byte!(analog_i2c::bbtop::byte_06_opaque::ADDRESS),
                self.parameter_ea,
            )),
            13 => Some((
                byte!(analog_i2c::bbtop::byte_07_opaque::ADDRESS),
                self.parameter_ea,
            )),
            14 => Some((
                byte!(analog_i2c::bbtop::byte_0c_opaque::ADDRESS),
                self.parameter_e9,
            )),
            15 => Some((
                byte!(analog_i2c::bbtop::byte_0d_opaque::ADDRESS),
                self.parameter_e9,
            )),
            16 => Some((
                byte!(analog_i2c::bbtop::byte_0e_opaque::ADDRESS),
                self.parameter_ea,
            )),
            17 => Some((
                byte!(analog_i2c::bbtop::byte_0f_opaque::ADDRESS),
                self.parameter_ea,
            )),
            _ => None,
        }
    }
}

/// Dynamic facts consumed by the first complete PHY-I²C initialization stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyI2cInitializationStageOneInputs {
    parameter_18e: u8,
    parameter_ee: u8,
}

impl PhyI2cInitializationStageOneInputs {
    pub const fn new(parameter_18e: u8, parameter_ee: u8) -> Self {
        Self {
            parameter_18e,
            parameter_ee,
        }
    }

    const fn command(self, index: u8) -> Option<(Request, u8)> {
        let parameter_ee_plus_two = self.parameter_ee.wrapping_add(2);
        match index {
            0 => Some((byte!(analog_i2c::txrf::byte_01_opaque::ADDRESS), 0x01)),
            1 => Some((byte!(analog_i2c::txrf::tx_capacitor_low::ADDRESS), 0x73)),
            2 => Some((
                byte!(analog_i2c::txrf::wifi_tx_temperature_tracking_0::ADDRESS),
                0xba,
            )),
            3 => Some((byte!(analog_i2c::txrf::byte_04_opaque::ADDRESS), 0x88)),
            4 => Some((byte!(analog_i2c::txrf::byte_0e_opaque::ADDRESS), 0xf4)),
            5 => Some((byte!(analog_i2c::txrf::byte_09_opaque::ADDRESS), 0x02)),
            6 => Some((
                byte!(analog_i2c::txrf::wifi_tx_temperature_tracking_1::ADDRESS),
                0xfd,
            )),
            7 => Some((byte!(analog_i2c::txrf::byte_08_opaque::ADDRESS), 0xbf)),
            8 => Some((byte!(analog_i2c::txrf::byte_05_opaque::ADDRESS), 0x01)),
            9 => Some((byte!(analog_i2c::txrf::byte_06_opaque::ADDRESS), 0x11)),
            10 => Some((byte!(analog_i2c::txrf::byte_0c_opaque::ADDRESS), 0xa7)),
            11 => Some((byte!(analog_i2c::txrf::byte_0d_opaque::ADDRESS), 0x77)),
            12 => Some((
                byte!(analog_i2c::txrf::byte_0a_opaque::ADDRESS),
                TXRF_INITIAL_RATE_CLASS,
            )),
            13 => Some((byte!(analog_i2c::txrf::byte_0b_opaque::ADDRESS), 0x04)),
            14 => Some((byte!(analog_i2c::txrf::rc_configuration_1::ADDRESS), 0x81)),
            15 => Some((byte!(analog_i2c::rfpll::restart_high::ADDRESS), 0x68)),
            16 => Some((byte!(analog_i2c::rfpll::dcode_ckgen_reset::ADDRESS), 0xa8)),
            17 => Some((
                byte!(analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS),
                self.parameter_18e,
            )),
            18 => Some((
                byte!(analog_i2c::rfpll::capacitor_search_enable::ADDRESS),
                0x44,
            )),
            19 => Some((byte!(analog_i2c::rfpll::byte_15_opaque::ADDRESS), 0x08)),
            20 => Some((byte!(analog_i2c::sdm::low::ADDRESS), 0x00)),
            21 => Some((byte!(analog_i2c::rfpll::byte_0d_opaque::ADDRESS), 0x0a)),
            22 => Some((byte!(analog_i2c::bbtop::rf_close_control::ADDRESS), 0x27)),
            23 => Some((byte!(analog_i2c::bbpll::oc_ref_div::ADDRESS), 0x70)),
            24 => Some((
                byte!(analog_i2c::bbtop::byte_18_opaque::ADDRESS),
                parameter_ee_plus_two,
            )),
            25 => Some((
                byte!(analog_i2c::bbtop::byte_19_opaque::ADDRESS),
                parameter_ee_plus_two,
            )),
            _ => None,
        }
    }
}

/// One complete PHY-I²C configuration operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyI2cConfigurationOperation {
    ConfigureAdcRate(PhyAdcRate),
    BiasRegisters,
    /// Clear the reviewed BBPLL calibration field and consume the vendor's
    /// final readback without exposing its register image.
    EnableBbpllCalibration,
    FilterDcap(PhyFilterDcapInputs),
    InitializationStageOne(PhyI2cInitializationStageOneInputs),
    RcCalibrationSettings,
    Sar2Initialization,
}

impl PhyI2cConfigurationOperation {
    /// The command at `index` on its routed byte, or `None` after the last:
    /// every byte and field value is built at compile time.
    pub const fn command(self, index: u8) -> Option<RoutedCommand> {
        let write = match self {
            Self::ConfigureAdcRate(PhyAdcRate::Low) => {
                return match index {
                    0 => Some(RoutedCommand::Modify(ADC_RATE.place(AdcRate::Low.code()))),
                    _ => None,
                };
            }
            Self::ConfigureAdcRate(PhyAdcRate::High) => {
                return match index {
                    0 => Some(RoutedCommand::Modify(ADC_RATE.place(AdcRate::High.code()))),
                    _ => None,
                };
            }
            Self::BiasRegisters => bias_register_command(index),
            Self::EnableBbpllCalibration => {
                return match index {
                    // The vendor clears the field: code 0, the model's `High`.
                    0 => Some(RoutedCommand::Modify(ADC_RATE.place(AdcRate::High.code()))),
                    1 => Some(RoutedCommand::Read(byte!(
                        analog_i2c::bbpll::rstb_div_adc::ADDRESS
                    ))),
                    _ => None,
                };
            }
            Self::FilterDcap(inputs) => inputs.command(index),
            Self::InitializationStageOne(inputs) => inputs.command(index),
            Self::RcCalibrationSettings => {
                return match index {
                    0 => Some(RoutedCommand::Modify(field_value!(
                        analog_i2c::txrf::rc_configuration_0::RC_CONFIGURATION_0,
                        3
                    ))),
                    1 => Some(RoutedCommand::Modify(field_value!(
                        analog_i2c::txrf::rc_configuration_1::RC_CONFIGURATION_1,
                        1
                    ))),
                    2 => Some(RoutedCommand::Modify(field_value!(
                        analog_i2c::txrf::rc_calibration_enable::RC_CONFIGURATION_2,
                        9
                    ))),
                    _ => None,
                };
            }
            Self::Sar2Initialization => {
                return match index {
                    0 => Some(RoutedCommand::Modify(field_value!(
                        analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR,
                        0x05
                    ))),
                    1 => Some(RoutedCommand::Write(
                        byte!(analog_i2c::saradc::adc_sar2_initial_code_low_addr::ADDRESS),
                        0x78,
                    )),
                    _ => None,
                };
            }
        };
        match write {
            Some((byte, value)) => Some(RoutedCommand::Write(byte, value)),
            None => None,
        }
    }
}

/// One of the four Bluetooth TX-power analog-control byte registers.
///
/// The same block-0x67 registers carry the filter-DCAP parameter `0xf0`.
/// SOURCE(esp32s31): `librftest.a[phy_test.o]::phy_test_filter_band_set`
/// writes parameter byte `0xef` or `0xf0` to both `Low0` and `Low1`
/// depending on its selector, so these two registers also select a filter
/// band; which band each value selects is not established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlRegister {
    Low0,
    Low1,
    High0,
    High1,
}

impl BluetoothTxPowerControlRegister {
    pub const fn address(self) -> Address {
        match self {
            Self::Low0 => analog_i2c::bbtop::byte_1c_opaque::ADDRESS,
            Self::Low1 => analog_i2c::bbtop::byte_1d_opaque::ADDRESS,
            Self::High0 => analog_i2c::bbtop::bluetooth_tx_power_high_0::ADDRESS,
            Self::High1 => analog_i2c::bbtop::bluetooth_tx_power_high_1::ADDRESS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_initial_rate_class_preserves_the_vendor_byte() {
        assert_eq!(TXRF_INITIAL_RATE_CLASS, 0x08);
        let row = Index::every()
            .map(|slot| PhyI2cCommandMemoryInputs::new(0, 0, 0, 0, 0, 0).command_memory_entry(slot))
            .find(|(address, _)| *address == analog_i2c::txrf::byte_0a_opaque::ADDRESS)
            .expect("initialization includes the TXRF class byte");
        assert_eq!(row.1, 0x08);
        assert_eq!(
            PhyI2cInitializationStageOneInputs::new(0, 0).command(12),
            Some((byte!(analog_i2c::txrf::byte_0a_opaque::ADDRESS), 0x08)),
        );
    }
}
