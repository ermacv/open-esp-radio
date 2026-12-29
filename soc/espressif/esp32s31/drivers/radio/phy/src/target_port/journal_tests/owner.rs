//! The PHY's owner over a radio domain placed on a journal: each operation
//! runs whole, over the devices' models, through the guard and the views the
//! owner has on the chip.

use core::cell::Cell;

use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};
use oer_ip_espressif_fe_model::frequency::FrequencyReadiness;
use oer_ip_espressif_tsens_driver::{Powered, Settled, TemperatureSensor};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Access, Direction, JournalLog, Unmarked};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply;
use oer_soc_espressif_esp32s31_hal::radio::{
    clocks::{RadioClocks, WifiBusHeld},
    ieee80211::client::LendsRadio,
    phy::PhyChannelWidth,
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
use oer_soc_espressif_esp32s31_testing_models::radio::RegModemClkEn;
use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;
use oer_soc_espressif_esp32s31_testing_models::radio::open_wifi_bus;
use oer_soc_espressif_esp32s31_testing_radio::with_phy_module;
use std::vec::Vec;

use super::{Devices, registration::models_of, run};
use crate::channel::{ChannelRequest, REGISTRATION_CHANNEL};
use crate::fault::PhyFault;
use crate::record::{PhyRecord, Transaction, WaitSite};
use crate::target_port::owner::RfState;
use crate::target_port::{NoopPhyObserver, Phy, PhyPlace, Rf, RfClosed, RfOpen, register};
use crate::tracking::decision::{Branch, Busy, Common, TrackingDecision};
use crate::{PhyConfig, PhyState};

type Placement<'l> = JournalPlaces<'l, Devices, Unmarked>;
type Place<'a, 'l> = PhyPlace<'a, Timer<'l>, Placement<'l>>;
type Guard<'p, 'a, 'l> = Phy<'p, 'a, Timer<'l>, Placement<'l>>;
type Open<'g, 'a, 'l> = RfOpen<'g, 'a, Timer<'l>, Placement<'l>>;
type Closed<'g, 'a, 'l> = RfClosed<'g, 'a, Timer<'l>, Placement<'l>>;

/// The journal's timer, whose waits end at once or, stalled, never:
/// what an operation let go in the middle waits on.
struct Timer<'l> {
    log: &'l JournalLog<Devices>,
    stalled: Cell<bool>,
}

impl oer_portable_time_contracts_clock::Clock for Timer<'_> {
    fn now(&self) -> Instant {
        self.log.now()
    }
}

impl oer_portable_time_contracts_clock::Timer for Timer<'_> {
    async fn wait_until(&self, at: Instant) {
        if self.stalled.get() {
            core::future::pending::<()>().await;
        }
        self.log.wait_until(at).await;
    }
}

impl oer_portable_time_contracts_settle::SettleCounter for Timer<'_> {
    type Counter = oer_portable_machine_model::RunSteps;
    fn begin(
        &self,
        ask: oer_portable_time_contracts_settle::Ask,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.log.begin(ask)
    }
    fn cycles(
        &self,
        limit: oer_portable_time_contracts_settle::SettleLimit,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.log.cycles(limit)
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.log.sample()
    }
}

impl crate::wait::WaitTally for Timer<'_> {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: crate::wait::Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: crate::wait::PollSpan,
    ) {
    }
}

/// The powered sensor beside the timer its readings wait by.
struct Sensor<'s, 'l> {
    powered: Powered<'s, SensorSupply<Placement<'l>>>,
    timer: &'s Timer<'l>,
}

impl<'s, 'l> Sensor<'s, 'l> {
    fn settled(&mut self) -> Settled<'_, 's, SensorSupply<Placement<'l>>, Timer<'l>> {
        run(self.powered.settled(self.timer))
    }
}

