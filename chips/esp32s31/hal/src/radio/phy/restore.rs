//! One restore authority shared by mutually exclusive PHY calibrations.
//!
//! TX-DC PWDET, TX-IQ tone control, RX-DCO control and Bluetooth TX-power
//! control each capture register fields, replace them for a calibration and
//! restore them afterwards. The restricted PAC performs only the capture,
//! replacement and restore transactions. This slot decides which calibration
//! owns the single restore obligation and rejects an interloper before any
//! register access. A route cannot release the neutral radio root while the
//! slot is occupied.

use super::registration::{PhyRegistration, PhyRegistrationEpoch};
use crate::radio::phy::i2c::Placed;
use crate::radio::phy::{
    baseband::{TxDcPwdetFields, TxIqToneControlFields},
    rx_dco::RxDcoControlField,
};

/// Preparing TX-DC PWDET was rejected before any register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxDcPwdetPrepareError {
    /// The physical temperature/SAR-I2C owner is idle (`TemperatureIdle`).
    TemperatureUnavailable,
    /// Another calibration still owns the one pending restore operation.
    RestorePending,
}

/// Restoring TX-DC PWDET was rejected before any register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxDcPwdetRestoreError {
    /// No successful prepare operation owns saved fields.
    RestoreNotPending,
}

/// A lifecycle operation would overwrite TX-DC fields awaiting restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxDcPwdetLifecycleError {
    RestorePending,
}

/// Preparing a TX-IQ tone-control restore was rejected before register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxIqToneControlPrepareError {
    /// The physical temperature/SAR-I2C owner is idle (`TemperatureIdle`).
    TemperatureUnavailable,
    /// Another calibration still owns the pending restore operation.
    RestorePending,
}

/// Restoring TX-IQ tone control was rejected before register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxIqToneControlRestoreError {
    /// No successful prepare operation owns saved field state.
    RestoreNotPending,
}

/// Preparing an RX-DCO control restore was rejected before register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxDcoControlPrepareError {
    /// The physical temperature/SAR-I2C owner is idle (`TemperatureIdle`).
    TemperatureUnavailable,
    /// A different calibration owns the shared restore slot.
    RestorePending,
    /// Both reviewed RX-DCO nesting levels already own saved fields.
    RestoreStackFull,
}

/// Restoring RX-DCO control was rejected before register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxDcoControlRestoreError {
    /// No RX-DCO control field is awaiting restoration.
    RestoreNotPending,
}

/// Preparing the Bluetooth TX-power analog-control restore was rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlPrepareError {
    /// The physical temperature/SAR-I2C owner is idle (`TemperatureIdle`).
    TemperatureUnavailable,
    /// Another calibration still owns the shared restore slot.
    RestorePending,
}

/// Using the Bluetooth TX-power analog-control restore was rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerControlRestoreError {
    /// No prepared Bluetooth TX-power analog-control restore is pending.
    RestoreNotPending,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(
    not(any(target_arch = "riscv32", test)),
    expect(dead_code, reason = "chip's")
)]
pub(super) enum Restore {
    #[default]
    TemperatureIdle,
    /// Acquired TSENS/SAR-I2C with no pending calibration restore. The other
    /// payload variants retain that acquisition while a calibration borrows it.
    Empty,
    TxDcPwdet(TxDcPwdetFields),
    TxIqToneControl(TxIqToneControlFields),
    RxDcoControlOne(RxDcoControlField),
    RxDcoControlTwo(RxDcoControlField, RxDcoControlField),
    BluetoothTxPowerControl {
        low: u8,
        high: Placed,
    },
}

/// What the restore slot owed, with the saved fields: what the PHY's
/// take-down writes back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owed {
    /// Nothing.
    Nothing,
    /// TX-DC PWDET's fields.
    TxDcPwdet(TxDcPwdetFields),
    /// TX-IQ's tone-control image.
    TxIqToneControl(TxIqToneControlFields),
    /// RX-DCO's control field, newest first, and a nested capture under it.
    RxDcoControl(RxDcoControlField, Option<RxDcoControlField>),
    /// The Bluetooth TX-power control's low byte and high field.
    BluetoothTxPowerControl { low: u8, high: Placed },
}

