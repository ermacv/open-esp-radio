//! The session over the PHY and Wi-Fi's level placed on a journal, against the
//! same operations written out in the order it must make them: the two runs make
//! the same accesses, or the session did something else, something more or in
//! another order. The port is a script over the link's own ends, and each case
//! runs with either side looked at first.

use crate::PassFailed;
use core::cell::Cell;
use core::future::{Future, poll_fn};
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::running;
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::WaitSite;
use std::boxed::Box;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use oer_ip_espressif_fe_model::estimator::{
    Accumulators, Activity, Estimator, EstimatorScript, Signal,
};
use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_fe_model::power_detector::{Samples, Sar, SarScript};
use oer_ip_espressif_fe_model::transmit_dc_offset::{Comparator, TxDcMeasurement, TxDcScript};
use oer_ip_espressif_i2c_ana_mst_model::{AnalogAsWritten, HostScript};
use oer_ip_espressif_tsens_driver::{Powered, Settled, TemperatureSensor};
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_block::receive::WalkerEdge;
use oer_ip_espressif_wifi_mac_model::interrupts::MacInterruptBank;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, Unmarked, Write, first_difference,
};
use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_memory_hand_over::exchange::{Asking, Exchange, LetGo};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{
    HaltedMac, MacAtRest, ResetMac, UnresetMac, WifiOff, WifiOn,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::{
    MacParts, wifi_off, with_mac_parts,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{
    Home, Lent, Link, NeedsMac, NoRadio, Reset, RfFailed, RfGone, RfTo, StopNeeded, TuneFailed,
    Tuned,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_phy_module;
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{
    Polled, Seen, WaitTally, Waited, short_settle,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, Phy, PhyPlace, Rf, register};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    SAR_I2C_RESET_SETTLE, SensorSupply,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::analog::{AnalogMaster, BehindTheSupply};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{
    After, OnBusy, OnPhy, Radio, Release, RfPolicy, Run, Thresholds, Turned, With, phy_channel,
    session,
};

/// The analog bus: answering, or its hosts never idle.
#[derive(Clone, Copy)]
enum Bus {
    Well,
    Stuck,
}

/// The PHY's devices, ready at once, until the analog bus is stuck: then its
/// hosts never go idle, and every operation that reaches it fails.
struct Devices {
    ready: PhyDevices<MacInterruptBank<FromFacts>, BehindTheSupply<AnalogAsWritten>>,
    busy: AnalogMaster<AnalogAsWritten>,
    bus: Cell<Bus>,
}

impl Devices {
    fn new() -> Self {
        let mut ready = PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AtFirstRead),
                BehindTheSupply::settled(
                    oer_soc_espressif_esp32s31_testing_models::analog::behind_the_sensor_s_power_on(
                    ),
                ),
            ),
            MacInterruptBank::at_reset(regions::wifi_mac::REGION, FromFacts),
        );
        ready.fe.frequency = FrequencySynthesizer::with_readiness(0, Readiness::AtFirstRead);
        ready.fe.sar = Sar::new(SarScript {
            ready: Readiness::AtFirstRead,
            samples: Samples::Cycling {
                base: 0x0f0,
                step: 37,
                period: 211,
            },
        });
        ready.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
            ready: Readiness::AtFirstRead,
            i: Comparator::Cycling {
                every: 3,
                from: 0,
                until: 1,
            },
            q: Comparator::Cycling {
                every: 5,
                from: 0,
                until: 2,
            },
        });
        ready.fe.estimator = Estimator::new(EstimatorScript {
            ready: Readiness::AtFirstRead,
            beside: 0,
            activity: Activity::First(0),
            accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
            signal: Signal::Constant([0x10, 0x10, 0x10, 0x10]),
        });
        Self {
            ready,
            busy: AnalogMaster::new(
                HostScript::Idle(HostIdle::Never),
                oer_soc_espressif_esp32s31_testing_models::analog::behind_the_sensor_s_power_on(),
            ),
            bus: Cell::new(Bus::Well),
        }
    }
}

impl Answers for Devices {
    fn lost_with_the_clock_shut(
        &self,
        region: oer_portable_machine_model::Region,
        offset: oer_portable_values_address_space::Offset,
    ) -> bool {
        self.ready.lost_with_the_clock_shut(region, offset)
    }

    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.ready.read(block, read);
        if let Bus::Stuck = self.bus.get() {
            self.busy.read(block, read);
        }
    }
    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.ready.written(block, write);
    }
}

type Log = JournalLog<Devices, Unmarked>;
type Placed = JournalPlaces<'static, Devices, Unmarked>;
type Up<'p, 'a> = Phy<'p, 'a, Time, Placed>;

/// The powered sensor, in a cell because the two halves of a run by hand both use it.
struct Sensor<'s>(core::cell::RefCell<Powered<'s, SensorSupply<Placed>>>);

impl<'s> Sensor<'s> {
    fn of(powered: Powered<'s, SensorSupply<Placed>>) -> Self {
        Self(core::cell::RefCell::new(powered))
    }

    /// `read` with the sensor once it can be read.
    fn settled<R>(
        &self,
        rig: &Rig,
        read: impl FnOnce(Settled<'_, 's, SensorSupply<Placed>, Time>) -> R,
    ) -> R {
        let mut powered = self.0.borrow_mut();
        read(rig.alone(powered.settled(&rig.time)))
    }
}

