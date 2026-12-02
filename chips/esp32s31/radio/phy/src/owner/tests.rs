use super::*;
use crate::{PhyConfig, PhyState};
use oer_chips_esp32s31_hal::radio::domain::Written;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::esp32s31_default());
    assert_eq!(tracking_due(&state, at(0)), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(5_000_000)),
        Tracking::NotBefore(at(6_000_000))
    );
    assert_eq!(
        tracking_due(&state, at(6_000_000)),
        Tracking::NotBefore(at(6_000_000)),
        "exactly the period is not more than it"
    );
    assert_eq!(tracking_due(&state, at(6_000_001)), Tracking::Due);
}

#[test]
fn an_instant_before_the_last_pass_waits_for_the_period() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1)),
        Tracking::NotBefore(at(6_000_000))
    );
}

/// A guard over a test's core, counting its stops.
fn open(stops: &core::cell::Cell<u8>) -> RfOpen<Counted<'_>> {
    RfOpen(Core::new(Counted {
        stops,
        state: PhyState::new(PhyConfig::esp32s31_default()),
    }))
}

/// A transition, as `close` makes it: the core moves, nothing stops.
fn closed(open: RfOpen<Counted<'_>>) -> RfClosed<Counted<'_>> {
    let RfOpen(core) = open;
    RfClosed(core)
}

/// A transition, as `wake` makes it.
fn woken(closed: RfClosed<Counted<'_>>) -> RfOpen<Counted<'_>> {
    let RfClosed(core) = closed;
    RfOpen(core)
}

/// An operation that fails, as a close whose edge misses its bound: the
/// core it took is dropped.
fn failed_close(open: RfOpen<Counted<'_>>) -> Result<RfClosed<Counted<'_>>, ()> {
    let RfOpen(_core) = open;
    Err(())
}

#[test]
fn a_guard_let_go_takes_the_phy_down_once() {
    let stops = core::cell::Cell::new(0);
    let guard = open(&stops);
    assert_eq!(stops.get(), 0);
    drop(guard);
    assert_eq!(stops.get(), 1);
    let closed = closed(open(&stops));
    drop(closed);
    assert_eq!(stops.get(), 2, "from RF closed too");
}

#[test]
fn a_transition_takes_nothing_down() {
    let stops = core::cell::Cell::new(0);
    let guard = woken(closed(woken(closed(open(&stops)))));
    assert_eq!(stops.get(), 0);
    drop(guard);
    assert_eq!(stops.get(), 1);
}

#[test]
fn a_failure_inside_an_operation_takes_the_phy_down_once() {
    let stops = core::cell::Cell::new(0);
    assert!(failed_close(open(&stops)).is_err());
    assert_eq!(stops.get(), 1);
}

#[test]
fn the_last_pass_outlives_rf_closed() {
    let stops = core::cell::Cell::new(0);
    let mut guard = open(&stops);
    guard.0.parts().state_mut().mark_tracked(at(7));
    let closed = closed(guard);
    assert_eq!(closed.state().tracked_at(), Some(at(7)));
    let open = woken(closed);
    assert_eq!(open.state().tracked_at(), Some(at(7)));
}

#[test]
fn the_calibration_cache_is_the_live_state_s() {
    let stops = core::cell::Cell::new(0);
    let mut open = open(&stops);
    let identity = crate::PhyCalibrationIdentity {
        rf_cal_version: 7,
        base_mac_address: [1, 2, 3, 4, 5, 6],
        mac_extension: 0x0908,
    };
    let before = *open.calibration_cache(identity).snapshot();
    // A later write to the registered state is in the next capture: the
    // reading is of the state as it is, not of the registration's end.
    open.0.parts().state_mut().apply_rc_calibration(45);
    let after = open.calibration_cache(identity);
    assert!(after.matches(identity));
    assert_ne!(*after.snapshot(), before);
    assert_eq!(
        after.snapshot(),
        open.state().calibration_cache(identity).snapshot()
    );
}

#[test]
fn a_threshold_reaches_the_registered_state() {
    let stops = core::cell::Cell::new(0);
    let mut open = open(&stops);
    open.set_calibration_threshold(crate::CalibrationThreshold::Diagnostic(0));
    assert_eq!(
        open.state()
            .temperature_tracking_debug()
            .calibration_threshold_override(),
        Some(0)
    );
}

/// What the slot owed, as the take-down writes it back.
#[derive(Debug, PartialEq)]
enum Wrote {
    TxDc,
    TxIq,
    RxDco(oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField),
    Read(oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister),
    Write(
        oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        u8,
    ),
}

/// A record of the writes; each high register reads `byte`, and an analog
/// access from `fail_at` on misses its bound.
struct Record {
    wrote: std::vec::Vec<Wrote>,
    byte: u8,
    fail_at: usize,
}

impl Record {
    fn new(byte: u8, fail_at: usize) -> Self {
        Self {
            wrote: std::vec::Vec::new(),
            byte,
            fail_at,
        }
    }

    fn analog(&mut self, wrote: Wrote) -> Result<(), ()> {
        let missed = self.wrote.len() >= self.fail_at;
        self.wrote.push(wrote);
        if missed { Err(()) } else { Ok(()) }
    }
}

impl WriteBackPort for Record {
    type Error = ();
    fn txdc(&mut self, _fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxDcPwdetFields) {
        self.wrote.push(Wrote::TxDc);
    }
    fn txiq(
        &mut self,
        _fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxIqToneControlFields,
    ) {
        self.wrote.push(Wrote::TxIq);
    }
    fn rx_dco(&mut self, field: oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField) {
        self.wrote.push(Wrote::RxDco(field));
    }
    fn read(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    ) -> Result<u8, ()> {
        self.analog(Wrote::Read(register)).map(|()| self.byte)
    }
    fn write(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), ()> {
        self.analog(Wrote::Write(register, value))
    }
}

#[test]
fn what_was_owed_is_written_back_newest_rx_dco_first() {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField;
    let (first, second) = (
        RxDcoControlField::for_host_test(1),
        RxDcoControlField::for_host_test(2),
    );
    let cases = [
        (Owed::Nothing, std::vec![]),
        (Owed::TxDcPwdet(Default::default()), std::vec![Wrote::TxDc]),
        (
            Owed::TxIqToneControl(Default::default()),
            std::vec![Wrote::TxIq],
        ),
        (
            Owed::RxDcoControl(first, None),
            std::vec![Wrote::RxDco(first)],
        ),
        (
            Owed::RxDcoControl(second, Some(first)),
            std::vec![Wrote::RxDco(second), Wrote::RxDco(first)],
        ),
    ];
    for (owed, expected) in cases {
        let mut record = Record::new(0, usize::MAX);
        assert_eq!(write_back(&mut record, owed), Written::NotNeeded);
        assert_eq!(record.wrote, expected);
    }
}

/// The Bluetooth control's low byte goes to both low registers and its
/// high field into each high register's other lanes as read; a miss is
/// recorded and every register is still attempted (a high register whose
/// read missed has no byte to merge, so it is not written).
#[test]
fn the_bluetooth_control_is_written_back_whole_and_a_miss_is_recorded() {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister as Register;
    let high = oer_chips_esp32s31_hal::radio::phy::i2c::analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0
        .value_in(0xff);
    let owed = Owed::BluetoothTxPowerControl { low: 0x5a, high };
    let byte = 0x00;
    let mut record = Record::new(byte, usize::MAX);
    assert_eq!(write_back(&mut record, owed), Written::Made);
    assert_eq!(
        record.wrote,
        [
            Wrote::Write(Register::Low0, 0x5a),
            Wrote::Write(Register::Low1, 0x5a),
            Wrote::Read(Register::High0),
            Wrote::Write(Register::High0, high.apply(byte)),
            Wrote::Read(Register::High1),
            Wrote::Write(Register::High1, high.apply(byte)),
        ]
    );
    let mut missed = Record::new(byte, 1);
    assert_eq!(write_back(&mut missed, owed), Written::Missed);
    assert_eq!(
        missed.wrote,
        [
            Wrote::Write(Register::Low0, 0x5a),
            Wrote::Write(Register::Low1, 0x5a),
            Wrote::Read(Register::High0),
            Wrote::Read(Register::High1),
        ],
        "every register is still attempted"
    );
}

#[test]
fn the_record_is_read_through_either_guard_and_outlives_rf_closed() {
    use crate::record::{PhyRecord, Transaction, WaitSite};
    use oer_chips_esp32s31_hal::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
    let stops = core::cell::Cell::new(0);
    let mut guard = open(&stops);
    assert_eq!(*guard.state().record(), PhyRecord::Clean);
    let command = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);
    guard
        .0
        .parts()
        .state_mut()
        .record_mut()
        .exhausted(WaitSite::WakePbusClear, Transaction::Pbus(command));
    let closed = closed(guard);
    assert_eq!(closed.state().record().count(), 1);
    let open = woken(closed);
    assert_eq!(
        open.state().record().last().map(|last| last.site),
        Some(WaitSite::WakePbusClear)
    );
}
