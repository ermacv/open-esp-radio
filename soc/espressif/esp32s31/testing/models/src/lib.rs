//! ESP32-S31 device models for the register journal that more than one
//! crate's tests read. A model lies here once a second crate reads it;
//! while one driver reads it, it lies with that driver's tests.
//!
//! - [`air`]: what the radio writes by itself, the MAC's local time and the noise floor, read by the
//!   MAC's driver.
//! - [`facts`]: where each block's memory begins, by the chip's facts.
//! - [`bus_alone`]: the analog I2C master over a run of its own, read by the bus's block and the drivers of what
//!   lies behind it.
//! - [`command_port`]: the command port of `SPI1` and of `MEMSPI3`, read by the two blocks and the drivers of the flash
//!   and of the PSRAM.
//! - [`counter`]: a settle counter that jumps, as a preemption makes it.
//! - [`phy`]: the router of a run's accesses to the models of the blocks that the PHY reaches, each beside its
//!   block (`ip/espressif/{fe,wifi-bb,tsens}/model`, `ip/{modem-syscon,i2c-ana-mst}/model` of the chip), read by the
//!   HAL, the PHY and the vendor's runs.
//! - [`pll`]: the calibrations of the CPU's and of the memory's PLL, which share a word, read by the drivers of the
//!   CPU's clock and of the PSRAM.
//! - [`psram`]: the PSRAM die on `MEMSPI3`'s command port, the
//!   composition of the die's model and the port's, read by the port's IP
//!   block and the PSRAM's driver.
//! - [`radio`]: the memories of the radio's blocks for a run by address, the clock of the modem's register bus, and the
//!   MAC's words by name, read by the HAL, the radio's drivers and the vendor's runs.
//! - [`regions`]: the journal's region of each PAC instance a test places.
//! - [`words`]: the words of blocks without a model that a comparison names.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod air;
pub mod bus_alone;
pub mod command_port;
pub mod counter;
pub mod facts;
pub mod phy;
pub mod pll;
pub mod psram;
pub mod radio;
pub mod regions;
pub mod words;
