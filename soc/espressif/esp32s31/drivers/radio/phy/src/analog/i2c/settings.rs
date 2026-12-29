//! What the PHY's analog bytes are set to, each written once, and the vendor's lists of them: data,
//! with no order of calls and no wait. The sequences that write a list are [`super::procedure`]'s.
//!
//! A byte's setting is a row, its address and what it holds: a constant, or a value that the cold
//! calibration found. A list is the rows of one vendor's function in its order. Two rows of two lists
//! hold another value than their byte's setting, and say why.

use super::{Byte, FilterCodes, PhyRfInitParameterSnapshot, analog_i2c};
use analog_i2c::{Address, bbpll, bbtop, bias, rfpll, sdm, txrf};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::ParallelPair;

/// A byte and what it holds: a constant alone (`u8`), a value of the filters' codes alone
/// ([`FilterValue`]), or any [`Value`].
#[derive(Clone, Copy)]
pub(super) struct Setting<V = Value> {
    byte: Byte,
    value: V,
}

/// What a byte holds.
#[derive(Clone, Copy)]
pub(super) enum Value {
    Fixed(u8),
    Filter(FilterValue),
    /// The RFPLL's charge-pump byte.
    ChargePump,
}

/// What a byte holds that is made of the filters' codes.
#[derive(Clone, Copy)]
pub(super) enum FilterValue {
    Primary20,
    Primary40,
    /// `auxiliary_36` and six more, within [`FILTER_LEAST`] and [`FILTER_MOST`].
    HighFilter,
    /// `auxiliary_36` less two, within the same bounds.
    LowFilter,
    Auxiliary36,
    Auxiliary40,
    Auxiliary40PlusTwo,
    Auxiliary32,
    Auxiliary32WithBit6,
}

const FILTER_LEAST: u8 = 2;
const FILTER_MOST: u8 = 0x3c;

/// The Bluetooth TX-power high byte's bit 6 set, in place.
const BIT_6_SET: analog_i2c::Placed =
    placed!(bbtop::bluetooth_tx_filter_capacitor_2::BIT_6_OPAQUE, 1);

impl FilterValue {
    /// The byte. A sum past the byte's range is past the filters' greatest, and a difference below
    /// zero below their least, so the byte's own bounds change neither.
    const fn of(self, codes: FilterCodes) -> u8 {
        const fn held(value: u8) -> u8 {
            if value < FILTER_LEAST {
                FILTER_LEAST
            } else if value > FILTER_MOST {
                FILTER_MOST
            } else {
                value
            }
        }
        match self {
            Self::Primary20 => codes.primary_20.get(),
            Self::Primary40 => codes.primary_40.get(),
            Self::HighFilter => held(codes.auxiliary_36.get().saturating_add(6)),
            Self::LowFilter => held(codes.auxiliary_36.get().saturating_sub(2)),
            Self::Auxiliary36 => codes.auxiliary_36.get(),
            Self::Auxiliary40 => codes.auxiliary_40.get(),
            Self::Auxiliary40PlusTwo => codes.auxiliary_40.get().wrapping_add(2),
            Self::Auxiliary32 => codes.auxiliary_32.get(),
            Self::Auxiliary32WithBit6 => BIT_6_SET.apply(codes.auxiliary_32.get()),
        }
    }
}

impl Setting<u8> {
    /// The byte and its value.
    pub(super) const fn held(self) -> (Byte, u8) {
        (self.byte, self.value)
    }

    const fn any(self) -> Setting {
        Setting {
            byte: self.byte,
            value: Value::Fixed(self.value),
        }
    }
}

impl Setting<FilterValue> {
    /// The byte and its value by `codes`.
    pub(super) const fn held(self, codes: FilterCodes) -> (Byte, u8) {
        (self.byte, self.value.of(codes))
    }

    const fn any(self) -> Setting {
        Setting {
            byte: self.byte,
            value: Value::Filter(self.value),
        }
    }
}

