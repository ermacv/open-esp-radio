//! ESP32-S31 device models for the register journal that more than one
//! crate's tests read. A model lies here once a second crate reads it;
//! while one driver reads it, it lies with that driver's tests.
//!
//! - [`air`]: what the radio writes by itself, the MAC's local time and the noise floor, read by the
//!   MAC's driver.
//! - [`facts`]: where each block's memory begins, by the chip's facts.
//! - [`analog_bus`]: the analog I2C master (`I2C_ANA_MST`) and the
//!   devices behind it, read by the bus's IP block, the HAL and the PHY.
//! - [`counter`]: a settle counter that jumps, as a preemption makes it.
//! - [`phy`]: the PHY's blocks (the frequency synthesizer, the power
//!   detector's SAR, the baseband's measurements, the modem's enables, the
//!   temperature sensor) and the router of a run's accesses to them and to
//!   the front end's own models (`ip/espressif/fe/model`), read by the HAL,
//!   the PHY and the vendor's runs.
//! - [`psram`]: the PSRAM die on `MEMSPI3`'s command port, the
//!   composition of the die's model and the port's, read by the port's IP
//!   block and the PSRAM's driver.
//! - [`regions`]: the journal's region of each PAC instance a test places.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod air;
pub mod analog_bus;
pub mod counter;
pub mod facts;
pub mod phy;
pub mod psram;
pub mod regions;
