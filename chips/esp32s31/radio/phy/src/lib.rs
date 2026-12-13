#![expect(
    clippy::fn_params_excessive_bools,
    clippy::struct_excessive_bools,
    reason = "the PHY's procedures in the one-loop form"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "the PHY's procedures as programs"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "the PHY's procedures as programs"
)]
#![expect(clippy::cast_sign_loss, reason = "the PHY's procedures as programs")]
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
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the PHY's procedures as programs"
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
//! ([`owner`]): the take-down asks the restore slot what it owed and writes
//! it back.
//!
//! Timing types identify raw ticks, microseconds, or absolute deadlines at
//! their owning API. [`HARDWARE_EDGE_LIMIT`] is an observation-attempt limit,
//! not a wall-clock duration. The chip Wi-Fi and Bluetooth drivers are the
//! real target consumers; host tests exercise the pure transitions without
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
            match oer_chips_esp32s31_hal::peripherals::analog_bus::routed_field($field) {
                Some(field) => match field.place($value) {
                    Some(value) => value,
                    None => panic!("the constant fits its analog field"),
                },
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
            match oer_chips_esp32s31_hal::peripherals::analog_bus::routed($address) {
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
            match oer_chips_esp32s31_hal::peripherals::analog_bus::routed_field($field) {
                Some(field) => field,
                None => panic!("a host serves the field's block"),
            }
        }
    };
}

pub mod executor;
pub mod serial;
mod target_executor;
mod target_port;

mod analog;
mod calibration;
mod channel;
mod hardware;
mod lifecycle;

mod rx;
mod scope;
pub mod state;
pub mod tracking;
mod tx;

mod diagnostic_path;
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
pub use analog::pbus::PhyForceTxRxDepth;
pub use analog::pbus::pbus_clear;
pub use target_port::channel::channel;
pub use target_port::pass::pass;
pub use target_port::tracking::{Stop, calibration, rfpll, tx_power};
pub use target_port::{
    PhyRfCloseTemperatureFailure, Registration, execute_rf_close_with_hal,
    observe_temperature_with_hal, register_state,
};
pub use tx::dc_offset::{PhyTxDcMode, TxDc, tx_dc};
// Value results of registration children that protocol reports and hardware
// evidence carry. The transitions that produce them stay crate-private.
#[cfg(oer_trace)]
pub use calibration::registration::{
    FrequencyCalibrationDiagnostics, RfCalibrationDiagnostics, RfpllCalibrationPoint,
};
pub use calibration::registration::{
    PhyRegisterBindingError, PhyRegisterFailure, PhyRegisterOutcome, PhyRegisterStage,
};
pub use executor::PhyRegisterRunError;
/// A channel's width, as the channel's request names it: the HAL's, which
/// translates it into the vendor's register images.
pub use oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
pub use state::{
    CalibrationThreshold, Channel14Mic, PhyCalibrationSnapshot, PhyCommonCalibration, PhyConfig,
    PhyState, PhyWifiCalibration,
};
pub use tx::power::{PhyChannelPowerCap, PhyTxTargetPowerPair, PhyTxTargetPowerProfile};
pub use {
    analog::{
        dcode::PhyDcodeOutcome, pbus::PhyPbusClearOutcome, rfpll::TableFrequency,
        temperature::PhyTemperatureOutcome,
    },
    channel::{ChannelRequest, PhyChipChannelFailure, REGISTRATION_CHANNEL, channel_number},
    rx::{
        gain::PhyRxGainInitOutcome,
        gain_calibration::{FINE_CODES as PHY_RX_FINE_DC_CODES, PhyRxGainDcQuality},
        saturation::RxSaturation,
    },
    tracking::calibration::PhyCalibrationTrackingFailure,
    tx::dc_power_detector::PhyTxDcPwdetOutcome,
};
/// Shared finite observation/attempt bound used by target executors and host
/// checks of typed timeout paths. This is not a microsecond duration: direct
/// readiness sampling and timer-backed bus retries have different costs.
pub const HARDWARE_EDGE_LIMIT: u16 = 10_000;
pub use executor::wait::PhyShortDelay;
pub use target_executor::PhyTargetPortError;
pub use target_executor::RomShortDelay;
pub use target_port::{
    ChannelFailure, CloseFailure, PhyParts, Registered, RegistrationFailure, RfClosed, RfOpen,
    TrackingFailure, WakeFailure, close, disable_wifi_rx, enable_wifi_rx, register, select_channel,
    switch_channel, track, wake,
};
pub use target_port::{
    NoopPhyTargetObserver, PhyGrantProtectPort, PhyRegisterFailed, PhyTargetObserver,
    PhyTargetPortCounters, TargetPhyParamTrackingError, TargetPhyRegisterError,
};