impl Setting {
    /// The byte and its value by `parameters`.
    pub(super) const fn held(self, parameters: PhyRfInitParameterSnapshot) -> (Byte, u8) {
        let value = match self.value {
            Value::Fixed(value) => value,
            Value::Filter(value) => value.of(parameters.filter_dcap()),
            Value::ChargePump => parameters.charge_pump().get(),
        };
        (self.byte, value)
    }

    /// The byte's address and its value by `parameters`.
    const fn placed(self, parameters: PhyRfInitParameterSnapshot) -> (Address, u8) {
        let (byte, value) = self.held(parameters);
        (byte.address(), value)
    }
}

/// `$value` in the byte `$register`.
macro_rules! setting {
    ($register:path, $value:expr) => {{
        use $register as register;
        Setting {
            byte: routed_byte!(register::ADDRESS),
            value: $value,
        }
    }};
}

// Each byte's setting. SOURCE: BLOB_LIBPHY_PHY_I2C, ROM_REV0_PHY_I2C and
// BLOB_LIBPHY_PHY_I2C_INIT2_20260907: every list below that has the byte gives it this value, but
// where a row beside it says otherwise.

const BBPLL_OC_REF_DIV: Setting = setting!(bbpll::oc_ref_div, Value::Fixed(0x70));

const BIAS_1P6: Setting<u8> = setting!(bias::i2c_bias_dreg_1p6, 0xaf);
const BIAS_1P1_PVT: Setting<u8> = setting!(bias::i2c_bias_dreg_1p1_pvt, 0x7f);

const SDM_LOW: Setting = setting!(sdm::low, Value::Fixed(0x00));

const RFPLL_RESTART_HIGH: Setting = setting!(rfpll::restart_high, Value::Fixed(0x68));
const RFPLL_DCODE_CKGEN_RESET: Setting = setting!(rfpll::dcode_ckgen_reset, Value::Fixed(0xa8));
const RFPLL_CAPACITOR_SEARCH: Setting =
    setting!(rfpll::capacitor_search_enable, Value::Fixed(0x44));
const RFPLL_0D: Setting = setting!(rfpll::byte_0d_opaque, Value::Fixed(0x0a));
const RFPLL_CHARGE_PUMP: Setting =
    setting!(rfpll::charge_pump_calibration_enable, Value::ChargePump);
const RFPLL_15: Setting = setting!(rfpll::byte_15_opaque, Value::Fixed(0x08));

const TXRF_01: Setting = setting!(txrf::byte_01_opaque, Value::Fixed(0x01));
const TXRF_STAGE_CAPACITORS: Setting = setting!(txrf::tx_stage_capacitors, Value::Fixed(0x73));
const TXRF_TEMPERATURE_TRACKING_0: Setting =
    setting!(txrf::wifi_tx_temperature_tracking_0, Value::Fixed(0xba));
const TXRF_04: Setting = setting!(txrf::byte_04_opaque, Value::Fixed(0x88));
const TXRF_05: Setting = setting!(txrf::byte_05_opaque, Value::Fixed(0x01));
const TXRF_06: Setting = setting!(txrf::byte_06_opaque, Value::Fixed(0x11));
const TXRF_TEMPERATURE_TRACKING_1: Setting =
    setting!(txrf::wifi_tx_temperature_tracking_1, Value::Fixed(0xfd));