/// `body` over a place at rest whose devices are `devices`, the sensor
/// powered, with the journal.
fn over<R>(
    devices: Devices,
    body: impl for<'l> FnOnce(&'l JournalLog<Devices>, &mut Place<'_, 'l>, &mut Sensor<'_, 'l>) -> R,
) -> R {
    let log = JournalLog::new(devices);
    // The module and the sensor open what they reach.
    log.begins_at_the_reset();
    let log = &log;
    let timer = Timer {
        log,
        stalled: Cell::new(false),
    };
    with_phy_module(log, |module, (mut sensor, mut supply)| {
        let mut sensor = TemperatureSensor::take(&mut sensor, &mut supply);
        let mut powered = Sensor {
            powered: sensor.power_on(|| (), &timer),
            timer: &timer,
        };
        let mut slot = core::mem::MaybeUninit::uninit();
        body(log, PhyPlace::over(&mut slot, module, &timer), &mut powered)
    })
}

/// [`over`] devices that are ready at once.
fn ready<R>(
    body: impl for<'l> FnOnce(&'l JournalLog<Devices>, &mut Place<'_, 'l>, &mut Sensor<'_, 'l>) -> R,
) -> R {
    over(models_of(HostScript::Idle(HostIdle::AtFirstRead)), body)
}

/// [`over`] an analog bus that never answers: every operation that
/// reaches it fails.
fn stuck<R>(
    body: impl for<'l> FnOnce(&'l JournalLog<Devices>, &mut Place<'_, 'l>, &mut Sensor<'_, 'l>) -> R,
) -> R {
    over(models_of(HostScript::Idle(HostIdle::Never)), body)
}

/// The place registered, by the registration.
fn registered<'p, 'a, 'l>(
    place: &'p mut Place<'a, 'l>,
    sensor: &mut Sensor<'_, 'l>,
) -> Guard<'p, 'a, 'l> {
    run(register(place, sensor.settled(), NoopPhyObserver)).expect("the registration ends")
}

/// [`registered`], and Wi-Fi's level begun over it: what tunes RF writes a word of the MAC.
fn registered_under_wifi<'p, 'a, 'l>(
    place: &'p mut Place<'a, 'l>,
    sensor: &mut Sensor<'_, 'l>,
) -> Guard<'p, 'a, 'l> {
    let phy = registered(place, sensor);
    open_wifi_bus(sensor.timer.log);
    phy
}

/// `body` over `phy` inside Wi-Fi's own level, which holds its module in the modem's accounting: for what depends on that
/// hold and not on the open bus alone.
fn inside_wifi<'a, 'l, R>(
    log: &'l JournalLog<Devices>,
    phy: &mut Guard<'_, 'a, 'l>,
    body: impl FnOnce(&mut Guard<'_, 'a, 'l>) -> R,
) -> R {
    let wifi = oer_soc_espressif_esp32s31_testing_radio::wifi_off(log);
    let (_wifi, out) = run(wifi.on(&mut OnPhy(phy), async |on, mac| {
        (mac.into(), body(on.over().0))
    }));
    out
}

/// What Wi-Fi's level stands on here, as the session has it.
struct OnPhy<'g, 'p, 'a, 'l>(&'g mut Guard<'p, 'a, 'l>);

impl<'l> LendsRadio for OnPhy<'_, '_, '_, 'l> {
    type Placement = Placement<'l>;
    fn clocks(&mut self) -> &mut RadioClocks<Placement<'l>> {
        self.0.clocks()
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.0.write_back_in_the_mac(width, wifi);
    }
}

/// The guard over a place as a registration leaves it, its clocks held and
/// RF open, without the registration's run.
fn opened<'p, 'a, 'l>(place: &'p mut Place<'a, 'l>) -> Guard<'p, 'a, 'l> {
    let _held = place.module.clocked();
    place.rf = RfState::Open(REGISTRATION_CHANNEL);
    Phy(place)
}

/// RF's view, which must be open.
fn open<'g, 'a, 'l>(phy: &'g mut Guard<'_, 'a, 'l>) -> Open<'g, 'a, 'l> {
    match phy.rf() {
        Rf::Open(open) => open,
        Rf::Closed(_) | Rf::Out => panic!("RF is open"),
    }
}

