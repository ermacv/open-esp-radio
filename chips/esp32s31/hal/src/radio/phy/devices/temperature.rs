//! The temperature sensor as a device model for the journal of register
//! accesses: its output answers the code the run scripts. Every other word
//! of its block, and its output where no code is scripted, reads as
//! written.

use oer_chips_esp32s31_pac::tsens::ctrl;
use oer_tools_test_journal::{Access, Direction, Read};

use crate::regions;

/// What the sensor's output reads (made up for a test: the code is the
/// sensor's measure of a temperature, which no run has).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SensorOutput {
    /// As written: the model of a run that does not read the sensor.
    AsWritten,
    /// This code.
    Code(u8),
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
        if read.offset != ctrl::OFFSET {
            return None;
        }
        Some(
            (read.written() & !ctrl::OUT_MASK)
                | (u32::from(code) << ctrl::OUT_MASK.trailing_zeros()),
        )
    }
}

/// A code of the sensor's output, as a read of its control word found it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SensorCode(u8);

impl SensorCode {
    /// The code's value, as the PHY's conversion takes it.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The code a read of the sensor's control word found, by the output
/// field's generated mask; `None` for every other access.
///
/// SOURCE: ROM_REV0_PHY_TSENS (`phy_tsens_temp_read_local` takes the low
/// byte of `TSENS.CTRL`, `OUT`).
pub fn code_of(access: &Access) -> Option<SensorCode> {
    if access.region != regions::lp_tsens::REGION
        || access.offset != ctrl::OFFSET
        || access.direction != Direction::Read
    {
        return None;
    }
    u8::try_from((access.value & ctrl::OUT_MASK) >> ctrl::OUT_MASK.trailing_zeros())
        .ok()
        .map(SensorCode)
}