/// The run's time as a timer: a wait ends when the time has come to it, which
/// [`Rig::drive`] sees to; a sample of the settle counter moves it on.
struct Time {
    log: &'static Log,
    next: Cell<Option<Instant>>,
}

impl Clock for Time {
    fn now(&self) -> Instant {
        self.log.now()
    }
}

impl Timer for Time {
    async fn wait_until(&self, at: Instant) {
        poll_fn(|_| {
            if self.now() >= at {
                return Poll::Ready(());
            }
            self.next
                .set(Some(self.next.get().map_or(at, |next| next.min(at))));
            Poll::Pending
        })
        .await;
    }
}

impl oer_portable_time_contracts_settle::SettleCounter for Time {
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

impl WaitTally for Time {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(
        &self,
        _kind: Polled,
        _reads: u32,
        _ready: Seen,
        _taken: oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PollSpan,
    ) {
    }
}

/// Whether a task was woken since the last look.
struct Woken(AtomicBool);
impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Which side a round looks at first.
#[derive(Clone, Copy, Debug)]
enum First {
    Session,
    Port,
}

/// One run's journal and time.
struct Rig {
    log: &'static Log,
    time: Time,
}

impl Rig {
    fn new() -> &'static Self {
        let log = Box::leak(Box::new(Log::new(Devices::new())));
        Box::leak(Box::new(Self {
            log,
            time: Time {
                log,
                next: Cell::new(None),
            },
        }))
    }

    /// The analog bus as `bus` says from here on.
    fn bus(&self, bus: Bus) {
        self.log.answers().bus.set(bus);
    }

    /// `port` to its end beside `session`, the time moved on to the next wait
    /// when neither has anything to do.
    fn drive<T, S>(
        &self,
        first: First,
        mut session: Pin<&mut impl Future<Output = S>>,
        mut port: Pin<&mut impl Future<Output = T>>,
    ) -> T {
        let woken = Arc::new(Woken(AtomicBool::new(false)));
        let waker = Waker::from(woken.clone());
        let mut cx = Context::from_waker(&waker);
        for _ in 0..100_000 {
            self.time.next.set(None);
            if let First::Session = first {
                assert!(session.as_mut().poll(&mut cx).is_pending());
            }
            if let Poll::Ready(ended) = port.as_mut().poll(&mut cx) {
                return ended;
            }
            if let First::Port = first {
                assert!(session.as_mut().poll(&mut cx).is_pending());
            }
            if woken.0.swap(false, Ordering::SeqCst) {
                continue;
            }
            let next = self.time.next.get().expect("both sides wait for the other");
            let ahead = next.saturating_duration_since(self.time.now());
            self.log
                .time()
                .advance(oer_portable_machine_model::RunDuration::from_micros(
                    ahead.as_micros(),
                ));
        }
        panic!("the port's script does not end");
    }

    /// A future that needs no other side, to its end.
    fn alone<T>(&self, future: impl Future<Output = T>) -> T {
        self.drive(
            First::Port,
            pin!(core::future::pending::<()>()),
            pin!(future),
        )
    }

    /// A MAC whose core was open, halted: another than the one lent, over the
    /// same registers. These tests hand the port's answers in themselves, and
    /// have no port that opens the core it was lent.
    fn halted(&self) -> HaltedMac<Placed> {
        let (access, mut walker) = with_mac_parts(self.log, |parts| {
            let MacParts { access, walker, .. } = parts;
            (access, walker)
        });
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        running(access).halt(edge, self.log)
    }

    fn wifi(&self) -> WifiOff<Placed> {
        wifi_off(self.log)
    }

    /// `body` over the PHY's place and the sensor.
    fn over<R>(
        &self,
        body: impl FnOnce(
            &mut PhyPlace<'_, Time, Placed>,
            TemperatureSensor<'_, SensorSupply<Placed>>,
        ) -> R,
    ) -> R {
        with_phy_module(self.log, |module, (mut sensor, mut supply)| {
            let mut slot = core::mem::MaybeUninit::uninit();
            body(
                PhyPlace::over(&mut slot, module, &self.time),
                TemperatureSensor::take(&mut sensor, &mut supply),
            )
        })
    }
}