/// RF's view, which must be closed.
fn closed<'g, 'a, 'l>(phy: &'g mut Guard<'_, 'a, 'l>) -> Closed<'g, 'a, 'l> {
    match phy.rf() {
        Rf::Closed(closed) => closed,
        Rf::Open(_) | Rf::Out => panic!("RF is closed"),
    }
}

/// Whether RF offers nothing.
fn is_out(phy: &mut Guard<'_, '_, '_>) -> bool {
    matches!(phy.rf(), Rf::Out)
}

/// Every branch of a pass, run.
const EVERY: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Common::Run(Busy::GoOn),
    transmit: Branch::Run,
};

/// Channel 14 at 20 MHz.
const FOURTEEN: ChannelRequest = ChannelRequest {
    frequency: crate::channel::CHANNEL_14,
    width: oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz20,
};

/// RF tuned to `request`.
fn tuned<'g, 'a, 'l>(
    open: Open<'g, 'a, 'l>,
    sensor: &mut Sensor<'_, 'l>,
    request: ChannelRequest,
) -> Result<Open<'g, 'a, 'l>, PhyFault> {
    open.select_channel(sensor.settled(), request, &(), &mut NoopPhyObserver)
}

// The clock's words, an operation a case.

/// The writes `log` holds from access `from` on.
fn writes(log: &JournalLog<Devices>, from: usize) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .skip(from)
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// What the module alone writes to hold its clocks, to hold and release the
/// calibration module's inside them, then the coexistence module's, and to release them.
struct ClockWrites {
    held: Vec<Access>,
    calibrated: Vec<Access>,
    protected: Vec<Access>,
    released: Vec<Access>,
}

impl ClockWrites {
    fn of_the_module() -> Self {
        ready(|log, place, _sensor| {
            let mut from = log.accesses().len();
            let mut since = || {
                let written = writes(log, from);
                from = log.accesses().len();
                written
            };
            let mut clocked = place.module.clocked();
            let held = since();
            drop(clocked.calibrating());
            let calibrated = since();
            drop(clocked.protecting());
            let protected = since();
            clocked.release();
            Self {
                held,
                calibrated,
                protected,
                released: since(),
            }
        })
    }

    /// The writes `log` holds from `from` on into any word these name.
    fn among(&self, log: &JournalLog<Devices>, from: usize) -> Vec<Access> {
        let named = |write: &Access| {
            [
                &self.held,
                &self.calibrated,
                &self.protected,
                &self.released,
            ]
            .into_iter()
            .flatten()
            .any(|named| named.place() == write.place())
        };
        writes(log, from).into_iter().filter(named).collect()
    }

    /// The hold with a calibration inside it: a registration's and a wake's.
    fn begun(&self) -> Vec<Access> {
        [self.held.clone(), self.calibrated.clone()].concat()
    }
}

/// `operation` over a registered PHY writes none of the clock's words.
#[track_caller]
fn writes_no_clock(operation: impl for<'l> FnOnce(&mut Guard<'_, '_, 'l>, &mut Sensor<'_, 'l>)) {
    let clock = ClockWrites::of_the_module();
    assert!(!clock.held.is_empty() && !clock.released.is_empty());
    ready(|log, place, sensor| {
        let mut phy = registered_under_wifi(place, sensor);
        let from = log.accesses().len();
        operation(&mut phy, sensor);
        assert!(log.accesses().len() > from, "the operation ran");
        assert_eq!(clock.among(log, from), []);
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Enabled));
    });
}

#[test]
fn the_registration_holds_the_clock_and_a_calibration_inside_it() {
    let clock = ClockWrites::of_the_module();
    ready(|log, place, sensor| {
        let from = log.accesses().len();
        let _phy = registered(place, sensor);
        assert_eq!(clock.among(log, from), clock.begun());
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Enabled));
    });
}

#[test]
fn a_reading_of_the_registers_writes_no_clock() {
    writes_no_clock(|phy, _sensor| {
        let mut open = open(phy);
        let mut hardware = open.hardware();
        let _fields = oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(&mut hardware)
            .observe_txdc_power_detector();
    });
}

