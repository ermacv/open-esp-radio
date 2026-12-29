#![no_std]
#![forbid(unsafe_code)]

//! Espressif's temperature sensor: its power, its code, its ranges and how long a reading
//! waits. The unit names no chip: a chip's register model makes the instance a type, and the
//! byte that holds the range lies on the chip's analog bus.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`).
//! - [`ShutSensor`] is the sensor's words behind its clock's gate: a store there is lost while the
//!   gate is shut, so the proof of the clock alone opens them.
//! - [`Sensor`] has the atoms. Their order is the owner's of the device that a chip makes of
//!   it, with the clock, the reset and the analog side.
//! - [`Range`] is the vendor's table: each range's number, its offset and its ends.
//! - [`Temperature`] is a number of degrees Celsius, by whichever formula, and [`TemperatureShift`]
//!   the distance of two.
//! - [`Reader`] is the view of a powered sensor: its code, and the note of a range written.
//! - [`Supply`] is what a chip gives for it: the clock, the reset and the analog side. The unit's
//!   driver (`../driver/`) switches it on and off by that.
//! - [`BEHIND_POWER_ON`] and [`BEHIND_A_RANGE`] are the vendor's waits.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{On, Placement, Shut, StandsOn};
use oer_portable_time_values::Duration;

pub use registers::ctrl::PowerUp;
use registers::{Control, clocks};

/// The registers and the division, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// From the sensor's power-on to a reading by the PHY's way.
///
/// SOURCE: ESP_IDF_B30AD8BA_TSENS_WAITS. The vendor's own driver waits 300 us there.
pub const BEHIND_POWER_ON: Duration = Duration::from_micros(200);

/// From a write of the range to a reading in it.
///
/// SOURCE: ESP_IDF_B30AD8BA_TSENS_WAITS.
pub const BEHIND_A_RANGE: Duration = Duration::from_micros(300);

/// The sensor's words, as the chip's root gives them out: without the proof of its clock they are none.
pub type ShutSensor<P> = Shut<Control<P>, clocks::Peripheral>;

/// The sensor's words, its clock on.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Sensor<P: Placement> {
    words: Control<P>,
}

impl<P: Placement> Sensor<P> {
    pub const fn new(words: Control<P>) -> Self {
        Self { words }
    }

    /// Enable the sensor's register bank.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_TSENS_READ_INIT.
    pub fn enable_register_bank(&mut self) {
        self.words.modify_clk_conf(|w| {
            w.set_clk_en();
        });
    }

    /// Enable the readout path as the PHY library does.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_TSENS_READ_INIT.
    pub fn enable_readout(&mut self) {
        self.words.modify_clk_conf(|w| {
            w.set_bit_23_opaque();
        });
    }

    /// Enable the conversion path as the PHY library does.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_TSENS_READ_INIT.
    pub fn enable_conversion(&mut self) {
        self.words.modify_clk_conf(|w| {
            w.set_bit_9_opaque();
        });
    }

    /// Power the sensor up or down.
    ///
    /// SOURCE: ROM_REV0_PHY_TSENS, BLOB_LIBPHY_PHY_TSENS_READ_INIT.
    pub fn power(&mut self, power: PowerUp) {
        self.words.modify_ctrl(|w| {
            w.set_power_up(power);
        });
    }

    /// The code: one read. It is a number of the range that stands.
    pub fn code(&self) -> Code {
        Code(self.words.read_ctrl().out())
    }
}

/// What an instance stands on, which its chip gives: its clock and its reset lie in a word of
/// another block, and so do the power and the reset of the analog side that holds its range.
pub trait Supply {
    /// Where the instance lies.
    type Place: Placement + StandsOn<clocks::Peripheral, Self::Clocked>;
    /// What shows that its clock is open. The guard alone lends it.
    type Clocked;
    /// The instance with its clock open. The guard's end closes the clock, then switches the analog
    /// side's power off and holds its reset, which its power-on begins from.
    type On<'s>: Supplied<Supply = Self, Clocked = Self::Clocked>
    where
        Self: 's;

    /// Its clock open, nothing else written.
    fn with_clock(&mut self) -> Self::On<'_>;

    /// The analog side on: its reset held, `settle`, its power, its reset released. The range is
    /// [`Range::BEHIND_POWER_ON`] from then on. The length of `settle` is the chip's to say. Then the
    /// clock open and the sensor's reset set and released.
    fn on(&mut self, settle: impl FnOnce()) -> Self::On<'_>;
}

/// The guard of a [`Supply`] that is on.
pub trait Supplied {
    type Supply;
    type Clocked;

    /// The writes of [`Supply::on`] over a clock that is open already.
    fn power_on(&mut self, settle: impl FnOnce());

