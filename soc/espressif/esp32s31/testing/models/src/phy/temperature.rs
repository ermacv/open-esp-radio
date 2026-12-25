//! The temperature sensor as a device model for the journal of register
//! accesses: its output answers the code the run scripts. Every other word
//! of its block, and its output where no code is scripted, reads as
//! written.

use oer_ip_espressif_tsens_block::registers::ctrl;
use oer_portable_machine_model::{Read, offset};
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
/// SOURCE: ROM_REV0_PHY_TSENS (`phy_tsens_temp_read_local` at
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

    /// The answer of `read` if it reads the control word with a code
    /// scripted: the word as written, the code in its output field.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        let SensorOutput::Code(code) = self.output else {
            return None;
        };
        if read.offset != offset!(ctrl::OFFSET) {
            return None;
        }
        Some(U32::<{ ctrl::OUT_WIDTH }>::from(code).place::<{ ctrl::OUT_START }>(read.written()))
    }
}