#[test]
fn a_temperature_reading_writes_no_clock() {
    writes_no_clock(|phy, sensor| {
        let measured = open(phy).measure_temperature(sensor.settled(), &mut NoopPhyObserver);
        assert!(measured.is_ok());
        let _still = open(phy);
    });
}

/// The clock's words that a pass of `decision` writes over `phy`.
fn written_by_a_pass<'l>(
    clock: &ClockWrites,
    log: &'l JournalLog<Devices>,
    phy: &mut Guard<'_, '_, 'l>,
    sensor: &mut Sensor<'_, 'l>,
    decision: TrackingDecision,
) -> Vec<Access> {
    let from = log.accesses().len();
    let mut open = open(phy);
    let measured = open
        .measure_temperature(sensor.settled(), &mut NoopPhyObserver)
        .expect("the sensor reads");
    let tracked = open.track(
        sensor.settled(),
        NoopPhyObserver,
        measured.decide(decision),
        &(),
    );
    assert!(tracked.is_ok());
    clock.among(log, from)
}

/// A pass asks the arbiter for the air, whose clock the PHY's module does not hold: with no Wi-Fi
/// that holds it, the pass switches it on and off again, once, and no other clock. The two
/// branches that write a word of the MAC run under Wi-Fi alone.
#[test]
fn a_tracking_pass_without_wifi_holds_the_arbiter_s_clock_alone() {
    let clock = ClockWrites::of_the_module();
    assert!(!clock.protected.is_empty());
    ready(|log, place, sensor| {
        let mut phy = registered(place, sensor);
        let decision = TrackingDecision {
            common: Common::Keep,
            transmit: Branch::Keep,
            ..EVERY
        };
        let written = written_by_a_pass(&clock, log, &mut phy, sensor, decision);
        assert_eq!(written, clock.protected);
    });
}

/// Under Wi-Fi, which holds the arbiter's clock, a pass of every branch writes none.
#[test]
fn a_tracking_pass_of_every_branch_under_wifi_writes_no_clock() {
    let clock = ClockWrites::of_the_module();
    ready(|log, place, sensor| {
        let mut phy = registered(place, sensor);
        let written = inside_wifi(log, &mut phy, |phy| {
            written_by_a_pass(&clock, log, phy, sensor, EVERY)
        });
        assert_eq!(written, []);
    });
}

#[test]
fn a_channel_writes_no_clock() {
    writes_no_clock(|phy, sensor| {
        assert!(tuned(open(phy), sensor, FOURTEEN).is_ok());
    });
}

#[test]
fn the_close_releases_the_clock_and_the_wake_holds_it_again() {
    let clock = ClockWrites::of_the_module();
    ready(|log, place, sensor| {
        let mut phy = registered(place, sensor);
        let from = log.accesses().len();
        assert!(open(&mut phy).close(sensor.settled()).is_ok());
        assert_eq!(clock.among(log, from), clock.released);
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
        let from = log.accesses().len();
        assert!(run(closed(&mut phy).wake()).is_ok());
        assert_eq!(clock.among(log, from), clock.begun());
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Enabled));
    });
}

#[test]
fn the_guard_s_end_releases_the_clock_once_from_either_state() {
    let clock = ClockWrites::of_the_module();
    ready(|log, place, sensor| {
        let from = log.accesses().len();
        drop(opened(place));
        assert_eq!(
            clock.among(log, from),
            [clock.held.clone(), clock.released.clone()].concat(),
            "from RF open: the clock was held, and the take-down holds nothing more"
        );
        let mut phy = opened(place);
        assert!(open(&mut phy).close(sensor.settled()).is_ok());
        let from = log.accesses().len();
        drop(phy);
        assert_eq!(
            clock.among(log, from),
            [clock.held.clone(), clock.released.clone()].concat(),
            "from RF closed: held for the take-down's own writes, then released"
        );
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
    });
}

// RF's state.