/// A question's asking end in the script's place, which is lent it.
struct PortAsk<Q: 'static, A: 'static>(Option<Asking<'static, Q, A, AtomicWaker, AtomicWaker>>);

impl<Q, A> PortAsk<Q, A> {
    async fn call(&mut self, question: Q) -> A {
        let end = self.0.take().expect("one question at a time");
        let (came, end) = end.ask(question).answered().await;
        self.0 = Some(end);
        let Ok(answer) = came else {
            panic!("the session lives");
        };
        answer
    }
}

/// The port's side of a case.
struct Port {
    rig: &'static Rig,
    mac: PortAsk<NeedsMac, Lent<Placed>>,
    channel: PortAsk<Ghz2_4Channel, Tuned>,
    rf: PortAsk<RfTo, RfGone>,
    reset: PortAsk<HaltedMac<Placed>, Reset<Placed>>,
    home: PortAsk<Home<Placed>, ()>,
    stop: StopNeeded<PassFailed>,
    release: PortAsk<Release, ()>,
}

const HOME: u8 = 13;
const AWAY: u8 = 6;

impl Port {
    async fn begin(&mut self) -> Result<MacAtRest<Placed>, NoRadio> {
        self.stop.begin();
        self.mac.call(NeedsMac).await.map(Into::into)
    }
    async fn tune(&mut self, channel: u8) -> Tuned {
        let channel = Ghz2_4Channel::new(channel, ChannelWidth::Mhz20).expect("a channel");
        self.channel.call(channel).await
    }
    /// The stop of a run whose core was open.
    async fn end(&mut self) {
        let mac = self.reset.call(self.rig.halted()).await;
        self.home.call(Home::Ended(mac.into())).await;
    }
    /// A run from its start to its stop.
    async fn run(&mut self) {
        assert!(self.begin().await.is_ok());
        assert_eq!(self.tune(HOME).await, Ok(None));
        self.end().await;
    }
    async fn pass_time(&self, time: Duration) {
        let at = self.rig.time.deadline_after(time).expect("a test's time");
        self.rig.time.wait_until(at).await;
    }
}

const IDLE: Duration = Duration::from_millis(100);
/// Past the time RF stays open for.
const PAST_IDLE: Duration = Duration::from_millis(101);
const MOMENT: Duration = Duration::from_millis(1);
const POLICY: RfPolicy = RfPolicy::vendor(IDLE);
/// Longer than the tracking's period.
const LONG: Duration = Duration::from_millis(1_010);

/// The session beside `script` makes the accesses of `expected`, whichever side
/// is looked at first.
#[track_caller]
fn makes(
    policy: RfPolicy,
    script: impl AsyncFn(&mut Port),
    expected: impl Fn(&'static Rig, &mut Hand<'_, '_>),
) {
    let by_hand = Rig::new();
    by_hand.over(|place, sensor| {
        expected(
            by_hand,
            &mut Hand {
                rig: by_hand,
                place,
                sensor,
                wifi: Some(by_hand.wifi()),
            },
        );
    });
    for first in [First::Session, First::Port] {
        let rig = Rig::new();
        rig.over(|place, sensor| {
            let link: &'static mut Link<AtomicWaker, PassFailed, Placed> =
                Box::leak(Box::new(Link::new(AtomicWaker::new)));
            let released: &'static mut Exchange<Release, ()> = Box::leak(Box::new(Exchange::new()));
            let (ends, mut link) = link.split();
            let (release, mut released) = released.split();
            let mut port = Port {
                rig,
                mac: PortAsk(Some(ends.mac)),
                channel: PortAsk(Some(ends.channel)),
                rf: PortAsk(Some(ends.rf)),
                reset: PortAsk(Some(ends.reset)),
                home: PortAsk(Some(ends.home)),
                stop: ends.stop,
                release: PortAsk(Some(release)),
            };
            let radio = Radio {
                place,
                sensor,
                timer: &rig.time,
            };
            let life = pin!(session(
                radio,
                rig.wifi(),
                &mut link,
                &mut released,
                &policy,
                NoopPhyObserver,
            ));
            let port = pin!(async {
                script(&mut port).await;
                // The take-down is part of what is compared.
                port.release.call(Release).await;
            });
            rig.drive(first, life, port);
        });
        let (made, by_hand) = (rig.log.entries(), by_hand.log.entries());
        assert!(!by_hand.is_empty());
        let parted = first_difference(&made, &by_hand);
        assert!(parted.is_none(), "{first:?} first: {parted:?}");
    }
}

/// The session's operations by hand.
struct Hand<'h, 'a> {
    rig: &'static Rig,
    place: &'h mut PhyPlace<'a, Time, Placed>,
    sensor: TemperatureSensor<'h, SensorSupply<Placed>>,
    wifi: Option<WifiOff<Placed>>,
}

impl Hand<'_, '_> {
    fn settle(rig: &Rig) {
        short_settle(&rig.time, SAR_I2C_RESET_SETTLE);
    }

    /// The PHY registered over a powered sensor for `body`; then the PHY down
    /// and the sensor off, in this order.
    fn registered(&mut self, body: impl FnOnce(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>)) {
        self.over(
            body,
            None::<(fn(), fn(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>))>,
        );
    }

    /// The same, and behind `body` the sensor off, `between`, and the sensor on again for `then`, as around a
    /// closed RF.
    fn registered_and_turned(
        &mut self,
        body: impl FnOnce(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>),
        between: impl FnOnce(),
        then: impl FnOnce(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>),
    ) {
        self.over(body, Some((between, then)));
    }

    fn over(
        &mut self,
        body: impl FnOnce(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>),
        again: Option<(
            impl FnOnce(),
            impl FnOnce(&mut Wifi, &mut Up<'_, '_>, &Sensor<'_>),
        )>,
    ) {
        let rig = self.rig;
        let mut wifi = Wifi {
            rig,
            off: self.wifi.take(),
        };
        let mut sensor = Sensor::of(self.sensor.power_on(|| Self::settle(rig), &rig.time));
        let mut phy = sensor
            .settled(rig, |settled| {
                rig.alone(register(&mut *self.place, settled, NoopPhyObserver))
            })
            .expect("the devices are ready");
        body(&mut wifi, &mut phy, &sensor);
        if let Some((between, then)) = again {
            drop(sensor);
            between();
            sensor = Sensor::of(self.sensor.power_on(|| Self::settle(rig), &rig.time));
            then(&mut wifi, &mut phy, &sensor);
        }
        drop(phy);
        drop(sensor);
        self.wifi = wifi.off;
    }

    /// A registration over a bus that is stuck.
    fn refused_registration(&mut self) {
        let rig = self.rig;
        let sensor = Sensor::of(self.sensor.power_on(|| Self::settle(rig), &rig.time));
        assert!(
            sensor
                .settled(rig, |settled| rig.alone(register(
                    &mut *self.place,
                    settled,
                    NoopPhyObserver
                )))
                .is_err()
        );
        drop(sensor);
    }
}

/// Wi-Fi's level by hand.
struct Wifi {
    rig: &'static Rig,
    off: Option<WifiOff<Placed>>,
}

type On<'r, 'g, 'p, 'a> = WifiOn<'r, OnPhy<'g, 'p, 'a, Time, Placed>>;

impl Wifi {
    /// Wi-Fi on for `body`.
    fn on(
        &mut self,
        phy: &mut Up<'_, '_>,
        body: impl FnOnce(
            &'static Rig,
            &mut On<'_, '_, '_, '_>,
            UnresetMac<Placed>,
        ) -> MacAtRest<Placed>,
    ) {
        let wifi = self.off.take().expect("off between two runs");
        let rig = self.rig;
        let (off, ()) =
            rig.alone(wifi.on(&mut OnPhy(phy), async |on, mac| (body(rig, on, mac), ())));
        self.off = Some(off);
    }

    /// A run on [`HOME`]: `before` it, and what the port asks after the first
    /// channel.
    fn run(
        &mut self,
        phy: &mut Up<'_, '_>,
        before: impl FnOnce(&'static Rig, &mut On<'_, '_, '_, '_>),
        during: impl FnOnce(&'static Rig, &mut On<'_, '_, '_, '_>),
    ) {
        self.on(phy, |rig, on, mac| {
            before(rig, on);
            let _lent: ResetMac<Placed> = on.first_reset(mac, PhyChannelWidth::Mhz20);
            during(rig, on);
            let mac = on.reset_halted(rig.halted(), PhyChannelWidth::Mhz20);
            mac.into()
        });
    }
}

/// What an operation of the PHY came to.
#[derive(Debug, Eq, PartialEq)]
enum Op {
    Done,
    Failed,
}

impl<T, E> From<Result<T, E>> for Op {
    fn from(answer: Result<T, E>) -> Self {
        match answer {
            Ok(_) => Self::Done,
            Err(_) => Self::Failed,
        }
    }
}

fn tune(rig: &Rig, on: &mut On<'_, '_, '_, '_>, sensor: &Sensor<'_>, channel: u8) -> Op {
    let channel = Ghz2_4Channel::new(channel, ChannelWidth::Mhz20).expect("a channel");
    let (OnPhy(phy), wifi) = on.over_and_bus();
    let Rf::Open(open) = phy.rf() else {
        panic!("RF is open");
    };
    sensor
        .settled(rig, |settled| {
            open.select_channel(settled, phy_channel(channel), wifi, &mut NoopPhyObserver)
        })
        .into()
}

fn track(rig: &Rig, on: &mut On<'_, '_, '_, '_>, sensor: &Sensor<'_>) -> Op {
    let (OnPhy(phy), wifi) = on.over_and_bus();
    let Rf::Open(mut open) = phy.rf() else {
        panic!("RF is open");
    };
    let Ok(measured) = sensor.settled(rig, |settled| {
        open.measure_temperature(settled, &mut NoopPhyObserver)
    }) else {
        return Op::Failed;
    };
    let inputs = open.state().tracking_inputs(&measured, rig.time.now());
    let decided = measured.decide(POLICY.decide(&inputs));
    sensor
        .settled(rig, |settled| {
            open.track(settled, NoopPhyObserver, decided, wifi)
        })
        .into()
}

fn close(rig: &Rig, phy: &mut Up<'_, '_>, sensor: &Sensor<'_>) -> Op {
    let Rf::Open(open) = phy.rf() else {
        panic!("RF is open");
    };
    sensor.settled(rig, |settled| open.close(settled)).into()
}

fn wake(phy: &mut Up<'_, '_>) -> Op {
    let Rf::Closed(closed) = phy.rf() else {
        panic!("RF is closed");
    };
    closed.wake().into()
}

fn nothing(_: &'static Rig, _: &mut On<'_, '_, '_, '_>) {}

/// The first run after a registration: its pass is due at once.
fn first_run(wifi: &mut Wifi, phy: &mut Up<'_, '_>, sensor: &Sensor<'_>) {
    wifi.run(
        phy,
        |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
        |rig, on| assert_eq!(tune(rig, on, sensor, HOME), Op::Done),
    );
}

/// The pass that is due, the reset, the channels, the stop; RF closed once
/// nobody needs it, the sensor off with it; the second run wakes it under
/// Wi-Fi's level, and no pass is due.
#[test]
fn a_run_with_a_move_then_a_second_one_after_rf_closed() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            assert_eq!(port.tune(AWAY).await, Ok(None));
            port.end().await;
            port.pass_time(PAST_IDLE).await;
            port.run().await;
        },
        |_, hand| {
            hand.registered_and_turned(
                |wifi, phy, sensor| {
                    wifi.run(
                        phy,
                        |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                        |rig, on| {
                            assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                            assert_eq!(tune(rig, on, sensor, AWAY), Op::Done);
                        },
                    );
                    assert_eq!(close(wifi.rig, phy, sensor), Op::Done);
                },
                || (),
                |wifi, phy, sensor| {
                    wifi.run(
                        phy,
                        |_, on| assert_eq!(wake(on.over().0), Op::Done),
                        |rig, on| assert_eq!(tune(rig, on, sensor, HOME), Op::Done),
                    );
                },
            );
        },
    );
}

/// The sensor is off for as long as RF is closed, not only turned before the
/// next run: when the port asks again nothing but its power's return is left.
#[test]
fn the_sensor_is_off_while_rf_is_closed() {
    let asked_after = Cell::new(0);
    let off_after = Cell::new(0);
    makes(
        POLICY,
        async |port| {
            port.run().await;
            port.pass_time(PAST_IDLE).await;
            asked_after.set(port.rig.log.entries().len());
            port.run().await;
            assert_eq!(asked_after.get(), off_after.get());
        },
        |rig, hand| {
            hand.registered_and_turned(
                |wifi, phy, sensor| {
                    first_run(wifi, phy, sensor);
                    assert_eq!(close(wifi.rig, phy, sensor), Op::Done);
                },
                || off_after.set(rig.log.entries().len()),
                |wifi, phy, sensor| {
                    wifi.run(
                        phy,
                        |_, on| assert_eq!(wake(on.over().0), Op::Done),
                        |rig, on| assert_eq!(tune(rig, on, sensor, HOME), Op::Done),
                    );
                },
            );
        },
    );
}

/// A turn that waits for the sensor and is let go took nothing: the port's question lies where it
/// lay, no register was reached, and the next turn answers it.
#[test]
fn a_turn_let_go_while_it_waits_for_the_sensor_has_taken_nothing() {
    let rig = Rig::new();
    rig.over(|place, mut sensor| {
        let link: &'static mut Link<AtomicWaker, PassFailed, Placed> =
            Box::leak(Box::new(Link::new(AtomicWaker::new)));
        let (ends, mut link) = link.split();
        let (mut mac, mut channel) = (PortAsk(Some(ends.mac)), PortAsk(Some(ends.channel)));
        let (mut reset, mut home) = (PortAsk(Some(ends.reset)), PortAsk(Some(ends.home)));
        let (asks, let_go) = (Cell::new(false), Cell::new(false));
        let life = pin!(async {
            let asked = link.mac.next().await;
            let settle = || Hand::settle(rig);
            let mut powered = sensor.power_on(settle, &rig.time);
            let settled = powered.settled(&rig.time).await;
            let mut phy = register(place, settled, NoopPhyObserver)
                .await
                .expect("the devices are ready");
            let mut over = OnPhy(&mut phy);
            let served = rig.wifi().on(&mut over, async |on, mac| {
                let Ok(mut run) =
                    Run::begin(on, mac, asked, &mut served_with(rig, &mut powered)).await
                else {
                    panic!("the devices are ready");
                };
                // The question lies there, and the sensor has a wait before it.
                poll_fn(|cx| {
                    cx.waker().wake_by_ref();
                    if asks.get() {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
                powered.settled(&rig.time).await.reader().range_is_written();
                let mut with = served_with(rig, &mut powered);
                let before = rig.log.entries().len();
                {
                    let mut turn = pin!(run.turn(on, &mut link.run, &mut with));
                    let first = poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx).is_pending()));
                    assert!(first.await, "the sensor's wait is not over");
                }
                assert_eq!(rig.log.entries().len(), before);
                let_go.set(true);
                let turned = run.turn(on, &mut link.run, &mut with).await;
                assert!(matches!(turned, Turned::Channel(Ok(None))));
                loop {
                    if let Turned::Home(mac, after) = run.turn(on, &mut link.run, &mut with).await {
                        break (mac, after);
                    }
                }
            });
            let (_wifi, after) = served.await;
            assert_eq!(after, After::Stays);
            core::future::pending::<()>().await;
        });
        let port = pin!(async {
            assert!(mac.call(NeedsMac).await.is_ok());
            asks.set(true);
            let home_channel = Ghz2_4Channel::new(HOME, ChannelWidth::Mhz20).expect("a channel");
            assert_eq!(channel.call(home_channel).await, Ok(None));
            assert!(let_go.get());
            let halted = reset.call(rig.halted()).await;
            home.call(Home::Ended(halted.into())).await;
        });
        rig.drive(First::Port, life, port);
    });
}

/// The application lets the session's future go while the port waits for the registration, and runs
/// the session anew over the same ends: the port is told that its question was let go, asks again, and
/// has its run.
#[test]
fn a_session_let_go_in_a_registration_tells_the_port_and_is_run_anew() {
    let rig = Rig::new();
    with_phy_module(rig.log, |module, (mut sensor, mut supply)| {
        let mut slot = core::mem::MaybeUninit::uninit();
        let place = PhyPlace::over(&mut slot, module, &rig.time);
        let link: &'static mut Link<AtomicWaker, PassFailed, Placed> =
            Box::leak(Box::new(Link::new(AtomicWaker::new)));
        let released: &'static mut Exchange<Release, ()> = Box::leak(Box::new(Exchange::new()));
        let (ends, mut link) = link.split();
        let (release, mut released) = released.split();
        let mut asked = ends.mac.ask(NeedsMac);
        {
            let radio = Radio {
                place: &mut *place,
                sensor: TemperatureSensor::take(&mut sensor, &mut supply),
                timer: &rig.time,
            };
            let first = pin!(session(
                radio,
                rig.wifi(),
                &mut link,
                &mut released,
                &POLICY,
                NoopPhyObserver,
            ));
            let soon = rig
                .time
                .deadline_after(Duration::from_micros(1))
                .expect("a test's time");
            rig.drive(First::Session, first, pin!(rig.time.wait_until(soon)));
            assert!(!rig.log.entries().is_empty(), "it registers");
        }
        let (came, mac) = rig.alone(async {
            asked.arrived().await;
            asked.answered().await
        });
        assert!(matches!(came, Err(LetGo(NeedsMac))));
        let mut port = Port {
            rig,
            mac: PortAsk(Some(mac)),
            channel: PortAsk(Some(ends.channel)),
            rf: PortAsk(Some(ends.rf)),
            reset: PortAsk(Some(ends.reset)),
            home: PortAsk(Some(ends.home)),
            stop: ends.stop,
            release: PortAsk(Some(release)),
        };
        let radio = Radio {
            place,
            sensor: TemperatureSensor::take(&mut sensor, &mut supply),
            timer: &rig.time,
        };
        let second = pin!(session(
            radio,
            rig.wifi(),
            &mut link,
            &mut released,
            &POLICY,
            NoopPhyObserver,
        ));
        rig.drive(
            First::Session,
            second,
            pin!(async {
                port.run().await;
                port.release.call(Release).await;
            }),
        );
    });
}

/// What a run of the test is served with.
fn served_with<'w, 's>(
    rig: &'static Rig,
    sensor: &'w mut Powered<'s, SensorSupply<Placed>>,
) -> With<'w, 's, Time, Placed, NoopPhyObserver> {
    With {
        sensor,
        timer: &rig.time,
        policy: &POLICY,
        observer: NoopPhyObserver,
    }
}

/// A run asked again at once: Wi-Fi's power goes off and on with RF open, and
/// nothing wakes.
#[test]
fn a_run_asked_again_at_once_finds_rf_open() {
    makes(
        POLICY,
        async |port| {
            port.run().await;
            port.run().await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
                wifi.run(phy, nothing, |rig, on| {
                    assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                });
            });
        },
    );
}

/// A pass each period while the MAC runs, and none once it is halted.
#[test]
fn a_run_is_tracked_at_the_policy_s_period_until_its_halt() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            port.pass_time(LONG).await;
            port.pass_time(LONG).await;
            let mac = port.reset.call(port.rig.halted()).await;
            port.pass_time(LONG).await;
            port.home.call(Home::Ended(mac.into())).await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.run(
                    phy,
                    |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                    |rig, on| {
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        assert_eq!(track(rig, on, sensor), Op::Done);
                        assert_eq!(track(rig, on, sensor), Op::Done);
                    },
                );
            });
        },
    );
}

