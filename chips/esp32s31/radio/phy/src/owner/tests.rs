use super::*;
use crate::{PhyConfig, PhyState};
use oer_chips_esp32s31_hal::radio::domain::Written;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::production());
    assert_eq!(tracking_due(&state, at(0)), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::production());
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
    let mut state = PhyState::new(PhyConfig::production());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1)),
        Tracking::NotBefore(at(6_000_000))
    );
}

/// A guard over a test's core, counting its stops.
fn open(stops: &core::cell::Cell<u8>) -> RfOpen<Counted<'_>> {
    RfOpen(
        Core::new(Counted {
            stops,
            state: PhyState::new(PhyConfig::production()),
        }),
        crate::channel::REGISTRATION_CHANNEL,
        (),
    )
}

/// A transition, as `close` makes it: the core moves, nothing stops.
fn closed(open: RfOpen<Counted<'_>>) -> RfClosed<Counted<'_>> {
    let RfOpen(core, channel, ()) = open;
    RfClosed(core, channel)
}

/// A transition, as `wake` makes it.
fn woken(closed: RfClosed<Counted<'_>>) -> RfOpen<Counted<'_>> {
    let RfClosed(core, channel) = closed;
    RfOpen(core, channel, ())
}

/// An operation that fails, as a close whose edge misses its bound: the
/// core it took is dropped.
fn failed_close(open: RfOpen<Counted<'_>>) -> Result<RfClosed<Counted<'_>>, ()> {
    let RfOpen(_core, _, ()) = open;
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
fn the_calibration_snapshot_is_the_live_state_s() {
    let stops = core::cell::Cell::new(0);
    let mut open = open(&stops);
    let before = open.calibration_snapshot();
    // A later write to the registered state is in the next snapshot: the
    // reading is of the state as it is, not of the registration's end.
    open.0.parts().state_mut().write_cold_results_for_tests(
        crate::calibration::cold::ColdResults::new(
            crate::analog::i2c::PhyRfInitParameterSnapshot::new(
                crate::analog::i2c::RcCalibration::of(45),
                0,
            ),
            [0; 3],
        ),
    );
    let after = open.calibration_snapshot();
    assert_ne!(after, before);
    assert_eq!(after, open.state().calibration_snapshot(open.channel()));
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
fn what_was_owed_is_written_back() {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    let cases = [
        (Owed::Nothing, std::vec![]),
        (Owed::TxDcPwdet(Default::default()), std::vec![Wrote::TxDc]),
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
    assert_eq!(*guard.state().record(), PhyRecord::CLEAN);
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

/// `future` polled to its end: the guard's operations over a test's
/// parts end at their first poll.
fn ended<F: core::future::Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("a test's operation ends at its first poll"),
    }
}

/// Channel 14 at 20 MHz.
const FOURTEEN: crate::channel::ChannelRequest = crate::channel::ChannelRequest {
    frequency: crate::channel::CHANNEL_14,
    width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
};

/// A guard over a test's core whose registration chose channel 14's
/// option, on the registration's channel.
fn open_with_the_mic(stops: &core::cell::Cell<u8>) -> RfOpen<Counted<'_>> {
    RfOpen(
        Core::new(Counted {
            stops,
            state: PhyState::new(
                PhyConfig::production().with_channel_14_mic(crate::Channel14Mic::On),
            ),
        }),
        crate::channel::REGISTRATION_CHANNEL,
        (),
    )
}

/// A tuning that succeeds: the guard holds its channel, which the cap and
/// the snapshot read; channel 14 with its option capped.
#[test]
fn a_channel_tuned_is_the_guard_s_and_its_cap_and_snapshot_read_it() {
    let stops = core::cell::Cell::new(0);
    let mut open = open_with_the_mic(&stops);
    assert_eq!(open.channel(), crate::channel::REGISTRATION_CHANNEL);
    assert_eq!(open.channel_power_cap(), crate::PhyChannelPowerCap::None);
    assert_eq!(open.calibration_snapshot().wifi.calibration_channel, 11);
    let tuned: Result<(), ()> = ended(open.tune(FOURTEEN, async |_, _, request| {
        assert_eq!(request, FOURTEEN);
        Ok(())
    }));
    assert_eq!(tuned, Ok(()));
    assert_eq!(open.channel(), FOURTEEN);
    assert_eq!(
        open.channel_power_cap(),
        crate::PhyChannelPowerCap::Channel14Mic
    );
    assert_eq!(open.calibration_snapshot().wifi.calibration_channel, 14);
}

/// A tuning that fails leaves the guard on the channel it held.
#[test]
fn a_failed_tuning_keeps_the_channel_the_guard_held() {
    let stops = core::cell::Cell::new(0);
    let mut open = open_with_the_mic(&stops);
    let tuned: Result<(), &str> =
        ended(open.tune(FOURTEEN, async |_, _, _| Err("the tuning failed")));
    assert_eq!(tuned, Err("the tuning failed"));
    assert_eq!(open.channel(), crate::channel::REGISTRATION_CHANNEL);
    assert_eq!(open.channel_power_cap(), crate::PhyChannelPowerCap::None);
    assert_eq!(stops.get(), 0);
}

/// Close and wake carry the guard's channel: the wake is handed it, and
/// the open guard after it holds it.
#[test]
fn close_and_wake_carry_the_channel() {
    let stops = core::cell::Cell::new(0);
    let mut open = open_with_the_mic(&stops);
    let tuned: Result<(), ()> = ended(open.tune(FOURTEEN, async |_, _, _| Ok(())));
    assert_eq!(tuned, Ok(()));
    let closed = open
        .close_with(|_, ()| Ok::<(), ()>(()))
        .expect("the close ends");
    assert_eq!(closed.channel(), FOURTEEN);
    assert_eq!(
        closed.channel_power_cap(),
        crate::PhyChannelPowerCap::Channel14Mic
    );
    let woken = ended(closed.wake_with(async |_, channel| {
        assert_eq!(channel, FOURTEEN);
        Ok::<(), ()>(())
    }))
    .expect("the wake ends");
    assert_eq!(woken.channel(), FOURTEEN);
    assert_eq!(woken.calibration_snapshot().wifi.calibration_channel, 14);
    assert_eq!(stops.get(), 0);
}

/// A close or a wake that fails drops the core: the PHY is taken down
/// once.
#[test]
fn a_failed_close_or_wake_takes_the_phy_down() {
    let stops = core::cell::Cell::new(0);
    assert!(
        open_with_the_mic(&stops)
            .close_with(|_, ()| Err::<(), ()>(()))
            .is_err()
    );
    assert_eq!(stops.get(), 1);
    let closed = open_with_the_mic(&stops)
        .close_with(|_, ()| Ok::<(), ()>(()))
        .expect("the close ends");
    assert!(ended(closed.wake_with(async |_, _| Err::<(), ()>(()))).is_err());
    assert_eq!(stops.get(), 2);
}