/// The chip's own life: a registration, a close, a wake and the end, each
/// view the state the last operation left.
#[test]
fn each_operation_gives_the_view_of_the_state_it_left() {
    ready(|_log, place, sensor| {
        let mut phy = registered(place, sensor);
        let open = open(&mut phy);
        assert_eq!(open.channel(), REGISTRATION_CHANNEL);
        let closed = open.close(sensor.settled()).expect("the close ends");
        assert_eq!(closed.channel(), REGISTRATION_CHANNEL);
        let open = run(closed.wake()).expect("the wake ends");
        assert_eq!(open.channel(), REGISTRATION_CHANNEL);
        let _open = self::open(&mut phy);
        drop(phy);
        assert_eq!(place.rf, RfState::Out);
    });
}

/// A view let go changes nothing: the next is of the same state.
#[test]
fn a_view_let_go_leaves_rf_s_state() {
    ready(|log, place, sensor| {
        let mut phy = opened(place);
        let from = log.accesses().len();
        let _let_go = open(&mut phy);
        let _still = open(&mut phy);
        assert!(open(&mut phy).close(sensor.settled()).is_ok());
        let closed_at = log.accesses().len();
        assert!(closed_at > from);
        let _let_go = closed(&mut phy);
        let _still = closed(&mut phy);
        assert_eq!(log.accesses().len(), closed_at);
    });
}

/// `operation` fails over a PHY whose analog bus never answers: RF offers
/// nothing, the PHY is not taken down before the guard's end, which takes it
/// down, and the place is free for the next guard.
#[track_caller]
fn fails_and_stays_up(
    operation: impl for<'l> FnOnce(&mut Guard<'_, '_, 'l>, &mut Sensor<'_, 'l>) -> Result<(), PhyFault>,
) {
    stuck(|log, place, sensor| {
        assert_eq!(place.last_take_down(), None);
        let mut phy = opened(place);
        assert_eq!(operation(&mut phy, sensor), Err(PhyFault));
        assert!(is_out(&mut phy));
        assert_eq!(phy.0.last_take_down(), None);
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Enabled));
        drop(phy);
        assert!(place.last_take_down().is_some());
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
        let mut again = opened(place);
        assert_eq!(open(&mut again).channel(), REGISTRATION_CHANNEL);
    });
}

#[test]
fn a_failed_close_leaves_the_phy_up_and_offers_nothing() {
    fails_and_stays_up(|phy, sensor| open(phy).close(sensor.settled()).map(|_closed| ()));
}

#[test]
fn a_failed_wake_leaves_the_phy_up_and_offers_nothing() {
    fails_and_stays_up(|phy, _sensor| {
        phy.0.rf = RfState::Closed(REGISTRATION_CHANNEL);
        run(closed(phy).wake()).map(|_open| ())
    });
}

/// The type does not refuse an operation after a failed pass, and cannot: a
/// failed PHY waits for the MAC's stop, so its guard lives on, and RF's state
/// is told when it runs.
#[test]
fn a_failed_pass_leaves_the_phy_up_and_offers_nothing() {
    fails_and_stays_up(|phy, sensor| {
        let measured = crate::tracking::decision::Measured::new(
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(60),
        );
        open(phy)
            .track(
                sensor.settled(),
                NoopPhyObserver,
                measured.decide(EVERY),
                &(),
            )
            .map(|_tracked| ())
    });
}

#[test]
fn a_failed_channel_leaves_the_phy_up_and_offers_nothing() {
    fails_and_stays_up(|phy, sensor| tuned(open(phy), sensor, FOURTEEN).map(|_open| ()));
}

/// The reading alone fails and RF stays open: nothing of a pass ran.
#[test]
fn a_failed_temperature_reading_leaves_rf_open() {
    stuck(|_log, place, sensor| {
        let mut phy = opened(place);
        let mut open = open(&mut phy);
        assert!(
            open.measure_temperature(sensor.settled(), &mut NoopPhyObserver)
                .is_err()
        );
        assert_eq!(open.channel(), REGISTRATION_CHANNEL);
        let _still = self::open(&mut phy);
    });
}

#[test]
fn a_failed_registration_takes_the_phy_down_and_frees_the_place() {
    stuck(|log, place, sensor| {
        for _ in 0..2 {
            assert!(run(register(place, sensor.settled(), NoopPhyObserver)).is_err());
            assert_eq!(place.rf, RfState::Out);
            assert!(place.last_take_down().is_some());
            assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
        }
    });
}

