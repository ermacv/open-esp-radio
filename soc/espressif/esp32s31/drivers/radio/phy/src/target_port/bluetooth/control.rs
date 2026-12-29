//! The analog control of the Bluetooth TX power: four bytes of BBTOP, which a registration's analog
//! configuration also writes, forced for the calibration and written back.

use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{
    analog_i2c::{self, bbtop},
    system::owner::SharedPhyAccess,
};

use crate::{
    analog::i2c::{Byte, FieldValue, FilterCode, RoutedField, write_byte, write_field},
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    wait::WaitTally,
};

/// One complete operation of the control: the two edges of the Bluetooth TX power's level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Control {
    /// Force the four bytes for the calibration.
    ConfigureCalibration,
    /// Write the four bytes back to the registration's value: the byte that the analog I2C
    /// configuration wrote there (the filter code `auxiliary_32`), to both low bytes whole and its
    /// high field into both high bytes. Known values: nothing is read to be written back.
    Restore {
        /// The registration's value of the four bytes.
        registration: FilterCode,
    },
}

/// The two low bytes. They carry the parameter `0xf0` of the filters too.
///
/// SOURCE(esp32s31): `librftest.a[phy_test.o]::phy_test_filter_band_set` writes parameter byte `0xef`
/// or `0xf0` to both depending on its selector, so these two bytes also select a filter band; which
/// band each value selects is not established.
pub(crate) const LOW: [Byte; 2] = [
    routed_byte!(bbtop::byte_1c_opaque::ADDRESS),
    routed_byte!(bbtop::byte_1d_opaque::ADDRESS),
];

/// The six-bit field of each high byte.
pub(crate) const HIGH: [RoutedField; 2] = [
    routed_field!(bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0),
    routed_field!(bbtop::bluetooth_tx_power_high_1::BLUETOOTH_TX_POWER_HIGH_1),
];

/// Where the record keeps a wait of the control that ran out.
const SITE: WaitSite = WaitSite::BluetoothTxPowerControl;

/// The low bytes' value the calibration writes.
const CALIBRATION_LOW: u8 = 2;

/// The high fields' value the calibration writes.
const CALIBRATION_HIGH: [FieldValue; 2] = [
    routed!(
        analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0,
        2
    ),
    routed!(
        analog_i2c::bbtop::bluetooth_tx_power_high_1::BLUETOOTH_TX_POWER_HIGH_1,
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
