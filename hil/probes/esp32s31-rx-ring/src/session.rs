//! The receiver's radio session, a task of the application's level: the
//! product's (`oer-soc-espressif-esp32s31-drivers-radio-session`) composed of
//! its parts in its order, with the probe's readings between its scopes and
//! between a run's turns. It answers its owner what it read ([`Ask`]), whatever
//! the port does.

use crate::apart::{apart, poll_apart};
use crate::image::Answer;
use crate::own_run::micros_between;
use crate::pair;
use crate::phy::{
    self, FirstRange, Phy, Place, PowerReadings, PowerRecord, SessionTimer, WaitBook, counted,
    power_words_into, taken_down_words_into,
};
use crate::radio::{POLICY, SessionParts};
use crate::restore::Restore as _;
use core::cell::Cell;
use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::task::Poll;
use oer_hil_agent::lent;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, Refusal};
use oer_ip_espressif_tsens_driver::{Powered, SwitchedOff, TemperatureSensor};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::start::{SystemClock, Timer as AppTimer};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{NoRadio, RunLink, SessionLink};
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::PhyRecord;
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
    Commit, PhyParamTrackingOutcome, Updated,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{PollSpan, Seen, short_settle};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyObserver, PhyTemperatureOutcome, Rf, register,
};
use oer_soc_espressif_esp32s31_drivers_radio_session::{After, Asked, Policy, Run, Turned, With};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Code, Range, SAR_I2C_RESET_SETTLE, SensorSupply,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, UnresetMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::places::ChipPlaces;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

/// What the owner asks of the session.
#[derive(Clone)]
pub(crate) enum Ask {
    /// A command of the host's that the session answers from what it read.
    Host(ReceiverCommand),
    /// What it read of the PHY at the last bring-up.
    BroughtUp,
    /// What it did between the last two runs, and the PHY's record.
    Turned,
    /// The PHY taken down, the port at rest.
    TakeDown(service::TakeDownKind),
    /// The radio back: the PHY down, the port at rest.
    Release,
}

/// What the session tells its owner.
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the session tells once and the owner takes it"
)]
pub(crate) enum Told {
    Answer(Answer),
    BroughtUp(service::BroughtUpPhy),
    Turned(TurnRead),
    TakenDown(TakenDown),
    Released,
    /// The question is not one of the state the session is in.
    Refused(Refusal),
}

/// What the session did between two runs, for the host's turn.
#[derive(Clone, Copy)]
pub(crate) struct TurnRead {
    pub(crate) rf: service::TurnedRf,
    pub(crate) first_range: Option<Range>,
    pub(crate) record: service::PhyRecord,
}

/// A take-down's record, for the host.
#[derive(Clone, Copy)]
pub(crate) struct TakenDown {
    pub(crate) record: Option<service::TakeDownRecord>,
    pub(crate) cycles: crate::cells::Cycles,
    pub(crate) polls: u32,
    pub(crate) finished: bool,
}

/// The session's end of its owner's questions.
pub(crate) type Inbox = lent::Asks<'static, 'static, Ask, Told>;
type Reply<'e> = lent::Owes<'e, 'static, 'static, Ask, Told>;

/// The observer of the session's passes: the range the first temperature read
/// found, when the first read of the turn in work ended (a pass that recalibrates
/// reads the temperature again), and the power detector's conversions.
struct Passing {
    clock: SystemClock,
    range: FirstRange,
    read: Cell<Option<Instant>>,
    conversions: Cell<service::Conversions>,
}

impl PhyObserver for &Passing {
    fn temperature_completed(&mut self, outcome: PhyTemperatureOutcome) {
        let mut range = &self.range;
        range.temperature_completed(outcome);
        if self.read.get().is_none() {
            self.read.set(Some(self.clock.now()));
        }
    }

    fn tx_sar_wait(&mut self, elapsed: PollSpan, observations: u32, ready: Seen) {
        let mut seen = self.conversions.get();
        phy::converted(&mut seen, elapsed, observations, ready);
        self.conversions.set(seen);
    }
}

/// The time between two runs.
#[derive(Clone, Copy)]
struct Between {
    went_down: Instant,
    close_micros: Option<u32>,
}

