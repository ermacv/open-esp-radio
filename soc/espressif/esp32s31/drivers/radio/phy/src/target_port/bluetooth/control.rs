//! Bluetooth's transmit filter under the calibration of its TX power: the filter's four capacitor codes
//! in BBTOP, which a registration's analog configuration writes, forced for the calibration and written
//! back.

use crate::registers::access::SharedPhyAccess;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{analog_i2c, analog_i2c::bbtop};

use crate::{
    analog::i2c::{Byte, FieldValue, FilterCode, RoutedField, write_byte, write_field},
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    wait::WaitTally,
};

/// One complete operation of the filter: the two edges of the Bluetooth TX power's level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Control {
    /// Force the four bytes for the calibration.
    ConfigureCalibration,
    /// Write the four bytes back to the registration's value: the byte that the analog I2C
    /// configuration wrote there (the filter code `auxiliary_32`), to the first two whole and its
    /// low six bits into the field of the last two. Known values: nothing is read to be written back.
    Restore {
        /// The registration's value of the four bytes.
        registration: FilterCode,
    },
}

/// The first two of the transmit filter's four capacitor codes, whole bytes; the registration writes
/// the parameter `0xf0` there.
///
/// SOURCE(esp32s31): BLOB_S31_FILTER_CAPACITORS_20261227. Which band in megahertz a code makes is not
/// established.
pub(crate) const LOW: [Byte; 2] = [
    routed_byte!(bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS),
    routed_byte!(bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS),
];

/// The six-bit field of each of the last two.
pub(crate) const HIGH: [RoutedField; 2] = [
    routed_field!(bbtop::bluetooth_tx_filter_capacitor_2::BLUETOOTH_TX_FILTER_CAPACITOR_2),
    routed_field!(bbtop::bluetooth_tx_filter_capacitor_3::BLUETOOTH_TX_FILTER_CAPACITOR_3),
];

/// Where the record keeps a wait of the control that ran out.
const SITE: WaitSite = WaitSite::BluetoothTxFilter;

/// The low bytes' value the calibration writes.
const CALIBRATION_LOW: u8 = 2;

/// The high fields' value the calibration writes.
const CALIBRATION_HIGH: [FieldValue; 2] = [
    routed!(
        analog_i2c::bbtop::bluetooth_tx_filter_capacitor_2::BLUETOOTH_TX_FILTER_CAPACITOR_2,
        2
    ),
    routed!(
        analog_i2c::bbtop::bluetooth_tx_filter_capacitor_3::BLUETOOTH_TX_FILTER_CAPACITOR_3,
        2
    ),
];

/// One operation of the control, whole: both low bytes, then each high byte's field, its other lanes
/// kept. Its polls, an observation settle each: two bytes written, and two read and written (10
/// polls, 200 µs).
///
/// SOURCE: pinned `libphy.a`, `phy_bt_tx_gain_init`'s save and restore of the four BBTOP bytes
/// through `phy_i2c_readReg` and `phy_i2c_writeReg_Mask`. The vendor reads the first low and high
/// bytes to write them back; ours writes the value the registration's analog I2C configuration wrote
/// there, which they hold whenever the calibration begins (no writer between:
/// BLOB_LIBPHY_CALIBRATION_LEVEL_FIELDS_20261214).
///
/// # Errors
///
/// [`PhyFault`]: a bus wait ran out; the record keeps the byte it stopped at, and the bytes before it
/// were written.
pub(crate) fn control<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    operation: Control,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    let (low, high) = match operation {
        Control::ConfigureCalibration => (CALIBRATION_LOW, CALIBRATION_HIGH),
        Control::Restore { registration } => {
            let value = registration.get();
            (value, HIGH.map(|field| field.value_in(value)))
        }
    };
    for byte in LOW {
        write_byte(counter, registers, byte, low, record, SITE)?;
    }
    for value in high {
        write_field(counter, registers, value, record, SITE)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
