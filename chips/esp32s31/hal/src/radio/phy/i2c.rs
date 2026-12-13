//! The PHY's use of the analog-register I2C master. The PAC renders the
//! analog-I²C vocabulary and the master's registers; the bus's atoms and
//! transactions are [`crate::peripherals::analog_bus`]'s. [`commands`] holds
//! the command tables. This module owns the configuration operations and the
//! Bluetooth TX-power operations over the bus's transactions, and the
//! restore obligation.

pub use oer_chips_esp32s31_pac::analog_i2c::{
    self as analog_i2c, Address, CAPTURE, Field, Host, Placed, Profile, Route, route,
};

pub mod commands;

pub use commands::{
    BluetoothTxPowerControlRegister, PhyAdcRate, PhyFilterDcapInputs, PhyI2cCommandMemoryInputs,
    PhyI2cConfigurationOperation, PhyI2cInitializationStageOneInputs, RoutedCommand,
};

pub use crate::radio::phy::restore::{
    BluetoothTxPowerControlPrepareError, BluetoothTxPowerControlRestoreError,
};
use crate::{
    peripherals::analog_bus,
    phy_blocks, phy_blocks_mut,
    system::owner::{SharedPhyAccess, phy_parts_mut},
};
use oer_portable_mmio::Placement;

/// One complete Bluetooth TX-power analog-control operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlOperation {
    /// Capture the two reviewed source values into the route restore slot.
    PrepareRestore,
    /// Force the four reviewed analog-control registers for calibration.
    ConfigureCalibration,
    /// Restore all four analog-control registers and release the restore slot.
    Restore,
}

/// Semantic result of a complete Bluetooth TX-power control transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlCompletion {
    RestorePrepared,
    CalibrationConfigured,
    Restored,
}

/// A Bluetooth TX-power control operation that did not complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlFailure<E> {
    /// The restore slot refused the capture: no temperature yet.
    TemperatureUnavailable,
    /// The restore slot holds an earlier capture.
    RestorePending,
    /// A configuration or restore found no capture.
    RestoreNotPending,
    /// A bus transaction's wait ran out: the byte it stopped at.
    Bus(analog_bus::Fault<E>),
}

/// The Bluetooth TX-power high field's value the calibration writes.
const CALIBRATION_HIGH: Placed =
    match analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0.place(2) {
        Some(value) => value,
        None => panic!("two fits the six-bit field"),
    };

/// The high field's value before a capture.
pub(crate) const UNCAPTURED_HIGH: Placed =
    analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0.value_in(0);

// The value captured from the first high register restores both: they lie
// in the same bits of their bytes.
const _: () = if !analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0
    .same_lanes(analog_i2c::bbtop::bluetooth_tx_power_high_1::BLUETOOTH_TX_POWER_HIGH_1)
{
    panic!("the two high fields share their lanes");
};

/// `address` as the analog bus routes it, built in a const item: the build
/// refuses a byte of a block no host serves.
const fn routed(address: Address) -> analog_bus::Request {
    match analog_bus::routed(address) {
        Some(byte) => byte,
        None => panic!("a host serves the BBTOP block"),
    }
}

const LOW_0: analog_bus::Request = routed(BluetoothTxPowerControlRegister::Low0.address());
const LOW_1: analog_bus::Request = routed(BluetoothTxPowerControlRegister::Low1.address());
const HIGH_0: analog_bus::Request = routed(BluetoothTxPowerControlRegister::High0.address());
const HIGH_1: analog_bus::Request = routed(BluetoothTxPowerControlRegister::High1.address());

impl BluetoothTxPowerControlRegister {
    /// The register's byte as the analog bus routes it, each routed in its
    /// const item.
    pub const fn request(self) -> analog_bus::Request {
        match self {
            Self::Low0 => LOW_0,
            Self::Low1 => LOW_1,
            Self::High0 => HIGH_0,
            Self::High1 => HIGH_1,
        }
    }
}

