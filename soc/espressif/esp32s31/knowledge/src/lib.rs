//! What is known of two radios of the ESP32-S31 that no code drives: tables, without hardware access. They go to the facts
//! of these radios' units as those are made.
//!
//! - [`ieee802154`]: the IEEE 802.15.4 receive sensitivity and RSSI
//!   compensation.
//! - [`low_power_clock`]: the divider of Bluetooth's low-power clock.
//! - [`tx_power`]: the BTBB provider's transmit-power levels.
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod ieee802154;

pub mod low_power_clock;

pub mod tx_power;