/// `future` polled once and let go.
fn let_go(future: impl core::future::Future) {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(
        future.as_mut().poll(&mut context).is_pending(),
        "the operation waits on its timer"
    );
}

#[test]
fn a_registration_let_go_takes_the_phy_down_and_frees_the_place() {
    ready(|log, place, sensor| {
        let settled = sensor.settled();
        place.timer.stalled.set(true);
        let_go(register(place, settled, NoopPhyObserver));
        assert_eq!(place.rf, RfState::Out);
        assert!(place.last_take_down().is_some());
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
        place.timer.stalled.set(false);
        let mut phy = registered(place, sensor);
        let _open = open(&mut phy);
    });
}

#[test]
fn a_wake_let_go_leaves_the_phy_up_and_offers_nothing() {
    // The wake's one wait on its timer: a synthesizer not ready at once.
    let devices = super::with_frequency(
        models_of(HostScript::Idle(HostIdle::AtFirstRead)),
        FrequencyReadiness::After(1),
    );
    over(devices, |log, place, sensor| {
        let mut phy = opened(place);
        assert!(open(&mut phy).close(sensor.settled()).is_ok());
        phy.0.timer.stalled.set(true);
        let_go(closed(&mut phy).wake());
        assert!(is_out(&mut phy));
        assert_eq!(phy.0.last_take_down(), None);
        drop(phy);
        assert!(place.last_take_down().is_some());
        assert_eq!(modem_bus_clock(log), Some(RegModemClkEn::Disabled));
    });
}

// What the views tell.

#[test]
fn the_last_pass_and_the_record_outlive_rf_closed() {
    let at = Instant::from_micros(7);
    let command = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);
    ready(|_log, place, sensor| {
        let mut phy = opened(place);
        assert_eq!(*phy.state().record(), PhyRecord::CLEAN);
        phy.0.state.mark_tracked(at);
        phy.0
            .state
            .record_mut()
            .exhausted(WaitSite::WakePbusClear, Transaction::Pbus(command));
        assert!(open(&mut phy).close(sensor.settled()).is_ok());
        let closed = closed(&mut phy);
        assert_eq!(closed.state().tracked_at(), Some(at));
        assert_eq!(closed.state().record().count(), 1);
        let open = run(closed.wake()).expect("the wake ends");
        assert_eq!(open.state().tracked_at(), Some(at));
        assert_eq!(
            open.state().record().last().map(|last| last.site),
            Some(WaitSite::WakePbusClear)
        );
    });
}

/// A failed operation takes no view of the state away: the guard tells the
/// last pass and the record, the failure's wait added.
#[test]
fn the_last_pass_and_the_record_outlive_a_failure() {
    let at = Instant::from_micros(7);
    stuck(|_log, place, sensor| {
        let mut phy = opened(place);
        phy.0.state.mark_tracked(at);
        assert!(tuned(open(&mut phy), sensor, FOURTEEN).is_err());
        assert!(is_out(&mut phy));
        assert_eq!(phy.state().tracked_at(), Some(at));
        assert_eq!(phy.state().record().count(), 1);
    });
}

#[test]
fn the_calibration_snapshot_is_the_live_state_s() {
    ready(|_log, place, _sensor| {
        let mut phy = opened(place);
        let before = open(&mut phy).calibration_snapshot();
        // A later write to the registered state is in the next snapshot: the
        // reading is of the state as it is, not of the registration's end.
        phy.0
            .state
            .write_cold_results_for_tests(crate::calibration::cold::ColdResults::new(
                crate::analog::i2c::PhyRfInitParameterSnapshot::new(
                    crate::analog::i2c::RcCalibration::of(45),
                    crate::analog::i2c::ChargePumpByte::ZERO,
                ),
                crate::analog::crystal_duty::CrystalDuties::ZERO,
            ));
        let open = open(&mut phy);
        let after = open.calibration_snapshot();
        assert_ne!(after, before);
        assert_eq!(after, open.state().calibration_snapshot(open.channel()));
    });
}

