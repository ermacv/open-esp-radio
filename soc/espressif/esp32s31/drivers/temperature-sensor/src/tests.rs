//! The sensor over the journal: when it is waited for, and when it is not. The timer is the
//! journal's, whose waits end at once with the time at their instant.

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked};
use oer_portable_time_contracts_settle::{Settle, SettleLimit};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::Range,
    radio::{
        domain::PhyModule,
        phy::registers::journal::{JournalPlacement, RadioMemories, with_phy_module},
    },
    system::owner::SensorAccess,
};
use oer_soc_espressif_esp32s31_testing_models::{
    analog_bus::{AnalogAsWritten, AnalogMaster, HostScript},
    host_idle::HostIdle,
    phy::{
        devices::PhyDevices,
        pbus::{PbusScript, WifiBaseband},
    },
};

use super::*;

type Devices = PhyDevices<AsWritten, AnalogAsWritten>;
type Log = JournalLog<Devices>;
type Placed<'l> = JournalPlacement<'l, Devices, Unmarked>;

/// The end of a future whose waits end at once.
fn end<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(ended) => ended,
        Poll::Pending => panic!("the journal's timer ends a wait at once"),
    }
}

/// `body` with the sensor off, the PHY's module that has its bus, and the time.
fn over(
    hosts: HostIdle,
    body: impl for<'l> FnOnce(&'l Log, TemperatureSensor<'_, Placed<'l>>, PhyModule<'_, Placed<'l>>),
) {
    let mut log = Log::new(PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(hosts),
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        ),
        AsWritten,
    ));
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    with_phy_module(log, memories, |module, (mut device, mut side)| {
        body(log, TemperatureSensor::take(&mut device, &mut side), module);
    })
    .expect("each memory holds its block's window");
}

/// The wait of one bus command.
fn command(log: &Log) -> Settle<'_, Log> {
    let limit = SettleLimit::new(Duration::from_micros(20)).expect("a settle's length");
    Settle::new(limit, log)
}

/// How long the sensor is waited for from here.
fn waited(log: &Log, powered: &mut Powered<'_, Placed<'_>>) -> Duration {
    let from = Clock::now(log);
    drop(end(powered.settled(log)));
    Clock::now(log).saturating_duration_since(from)
}

fn passed(log: &Log, time: Duration) {
    log.time()
        .advance(u32::try_from(time.as_micros()).expect("a test's time"));
}

const NOTHING: Duration = Duration::from_micros(0);

#[test]
fn behind_a_power_on_what_is_left_of_its_time_is_waited_once() {
    over(HostIdle::AtFirstRead, |log, mut sensor, _module| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        passed(log, Duration::from_micros(150));
        assert_eq!(waited(log, &mut powered), Duration::from_micros(50));
        assert_eq!(waited(log, &mut powered), NOTHING);
        // A new power-on has its own time.
        let mut powered = powered.switch_off().power_on(|| {}, log);
        assert_eq!(waited(log, &mut powered), BEHIND_POWER_ON);
        drop(powered);
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        passed(log, BEHIND_POWER_ON);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

#[test]
fn a_range_written_is_waited_for_from_the_sensor_s_return() {
    over(HostIdle::AtFirstRead, |log, mut sensor, mut module| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        let mut settled = end(powered.settled(log));
        module
            .clocked()
            .sensed(settled.reader())
            .write_temperature_range(Range::To50, command(log))
            .expect("the bus answers");
        // The operation goes on, and gives the sensor back.
        passed(log, Duration::from_micros(1_000));
        drop(settled);
        assert_eq!(waited(log, &mut powered), BEHIND_A_RANGE);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

/// The bus's fault does not say whether the byte was written.
#[test]
fn a_range_whose_write_failed_is_waited_for_too() {
    over(HostIdle::Never, |log, mut sensor, mut module| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        let mut settled = end(powered.settled(log));
        assert!(
            module
                .clocked()
                .sensed(settled.reader())
                .write_temperature_range(Range::To50, command(log))
                .is_err()
        );
        drop(settled);
        assert_eq!(waited(log, &mut powered), BEHIND_A_RANGE);
    });
}

#[test]
fn a_reading_moves_nothing() {
    over(HostIdle::AtFirstRead, |log, mut sensor, _module| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        let mut settled = end(powered.settled(log));
        let _code = settled.reader().code();
        drop(settled);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

/// A start without an executor: what is left is asked of its hold, once, and a hold that
/// fails gives no reading and leaves the time as it was.
#[test]
fn a_start_holds_for_what_is_left_and_no_longer() {
    over(HostIdle::AtFirstRead, |log, mut sensor, _module| {
        let mut powered = sensor.power_on(|| {}, log);
        passed(log, Duration::from_micros(150));
        assert!(powered.settled_by(log, Err).is_err());
        let mut held = None;
        let hold = |left| {
            held = Some(left);
            passed(log, left);
            Ok::<_, ()>(())
        };
        drop(powered.settled_by(log, hold).expect("it is held"));
        assert_eq!(held, Some(Duration::from_micros(50)));
        let never = |_| -> Result<(), ()> { panic!("nothing is left") };
        drop(powered.settled_by(log, never).expect("it is ready"));
    });
}