/// RF closed under a MAC that runs, and woken: no pass runs meanwhile, and the one that fell due runs behind the channel
/// that the port asks as it wakes. A stop finds RF closed, and the next run wakes it.
#[test]
fn a_sleep_closes_rf_under_the_run_and_its_due_pass_waits_for_the_waking() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            assert_eq!(port.rf.call(RfTo::Close).await, Ok(()));
            port.pass_time(LONG).await;
            port.pass_time(LONG).await;
            assert_eq!(port.rf.call(RfTo::Wake).await, Ok(()));
            assert_eq!(port.tune(HOME).await, Ok(None));
            port.pass_time(MOMENT).await;
            assert_eq!(port.rf.call(RfTo::Close).await, Ok(()));
            port.end().await;
            port.run().await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.run(
                    phy,
                    |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                    |rig, on| {
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        assert_eq!(close(rig, on.over().0, sensor), Op::Done);
                        assert_eq!(wake(on.over().0), Op::Done);
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        assert_eq!(track(rig, on, sensor), Op::Done);
                        assert_eq!(close(rig, on.over().0, sensor), Op::Done);
                    },
                );
                wifi.run(
                    phy,
                    |_, on| assert_eq!(wake(on.over().0), Op::Done),
                    |rig, on| assert_eq!(tune(rig, on, sensor, HOME), Op::Done),
                );
            });
        },
    );
}