/// The place of what the session keeps and counts, for the image's life: its task lends it, and
/// its future holds none of it.
pub(crate) struct SessionPlace {
    book: MaybeUninit<WaitBook>,
    stored: MaybeUninit<Stored>,
    /// The snapshot after the bring-up: a constant, too long to be made in a frame.
    up: pair::Readings,
}

impl SessionPlace {
    pub(crate) const fn new() -> Self {
        Self {
            book: MaybeUninit::uninit(),
            stored: MaybeUninit::uninit(),
            up: pair::Readings::new(),
        }
    }
}

/// The readings that the session keeps for its owner's questions.
struct Stored {
    trial: crate::trial::TrialBook,
    fields: crate::restore::Observer,
    /// The PHY's record after the last channel, and its searches.
    record: PhyRecord,
    /// The power and clock words just after Wi-Fi's first power-up.
    powered: Option<PowerReadings>,
    words: PowerRecord,
    taken_down: Option<PowerReadings>,
    policy: Policy,
    tally: service::PassTally,
    last_pass: Option<service::TrackingPass>,
    /// The registration's own part of what a bring-up reads.
    registered: (u32, u32),
    brought: Option<service::BroughtUpPhy>,
    /// When Wi-Fi's level went down before the run in work, and RF's close
    /// since; absent for a registration's first run.
    between: Option<Between>,
    turned: Option<TurnRead>,
}

/// What the session keeps for its owner's questions.
struct Kept<'b> {
    book: &'b WaitBook,
    stored: &'b mut Stored,
    /// The snapshot after the bring-up.
    up: &'b mut pair::Readings,
    observer: Passing,
    reset: u32,
}

impl Kept<'_> {
    /// Answer a question that no state of the radio decides.
    fn told(&mut self, ask: Ask, reply: Reply<'_>, when: Refusal) {
        let answer = match ask {
            Ask::Host(command) => Told::Answer(self.host(command, when)),
            Ask::BroughtUp => self
                .stored
                .brought
                .map_or(Told::Refused(when), Told::BroughtUp),
            Ask::Turned => self.stored.turned.map_or(Told::Refused(when), Told::Turned),
            Ask::TakeDown(_) | Ask::Release => Told::Refused(when),
        };
        reply.answer(answer);
    }

    fn host(&mut self, command: ReceiverCommand, when: Refusal) -> Answer {
        match command {
            ReceiverCommand::RegistrationWaits(_) => self.book.registration().into(),
            ReceiverCommand::RestoreFields(_) => self.stored.fields.table().into(),
            ReceiverCommand::SetPasses(request) => {
                self.stored.policy = match request.passes {
                    service::Passes::Vendor => POLICY,
                    service::Passes::Every { millis, threshold } => {
                        let mut policy = POLICY;
                        policy.tracking_period = Duration::from_millis(millis);
                        if let service::PassThreshold::Zero = threshold {
                            policy.thresholds.calibration =
                                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift::from_degrees(0);
                        }
                        policy
                    }
                };
                let mut tally = core::mem::take(&mut self.stored.tally);
                tally.conversions = self.observer.conversions.take();
                service::PassesSet::Set(tally).into()
            }
            ReceiverCommand::LastPass(_) => match self.stored.last_pass {
                Some(pass) => service::LastPassed::Passed(pass),
                None => service::LastPassed::NoPass,
            }
            .into(),
            ReceiverCommand::PowerWords(request) => {
                let words = match request.which {
                    service::PowerPoint::TakenDown => self.stored.taken_down.as_ref(),
                    which => self.stored.words.at(self.stored.powered.as_ref(), which),
                };
                match words {
                    Some(words) => pair::page(words, request.page),
                    None => service::SnapshotPage::Refused(Refusal::NoSuchPage),
                }
                .into()
            }
            ReceiverCommand::SnapshotUp(request) if self.stored.brought.is_some() => {
                pair::page(self.up, request.page).into()
            }
            ReceiverCommand::SnapshotUp(_) => service::SnapshotPage::Refused(when).into(),
            ReceiverCommand::PhySearches(_) if self.stored.brought.is_some() => {
                phy::searches_of(&self.stored.record).into()
            }
            ReceiverCommand::PhySearches(_) => service::Searches::Refused(when).into(),
            // The port's: the owner asks it.
            other => crate::image::refused(other, when),
        }
    }

    /// A pass that ended, counted.
    fn tracked(&mut self, outcome: &PhyParamTrackingOutcome, phy: &Phy<'_, '_, '_>) {
        let ended = self.observer.clock.now();
        let micros = self
            .observer
            .read
            .take()
            .map_or(0, |read| micros_between(read, ended));
        let child = |updated: Updated| match updated {
            Updated::Updated => service::Child::Updated,
            Updated::Unchanged => service::Child::Unchanged,
        };
        let branch = |committed: Commit| match committed {
            Commit::Committed => service::Branch::Committed,
            Commit::NotRun => service::Branch::NotRun,
        };
        let pass = service::TrackingPass {
            temperature: phy.state().temperature().celsius(),
            rfpll: child(outcome.rfpll_corrected),
            wifi_i2c: child(outcome.wifi_i2c_changed),
            tx_power: child(outcome.tx_power.wifi),
            calibration_common: branch(outcome.calibration.common),
            calibration_transmit: branch(outcome.calibration.transmit),
        };
        self.stored.tally.passes = self.stored.tally.passes.saturating_add(1);
        let longest = match (outcome.calibration.common, outcome.calibration.transmit) {
            (Commit::NotRun, Commit::NotRun) => &mut self.stored.tally.longest_light_micros,
            _ => {
                self.stored.tally.recalibrated = self.stored.tally.recalibrated.saturating_add(1);
                &mut self.stored.tally.longest_heavy_micros
            }
        };
        *longest = (*longest).max(micros);
        self.stored.last_pass = Some(pass);
    }

    /// The registration's end: what the next is asked of begins anew.
    fn forget(&mut self) {
        self.stored.brought = None;
        self.stored.between = None;
        self.stored.turned = None;
    }
}