/// The low registers' value the calibration writes.
const CALIBRATION_LOW: u8 = 2;

/// One Bluetooth TX-power analog-control operation, whole: each byte a
/// transaction of the analog bus (`analog_bus::read_byte`, `write_byte`),
/// each of its waits a copy of `wait`, the restore slot updated as the
/// vendor's leaves keep their saved bytes.
///
/// - `PrepareRestore` reserves the slot, reads the first low byte and the
///   first high byte and captures them.
/// - `ConfigureCalibration` writes 2 to both low bytes and the calibration's
///   high field into both high bytes, each high byte read and its other lanes
///   kept.
/// - `Restore` writes the captured values the same way and releases the slot.
///
/// SOURCE: pinned `libphy.a`, `phy_bt_tx_gain_init`'s save and restore of the
/// four BBTOP bytes through `phy_i2c_readReg` and `phy_i2c_writeReg_Mask`.
///
/// # Errors
///
/// The restore slot refused the operation (nothing written), or a bus wait
/// ran out: the byte it stopped at; the bytes before it were written.
pub fn run_bluetooth_tx_power_control<W: crate::wait::Wait>(
    registers: &mut impl SharedPhyAccess,
    operation: BluetoothTxPowerControlOperation,
    wait: W,
) -> Result<BluetoothTxPowerControlCompletion, BluetoothTxPowerControlFailure<W::Exhausted>> {
    let (phy, restore) = phy_parts_mut(registers);
    let master = &mut phy.peripherals.i2c_ana_mst;
    let restore_error = |error| match error {
        BluetoothTxPowerControlRestoreError::RestoreNotPending => {
            BluetoothTxPowerControlFailure::RestoreNotPending
        }
    };
    match operation {
        BluetoothTxPowerControlOperation::PrepareRestore => {
            restore
                .prepare_bluetooth_tx_power_control()
                .map_err(|error| match error {
                    BluetoothTxPowerControlPrepareError::TemperatureUnavailable => {
                        BluetoothTxPowerControlFailure::TemperatureUnavailable
                    }
                    BluetoothTxPowerControlPrepareError::RestorePending => {
                        BluetoothTxPowerControlFailure::RestorePending
                    }
                })?;
            let low = analog_bus::read_byte(analog_bus::Master::new(master), LOW_0, wait)
                .map_err(BluetoothTxPowerControlFailure::Bus)?;
            restore
                .capture_bluetooth_tx_power_control_low(low)
                .map_err(restore_error)?;
            let high = analog_bus::read_byte(analog_bus::Master::new(master), HIGH_0, wait)
                .map_err(BluetoothTxPowerControlFailure::Bus)?;
            restore
                .capture_bluetooth_tx_power_control_high(
                    analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0
                        .value_in(high),
                )
                .map_err(restore_error)?;
            Ok(BluetoothTxPowerControlCompletion::RestorePrepared)
        }
        BluetoothTxPowerControlOperation::ConfigureCalibration => {
            restore
                .bluetooth_tx_power_control_values()
                .map_err(restore_error)?;
            write_bluetooth_tx_power_control(master, CALIBRATION_LOW, CALIBRATION_HIGH, wait)?;
            Ok(BluetoothTxPowerControlCompletion::CalibrationConfigured)
        }
        BluetoothTxPowerControlOperation::Restore => {
            let (low, high) = restore
                .bluetooth_tx_power_control_values()
                .map_err(restore_error)?;
            write_bluetooth_tx_power_control(master, low, high, wait)?;
            restore
                .finish_bluetooth_tx_power_control_restore()
                .map_err(restore_error)?;
            Ok(BluetoothTxPowerControlCompletion::Restored)
        }
    }
}