/// RF that does not wake: the port is told so, nothing more is asked of the PHY, and it goes down once the MAC is home.
#[test]
fn a_failed_waking_in_a_run_takes_the_phy_down_after_the_mac_is_home() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            assert_eq!(port.rf.call(RfTo::Close).await, Ok(()));
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.rf.call(RfTo::Wake).await, Err(RfFailed));
            port.pass_time(LONG).await;
            port.end().await;
            port.pass_time(MOMENT).await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.run(
                    phy,
                    |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                    |rig, on| {
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        assert_eq!(close(rig, on.over().0, sensor), Op::Done);
                        rig.bus(Bus::Stuck);
                        assert_eq!(wake(on.over().0), Op::Failed);
                    },
                );
            });
        },
    );
}

/// A registration that fails refuses the run with its name and leaves nothing
/// up; the next question registers again.
#[test]
fn a_failed_registration_is_named_and_the_next_run_registers_again() {
    makes(
        POLICY,
        async |port| {
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.begin().await.err(), Some(NoRadio::Registration));
            port.rig.bus(Bus::Well);
            port.run().await;
        },
        |rig, hand| {
            rig.bus(Bus::Stuck);
            hand.refused_registration();
            rig.bus(Bus::Well);
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
            });
        },
    );
}

/// A wake that fails: Wi-Fi's level down, then the PHY, then the sensor, and the
/// next run registers.
#[test]
fn a_failed_wake_is_named_and_takes_the_phy_down() {
    makes(
        POLICY,
        async |port| {
            port.run().await;
            port.pass_time(PAST_IDLE).await;
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.begin().await.err(), Some(NoRadio::Wake));
            port.pass_time(MOMENT).await;
            port.rig.bus(Bus::Well);
            port.run().await;
        },
        |rig, hand| {
            hand.registered_and_turned(
                |wifi, phy, sensor| {
                    first_run(wifi, phy, sensor);
                    assert_eq!(close(wifi.rig, phy, sensor), Op::Done);
                    rig.bus(Bus::Stuck);
                },
                || (),
                |wifi, phy, _| {
                    wifi.on(phy, |_, on, mac| {
                        assert_eq!(wake(on.over().0), Op::Failed);
                        mac.into()
                    });
                },
            );
            rig.bus(Bus::Well);
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
            });
        },
    );
}

