//! ESP32-S31 device models for the register journal that more than one
//! crate's tests read. A model lies here once a second crate reads it;
//! while one driver reads it, it lies with that driver's tests.
//!
//! - [`analog_bus`]: the analog I2C master (`I2C_ANA_MST`) and the
//!   devices behind it, read by the bus's IP block, the HAL and the PHY.
//! - [`host_idle`]: a host's busy script over the run's time, read by the
//!   analog master's model and the HAL's PBUS model.
//! - [`counter`]: a settle counter that jumps, as a preemption makes it.
//! - [`phy`]: the PHY's blocks (PBUS, the frequency synthesizer, the
//!   DC/IQ estimator, the power detector's SAR, the baseband's
//!   measurements, the PBUS table memory, the temperature sensor) and the
//!   router of a run's accesses to them, read by the HAL, the PHY and
//!   the vendor's runs.
//! - [`psram_command_port`]: the PSRAM behind `MEMSPI3`'s command port,
//!   its mode registers and transactions, read by the port's IP block and
//!   the PSRAM's driver.
//! - [`regions`]: the journal's region of each PAC instance a test places.
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

extern crate alloc;

pub mod analog_bus;
pub mod counter;
pub mod host_idle;
pub mod phy;
pub mod psram_command_port;
pub mod regions;
