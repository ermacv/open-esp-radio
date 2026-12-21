#![no_std]
#![forbid(unsafe_code)]
// A forgotten owner never releases what it holds, such as a modem clock lease,
// so radio ownership must end in `Drop`.
#![deny(clippy::mem_forget)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::else_if_without_else,
        clippy::panic_in_result_fn,
        clippy::unwrap_in_result,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Source-only ESP32-S31 shared RF/PHY ownership frontier.
//!
//! This crate turns a cold radio owner into a registered calibration epoch,
//! tracks it, and closes RF while the registration stays. It deliberately has no dependency on
//! `esp-wifi-sys`, vendor archives, or a radio/Wi-Fi ROM ABI. PAC ownership and
//! semantic register access come from the HAL; protocol roles and executors
//! live above this layer.
//!
//! Start with [`PhyConfig`] and the registration state machine. The PHY has
//! one owner ([`owner`]): it holds the place of the PHY's
//! state, which a registration fills, and the proof of RF open or closed.
//!
//! # Ownership and cancellation
//!
//! Registration, tracking, RF close, and retained wake are hardware
//! transactions. A failure returns its leaf cause and has consumed its proof
//! of RF. The lifecycle and tracking futures consume the radio domain and
//! return it with their typed result. A failure, or a future let go before
//! its end, drops the PHY's core, whose destructor takes the PHY down
//! ([`owner`]). A calibration that changes a field the registration set is
//! a level whose take-down writes the registration's value back.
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
            match oer_chips_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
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
            match oer_chips_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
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
            match oer_chips_esp32s31_ip_i2c_ana_mst_block::routed($address) {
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
            match oer_chips_esp32s31_ip_i2c_ana_mst_block::routed_field($field) {
                Some(field) => field,
                None => panic!("a host serves the field's block"),
            }
        }
    };
}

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
// PHY's state right (or the HAL's journal in a test) is lent.
pub use analog::dcode::dcode;
pub use analog::i2c::PHY_I2C_SDM_STABLE_VALUE;
pub use analog::i2c::{SdmStability, open_i2c_power, open_i2c_xpd};
pub use analog::pbus::ForceTxRxDepth;
pub use analog::pbus::pbus_clear;
/// A channel's width, as the channel's request names it: the HAL's, which
/// translates it into the vendor's register images.
pub use oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
pub use scope::{Level, within};
pub use state::{
    Channel14Mic, PhyCalibrationSnapshot, PhyCommonCalibration, PhyConfig, PhyState,
    PhyWifiCalibration,
};
pub use target_port::bluetooth::BluetoothTxPowerLevel;
pub use target_port::calibration::TxDcPwdetFields;
pub use target_port::channel::channel;
pub use target_port::pass::{measure, pass};
pub use target_port::tracking::{calibration, rfpll, tx_power};
pub use target_port::{NoopPhyObserver, PhyGrantProtectPort, PhyObserver};
pub use target_port::{
    PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT, execute_rf_close_with_hal, execute_rf_wake_with_hal,
    observe_temperature_with_hal, register_state,
};
pub use target_port::{
    PhyPlace, Registered, RfClosed, RfOpen, close, measure_temperature, register, select_channel,
    switch_channel, track, wake,
};
pub use tx::calibration::PhyTxCalibrationParameters;
pub use tx::dc_offset::{PhyTxDcMode, TxDc, tx_dc};
pub use tx::power::{PhyChannelPowerCap, PhyTxTargetPowerPair, PhyTxTargetPowerProfile};
pub use {
    analog::{
        dcode::PhyDcodeOutcome,
        rfpll::TableFrequency,
        temperature::{PhyTemperatureOutcome, TemperatureRange, selected_from},
    },
    channel::{ChannelNumber, ChannelRequest, REGISTRATION_CHANNEL},
    rx::{
        gain_calibration::{FINE_CODES as PHY_RX_FINE_DC_CODES, PhyRxGainDcQuality},
        saturation::RxSaturation,
    },
    tx::dc_power_detector::PhyTxDcPwdetOutcome,
};