const TXRF_08: Setting = setting!(txrf::byte_08_opaque, Value::Fixed(0xbf));
const TXRF_09: Setting = setting!(txrf::byte_09_opaque, Value::Fixed(0x02));
/// Class 1, every other bit 0.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RATE_CLASS; opaque-blobray-phy.md, TXRF.
const TXRF_RATE_CLASS: Setting = setting!(
    txrf::byte_0a_opaque,
    Value::Fixed(
        txrf::byte_0a_opaque::PHY_SET_RATE_CLASS
            .place(txrf::byte_0a_opaque::PhySetRateClass::ArgumentAtLeast8.code())
            .apply(0)
    )
);
const TXRF_0B: Setting = setting!(txrf::byte_0b_opaque, Value::Fixed(0x04));
const TXRF_0C: Setting = setting!(txrf::byte_0c_opaque, Value::Fixed(0xa7));
const TXRF_0D: Setting = setting!(txrf::byte_0d_opaque, Value::Fixed(0x77));
const TXRF_0E: Setting = setting!(txrf::byte_0e_opaque, Value::Fixed(0xf4));
const TXRF_RC_1: Setting = setting!(txrf::rc_configuration_1, Value::Fixed(0x81));

/// The byte that closes the RF, as `phy_xpd_rf_new` writes it at a close.
///
/// SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907.
pub(crate) const RF_CLOSED: u8 = 0x07;
const BBTOP_RF_OPEN: Setting = setting!(bbtop::rf_close_control, Value::Fixed(0x27));
/// The command memory's slot 0 closes the RF and its slot 23 opens it, so the one byte has two rows
/// there, and every other list writes the open one. That the hardware runs the memory from slot 0 at
/// a close is not established: the values are the vendor's.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
const BBTOP_RF_CLOSED: Setting = setting!(bbtop::rf_close_control, Value::Fixed(RF_CLOSED));

const BBTOP_04: Setting<FilterValue> =
    setting!(bbtop::wifi_filter_capacitor_0, FilterValue::Primary20);
const BBTOP_05: Setting<FilterValue> =
    setting!(bbtop::wifi_filter_capacitor_1, FilterValue::Primary20);
const BBTOP_06: Setting<FilterValue> =
    setting!(bbtop::wifi_filter_capacitor_2, FilterValue::Primary40);
const BBTOP_07: Setting<FilterValue> =
    setting!(bbtop::wifi_filter_capacitor_3, FilterValue::Primary40);
const BBTOP_0C: Setting<FilterValue> =
    setting!(bbtop::wifi_tx_filter_capacitor_0, FilterValue::Primary20);
const BBTOP_0D: Setting<FilterValue> =
    setting!(bbtop::wifi_tx_filter_capacitor_1, FilterValue::Primary20);
const BBTOP_0E: Setting<FilterValue> =
    setting!(bbtop::wifi_tx_filter_capacitor_2, FilterValue::Primary40);
const BBTOP_0F: Setting<FilterValue> =
    setting!(bbtop::wifi_tx_filter_capacitor_3, FilterValue::Primary40);
const BBTOP_14: Setting<FilterValue> =
    setting!(bbtop::bluetooth_filter_capacitor_0, FilterValue::HighFilter);
const BBTOP_15: Setting<FilterValue> =
    setting!(bbtop::bluetooth_filter_capacitor_1, FilterValue::HighFilter);
const BBTOP_16: Setting<FilterValue> =
    setting!(bbtop::bluetooth_filter_capacitor_2, FilterValue::LowFilter);