/// HAL software state beside the shared PHY partition for one route: the
/// single calibration restore obligation and the PHY registration epoch.
#[derive(Debug)]
pub struct PhyRouteState {
    restore: Restore,
    registration: PhyRegistration,
}

impl PhyRouteState {
    /// Enter a route with the root's registration counter and no restore.
    pub(crate) const fn new(registration: PhyRegistration) -> Self {
        Self {
            restore: Restore::TemperatureIdle,
            registration,
        }
    }

    /// Fresh state for a host test.
    #[cfg(test)]
    pub(crate) const fn for_host_test() -> Self {
        Self::new(PhyRegistration::new())
    }

    /// Leave the route: retire the current registration and return the
    /// counter to the neutral root. The caller has checked that no restore
    /// obligation remains.
    pub(crate) fn into_registration(self) -> PhyRegistration {
        debug_assert_eq!(self.restore, Restore::TemperatureIdle);
        self.registration.retired()
    }

    pub(super) fn resources_mut(&mut self) -> &mut Restore {
        &mut self.restore
    }

    const fn temperature_unavailable(&self) -> bool {
        matches!(self.restore, Restore::TemperatureIdle)
    }

    /// A powered route fixture; no MMIO is performed by this test owner.
    #[cfg(test)]
    fn powered_for_test() -> Self {
        let mut route = Self::for_host_test();
        route.restore = Restore::Empty;
        route
    }

    /// The registration that currently describes the route's PHY, if any.
    pub(crate) const fn registration_epoch(&self) -> Option<PhyRegistrationEpoch> {
        self.registration.current()
    }

    /// Begin a registration and retire every earlier epoch.
    pub(crate) fn begin_registration_epoch(&mut self) -> PhyRegistrationEpoch {
        self.registration.begin()
    }

    #[cfg(target_arch = "riscv32")]
    pub(crate) const fn txdc_pending(&self) -> bool {
        matches!(self.restore, Restore::TxDcPwdet(_))
    }

    /// What must be restored, with the saved fields: the take-down's one
    /// question. After it the slot holds no obligation; TSENS's
    /// acquisition stays as it was.
    pub(crate) fn take_owed(&mut self) -> Owed {
        let owed = match self.restore {
            Restore::TemperatureIdle | Restore::Empty => return Owed::Nothing,
            Restore::TxDcPwdet(fields) => Owed::TxDcPwdet(fields),
            Restore::TxIqToneControl(fields) => Owed::TxIqToneControl(fields),
            Restore::RxDcoControlOne(field) => Owed::RxDcoControl(field, None),
            Restore::RxDcoControlTwo(first, second) => Owed::RxDcoControl(second, Some(first)),
            Restore::BluetoothTxPowerControl { low, high } => {
                Owed::BluetoothTxPowerControl { low, high }
            }
        };
        self.restore = Restore::Empty;
        owed
    }

    pub(crate) const fn bluetooth_tx_power_control_pending(&self) -> bool {
        matches!(self.restore, Restore::BluetoothTxPowerControl { .. })
    }

