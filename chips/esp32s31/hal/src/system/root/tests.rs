use super::RadioHardware;
use crate::{
    radio::domain::{AnalogRestore, RadioDomain},
    radio::phy::restore::{PhyRouteState, RestorePort},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Restore {
    TxDcPwdet,
    TxIqToneControl,
    RxDcoControl,
    BluetoothTxPowerControl,
}

impl Restore {
    const ALL: [Self; 4] = [
        Self::TxDcPwdet,
        Self::TxIqToneControl,
        Self::RxDcoControl,
        Self::BluetoothTxPowerControl,
    ];

    fn occupy(self, slot: &mut PhyRouteState) {
        match self {
            Self::TxDcPwdet => slot.occupy_txdc_for_test(),
            Self::TxIqToneControl => slot.occupy_txiq_for_test(),
            Self::RxDcoControl => slot.occupy_rx_dco_for_test(),
            Self::BluetoothTxPowerControl => slot.occupy_bluetooth_tx_power_control_for_test(),
        }
    }
}

/// The writes a restore's end makes, recorded.
#[derive(Default)]
struct Writes(std::vec::Vec<Restore>);

impl RestorePort for Writes {
    fn restore_txdc(&mut self, _fields: crate::radio::phy::baseband::TxDcPwdetFields) {
        self.0.push(Restore::TxDcPwdet);
    }
    fn restore_txiq(&mut self, _fields: crate::radio::phy::baseband::TxIqToneControlFields) {
        self.0.push(Restore::TxIqToneControl);
    }
    fn restore_rx_dco(&mut self, _field: crate::radio::phy::rx_dco::RxDcoControlField) {
        self.0.push(Restore::RxDcoControl);
    }
}

/// Every pending restore is ended by its writes, the Bluetooth control's
/// by the caller's analog writes or their recorded miss; the slot is then
/// empty and a second end writes nothing.
#[test]
fn every_pending_restore_ends_by_its_writes() {
    for restore in Restore::ALL {
        let mut slot = PhyRouteState::for_host_test();
        restore.occupy(&mut slot);
        let mut writes = Writes::default();
        let left = slot.end_register_restores(&mut writes);
        match restore {
            Restore::BluetoothTxPowerControl => {
                assert_eq!(left, AnalogRestore::Bluetooth);
                assert!(writes.0.is_empty());
                assert!(slot.bluetooth_tx_power_control_pending());
                slot.abandon_bluetooth_restore();
            }
            other => {
                assert_eq!(left, AnalogRestore::None);
                assert_eq!(writes.0, [other]);
            }
        }
        assert!(!slot.restore_pending(), "{restore:?} left the slot pending");
        let mut again = Writes::default();
        assert_eq!(slot.end_register_restores(&mut again), AnalogRestore::None);
        assert!(again.0.is_empty());
    }
}

/// Two nested RX-DCO captures are written back newest first.
#[test]
fn nested_rx_dco_captures_end_newest_first() {
    let mut slot = PhyRouteState::for_host_test();
    slot.occupy_rx_dco_for_test();
    slot.occupy_second_rx_dco_for_test();
    let mut writes = Writes::default();
    assert_eq!(slot.end_register_restores(&mut writes), AnalogRestore::None);
    assert_eq!(writes.0, [Restore::RxDcoControl, Restore::RxDcoControl]);
    assert!(!slot.restore_pending());
}

/// Begin one registration in `shared`.
fn register(shared: &mut RadioDomain) -> crate::system::owner::PhyRegistrationEpoch {
    shared.begin_registration_for_host_test().epoch()
}

#[test]
fn a_split_reunites_and_retires_the_registration() {
    let (mut shared, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let first = register(&mut shared);
    let second = register(&mut shared);
    assert_ne!(first, second);
    let hardware = RadioHardware::reunite(shared, partitions);

    // Returning to the neutral root retires the registration.
    let (mut shared, _partitions) = hardware.split(crate::system::root::host_place());
    {
        let radio = &mut shared;
        assert_eq!(radio.registration_epoch(), None);
    }
    let third = register(&mut shared);
    assert!(third != first && third != second);
}
