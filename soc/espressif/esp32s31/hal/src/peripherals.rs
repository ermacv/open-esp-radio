//! Ordinary (non-radio) peripheral blocks: each module owns one block's
//! words, split from the reset root's partitions, and exposes its atoms and
//! the family drivers' register ports on them.
//!
//! - [`analog_bus`]: the analog I2C master and its command memory, the bus
//!   of the analog register space, and its whole transactions;
//! - [`cache`]: the access counters of the L1 cache;
//! - [`crypto_clocks`]: the crypto blocks' clocks and their source;
//! - [`ecc`]: the ECC accelerator;
//! - [`efuse`]: the factory identity from eFuse;
//! - [`entropy`]: the true random number generator;
//! - [`reset_cause`]: why each HP core last left reset;
//! - [`sha`]: the SHA accelerator;
//! - [`sleep`]: the PMU's light-sleep request and the LP timer that wakes it;
//! - [`software_interrupt`]: the FROM_CPU software interrupt lines;
//! - [`system_timer`]: the SYSTIMER counter and comparators;
//! - [`timer_group`]: the two timer groups' alarms, each its timer 0;
//! - [`usb_serial_jtag`]: the USB Serial/JTAG console.

pub mod aes;
pub mod analog_bus;
pub mod bus_monitor;
pub mod cache;
pub mod crypto_clocks;
pub mod ecc;
pub mod efuse;
pub mod entropy;
pub mod reset_cause;
pub mod sha;
pub mod software_interrupt;
pub mod system_timer;
pub mod temperature_sensor;
pub mod timer_group;
pub mod usb_serial_jtag;