const BBTOP_17: Setting<FilterValue> = setting!(
    bbtop::bluetooth_filter_capacitor_3,
    FilterValue::Auxiliary36
);
const BBTOP_18: Setting<FilterValue> = setting!(
    bbtop::bluetooth_filter_capacitor_4,
    FilterValue::Auxiliary40PlusTwo
);
const BBTOP_19: Setting<FilterValue> = setting!(
    bbtop::bluetooth_filter_capacitor_5,
    FilterValue::Auxiliary40PlusTwo
);
/// `auxiliary_40` as it is, in [`FILTERS`] alone: rev0 ROM `phy_filter_dcap_set` writes the byte of the
/// parameters unchanged, and each of the other lists, libphy's, adds two to it.
const BBTOP_18_AS_CALIBRATED: Setting<FilterValue> = setting!(
    bbtop::bluetooth_filter_capacitor_4,
    FilterValue::Auxiliary40
);
const BBTOP_19_AS_CALIBRATED: Setting<FilterValue> = setting!(
    bbtop::bluetooth_filter_capacitor_5,
    FilterValue::Auxiliary40
);
const BBTOP_1C: Setting<FilterValue> = setting!(
    bbtop::bluetooth_tx_filter_capacitor_0,
    FilterValue::Auxiliary32
);
const BBTOP_1D: Setting<FilterValue> = setting!(
    bbtop::bluetooth_tx_filter_capacitor_1,
    FilterValue::Auxiliary32
);
const BBTOP_BLUETOOTH_HIGH_0: Setting<FilterValue> = setting!(
    bbtop::bluetooth_tx_filter_capacitor_2,
    FilterValue::Auxiliary32WithBit6
);
const BBTOP_BLUETOOTH_HIGH_1: Setting<FilterValue> = setting!(
    bbtop::bluetooth_tx_filter_capacitor_3,
    FilterValue::Auxiliary32
);

/// The two bias bytes.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C.
pub(super) const BIAS: [Setting<u8>; 2] = [BIAS_1P6, BIAS_1P1_PVT];

/// Rev0 ROM `phy_filter_dcap_set`.
///
/// SOURCE: ROM_REV0_PHY_I2C.
pub(super) const FILTERS: [Setting<FilterValue>; 18] = [
    BBTOP_14,
    BBTOP_15,
    BBTOP_16,
    BBTOP_17,
    // REDUNDANT: `auxiliary_40` written to BBTOP 0x18 and 0x19, which `phy_i2c_init1` writes again
    // with two more. The one caller, libphy `phy_rf_init`, runs the two one after the other with a
    // read of the charge pump's byte between them (`cargo vendor-run registration` holds the order;
    // [`STAGE_ONE`] ends with both bytes), and nothing reads either byte there. Not known: whether
    // the first value acts on the filters while it stands, for no run left the write out; so it
    // stays.
    BBTOP_18_AS_CALIBRATED,
    BBTOP_19_AS_CALIBRATED,
    BBTOP_1C,
    BBTOP_1D,
    BBTOP_BLUETOOTH_HIGH_0,
    BBTOP_BLUETOOTH_HIGH_1,
    BBTOP_04,
    BBTOP_05,
    BBTOP_06,
    BBTOP_07,
    BBTOP_0C,
    BBTOP_0D,
    BBTOP_0E,
    BBTOP_0F,
];

/// `phy_i2c_init1`, a registration's first stage.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C.
pub(super) const STAGE_ONE: [Setting; 26] = [
    TXRF_01,
    TXRF_STAGE_CAPACITORS,
    TXRF_TEMPERATURE_TRACKING_0,
    TXRF_04,
    TXRF_0E,
    TXRF_09,
    TXRF_TEMPERATURE_TRACKING_1,
    TXRF_08,
    TXRF_05,
    TXRF_06,
    TXRF_0C,
    TXRF_0D,
    TXRF_RATE_CLASS,
    TXRF_0B,
    TXRF_RC_1,
    RFPLL_RESTART_HIGH,
    RFPLL_DCODE_CKGEN_RESET,
    RFPLL_CHARGE_PUMP,
    RFPLL_CAPACITOR_SEARCH,
    RFPLL_15,
    SDM_LOW,
    RFPLL_0D,
    BBTOP_RF_OPEN,
    BBPLL_OC_REF_DIV,
    BBTOP_18.any(),
    BBTOP_19.any(),
];

/// A pair of the retained wake's stage two, in the vendor's order.
pub(crate) type StageTwoPair = Index<22>;