/// A channel tuned is the view's, and its cap and snapshot read it; the
/// close and the wake carry it.
#[test]
fn a_channel_tuned_is_every_later_view_s() {
    use oer_protocols_radio_regulatory::QuarterDbm;
    ready(|_log, place, sensor| {
        place.state =
            PhyState::new(PhyConfig::production().with_channel_14_mic(crate::Channel14Mic::On));
        let mut phy = opened(place);
        open_wifi_bus(sensor.timer.log);
        let first = open(&mut phy);
        assert_eq!(first.channel_power_cap(), None);
        let number =
            |snapshot: crate::PhyCalibrationSnapshot| snapshot.wifi.calibration_channel.number();
        assert_eq!(number(first.calibration_snapshot()), 11);
        let tuned = tuned(first, sensor, FOURTEEN).expect("the tuning ends");
        assert_eq!(tuned.channel(), FOURTEEN);
        assert_eq!(tuned.channel_power_cap(), Some(QuarterDbm::new(0x30)));
        assert_eq!(number(tuned.calibration_snapshot()), 14);
        // The place's word, not the view's alone.
        let lent_again = open(&mut phy);
        assert_eq!(lent_again.channel(), FOURTEEN);
        let closed = lent_again.close(sensor.settled()).expect("the close ends");
        assert_eq!(closed.channel(), FOURTEEN);
        assert_eq!(closed.channel_power_cap(), Some(QuarterDbm::new(0x30)));
        let woken = run(closed.wake()).expect("the wake ends");
        assert_eq!(woken.channel(), FOURTEEN);
        assert_eq!(number(woken.calibration_snapshot()), 14);
        assert_eq!(open(&mut phy).channel(), FOURTEEN);
    });
}

/// The wake tunes the synthesizer to the channel RF was closed on, not to the
/// registration's.
#[test]
fn a_wake_tunes_the_channel_rf_was_closed_on() {
    let frequency = |open: &mut Open<'_, '_, '_>| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(&mut open.hardware())
            .observe()
    };
    ready(|_log, place, sensor| {
        let mut phy = registered_under_wifi(place, sensor);
        let registration = frequency(&mut open(&mut phy));
        let mut tuned = tuned(open(&mut phy), sensor, FOURTEEN).expect("the tuning ends");
        let fourteen = frequency(&mut tuned);
        assert_ne!(fourteen, registration);
        let closed = tuned.close(sensor.settled()).expect("the close ends");
        let mut woken = run(closed.wake()).expect("the wake ends");
        assert_eq!(frequency(&mut woken), fourteen);
    });
}

/// A tracking pass that ended is the state's last one: the next is due a
/// period after it, not at once.
#[test]
fn a_pass_that_ended_is_the_last_one() {
    ready(|_log, place, sensor| {
        let mut phy = registered_under_wifi(place, sensor);
        assert_eq!(phy.state().tracked_at(), None);
        let mut open = open(&mut phy);
        let measured = open
            .measure_temperature(sensor.settled(), &mut NoopPhyObserver)
            .expect("the sensor reads");
        let (open, _outcome) = open
            .track(
                sensor.settled(),
                NoopPhyObserver,
                measured.decide(EVERY),
                &(),
            )
            .expect("the pass ends");
        assert!(open.state().tracked_at().is_some());
    });
}

/// A registration writes the state whole: nothing of the last guard's life is
/// in it.
#[test]
fn a_second_registration_begins_from_a_new_state() {
    let command = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);
    ready(|_log, place, sensor| {
        let phy = registered(place, sensor);
        let first = *phy.state().record();
        phy.0.state.mark_tracked(Instant::from_micros(7));
        phy.0
            .state
            .record_mut()
            .exhausted(WaitSite::WakePbusClear, Transaction::Pbus(command));
        drop(phy);
        let phy = registered(place, sensor);
        assert_eq!(phy.state().tracked_at(), None);
        assert_eq!(*phy.state().record(), first);
    });
}

mod state;
