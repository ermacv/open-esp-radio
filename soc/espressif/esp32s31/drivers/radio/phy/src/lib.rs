#![no_std]
#![forbid(unsafe_code)]
// A forgotten owner never releases what it holds, such as a modem clock lease,
// so radio ownership must end in `Drop`.

//! Source-only ESP32-S31 shared RF/PHY ownership frontier.
//!
//! This crate turns a cold radio owner into a registered calibration epoch,
//! tracks it, and closes RF while the registration stays. It deliberately has no dependency on
//! `esp-wifi-sys`, vendor archives, or a radio/Wi-Fi ROM ABI. The PAC's partition comes
//! from the HAL, and [`registers`] is made of it; protocol roles and executors
//! live above this layer.
//!
//! Start with [`PhyConfig`] and the registration state machine. The PHY has
//! one owner ([`Phy`], the guard a registration gives over [`PhyPlace`]):
//! the place holds the PHY's state, which a registration fills, and RF's.
//!
//! # Ownership and cancellation
//!
//! Registration, tracking, RF close, and retained wake are hardware
//! transactions. A failure returns its leaf cause and leaves RF out
//! ([`Rf::Out`]), as a future let go before its end does: no operation is
//! offered, and the PHY goes down when its guard ends. A failed registration
//! takes the PHY down at once: the guard is in it. A calibration that
//! changes a field the registration set is a level whose take-down writes
//! the registration's value back.
//!
//! Timing types identify raw ticks, microseconds, or absolute deadlines at
//! their owning API. The chip Wi-Fi and Bluetooth drivers are the
//! real target consumers; host tests exercise the procedures without
//! claiming RF readiness.

#[cfg(test)]
extern crate std;

/// `$value` placed in the analog field `$field`, checked at build: a value
/// that does not fit the field refuses to compile.
macro_rules! placed {
    ($field:expr, $value:expr) => {
        const {
            match $field.place($value) {
                Some(value) => value,
                None => panic!("the constant fits its analog field"),
            }
        }
    };
}

/// `$value` in `$field` on its routed byte, built at compile time: a field
/// of a block no host serves, or a value wider than its field, fails the
/// build.
macro_rules! routed {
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

/// `$value` of its field's dictionary on the field's routed byte, built at
/// compile time: it fits its field, so only a field of a block no host
/// serves fails the build.
macro_rules! routed_value {
    ($field:expr, $value:expr) => {
        const {
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
                Some(field) => field.place($value.code()),
                None => panic!("a host serves the field's block"),
            }
        }
    };
}

/// The byte `$address` as the analog bus routes it, built at compile time:
/// a byte of a block no host serves fails the build.
macro_rules! routed_byte {
    ($address:expr) => {
        const {
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed($address) {
                Some(byte) => byte,
                None => panic!("a host serves the byte's block"),
            }
        }
    };
}

/// `$field` on its routed byte, built at compile time: a field of a block
/// no host serves fails the build.
macro_rules! routed_field {
    ($field:expr) => {
        const {
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
                Some(field) => field,
                None => panic!("a host serves the field's block"),
            }
        }
    };
}

#[cfg(any(test, feature = "test-support"))]
pub mod hooked;
pub mod places;
pub mod registers;
/// TRIAL, no request: a build with `OER_MARKS_OUT` has none of the vendor's steps of the marks 8, 9 and 12
/// of `HW_S31_PHY_MARKS_20261223`, and its `VENDOR_ORDER` turned.
pub(crate) const MARKS_OUT: bool = option_env!("OER_MARKS_OUT").is_some();

mod target_port;
pub mod wait;

mod analog;
mod calibration;
mod channel;
mod hardware;

mod rx;
mod scope;
pub mod state;
pub mod tracking;
mod tx;
pub mod wake;

mod division;
pub mod fault;
pub mod owner;
pub mod record;

mod size_limits;

#[cfg(test)]
mod journal_runs;

// The procedures a reader outside the crate runs against the vendor's own
// (`tools/vendor/run`), each opened by the comparison that runs
// it. Each takes `&mut impl SharedPhyContext`, which only the holder of the
// PHY's state right (or `hooked` in a test) is lent.
pub use analog::crystal_duty::{FIRST_PASS, crystal_duty};
pub use analog::dcode::dcode;
pub use analog::frequency::{PhyChannelFrequencyInitRequest, channel_frequency_init};
pub use analog::i2c::{SdmStability, open_i2c_power, open_i2c_xpd};
pub use analog::pbus::ForceTxRxDepth;
pub use analog::pbus::memory::pbus_memory;
pub use analog::pbus::pbus_clear;
pub use calibration::estimator::{Readiness, WholeDb, Window, start_estimate};
pub use hardware::ToneSelector;
pub use rx::dc_offset::ControlCleared;
pub use rx::gain::{PhyRxGainInitParameters, rx_gain_unless_busy};
pub use scope::{Level, within};
pub use state::{
    Channel14Mic, PhyCalibrationSnapshot, PhyCommonCalibration, PhyConfig, PhyState,
    PhyWifiCalibration,
};
pub use target_port::bluetooth::BluetoothTxPowerLevel;
pub use target_port::calibration::TxDcPwdetFields;
pub use target_port::channel::channel;
pub use target_port::known_values::known_values;
pub use target_port::pass::{measure, pass};
pub use target_port::tracking::{calibration, disable_hardware_frequency, rfpll, tx_power};
pub use target_port::{NoopPhyObserver, PhyGrantProtectPort, PhyObserver};
pub use target_port::{Phy, PhyPlace, PhyTakeDown, Rf, RfClosed, RfOpen, Written, register};
pub use target_port::{
    execute_rf_close_with_hal, execute_rf_wake_with_hal, observe_temperature_with_hal,
    power_off_rf, register_state,
};
pub use tx::calibration::{
    PhyTxCalibrationParameters, ToneAttenuation, TxCapacitance, TxCapacitances,
};
pub use tx::dc_offset::{
    PhyTxDcMode, PowerDetectorRow, TransmitDcCode, TransmitDcPoints, TxDc, tx_dc,
};
pub use tx::dc_power_detector::{Component, PhyTxDcPwdetSearchRequest, tx_dc_pwdet_search};
pub use tx::gain::GainAdjustment;
pub use tx::iq::{PhyTxIqCalibrationRequest, PhyTxIqCalibrationVariant, tx_iq_calibration};
pub use tx::power::{CurveCorrections, GainCurve, PhyTxTargetPowerProfile};
pub use tx::power_detector::{ReferenceCodes, pwdet};
pub use tx::sar::{Unwatched, start_conversion};
pub use {
    analog::{
        crystal_duty::{CrystalDuties, CrystalDuty},
        dcode::{ChannelDcodes, DcodePair, Dcodes},
        i2c::{ChargePumpByte, FilterCode, FilterCodes, RcResult},
        rfpll::{TableFrequency, await_frequency, switch_synthesizer},
        temperature::{PhyTemperatureOutcome, selected_from},
    },
    channel::{ChannelNumber, ChannelRequest, REGISTRATION_CHANNEL},
    rx::{
        dc_offset::{ReceiveDcCode, ReceiveDcPair},
        gain_calibration::{PhyRxGainDcQuality, PhyRxGainTables},
        saturation::RxSaturation,
    },
};