/// `phy_i2c_init2`, the retained wake's stage two: host 0's byte and host 1's of each pair.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C_INIT2_20260907.
const STAGE_TWO: [(Setting, Setting); 22] = [
    (TXRF_STAGE_CAPACITORS, BBTOP_RF_OPEN),
    (TXRF_TEMPERATURE_TRACKING_0, BBTOP_14.any()),
    (TXRF_04, BBTOP_15.any()),
    (TXRF_0E, BBTOP_16.any()),
    (TXRF_09, BBTOP_17.any()),
    (TXRF_TEMPERATURE_TRACKING_1, BBTOP_18.any()),
    (TXRF_08, BBTOP_19.any()),
    (TXRF_05, BBTOP_1C.any()),
    (TXRF_06, BBTOP_1D.any()),
    (TXRF_0C, BBTOP_BLUETOOTH_HIGH_0.any()),
    (TXRF_0D, BBTOP_BLUETOOTH_HIGH_1.any()),
    (TXRF_RATE_CLASS, BBTOP_04.any()),
    (TXRF_0B, BBTOP_05.any()),
    (TXRF_RC_1, BBTOP_06.any()),
    (TXRF_01, BBTOP_07.any()),
    (RFPLL_RESTART_HIGH, BBTOP_0C.any()),
    (RFPLL_DCODE_CKGEN_RESET, BBTOP_0D.any()),
    (RFPLL_CHARGE_PUMP, BBTOP_0E.any()),
    (RFPLL_CAPACITOR_SEARCH, BBTOP_0F.any()),
    (RFPLL_0D, SDM_LOW),
    (RFPLL_15, SDM_LOW),
    (BBPLL_OC_REF_DIV, SDM_LOW),
];

/// `phy_i2c_master_cmd_mem_init`, the master's command memory by its slots.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C.
const COMMAND_MEMORY: [Setting; 45] = [
    BBTOP_RF_CLOSED,
    TXRF_01,
    TXRF_STAGE_CAPACITORS,
    TXRF_TEMPERATURE_TRACKING_0,
    TXRF_04,
    TXRF_05,
    TXRF_06,
    TXRF_TEMPERATURE_TRACKING_1,
    TXRF_08,
    TXRF_09,
    TXRF_RATE_CLASS,
    TXRF_0B,
    TXRF_0C,
    TXRF_0D,
    TXRF_0E,
    TXRF_RC_1,
    RFPLL_RESTART_HIGH,
    RFPLL_DCODE_CKGEN_RESET,
    RFPLL_CAPACITOR_SEARCH,
    RFPLL_0D,
    RFPLL_CHARGE_PUMP,
    RFPLL_15,
    BBPLL_OC_REF_DIV,
    BBTOP_RF_OPEN,
    BBTOP_04.any(),
    BBTOP_05.any(),
    BBTOP_06.any(),
    BBTOP_07.any(),
    BBTOP_0C.any(),
    BBTOP_0D.any(),
    BBTOP_0E.any(),
    BBTOP_0F.any(),
    BBTOP_14.any(),
    BBTOP_15.any(),
    BBTOP_16.any(),
    BBTOP_17.any(),
    BBTOP_18.any(),
    BBTOP_19.any(),
    BBTOP_1C.any(),
    BBTOP_1D.any(),
    BBTOP_BLUETOOTH_HIGH_0.any(),
    BBTOP_BLUETOOTH_HIGH_1.any(),
    SDM_LOW,
    BIAS_1P6.any(),
    BIAS_1P1_PVT.any(),
];

impl PhyRfInitParameterSnapshot {
    /// The retained wake's stage-two pair at `index`.
    pub(crate) fn initialization_stage_two_pair(self, index: StageTwoPair) -> ParallelPair {
        let (first, second) = index.read(&STAGE_TWO);
        ParallelPair {
            host_0: first.placed(self),
            host_1: second.placed(self),
        }
    }

    /// The command memory's entry of `slot`.
    pub(crate) fn command_memory_entry(self, slot: Index<45>) -> (Address, u8) {
        slot.read(&COMMAND_MEMORY).placed(self)
    }
}

#[cfg(test)]
mod tests;