/// A pass that is due before a run and fails refuses the run.
#[test]
fn a_failed_pass_before_a_run_is_named_and_takes_the_phy_down() {
    makes(
        RfPolicy::vendor(Duration::from_millis(10_000)),
        async |port| {
            port.run().await;
            port.pass_time(LONG).await;
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.begin().await.err(), Some(NoRadio::Tracking));
            port.pass_time(MOMENT).await;
        },
        |rig, hand| {
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
                rig.bus(Bus::Stuck);
                wifi.on(phy, |rig, on, mac| {
                    assert_eq!(track(rig, on, sensor), Op::Failed);
                    mac.into()
                });
            });
        },
    );
}

/// The first channel fails: the MAC that was prepared for it comes home by its block's reset,
/// though the PHY failed, and then the PHY goes down.
#[test]
fn a_failed_first_channel_brings_the_mac_home_by_its_reset() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.tune(HOME).await, Err(TuneFailed));
            port.end().await;
            port.pass_time(MOMENT).await;
        },
        |rig, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.on(phy, |_, on, mac| {
                    assert_eq!(track(rig, on, sensor), Op::Done);
                    let _lent = on.first_reset(mac, PhyChannelWidth::Mhz20);
                    rig.bus(Bus::Stuck);
                    assert_eq!(tune(rig, on, sensor, HOME), Op::Failed);
                    on.reset_halted(rig.halted(), PhyChannelWidth::Mhz20).into()
                });
            });
        },
    );
}