/// The four bytes in the vendor's order: both low bytes whole, then each
/// high byte read and `high` placed into it.
fn write_bluetooth_tx_power_control<P: Placement, W: crate::wait::Wait>(
    master: &mut oer_chips_esp32s31_pac::i2c_ana_mst::I2cAnaMst<P>,
    low: u8,
    high: Placed,
    wait: W,
) -> Result<(), BluetoothTxPowerControlFailure<W::Exhausted>> {
    let bus = BluetoothTxPowerControlFailure::Bus;
    analog_bus::write_byte(analog_bus::Master::new(master), LOW_0, low, wait).map_err(bus)?;
    analog_bus::write_byte(analog_bus::Master::new(master), LOW_1, low, wait).map_err(bus)?;
    for byte in [HIGH_0, HIGH_1] {
        let read =
            analog_bus::read_byte(analog_bus::Master::new(master), byte, wait).map_err(bus)?;
        analog_bus::write_byte(
            analog_bus::Master::new(master),
            byte,
            high.apply(read),
            wait,
        )
        .map_err(bus)?;
    }
    Ok(())
}

/// Publish one full-word PHY-I2C master reset command.
///
/// The complete ROM parent writes only bit 26 to a busy host and then polls
/// bit 25. This finite method publishes that one edge; retry and timeout
/// ownership remain in the Rust transition.
pub fn pulse_master_reset(registers: &mut impl SharedPhyAccess, host: Host) {
    analog_bus::pulse_master_reset(&mut phy_blocks_mut(registers).i2c_ana_mst, host);
}

/// Sample one PHY-I2C master reset busy edge without retrying.
pub fn sample_master_reset_busy(registers: &impl SharedPhyAccess, host: Host) -> bool {
    analog_bus::is_busy(&phy_blocks(registers).i2c_ana_mst, host)
}

/// Apply all six writes of the recovered PHY-I2C clock selection.
///
/// Basis: complete rev0 ROM `phy_i2c_clk_sel` at `0x2f829f1c`, size `0x68`.
/// Each of three registers receives a high-field update followed by a fresh
/// read and low-field update, preserving all instruction-evidenced
/// intermediate states.
pub fn configure_clock_selection(registers: &mut impl SharedPhyAccess) {
    analog_bus::configure_clock_selection(&mut phy_blocks_mut(registers).i2c_ana_mst);
}

/// Configure the PHY-I2C master register mode and enable bit.
///
/// Basis: complete rev0 ROM `phy_i2cmst_reg_init` at `0x2f8276c4`, size
/// `0x22`. It writes `MASTER_CONTROL.REGISTER_MODE = 2`, then sets
/// `REGISTER_ENABLE`, using a fresh read for each update.
pub fn configure_master_registers(registers: &mut impl SharedPhyAccess) {
    analog_bus::configure_master_registers(&mut phy_blocks_mut(registers).i2c_ana_mst);
}

/// Select the complete rev0 ROM `phy_bbpll_cal` mode.
///
/// The body at `0x2f82_7dbc`, size `0x1c`, performs one fresh-read
/// replacement of `MASTER_CONTROL` bits 3:2. Zero selects encoded mode one;
/// every nonzero input selects encoded mode two. The two names of the
/// model's dictionary are that two-state contract; every unrelated shared
/// field is preserved.
pub fn configure_bbpll_calibration(
    registers: &mut impl SharedPhyAccess,
    mode: crate::types::PhyBbpllCalibration,
) {
    analog_bus::set_bbpll_calibration(&mut phy_blocks_mut(registers).i2c_ana_mst, mode);
}

/// Program the complete PHY-I²C command memory.
///
/// Basis: complete S31
/// `libphy.a[phy_i2c.o]::phy_i2c_master_cmd_mem_init`. The SVD `dim=45`
/// array localizes every destination; its indices, internal analog addresses,
/// fixed values and derived images stay in [`commands`].
pub fn configure_command_memory(
    registers: &mut impl SharedPhyAccess,
    inputs: PhyI2cCommandMemoryInputs,
) {
    let entry = |slot| inputs.command_memory_entry(slot);
    analog_bus::load_command_memory(&mut phy_blocks_mut(registers).phy_i2c_command_ram, entry);
}

#[cfg(test)]
mod tests;
