//! The temperature sensor as a device model for the journal of register
//! accesses: its output answers the code the run scripts. Every other word
//! of its block, and its output where no code is scripted, reads as
//! written.
#![no_std]
#![forbid(unsafe_code)]

pub mod words;

use oer_ip_espressif_tsens_block::registers::{clk_conf, ctrl};
use oer_portable_machine_model::{BlockWords, Read, offset};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U32;

/// What the sensor's output reads (made up for a test: the code is the
/// sensor's measure of a temperature, which no run has).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SensorOutput {
    /// As written: the model of a run that does not read the sensor.
    AsWritten,
    /// This code.
    Code(u8),
}

/// The code a read of the control word that answered `word` found, in its
/// output field.
pub const fn code_of(word: u32) -> u8 {
    U32::<{ ctrl::OUT_WIDTH }>::field::<{ ctrl::OUT_START }>(word).to_u8()
}

/// The temperature sensor, of which the PHY reads the code in the control
/// word's output field.
///
/// The output field is read-only, so the PAC gives it no setter: the model
/// places the code by its generated mask, over the word as written.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_TSENS (`phy_tsens_temp_read_local` at
/// `0x2f82_5f1e` loads `TSENS.CTRL` and takes its low byte, `OUT`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TemperatureSensor {
    output: SensorOutput,
}

impl TemperatureSensor {
    /// The sensor whose output reads as `output` says.
    pub const fn new(output: SensorOutput) -> Self {
        Self { output }
    }

    /// `read` comes: the control word holds the code
    /// scripted in its output field.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if let SensorOutput::Code(code) = self.output
            && read.offset == offset!(ctrl::OFFSET)
        {
            let word =
                U32::<{ ctrl::OUT_WIDTH }>::from(code).place::<{ ctrl::OUT_START }>(read.word);
            block.set(read.offset, word);
        }
    }
}

/// Whether `offset` is the sensor's readout word, which a registration's power-on writes once before the sensor's clock is open, in the
/// vendor's order: the store is lost, and the word reads 0 behind the registration whatever it was.
///
/// SOURCE(esp32s31): HW_S31_TSENS_CLK_CONF_LOST_20261218, BLOB_S31_TSENS_CLK_CONF_WRITES_20261027.
pub fn lost_with_the_clock_shut(offset: Offset) -> bool {
    offset == offset!(clk_conf::OFFSET)
}
