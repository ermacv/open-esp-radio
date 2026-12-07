use crate::radio::phy::baseband::TxDcPwdetFields;

use super::{PhyRouteState, TxDcPwdetPrepareError, TxDcPwdetRestoreError};
use std::{cell::RefCell, vec::Vec};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RestoreEvent {
    Capture,
    Prepare,
    Restore,
}

#[test]
fn txdc_restore_slot_rejects_interlopers_and_preserves_operation_order() {
    let mut slot = PhyRouteState::powered_for_test();
    let events = RefCell::new(Vec::new());
    slot.prepare_txdc_with(
        &mut (),
        |()| {
            events.borrow_mut().push(RestoreEvent::Capture);
            TxDcPwdetFields::default()
        },
        |()| events.borrow_mut().push(RestoreEvent::Prepare),
    )
    .unwrap();
    assert_eq!(
        events.borrow().as_slice(),
        [RestoreEvent::Capture, RestoreEvent::Prepare]
    );

    let rejected = slot.prepare_txdc_with(
        &mut (),
        |()| panic!("occupied restore slot must not capture registers"),
        |()| panic!("occupied restore slot must not prepare registers"),
    );
    assert_eq!(rejected, Err(TxDcPwdetPrepareError::RestorePending));
    assert_eq!(
        events.borrow().as_slice(),
        [RestoreEvent::Capture, RestoreEvent::Prepare]
    );

    slot.restore_txdc_with(|_| {
        events.borrow_mut().push(RestoreEvent::Restore);
    })
    .unwrap();
    assert_eq!(
        events.borrow().as_slice(),
        [
            RestoreEvent::Capture,
            RestoreEvent::Prepare,
            RestoreEvent::Restore
        ]
    );

    let rejected =
        slot.restore_txdc_with(|_| panic!("empty restore slot must not touch registers"));
    assert_eq!(rejected, Err(TxDcPwdetRestoreError::RestoreNotPending));
}

#[test]
fn bluetooth_tx_power_restore_owns_the_slot_until_finished() {
    let mut slot = PhyRouteState::powered_for_test();
    assert!(slot.bluetooth_tx_power_control_values().is_err());
    slot.prepare_bluetooth_tx_power_control().unwrap();
    slot.capture_bluetooth_tx_power_control_low(3).unwrap();
    let high = super::super::i2c::UNCAPTURED_HIGH;
    let seven = oer_chips_esp32s31_pac::analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0
        .value_in(7);
    assert_ne!(seven, high);
    slot.capture_bluetooth_tx_power_control_high(seven).unwrap();
    assert_eq!(slot.bluetooth_tx_power_control_values(), Ok((3, seven)));
    assert!(slot.prepare_bluetooth_tx_power_control().is_err());
    let rejected = slot.prepare_txdc_with(
        &mut (),
        |()| panic!("Bluetooth owner must exclude TX-DC capture"),
        |()| panic!("Bluetooth owner must exclude TX-DC preparation"),
    );
    assert_eq!(rejected, Err(TxDcPwdetPrepareError::RestorePending));

    slot.finish_bluetooth_tx_power_control_restore().unwrap();
    assert!(!slot.bluetooth_tx_power_control_pending());
    assert!(slot.finish_bluetooth_tx_power_control_restore().is_err());
}

/// Each pending obligation is answered with its saved fields; the slot then
/// holds none and keeps TSENS's acquisition.
#[test]
fn the_slot_answers_what_is_owed_once_and_keeps_tsens() {
    use super::{Owed, Restore};
    let low = 7;
    let high = crate::radio::phy::i2c::UNCAPTURED_HIGH;
    let cases = [
        (
            Restore::TxDcPwdet(TxDcPwdetFields::default()),
            Owed::TxDcPwdet(TxDcPwdetFields::default()),
        ),
        (
            Restore::BluetoothTxPowerControl { low, high },
            Owed::BluetoothTxPowerControl { low, high },
        ),
    ];
    for (pending, owed) in cases {
        let mut slot = PhyRouteState::for_host_test();
        slot.restore = pending;
        assert_eq!(slot.take_owed(), owed);
        assert_eq!(slot.restore, Restore::Empty);
        assert_eq!(slot.take_owed(), Owed::Nothing);
    }
    let mut idle = PhyRouteState::for_host_test();
    assert_eq!(idle.take_owed(), Owed::Nothing);
    assert_eq!(idle.restore, Restore::TemperatureIdle, "TSENS as it was");
}

/// The Bluetooth preparation names what refuses it, starts from a low byte
/// of zero and an uncaptured high field, and its end leaves TSENS held.
#[test]
fn the_bluetooth_restore_refuses_by_name_starts_uncaptured_and_ends_with_tsens_held() {
    use super::{
        BluetoothTxPowerControlPrepareError, BluetoothTxPowerControlRestoreError, Restore,
    };
    let mut idle = PhyRouteState::for_host_test();
    assert_eq!(
        idle.prepare_bluetooth_tx_power_control(),
        Err(BluetoothTxPowerControlPrepareError::TemperatureUnavailable)
    );
    assert_eq!(idle.restore, Restore::TemperatureIdle);

    let mut slot = PhyRouteState::powered_for_test();
    slot.prepare_bluetooth_tx_power_control().unwrap();
    assert_eq!(
        slot.bluetooth_tx_power_control_values(),
        Ok((0, crate::radio::phy::i2c::UNCAPTURED_HIGH))
    );
    assert_eq!(
        slot.prepare_bluetooth_tx_power_control(),
        Err(BluetoothTxPowerControlPrepareError::RestorePending)
    );
    slot.finish_bluetooth_tx_power_control_restore().unwrap();
    assert_eq!(slot.restore, Restore::Empty, "TSENS stays acquired");
    assert_eq!(
        slot.finish_bluetooth_tx_power_control_restore(),
        Err(BluetoothTxPowerControlRestoreError::RestoreNotPending)
    );
}