/// What came first of two that both wait for a question or a time.
enum Came<A, B> {
    First(A),
    Other(B),
}

async fn either<A, B>(
    first: impl Future<Output = A>,
    other: impl Future<Output = B>,
) -> Came<A, B> {
    pinned!(mut first = first);
    pinned!(mut other = other);
    // The first `Ready` ends the wait: neither is polled after its end.
    core::future::poll_fn(|cx| match first.as_mut().poll(cx) {
        Poll::Ready(first) => Poll::Ready(Came::First(first)),
        Poll::Pending => other.as_mut().poll(cx).map(Came::Other),
    })
    .await
}

/// The sensor between two runs.
enum Sensor<'s> {
    On(Powered<'s, SensorSupply>),
    Off(SwitchedOff<'s, SensorSupply>),
}

impl<'s> Sensor<'s> {
    fn on(self, timer: &SessionTimer<'_>) -> Powered<'s, SensorSupply> {
        match self {
            Self::On(sensor) => sensor,
            Self::Off(sensor) => sensor.power_on(|| settle(timer), timer),
        }
    }
}

/// The SAR's reset held for its named settle before its power.
fn settle(timer: &SessionTimer<'_>) {
    short_settle(timer, SAR_I2C_RESET_SETTLE);
}

/// How the PHY goes down once the port is at rest.
enum Down<'e> {
    /// An operation of it failed, or the run's start failed at the MAC.
    Failed,
    /// The owner asked.
    Asked(service::TakeDownKind, Reply<'e>),
    Released(Reply<'e>),
}

/// The session's life.
///
/// No `async fn`: one keeps what it is given twice, as it came and as it is used.
pub(crate) fn life<'a, N: QueueNotify>(
    parts: SessionParts,
    SessionPlace { book, stored, up }: &'a mut SessionPlace,
    link: &'a mut SessionLink<N>,
    inbox: &'a mut Inbox,
    reset: u32,
    (app, clock): (&'a AppTimer<'a>, SystemClock),
) -> impl Future<Output = Infallible> + 'a {
    let SessionParts {
        mut radio,
        mut right,
        mut bus,
        mut sensor,
        mut sensor_supply,
        mut wifi,
        cycles,
    } = parts;
    let book: &'a WaitBook = book.write(WaitBook::new(cycles));
    let timer = SessionTimer::counted(app, &book.breaker, book);
    let mut kept = Kept {
        book,
        stored: stored.write(Stored {
            trial: crate::trial::TrialBook::NEW,
            fields: crate::restore::Observer::default(),
            record: PhyRecord::CLEAN,
            powered: None,
            words: PowerRecord::default(),
            taken_down: None,
            policy: POLICY,
            tally: service::PassTally::default(),
            last_pass: None,
            registered: (0, 0),
            brought: None,
            between: None,
            turned: None,
        }),
        up,
        observer: Passing {
            clock,
            range: FirstRange::default(),
            read: Cell::new(None),
            conversions: Cell::default(),
        },
        reset,
    };
    async move {
        kept.stored.fields.boot(&mut radio, &mut right, &mut bus);
        let mut sensor = TemperatureSensor::take(&mut sensor, &mut sensor_supply);
        let mut slot = MaybeUninit::uninit();
        let place = Place::place(&mut slot, &mut radio, &mut right, &mut bus, &timer);
        loop {
            // Nothing is registered.
            kept.stored.trial.pulsed = None;
            loop {
                // Behind a pulse the host asks again soon, or its console is gone.
                let silent = async {
                    match kept
                        .stored
                        .trial
                        .pulsed
                        .and_then(|at| at.checked_add(Duration::from_millis(10_000)))
                    {
                        Some(at) => timer.wait_until(at).await,
                        None => core::future::pending().await,
                    }
                };
                match either(either(link.mac.arrived(), inbox.arrived()), silent).await {
                    Came::First(Came::First(())) => break,
                    Came::First(Came::Other(())) => {}
                    Came::Other(()) => {
                        crate::image::warm_reset(service::WarmResetKind::Software);
                    }
                }
                let (ask, reply) = lent::next(inbox).await;
                kept.stored.trial.pulsed = None;
                match ask {
                    Ask::Host(ReceiverCommand::Trial(service::Trial {
                        ask: service::TrialAsk::Fail { how, at },
                    })) => {
                        let began = timer.now();
                        let ended_well = {
                            let mut powered =
                                sensor.power_on_for_registration(|| settle(&timer), &timer);
                            let settled = powered.settled(&timer).await;
                            book.breaker.arm(how, at);
                            pinned!(register = register(&mut *place, settled, NoopPhyObserver));
                            register.await.is_ok()
                        };
                        let polls = book.breaker.disarm();
                        let _waits = book.take();
                        reply.answer(Told::Answer(
                            service::Tried::Registered {
                                ended_well,
                                polls,
                                micros: micros_between(began, timer.now()),
                                record: phy::phy_record_of(place.trial_record()),
                                first: place.trial_record().trial_first.map(phy::wait_of),
                                loopback: place.trial_record().trial_loopback,
                                sdm: place.trial_record().trial_loopback.map(|bits| bits & 0x08),
                            }
                            .into(),
                        ));
                    }
                    Ask::Host(ReceiverCommand::Trial(trial)) => {
                        let tried = kept.stored.trial.at_rest(trial.ask, &timer);
                        if let service::Tried::Pulsed { .. } = tried {
                            kept.stored.trial.pulsed = Some(timer.now());
                        }
                        reply.answer(Told::Answer(tried.into()));
                    }
                    Ask::Release => {
                        reply.answer(Told::Released);
                    }
                    ask => kept.told(ask, reply, Refusal::NotUp),
                }
            }
            let asked = link.mac.next().await;
            // The PHY registered: its guard and the powered sensor end with the
            // block, the sensor after the PHY.
            let taken = {
                // Off after the PHY's guard, on every way out.
                let mut powered = sensor.power_on_for_registration(|| settle(&timer), &timer);
                kept.stored.fields.before_registration(place);
                let _before = book.take();
                let began = timer.now();
                let settled = powered.settled(&timer).await;
                let (registered, polls) = {
                    pinned!(register = register(&mut *place, settled, NoopPhyObserver));
                    counted(register).await
                };
                kept.stored.registered = (micros_between(began, timer.now()), polls);
                // The registration's waits are kept whether it completed or failed.
                book.registered();
                let Ok(mut phy) = registered else {
                    asked.give(Err(NoRadio::Registration));
                    continue;
                };
                kept.stored
                    .fields
                    .open(service::RestoreAt::Registered, &mut phy);
                let mut asked = asked;
                let mut powered = powered;
                let down = loop {
                    // Pinned where it is made: a life's future is never moved.
                    let (off, after) = apart!(wifi.on(&mut phy, async |on, mac| {
                        apart!(run(
                            on,
                            mac,
                            asked,
                            Ends {
                                link: &mut link.run,
                                inbox: &mut *inbox
                            },
                            &mut kept,
                            &mut powered,
                            &timer
                        ))
                    }));
                    wifi = off;
                    power_words_into(
                        &mut kept.stored.words.last_down,
                        phy.radio(),
                        powered.supply().observe_power_word(),
                    );
                    let went_down = timer.now();
                    kept.stored.turned = None;
                    match after {
                        After::Stays => {}
                        After::Ends => break (Down::Failed, powered),
                    }
                    // Nobody needs RF. It stays open for the policy's time.
                    let mut sensor = Sensor::On(powered);
                    let mut close_micros = None;
                    let down = loop {
                        let idle = async {
                            match &sensor {
                                Sensor::On(_) => {
                                    match went_down.checked_add(kept.stored.policy.rf_idle) {
                                        Some(at) => timer.wait_until(at).await,
                                        None => core::future::pending().await,
                                    }
                                }
                                Sensor::Off(_) => core::future::pending().await,
                            }
                        };
                        match either(either(link.mac.arrived(), inbox.arrived()), idle).await {
                            Came::First(Came::First(())) => break None,
                            Came::First(Came::Other(())) => {
                                let (ask, reply) = lent::next(inbox).await;
                                match ask {
                                    Ask::TakeDown(kind) => break Some(Down::Asked(kind, reply)),
                                    Ask::Release => break Some(Down::Released(reply)),
                                    ask => kept.told(ask, reply, Refusal::NotUp),
                                }
                            }
                            Came::Other(()) => {
                                let Sensor::On(mut on) = sensor else {
                                    continue;
                                };
                                let began = timer.now();
                                let closed = match phy.rf() {
                                    Rf::Open(open) => open.close(on.settled(&timer).await).is_ok(),
                                    Rf::Closed(_) | Rf::Out => false,
                                };
                                if !closed {
                                    sensor = Sensor::On(on);
                                    break Some(Down::Failed);
                                }
                                close_micros = Some(micros_between(began, timer.now()));
                                sensor = Sensor::Off(on.switch_off());
                            }
                        }
                    };
                    // The override's acquire at `phy_wakeup_init`, before the wake.
                    powered = sensor.on(&timer);
                    if let Some(down) = down {
                        break (down, powered);
                    }
                    asked = link.mac.next().await;
                    kept.stored.between = Some(Between {
                        went_down,
                        close_micros,
                    });
                };
                let (down, powered) = down;
                kept.forget();
                match down {
                    Down::Failed => {
                        drop(phy);
                        drop(powered);
                        None
                    }
                    Down::Released(reply) => {
                        drop(phy);
                        drop(powered);
                        Some((None, reply))
                    }
                    Down::Asked(kind, reply) => {
                        let taken = take_down(phy, powered, kind, cycles, &timer).await;
                        Some((Some(taken), reply))
                    }
                }
            };
            let taken = match taken {
                // A registration let go is made here, the guard gone.
                Some((Some(Taken::Registration { polls }), reply)) => {
                    let (ended, taken, began) = {
                        // Powered for the registration as a bring-up's, switched off
                        // at this scope's end, after the registration's future.
                        let mut powered =
                            sensor.power_on_for_registration(|| settle(&timer), &timer);
                        let settled = powered.settled(&timer).await;
                        pinned!(register = register(&mut *place, settled, NoopPhyObserver));
                        let (ended, taken) = polled_at_most(register, polls).await;
                        (ended.is_some(), taken, cycles.sample())
                        // The registration's future is let go here, at its scope's
                        // end, with what it holds.
                    };
                    let dropped = cycles.sample().since(began);
                    Some((Some((dropped, taken, ended)), reply))
                }
                Some((
                    Some(Taken::Done {
                        cycles,
                        polls,
                        finished,
                    }),
                    reply,
                )) => Some((Some((cycles, polls, finished)), reply)),
                Some((None, reply)) => Some((None, reply)),
                None => None,
            };
            taken_down_words_into(
                &mut kept.stored.taken_down,
                place.radio(),
                sensor.supply().observe_power_word(),
            );
            kept.stored.fields.taken_down(place);
            match taken {
                Some((Some((cycles, polls, finished)), reply)) => {
                    reply.answer(Told::TakenDown(TakenDown {
                        record: place.radio().last_phy_take_down().map(phy::record_of),
                        cycles,
                        polls,
                        finished,
                    }));
                }
                Some((None, reply)) => {
                    reply.answer(Told::Released);
                }
                None => {}
            }
        }
    }
}

/// What a run waits for: the port's questions and its owner's.
struct Ends<'l, N: QueueNotify + 'static> {
    link: &'l mut RunLink<N>,
    inbox: &'l mut Inbox,
}

/// One run under Wi-Fi's level, the product's by turns: the words after its
/// power-up read before it, the registers after its first channel, the passes
/// counted.
async fn run<'t, N: QueueNotify>(
    on: &mut WifiOn<'_, Phy<'_, '_, 't>>,
    mac: UnresetMac,
    asked: Asked<'_, N, ChipPlaces>,
    ends: Ends<'_, N>,
    kept: &mut Kept<'_>,
    sensor: &mut Powered<'_, SensorSupply>,
    timer: &SessionTimer<'t>,
) -> (MacAtRest, After) {
    let Ends { link, inbox } = ends;
    let first = kept.stored.brought.is_none();
    let between = kept.stored.between.take();
    let words = if first {
        &mut kept.stored.powered
    } else {
        &mut kept.stored.words.last_up
    };
    power_words_into(
        words,
        on.over().radio(),
        sensor.supply().observe_power_word(),
    );
    let power_micros = between.map_or(0, |between| micros_between(between.went_down, timer.now()));
    let closed = matches!(on.over().rf(), Rf::Closed(_));
    kept.observer.range = FirstRange::default();
    let began = timer.now();
    let begun = {
        let mut with = With {
            sensor: &mut *sensor,
            timer,
            policy: &kept.stored.policy,
            observer: &kept.observer,
        };
        apart!(Run::begin(on, mac, asked, &mut with))
    };
    let mut run = match begun {
        Ok(run) => run,
        Err(mac) => return (mac, After::Ends),
    };
    let begin_micros = micros_between(began, timer.now());
    if closed {
        power_words_into(
            &mut kept.stored.words.woken,
            on.over().radio(),
            sensor.supply().observe_power_word(),
        );
    }
    // What the run's first channel is told with.
    let mut turning = between.map(|between| match between.close_micros {
        None => service::TurnedRf::Kept { power_micros },
        Some(close_micros) => service::TurnedRf::PowerTurned {
            close_micros,
            begin_micros,
        },
    });
    // The first pass after a registration's first channel is a point of the
    // written-back fields.
    let mut pointed = !first;
    loop {
        kept.observer.read.set(None);
        // Taken for each turn: the owner may set another between two.
        let policy = kept.stored.policy;
        let came = {
            let mut with = With {
                sensor: &mut *sensor,
                timer,
                policy: &policy,
                observer: &kept.observer,
            };
            either(run.turn(on, link, &mut with), inbox.arrived()).await
        };
        match came {
            Came::Other(()) => {
                let (ask, reply) = lent::next(inbox).await;
                if let Ask::Host(ReceiverCommand::Trial(trial)) = &ask {
                    let tried = kept.stored.trial.up(trial.ask, on.over(), timer);
                    reply.answer(Told::Answer(tried.into()));
                    continue;
                }
                kept.told(ask, reply, Refusal::AlreadyUp);
            }
            Came::First(Turned::Channel(Ok(_cap))) => {
                let phy = on.over();
                kept.stored.record = *phy.state().record();
                let range = kept.observer.range.get();
                let record = phy::phy_record_of(&kept.stored.record);
                if kept.stored.brought.is_none() {
                    kept.stored.fields.open(service::RestoreAt::Tuned, phy);
                    let code = sensor.settled(timer).await.reader().code();
                    pair_up(kept, phy, sensor, code);
                    let (register_micros, register_polls) = kept.stored.registered;
                    kept.stored.brought = Some(service::BroughtUpPhy {
                        register_micros,
                        register_polls,
                        temperature_dac: range.map(Range::dac),
                        record,
                    });
                }
                if let Some(rf) = turning.take() {
                    kept.stored.turned = Some(TurnRead {
                        rf,
                        first_range: range,
                        record,
                    });
                }
            }
            Came::First(Turned::Tracked(Ok(outcome))) => {
                let phy = on.over();
                kept.tracked(&outcome, phy);
                if !pointed && kept.stored.brought.is_some() {
                    pointed = true;
                    kept.stored.fields.open(
                        service::RestoreAt::Tracked {
                            common: matches!(outcome.calibration.common, Commit::Committed),
                        },
                        phy,
                    );
                }
            }
            Came::First(Turned::Channel(Err(_)) | Turned::Tracked(Err(_)) | Turned::Halted) => {}
            Came::First(Turned::Home(mac, after)) => return (mac, after),
        }
    }
}