/// The MAC does not become ready: it comes home by its reset, and the PHY, which is sound, goes down
/// with the start. The next start is as the first: it registers.
#[test]
fn a_start_that_fails_at_the_mac_ends_the_registration() {
    makes(
        POLICY,
        async |port| {
            for _ in 0..2 {
                assert!(port.begin().await.is_ok());
                let mac = port.reset.call(port.rig.halted()).await;
                port.home.call(Home::NotReady(mac.into())).await;
                port.pass_time(MOMENT).await;
            }
            port.run().await;
        },
        |rig, hand| {
            for _ in 0..2 {
                hand.registered(|wifi, phy, sensor| {
                    wifi.on(phy, |_, on, mac| {
                        assert_eq!(track(rig, on, sensor), Op::Done);
                        let _lent = on.first_reset(mac, PhyChannelWidth::Mhz20);
                        on.reset_halted(rig.halted(), PhyChannelWidth::Mhz20).into()
                    });
                });
            }
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
            });
        },
    );
}

/// The port asks its MAC for nothing: it comes home as it was lent, the PHY is sound, and the next
/// run finds it registered.
#[test]
fn a_mac_that_comes_home_unasked_for_a_channel_ends_the_run() {
    makes(
        POLICY,
        async |port| {
            let mac = port.begin().await;
            let mac = mac.expect("the MAC is lent");
            port.home.call(Home::Ended(mac)).await;
            port.run().await;
        },
        |rig, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.on(phy, |_, on, mac| {
                    assert_eq!(track(rig, on, sensor), Op::Done);
                    on.first_reset(mac, PhyChannelWidth::Mhz20).into()
                });
                wifi.run(phy, nothing, |rig, on| {
                    assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                });
            });
        },
    );
}

/// A move's channel fails: the port halts, the MAC's block is reset, and the
/// PHY goes down once the MAC is home. Nothing tracks a PHY that failed.
#[test]
fn a_failed_move_takes_the_phy_down_after_the_mac_is_home() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.tune(AWAY).await, Err(TuneFailed));
            port.pass_time(LONG).await;
            port.end().await;
            port.pass_time(MOMENT).await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.run(
                    phy,
                    |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                    |rig, on| {
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        rig.bus(Bus::Stuck);
                        assert_eq!(tune(rig, on, sensor, AWAY), Op::Failed);
                    },
                );
            });
        },
    );
}

