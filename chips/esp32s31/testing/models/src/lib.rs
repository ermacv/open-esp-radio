//! ESP32-S31 device models for the register journal that more than one
//! crate's tests read. A model lies here once a second crate reads it;
//! while one driver reads it, it lies with that driver's tests.
//!
//! - [`analog_bus`]: the analog I2C master (`I2C_ANA_MST`) and the
//!   devices behind it, read by the bus's IP block, the HAL and the PHY.
//! - [`host_idle`]: a host's busy script over the run's time, read by the
//!   analog master's model and the HAL's PBUS model.
//! - [`counter`]: a settle counter that jumps, as a preemption makes it.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod analog_bus;
pub mod counter;
pub mod host_idle;
pub mod regions;