    /// Capture, record and then replace the TX-DC PWDET fields.
    ///
    /// The slot is filled before either temporary field is published. A
    /// second caller is rejected without touching MMIO, so it cannot steal
    /// the first caller's restore authority.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn prepare_txdc_with<Port: ?Sized>(
        &mut self,
        port: &mut Port,
        capture: impl FnOnce(&Port) -> TxDcPwdetFields,
        apply: impl FnOnce(&mut Port),
    ) -> Result<(), TxDcPwdetPrepareError> {
        if self.temperature_unavailable() {
            return Err(TxDcPwdetPrepareError::TemperatureUnavailable);
        }
        if self.restore != Restore::Empty {
            return Err(TxDcPwdetPrepareError::RestorePending);
        }
        self.restore = Restore::TxDcPwdet(capture(port));
        apply(port);
        Ok(())
    }

    /// Restore the saved TX-DC fields and only then release the slot.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn restore_txdc_with(
        &mut self,
        restore: impl FnOnce(TxDcPwdetFields),
    ) -> Result<(), TxDcPwdetRestoreError> {
        let Restore::TxDcPwdet(fields) = self.restore else {
            return Err(TxDcPwdetRestoreError::RestoreNotPending);
        };
        restore(fields);
        self.restore = Restore::Empty;
        Ok(())
    }

    pub(crate) fn prepare_txiq_with(
        &mut self,
        capture: impl FnOnce() -> TxIqToneControlFields,
    ) -> Result<(), TxIqToneControlPrepareError> {
        if self.temperature_unavailable() {
            return Err(TxIqToneControlPrepareError::TemperatureUnavailable);
        }
        if self.restore != Restore::Empty {
            return Err(TxIqToneControlPrepareError::RestorePending);
        }
        self.restore = Restore::TxIqToneControl(capture());
        Ok(())
    }

    pub(crate) fn restore_txiq_with(
        &mut self,
        restore: impl FnOnce(TxIqToneControlFields),
    ) -> Result<(), TxIqToneControlRestoreError> {
        let Restore::TxIqToneControl(fields) = self.restore else {
            return Err(TxIqToneControlRestoreError::RestoreNotPending);
        };
        restore(fields);
        self.restore = Restore::Empty;
        Ok(())
    }

    /// Push one RX-DCO control capture onto the two-entry LIFO.
    ///
    /// The crystal-duty operation masks this field around a nested RX-DCO
    /// calibration which independently performs the same sequence.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn prepare_rx_dco_with(
        &mut self,
        capture: impl FnOnce() -> RxDcoControlField,
    ) -> Result<(), RxDcoControlPrepareError> {
        if self.temperature_unavailable() {
            return Err(RxDcoControlPrepareError::TemperatureUnavailable);
        }
        self.restore = match self.restore {
            Restore::Empty => Restore::RxDcoControlOne(capture()),
            Restore::RxDcoControlOne(first) => Restore::RxDcoControlTwo(first, capture()),
            Restore::RxDcoControlTwo(..) => return Err(RxDcoControlPrepareError::RestoreStackFull),
            _ => return Err(RxDcoControlPrepareError::RestorePending),
        };
        Ok(())
    }

    /// Restore the most recent RX-DCO control capture.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn restore_rx_dco_with(
        &mut self,
        restore: impl FnOnce(RxDcoControlField),
    ) -> Result<(), RxDcoControlRestoreError> {
        let (field, next) = match self.restore {
            Restore::RxDcoControlOne(first) => (first, Restore::Empty),
            Restore::RxDcoControlTwo(first, second) => (second, Restore::RxDcoControlOne(first)),
            _ => return Err(RxDcoControlRestoreError::RestoreNotPending),
        };
        restore(field);
        self.restore = next;
        Ok(())
    }

    pub(crate) fn prepare_bluetooth_tx_power_control(
        &mut self,
    ) -> Result<(), BluetoothTxPowerControlPrepareError> {
        if self.temperature_unavailable() {
            return Err(BluetoothTxPowerControlPrepareError::TemperatureUnavailable);
        }
        if self.restore != Restore::Empty {
            return Err(BluetoothTxPowerControlPrepareError::RestorePending);
        }
        self.restore = Restore::BluetoothTxPowerControl {
            low: 0,
            high: super::i2c::UNCAPTURED_HIGH,
        };
        Ok(())
    }

    pub(crate) fn capture_bluetooth_tx_power_control_low(
        &mut self,
        value: u8,
    ) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Restore::BluetoothTxPowerControl { low, .. } = &mut self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        *low = value;
        Ok(())
    }

    pub(crate) fn capture_bluetooth_tx_power_control_high(
        &mut self,
        value: Placed,
    ) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Restore::BluetoothTxPowerControl { high, .. } = &mut self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        *high = value;
        Ok(())
    }

    pub(crate) fn bluetooth_tx_power_control_values(
        &self,
    ) -> Result<(u8, Placed), BluetoothTxPowerControlRestoreError> {
        let Restore::BluetoothTxPowerControl { low, high } = self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        Ok((low, high))
    }

    pub(crate) fn finish_bluetooth_tx_power_control_restore(
        &mut self,
    ) -> Result<(), BluetoothTxPowerControlRestoreError> {
        if !self.bluetooth_tx_power_control_pending() {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        }
        self.restore = Restore::Empty;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
