use std::{cell::RefCell, collections::VecDeque, vec::Vec};

use crate::radio::phy::i2c::Placed;

use super::{
    BluetoothTxPowerControlAction, BluetoothTxPowerControlCompletion, BluetoothTxPowerControlError,
    BluetoothTxPowerControlI2cAccess, BluetoothTxPowerControlObservation,
    BluetoothTxPowerControlOperation, BluetoothTxPowerControlPrepareError,
    BluetoothTxPowerControlRegister, BluetoothTxPowerControlRestoreError,
    BluetoothTxPowerControlTransaction, UNCAPTURED_HIGH,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    Read(BluetoothTxPowerControlRegister),
    Write(BluetoothTxPowerControlRegister, u8),
}

struct FakeI2c {
    restore: Option<(u8, Placed)>,
    reads: RefCell<VecDeque<u8>>,
    operations: Vec<Operation>,
    busy_starts: u8,
}

impl FakeI2c {
    fn new(reads: impl IntoIterator<Item = u8>) -> Self {
        Self {
            restore: None,
            reads: RefCell::new(reads.into_iter().collect()),
            operations: Vec::new(),
            busy_starts: 0,
        }
    }

    fn accept_start(&mut self) -> Result<(), ()> {
        if self.busy_starts == 0 {
            Ok(())
        } else {
            self.busy_starts -= 1;
            Err(())
        }
    }
}

impl BluetoothTxPowerControlI2cAccess for FakeI2c {
    fn reserve_restore(&mut self) -> Result<(), BluetoothTxPowerControlPrepareError> {
        if self.restore.is_some() {
            Err(BluetoothTxPowerControlPrepareError::RestorePending)
        } else {
            self.restore = Some((0, UNCAPTURED_HIGH));
            Ok(())
        }
    }

    fn capture_low(&mut self, value: u8) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Some((_, high)) = self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        self.restore = Some((value, high));
        Ok(())
    }

    fn capture_high(&mut self, value: Placed) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Some((low, _)) = self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        self.restore = Some((low, value));
        Ok(())
    }

    fn restore_values(&self) -> Result<(u8, Placed), BluetoothTxPowerControlRestoreError> {
        self.restore
            .ok_or(BluetoothTxPowerControlRestoreError::RestoreNotPending)
    }

    fn finish_restore(&mut self) -> Result<(), BluetoothTxPowerControlRestoreError> {
        self.restore_values()?;
        self.restore = None;
        Ok(())
    }

    fn start_read(&mut self, register: BluetoothTxPowerControlRegister) -> Result<(), ()> {
        self.accept_start()?;
        self.operations.push(Operation::Read(register));
        Ok(())
    }

    fn start_write(
        &mut self,
        register: BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), ()> {
        self.accept_start()?;
        self.operations.push(Operation::Write(register, value));
        Ok(())
    }

    fn observe_read(&self) -> Result<u8, ()> {
        self.reads.borrow_mut().pop_front().ok_or(())
    }

    fn observe_write(&self) -> Result<(), ()> {
        Ok(())
    }
}

fn drive(
    transaction: &mut BluetoothTxPowerControlTransaction,
    access: &mut FakeI2c,
) -> BluetoothTxPowerControlCompletion {
    for _ in 0..32 {
        match transaction.action() {
            BluetoothTxPowerControlAction::StartCommand => {
                transaction.start_with(access).unwrap();
            }
            BluetoothTxPowerControlAction::AwaitCompletionEdge => {
                assert_eq!(
                    transaction.observe_with(access).unwrap(),
                    BluetoothTxPowerControlObservation::EdgeConsumed
                );
            }
            BluetoothTxPowerControlAction::Complete(completion) => return completion,
        }
    }
    panic!("Bluetooth TX-power control transaction exceeded its finite plan")
}

#[test]
fn prepare_configure_and_restore_preserve_analog_order_and_snapshot() {
    let mut access = FakeI2c::new([0xa5, 0xd5]);
    let mut prepare =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    assert_eq!(
        drive(&mut prepare, &mut access),
        BluetoothTxPowerControlCompletion::RestorePrepared
    );
    assert_eq!(
        access.restore.map(|(low, high)| (low, high.value())),
        Some((0xa5, 0x15))
    );

    access.operations.clear();
    *access.reads.borrow_mut() = [0xc0, 0x80].into_iter().collect();
    let mut configure = BluetoothTxPowerControlTransaction::new(
        BluetoothTxPowerControlOperation::ConfigureCalibration,
    );
    assert_eq!(
        drive(&mut configure, &mut access),
        BluetoothTxPowerControlCompletion::CalibrationConfigured
    );
    assert_eq!(
        access.operations,
        [
            Operation::Write(BluetoothTxPowerControlRegister::Low0, 2),
            Operation::Write(BluetoothTxPowerControlRegister::Low1, 2),
            Operation::Read(BluetoothTxPowerControlRegister::High0),
            Operation::Write(BluetoothTxPowerControlRegister::High0, 0xc2),
            Operation::Read(BluetoothTxPowerControlRegister::High1),
            Operation::Write(BluetoothTxPowerControlRegister::High1, 0x82),
        ]
    );

    access.operations.clear();
    *access.reads.borrow_mut() = [0xc0, 0x80].into_iter().collect();
    let mut restore =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::Restore);
    assert_eq!(
        drive(&mut restore, &mut access),
        BluetoothTxPowerControlCompletion::Restored
    );
    assert_eq!(
        access.operations,
        [
            Operation::Write(BluetoothTxPowerControlRegister::Low0, 0xa5),
            Operation::Write(BluetoothTxPowerControlRegister::Low1, 0xa5),
            Operation::Read(BluetoothTxPowerControlRegister::High0),
            Operation::Write(BluetoothTxPowerControlRegister::High0, 0xd5),
            Operation::Read(BluetoothTxPowerControlRegister::High1),
            Operation::Write(BluetoothTxPowerControlRegister::High1, 0x95),
        ]
    );
    assert_eq!(access.restore, None);
}

#[test]
fn prepare_rejects_an_owned_restore_before_starting_i2c() {
    let mut access = FakeI2c::new([]);
    access.restore = Some((0, UNCAPTURED_HIGH));
    let mut transaction =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    assert_eq!(
        transaction.start_with(&mut access),
        Err(BluetoothTxPowerControlError::RestorePending)
    );
    assert!(access.operations.is_empty());
}

#[test]
fn prepare_retries_a_busy_first_command_without_reserving_restore_twice() {
    let mut access = FakeI2c::new([0xa5, 0xd5]);
    access.busy_starts = 1;
    let mut transaction =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);

    assert_eq!(
        transaction.start_with(&mut access),
        Err(BluetoothTxPowerControlError::BusyAtStart)
    );
    assert_eq!(
        transaction.action(),
        BluetoothTxPowerControlAction::StartCommand
    );
    assert!(access.operations.is_empty());

    assert_eq!(
        drive(&mut transaction, &mut access),
        BluetoothTxPowerControlCompletion::RestorePrepared
    );
    assert_eq!(
        access.restore.map(|(low, high)| (low, high.value())),
        Some((0xa5, 0x15))
    );
}