/// A pass that fails under a MAC that runs: the port is told once that a stop is
/// needed, a channel it asks for meanwhile fails, and the PHY goes down after
/// the MAC is home.
#[test]
fn a_failed_pass_in_a_run_asks_the_port_for_a_stop() {
    makes(
        POLICY,
        async |port| {
            assert!(port.begin().await.is_ok());
            assert_eq!(port.tune(HOME).await, Ok(None));
            port.rig.bus(Bus::Stuck);
            assert_eq!(port.stop.take(), None);
            port.pass_time(LONG).await;
            // By the wait that ran out in it: the pass's first, the temperature's.
            let wait = port.stop.take().and_then(|failed| failed.wait);
            let site = wait.map(|wait| wait.site);
            assert_eq!(site, Some(WaitSite::TrackingTemperature));
            port.pass_time(LONG).await;
            assert_eq!(port.stop.take(), None);
            assert_eq!(port.tune(AWAY).await, Err(TuneFailed));
            port.end().await;
            port.pass_time(MOMENT).await;
        },
        |_, hand| {
            hand.registered(|wifi, phy, sensor| {
                wifi.run(
                    phy,
                    |rig, on| assert_eq!(track(rig, on, sensor), Op::Done),
                    |rig, on| {
                        assert_eq!(tune(rig, on, sensor, HOME), Op::Done);
                        rig.bus(Bus::Stuck);
                        assert_eq!(track(rig, on, sensor), Op::Failed);
                    },
                );
            });
        },
    );
}

/// A close that fails takes the PHY down, and the next run registers.
#[test]
fn a_failed_close_takes_the_phy_down() {
    makes(
        POLICY,
        async |port| {
            port.run().await;
            port.rig.bus(Bus::Stuck);
            port.pass_time(PAST_IDLE).await;
            port.rig.bus(Bus::Well);
            port.run().await;
        },
        |rig, hand| {
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
                rig.bus(Bus::Stuck);
                assert_eq!(close(wifi.rig, phy, sensor), Op::Failed);
            });
            rig.bus(Bus::Well);
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
            });
        },
    );
}

/// The application asks the radio back with nothing registered, which does
/// nothing, and with RF closed: the PHY goes down, and a later run registers.
/// (Every case ends with a release of its own, RF open.)
#[test]
fn a_release_takes_down_what_is_up() {
    makes(
        POLICY,
        async |port| {
            port.release.call(Release).await;
            port.run().await;
            port.pass_time(PAST_IDLE).await;
            port.release.call(Release).await;
            port.run().await;
        },
        |_, hand| {
            hand.registered_and_turned(
                |wifi, phy, sensor| {
                    first_run(wifi, phy, sensor);
                    assert_eq!(close(wifi.rig, phy, sensor), Op::Done);
                },
                || (),
                |_, _, _| {},
            );
            hand.registered(|wifi, phy, sensor| {
                first_run(wifi, phy, sensor);
            });
        },
    );
}

/// Each branch runs from its own threshold on, and not below it.
#[test]
fn a_branch_runs_from_its_threshold_on() {
    use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
        Branch, Busy, Common, TrackingInputs,
    };
    use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;
    let inputs = |rfpll, tx_power, common, transmit| {
        let rig = Rig::new();
        let mut made = None;
        rig.over(|place, mut sensor| {
            let mut powered = sensor.power_on(|| Hand::settle(rig), &rig.time);
            let settled = rig.alone(powered.settled(&rig.time));
            let mut phy = rig
                .alone(register(place, settled, NoopPhyObserver))
                .expect("the devices are ready");
            let Rf::Open(mut open) = phy.rf() else {
                panic!("RF is open");
            };
            let measured = open
                .measure_temperature(rig.alone(powered.settled(&rig.time)), &mut NoopPhyObserver)
                .expect("the sensor answers");
            made = Some(open.state().tracking_inputs(&measured, rig.time.now()));
        });
        let shift = TemperatureShift::from_degrees;
        TrackingInputs {
            rfpll: shift(rfpll),
            tx_power: shift(tx_power),
            common: shift(common),
            transmit: shift(transmit),
            ..made.expect("measured")
        }
    };
    let below = POLICY.decide(&inputs(14, 9, 29, 29));
    assert_eq!(
        (below.rfpll, below.tx_power, below.common, below.transmit),
        (Branch::Keep, Branch::Keep, Common::Keep, Branch::Keep)
    );
    let at = POLICY.decide(&inputs(15, 10, 30, 30));
    assert_eq!(
        (at.rfpll, at.tx_power, at.common, at.transmit),
        (
            Branch::Run,
            Branch::Run,
            Common::Run(Busy::GoOn),
            Branch::Run
        )
    );
    let transmit_alone = POLICY.decide(&inputs(0, 0, 0, 30));
    assert_eq!(transmit_alone.common, Common::Keep);
    assert_eq!(transmit_alone.transmit, Branch::Run);
    let keeping = const {
        match POLICY.with(
            Thresholds::VENDOR,
            OnBusy::KeepBelow(TemperatureShift::from_degrees(45)),
        ) {
            Some(policy) => policy,
            None => panic!("the limit is above the threshold"),
        }
    };
    for (shift, common) in [
        (29, Common::Keep),
        (30, Common::Run(Busy::Keep)),
        (44, Common::Run(Busy::Keep)),
        (45, Common::Run(Busy::GoOn)),
        (46, Common::Run(Busy::GoOn)),
    ] {
        assert_eq!(
            keeping.decide(&inputs(0, 0, shift, 0)).common,
            common,
            "{shift}"
        );
    }
}

/// A limit at the calibration's threshold or under it would keep nothing, and is no policy.
#[test]
fn a_limit_that_keeps_nothing_is_refused() {
    use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;
    let with = |limit| {
        POLICY.with(
            Thresholds::VENDOR,
            OnBusy::KeepBelow(TemperatureShift::from_degrees(limit)),
        )
    };
    assert_eq!(with(29), None);
    assert_eq!(with(30), None);
    assert!(with(31).is_some());
    assert!(POLICY.with(Thresholds::VENDOR, OnBusy::GoOn).is_some());
}