    /// The proof that opens the sensor's words (`oer_portable_machine_mmio::Shut::opened`).
    fn clocked(&self) -> &Self::Clocked;

    /// What the sensor stands on, for a diagnostic's reading.
    fn supply(&self) -> &Self::Supply;
}

/// Whether the range was written since the sensor was last lent as settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RangeSince {
    Stands,
    Written,
}

/// The view of a powered sensor, lent to an operation that reads it. Who writes the range over
/// the chip's analog bus says so here, and the sensor's driver counts its wait from that.
pub struct Reader<'a, P: Placement> {
    sensor: Sensor<On<'a, P>>,
    range: &'a mut RangeSince,
}

impl<'a, P: Placement> Reader<'a, P> {
    /// The view of `sensor`, which is powered. `range` is told of a write.
    pub const fn new(sensor: Sensor<On<'a, P>>, range: &'a mut RangeSince) -> Self {
        Self { sensor, range }
    }

    /// The sensor's code, its control word's output: one read.
    pub fn code(&self) -> Code {
        self.sensor.code()
    }

    /// The range is written now. It is said before the transaction: one whose wait ran out may
    /// have written it.
    pub const fn range_is_written(&mut self) {
        *self.range = RangeSince::Written;
    }
}

/// What the sensor counts: a number of the range that stands, and no temperature without it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Code(u8);

impl Code {
    /// A code as a record or a model has it.
    pub const fn new(count: u8) -> Self {
        Self(count)
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

/// One of the sensor's five ranges, by the highest temperature it holds: a row of the ROM's
/// 30-byte object `phy_tsens_attribute` at 0x2f84d9ec, and of the table of the vendor's driver.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_TSENS; ESP-IDF b30ad8ba
/// `components/esp_hal_ana_conv/esp32s31/temperature_sensor_periph.c`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Range {
    To125,
    To100,
    To80,
    To50,
    To20,
}

impl Range {
    /// What an analog side leaves that was just powered on.
    pub const BEHIND_POWER_ON: Self = Self::To80;

    /// The range that the number `dac` selects, if the table has it.
    pub const fn of_dac(dac: u8) -> Option<Self> {
        match dac {
            5 => Some(Self::To125),
            7 => Some(Self::To100),
            15 => Some(Self::To80),
            11 => Some(Self::To50),
            10 => Some(Self::To20),
            _ => None,
        }
    }

    /// The number that selects it.
    pub const fn dac(self) -> u8 {
        match self {
            Self::To125 => 5,
            Self::To100 => 7,
            Self::To80 => 15,
            Self::To50 => 11,
            Self::To20 => 10,
        }
    }

    /// Its place in the vendor's table, from the hottest.
    pub const fn index(self) -> u8 {
        match self {
            Self::To125 => 0,
            Self::To100 => 1,
            Self::To80 => 2,
            Self::To50 => 3,
            Self::To20 => 4,
        }
    }

    /// Its offset, which either of the vendor's formulas takes.
    pub const fn offset(self) -> i8 {
        match self {
            Self::To125 => -2,
            Self::To100 => -1,
            Self::To80 => 0,
            Self::To50 => 1,
            Self::To20 => 2,
        }
    }

    /// Whether it holds `temperature`, its ends included.
    pub const fn holds(self, temperature: Temperature) -> bool {
        let (low, high) = match self {
            Self::To125 => (50, 125),
            Self::To100 => (20, 100),
            Self::To80 => (-10, 80),
            Self::To50 => (-30, 50),
            Self::To20 => (-40, 20),
        };
        let celsius = temperature.celsius();
        celsius >= low && celsius <= high
    }
}

/// A temperature in whole degrees Celsius. How true it is of the die is the affair of who made it
/// of a [`Code`]: the vendor has two formulas, and a correction of the part in its eFuse that
/// neither holds.
///
/// SOURCE: ESP_IDF_B30AD8BA_TSENS_CELSIUS.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Temperature(i16);

impl Temperature {
    pub const fn from_celsius(celsius: i16) -> Self {
        Self(celsius)
    }

    pub const fn celsius(self) -> i16 {
        self.0
    }

    /// How far it lies from `reference`, warmer or cooler.
    pub const fn shift_from(self, reference: Self) -> TemperatureShift {
        TemperatureShift(self.0.abs_diff(reference.0))
    }
}

/// The distance of two temperatures, in degrees Celsius, without a direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TemperatureShift(u16);

impl TemperatureShift {
    pub const fn from_degrees(degrees: u16) -> Self {
        Self(degrees)
    }

    /// Whether it is the longer of the two, for a check as the code builds.
    pub const fn exceeds(self, other: Self) -> bool {
        self.0 > other.0
    }
}