/// The registers after a bring-up, in a frame of its own.
#[inline(never)]
fn pair_up(
    kept: &mut Kept<'_>,
    phy: &mut Phy<'_, '_, '_>,
    sensor: &Powered<'_, SensorSupply>,
    code: Code,
) {
    phy::up(kept.up, kept.reset, phy, sensor, code);
}

/// What a take-down did, or the registration to make after it, with the
/// guard gone.
enum Taken {
    Done {
        cycles: crate::cells::Cycles,
        polls: u32,
        finished: bool,
    },
    /// A registration to let go after `polls` polls.
    Registration { polls: u32 },
}

/// The PHY down as `kind` asks, the sensor after it.
async fn take_down(
    mut phy: Phy<'_, '_, '_>,
    mut sensor: Powered<'_, SensorSupply>,
    kind: service::TakeDownKind,
    cycles: CycleCounter,
    timer: &SessionTimer<'_>,
) -> Taken {
    match kind {
        service::TakeDownKind::FromOpen => {
            let began = cycles.sample();
            drop(phy);
            drop(sensor);
            Taken::Done {
                cycles: cycles.sample().since(began),
                polls: 0,
                finished: true,
            }
        }
        service::TakeDownKind::LetGoRegistration { polls } => {
            drop(phy);
            drop(sensor);
            Taken::Registration { polls }
        }
        service::TakeDownKind::FromClosed => {
            let finished = match phy.rf() {
                Rf::Open(open) => open.close(sensor.settled(timer).await).is_ok(),
                Rf::Closed(_) | Rf::Out => false,
            };
            // The override's release after `phy_close_rf`: the sensor's
            // owner's.
            drop(sensor);
            // A failed close leaves the PHY up: the guard's end takes it
            // down as after a close.
            let began = cycles.sample();
            drop(phy);
            Taken::Done {
                cycles: cycles.sample().since(began),
                polls: 0,
                finished,
            }
        }
    }
}

/// A future, pinned where its caller made it, polled at most `polls` times:
/// its output if it ended by then, and the polls it took. It owns nothing:
/// the caller's scope holds the future, and its end lets it go.
async fn polled_at_most<F: core::future::Future>(
    mut future: core::pin::Pin<&mut F>,
    polls: u32,
) -> (Option<F::Output>, u32) {
    let mut taken = 0u32;
    core::future::poll_fn(|context| {
        if taken >= polls {
            return core::task::Poll::Ready((None, taken));
        }
        taken = taken.saturating_add(1);
        match poll_apart(future.as_mut(), context) {
            core::task::Poll::Ready(output) => core::task::Poll::Ready((Some(output), taken)),
            core::task::Poll::Pending => core::task::Poll::Pending,
        }
    })
    .await
}
