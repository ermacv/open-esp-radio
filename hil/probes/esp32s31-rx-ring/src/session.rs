//! The receiver's radio session, a task of the application's level: the
//! product's (`oer-soc-espressif-esp32s31-drivers-radio-session`) composed of
//! its parts in its order, with the probe's readings between its scopes and
//! between a run's turns. It answers its owner what it read ([`Ask`]), whatever
//! the port does.

use crate::image::Answer;
use crate::pair;
use crate::phy::{
    self, FirstDac, Phy, Place, PowerReadings, PowerRecord, SessionTimer, WaitBook, counted,
    power_words_into, taken_down_words_into,
};
use crate::radio::{POLICY, SessionParts, apart, micros_between, poll_apart};
use crate::restore::Restore as _;
use core::cell::Cell;
use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::Poll;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, Refusal};
use oer_portable_clock::{Clock as _, Timer as _};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_hand_over::QueueNotify;
use oer_portable_hand_over::exchange::Answering;
use oer_portable_settle::SettleCounter as _;
use oer_portable_time::{Duration, Instant};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::link::{
    NoRadio, RunLink, SessionLink,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::fault::PhyFault;
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::PhyRecord;
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
    Commit, PhyParamTrackingOutcome, Updated,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{Seen, short_settle};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyObserver, PhyTemperatureOutcome, Rf, register,
};
use oer_soc_espressif_esp32s31_drivers_radio_session::{Asked, Policy, Run, Turned, With};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    PoweredTemperature, SAR_I2C_RESET_SETTLE, SwitchedOffTemperature,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, UnresetMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Chip;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

/// What the owner asks of the session.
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
    pub(crate) temperature_dac: Option<u8>,
    pub(crate) record: service::PhyRecord,
}

/// A take-down's record, for the host.
#[derive(Clone, Copy)]
pub(crate) struct TakenDown {
    pub(crate) record: Option<service::TakeDownRecord>,
    pub(crate) cycles: u32,
    pub(crate) polls: u32,
    pub(crate) finished: bool,
}

/// The session's end of its owner's questions.
pub(crate) type Inbox = Answering<'static, Ask, Told>;
type Reply<'e> = oer_portable_hand_over::exchange::Reply<'e, 'static, Ask, Told>;

/// The observer of the session's passes: the DAC the first temperature read
/// found, when the first read of the turn in work ended (a pass that recalibrates
/// reads the temperature again), and the power detector's conversions.
#[derive(Default)]
struct Passing {
    dac: FirstDac,
    read: Cell<Option<Instant>>,
    conversions: Cell<service::Conversions>,
}

impl PhyObserver for &Passing {
    fn temperature_completed(&mut self, outcome: PhyTemperatureOutcome) {
        let mut dac = &self.dac;
        dac.temperature_completed(outcome);
        if self.read.get().is_none() {
            self.read.set(Some(EmbassyClock.now()));
        }
    }

    fn tx_sar_wait(&mut self, elapsed_micros: u64, observations: u16, ready: Seen) {
        let mut seen = self.conversions.get();
        phy::converted(&mut seen, elapsed_micros, observations, ready);
        self.conversions.set(seen);
    }
}

/// The time between two runs.
#[derive(Clone, Copy)]
struct Between {
    went_down: Instant,
    close_micros: Option<u32>,
}

/// What the session keeps for its owner's questions.
struct Kept<'b> {
    book: &'b WaitBook,
    observer: Passing,
    fields: crate::restore::Observer,
    reset: u32,
    policy: Policy,
    tally: service::PassTally,
    last_pass: Option<service::TrackingPass>,
    /// TRIAL (tasks/717): what was read after the bring-up and after the last wake.
    peeked: [Option<[u32; service::PEEKED]>; 3],
    /// The registration's own part of what a bring-up reads.
    registered: (u32, u32),
    /// The PHY's record after the last channel, and its searches.
    record: PhyRecord,
    brought: Option<service::BroughtUpPhy>,
    /// When Wi-Fi's level went down before the run in work, and RF's close
    /// since; absent for a registration's first run.
    between: Option<Between>,
    turned: Option<TurnRead>,
    /// The snapshot after the bring-up.
    up: pair::Readings,
    /// The power and clock words just after Wi-Fi's first power-up.
    powered: Option<PowerReadings>,
    words: PowerRecord,
    taken_down: Option<PowerReadings>,
}

impl Kept<'_> {
    /// Answer a question that no state of the radio decides.
    fn told(&mut self, ask: Ask, reply: Reply<'_>, when: Refusal) {
        let answer = match ask {
            Ask::Host(command) => Told::Answer(self.host(command, when)),
            Ask::BroughtUp => self.brought.map_or(Told::Refused(when), Told::BroughtUp),
            Ask::Turned => self.turned.map_or(Told::Refused(when), Told::Turned),
            Ask::TakeDown(_) | Ask::Release => Told::Refused(when),
        };
        reply.answer(answer);
    }

    fn host(&mut self, command: ReceiverCommand, when: Refusal) -> Answer {
        match command {
            ReceiverCommand::RegistrationWaits(_) => self.book.registration().into(),
            ReceiverCommand::RestoreFields(_) => self.fields.table().into(),
            ReceiverCommand::SetPasses(request) => {
                self.policy = match request.passes {
                    service::Passes::Vendor => POLICY,
                    service::Passes::Every { millis, threshold } => {
                        let mut policy = POLICY;
                        policy.tracking_period = Duration::from_millis(millis);
                        if let service::PassThreshold::Zero = threshold {
                            policy.thresholds.calibration =
                                oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::TemperatureShift::from_sensor_units(0);
                        }
                        policy
                    }
                };
                let mut tally = core::mem::take(&mut self.tally);
                tally.conversions = self.observer.conversions.take();
                service::PassesSet::Set(tally).into()
            }
            ReceiverCommand::LastPass(_) => match self.last_pass {
                Some(pass) => service::LastPassed::Passed(pass),
                None => service::LastPassed::NoPass,
            }
            .into(),
            ReceiverCommand::Peek(request) => peeked(
                match request.at {
                    service::PeekAt::BroughtUp => &self.peeked[0],
                    service::PeekAt::Woken => &self.peeked[1],
                    service::PeekAt::Tracked => &self.peeked[2],
                },
                request.page,
            )
            .into(),
            ReceiverCommand::PowerWords(request) => {
                let words = match request.which {
                    service::PowerPoint::TakenDown => self.taken_down.as_ref(),
                    which => self.words.at(self.powered.as_ref(), which),
                };
                match words {
                    Some(words) => pair::page(words, request.page),
                    None => service::SnapshotPage::Refused(Refusal::NoSuchPage),
                }
                .into()
            }
            ReceiverCommand::SnapshotUp(request) if self.brought.is_some() => {
                pair::page(&self.up, request.page).into()
            }
            ReceiverCommand::SnapshotUp(_) => service::SnapshotPage::Refused(when).into(),
            ReceiverCommand::PhySearches(_) if self.brought.is_some() => {
                phy::searches_of(&self.record).into()
            }
            ReceiverCommand::PhySearches(_) => service::Searches::Refused(when).into(),
            // The port's: the owner asks it.
            other => crate::image::refused(other, when),
        }
    }

    /// A pass that ended, counted.
    fn tracked(&mut self, outcome: &PhyParamTrackingOutcome, phy: &Phy<'_, '_, '_>) {
        let ended = EmbassyClock.now();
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
            temperature: phy.state().temperature_observation().value,
            rfpll: child(outcome.rfpll_corrected),
            wifi_i2c: child(outcome.wifi_i2c_changed),
            tx_power: if outcome.tx_power.wifi {
                service::Child::Updated
            } else {
                service::Child::Unchanged
            },
            calibration_common: branch(outcome.calibration.common),
            calibration_transmit: branch(outcome.calibration.transmit),
        };
        self.tally.passes = self.tally.passes.saturating_add(1);
        let longest = match (outcome.calibration.common, outcome.calibration.transmit) {
            (Commit::NotRun, Commit::NotRun) => &mut self.tally.longest_light_micros,
            _ => {
                self.tally.recalibrated = self.tally.recalibrated.saturating_add(1);
                &mut self.tally.longest_heavy_micros
            }
        };
        *longest = (*longest).max(micros);
        self.last_pass = Some(pass);
    }

    /// The registration's end: what the next is asked of begins anew.
    fn forget(&mut self) {
        self.brought = None;
        self.between = None;
        self.turned = None;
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
    let (mut first, mut other) = (pin!(first), pin!(other));
    core::future::poll_fn(|cx| match first.as_mut().poll(cx) {
        Poll::Ready(first) => Poll::Ready(Came::First(first)),
        Poll::Pending => other.as_mut().poll(cx).map(Came::Other),
    })
    .await
}

/// The sensor between two runs.
enum Sensor<'s> {
    On(PoweredTemperature<'s>),
    Off(SwitchedOffTemperature<'s>),
}

impl<'s> Sensor<'s> {
    fn on(self, timer: &SessionTimer<'_>) -> PoweredTemperature<'s> {
        match self {
            Self::On(sensor) => sensor,
            Self::Off(sensor) => sensor.power_on(|| settle(timer)),
        }
    }
}

/// The SAR's reset held for its named settle before its power.
fn settle(timer: &SessionTimer<'_>) {
    short_settle(timer, SAR_I2C_RESET_SETTLE);
}

/// How the PHY goes down once the port is at rest.
enum Down<'e> {
    /// An operation of it failed.
    Failed,
    /// The owner asked.
    Asked(service::TakeDownKind, Reply<'e>),
    Released(Reply<'e>),
}

/// The session's life.
pub(crate) async fn life<N: QueueNotify>(
    parts: SessionParts,
    link: &mut SessionLink<N>,
    inbox: &mut Inbox,
    reset: u32,
) -> Infallible {
    let SessionParts {
        mut radio,
        mut right,
        mut bus,
        mut sensor,
        mut wifi,
        cycles,
    } = parts;
    let book = WaitBook::default();
    let timer = SessionTimer::counted(&EmbassyClock, cycles, &book);
    let mut kept = Kept {
        book: &book,
        observer: Passing::default(),
        fields: crate::restore::Observer::default(),
        reset,
        policy: POLICY,
        tally: service::PassTally::default(),
        last_pass: None,
        peeked: [None; 3],
        registered: (0, 0),
        record: PhyRecord::CLEAN,
        brought: None,
        between: None,
        turned: None,
        up: pair::Readings::new(),
        powered: None,
        words: PowerRecord::default(),
        taken_down: None,
    };
    kept.fields.boot(&mut radio, &mut right, &mut bus);
    let mut slot = MaybeUninit::uninit();
    let place = Place::place(&mut slot, &mut radio, &mut right, &mut bus, &timer);
    loop {
        // Nothing is registered.
        while let Came::Other(()) = either(link.mac.arrived(), inbox.arrived()).await {
            let (ask, reply) = inbox.next().await;
            match ask {
                Ask::Release => {
                    reply.answer(Told::Released);
                }
                ask => kept.told(ask, reply, Refusal::NotUp),
            }
        }
        let (_needs, asked) = link.mac.next().await;
        // The PHY registered: its guard and the powered sensor end with the
        // block, the sensor after the PHY.
        let taken = {
            // Off after the PHY's guard, on every way out.
            let powered = sensor.power_on_for_registration(|| settle(&timer));
            kept.fields.before_registration(place);
            let _before = book.take();
            let began = timer.now();
            let (registered, polls) =
                counted(pin!(register(&mut *place, &powered, NoopPhyObserver))).await;
            kept.registered = (micros_between(began, timer.now()), polls);
            // The registration's waits are kept whether it completed or failed.
            book.registered();
            let Ok(mut phy) = registered else {
                asked.answer(Err(NoRadio::Registration));
                continue;
            };
            kept.fields.open(service::RestoreAt::Registered, &mut phy);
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
                        &powered,
                        &timer
                    ))
                }));
                wifi = off;
                power_words_into(
                    &mut kept.words.last_down,
                    phy.radio(),
                    powered.observe_power_word(),
                );
                let went_down = timer.now();
                kept.turned = None;
                if let Err(PhyFault) = after {
                    break (Down::Failed, powered);
                }
                // Nobody needs RF. It stays open for the policy's time.
                let mut sensor = Sensor::On(powered);
                let mut close_micros = None;
                let down = loop {
                    let idle = async {
                        match &sensor {
                            Sensor::On(_) => match went_down.checked_add(kept.policy.rf_idle) {
                                Some(at) => timer.wait_until(at).await,
                                None => core::future::pending().await,
                            },
                            Sensor::Off(_) => core::future::pending().await,
                        }
                    };
                    match either(either(link.mac.arrived(), inbox.arrived()), idle).await {
                        Came::First(Came::First(())) => break None,
                        Came::First(Came::Other(())) => {
                            let (ask, reply) = inbox.next().await;
                            match ask {
                                Ask::TakeDown(kind) => break Some(Down::Asked(kind, reply)),
                                Ask::Release => break Some(Down::Released(reply)),
                                ask => kept.told(ask, reply, Refusal::NotUp),
                            }
                        }
                        Came::Other(()) => {
                            let Sensor::On(on) = sensor else {
                                continue;
                            };
                            let began = timer.now();
                            let closed = match phy.rf() {
                                Rf::Open(open) => open.close(&on).is_ok(),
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
                asked = link.mac.next().await.1;
                kept.between = Some(Between {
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
                    let taken = take_down(phy, powered, kind, cycles);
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
                    let powered = sensor.power_on_for_registration(|| settle(&timer));
                    let register = pin!(register(&mut *place, &powered, NoopPhyObserver));
                    let (ended, taken) = polled_at_most(register, polls).await;
                    (ended.is_some(), taken, cycles.sample())
                    // The registration's future is let go here, at its scope's
                    // end, with what it holds.
                };
                let dropped = cycles.sample().wrapping_sub(began);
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
            &mut kept.taken_down,
            place.radio(),
            sensor.observe_power_word(),
        );
        kept.fields.taken_down(place);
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

/// What a run waits for: the port's questions and its owner's.
struct Ends<'l, N: 'static> {
    link: &'l mut RunLink<N>,
    inbox: &'l mut Inbox,
}

/// One run under Wi-Fi's level, the product's by turns: the words after its
/// power-up read before it, the registers after its first channel, the passes
/// counted.
async fn run<'t, N: QueueNotify>(
    on: &mut WifiOn<'_, Phy<'_, '_, 't>>,
    mac: UnresetMac,
    asked: Asked<'_, N, Chip>,
    ends: Ends<'_, N>,
    kept: &mut Kept<'_>,
    sensor: &PoweredTemperature<'_>,
    timer: &SessionTimer<'t>,
) -> (MacAtRest, Result<(), PhyFault>) {
    let Ends { link, inbox } = ends;
    let first = kept.brought.is_none();
    let between = kept.between.take();
    let words = if first {
        &mut kept.powered
    } else {
        &mut kept.words.last_up
    };
    power_words_into(words, on.over().radio(), sensor.observe_power_word());
    let power_micros = between.map_or(0, |between| micros_between(between.went_down, timer.now()));
    let closed = matches!(on.over().rf(), Rf::Closed(_));
    kept.observer.dac = FirstDac::default();
    let began = timer.now();
    let begun = {
        let with = With {
            sensor,
            timer,
            policy: &kept.policy,
            observer: &kept.observer,
        };
        apart!(Run::begin(on, mac, asked, &with))
    };
    let mut run = match begun {
        Ok(run) => run,
        Err(mac) => return (mac, Err(PhyFault)),
    };
    let begin_micros = micros_between(began, timer.now());
    if closed {
        power_words_into(
            &mut kept.words.woken,
            on.over().radio(),
            sensor.observe_power_word(),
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
        let policy = kept.policy;
        let came = {
            let with = With {
                sensor,
                timer,
                policy: &policy,
                observer: &kept.observer,
            };
            either(run.turn(on, link, &with), inbox.arrived()).await
        };
        match came {
            Came::Other(()) => {
                let (ask, reply) = inbox.next().await;
                kept.told(ask, reply, Refusal::AlreadyUp);
            }
            Came::First(Turned::Channel(Ok(()))) => {
                let phy = on.over();
                kept.record = *phy.state().record();
                let temperature_dac = kept.observer.dac.get();
                let record = phy::phy_record_of(&kept.record);
                if kept.brought.is_none() {
                    kept.fields.open(service::RestoreAt::Tuned, phy);
                    pair_up(kept, phy, sensor);
                    peek(&mut kept.peeked[0], phy);
                    let (register_micros, register_polls) = kept.registered;
                    kept.brought = Some(service::BroughtUpPhy {
                        register_micros,
                        register_polls,
                        temperature_dac,
                        record,
                    });
                }
                if let Some(rf) = turning.take() {
                    if let service::TurnedRf::PowerTurned { .. } = rf {
                        peek(&mut kept.peeked[1], phy);
                    }
                    kept.turned = Some(TurnRead {
                        rf,
                        temperature_dac,
                        record,
                    });
                }
            }
            Came::First(Turned::Tracked(Ok(outcome))) => {
                let phy = on.over();
                kept.tracked(&outcome, phy);
                if matches!(outcome.calibration.common, Commit::Committed) {
                    peek(&mut kept.peeked[2], phy);
                }
                if !pointed && kept.brought.is_some() {
                    pointed = true;
                    kept.fields.open(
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

/// TRIAL (tasks/717, not for a PR): the table's words and analog registers as
/// they are now, RF open.
#[inline(never)]
#[expect(
    unsafe_code,
    reason = "tasks/717 trial: volatile reads of the table's words"
)]
fn peek(into: &mut Option<[u32; service::PEEKED]>, phy: &mut Phy<'_, '_, '_>) {
    let Rf::Open(mut open) = phy.rf() else {
        return;
    };
    let into = into.insert([0; service::PEEKED]);
    let mut values = into.iter_mut();
    for (&address, value) in service::PEEK_WORDS.iter().zip(values.by_ref()) {
        // SAFETY: trial, not for a PR: one volatile read of a word the
        // registration wrote, its block clocked while RF is open.
        *value = unsafe { core::ptr::read_volatile(address as usize as *const u32) };
    }
    for (&(block, index), value) in service::PEEK_ANALOG.iter().zip(values) {
        *value = oer_soc_espressif_esp32s31_drivers_radio_phy::trial_read_analog(
            &mut open, block, index,
        )
        .map_or(u32::MAX, u32::from);
    }
}

/// TRIAL: a page of `values`.
fn peeked(values: &Option<[u32; service::PEEKED]>, page: u16) -> service::Peeked {
    const PAGES: u16 = 5;
    match values {
        Some(values) if page < PAGES => service::Peeked::Page {
            page,
            pages: PAGES,
            values: values
                .iter()
                .skip(usize::from(page).saturating_mul(service::PEEK_PAGE))
                .take(service::PEEK_PAGE)
                .copied()
                .collect(),
        },
        _ => service::Peeked::Refused(Refusal::NoSuchPage),
    }
}

/// The registers after a bring-up, in a frame of its own.
#[inline(never)]
fn pair_up(kept: &mut Kept<'_>, phy: &mut Phy<'_, '_, '_>, sensor: &PoweredTemperature<'_>) {
    phy::up(&mut kept.up, kept.reset, phy, sensor);
}

/// What a take-down did, or the registration to make after it, with the
/// guard gone.
enum Taken {
    Done {
        cycles: u32,
        polls: u32,
        finished: bool,
    },
    /// A registration to let go after `polls` polls.
    Registration { polls: u32 },
}

/// The PHY down as `kind` asks, the sensor after it.
fn take_down(
    mut phy: Phy<'_, '_, '_>,
    sensor: PoweredTemperature<'_>,
    kind: service::TakeDownKind,
    cycles: CycleCounter,
) -> Taken {
    match kind {
        service::TakeDownKind::FromOpen => {
            let began = cycles.sample();
            drop(phy);
            drop(sensor);
            Taken::Done {
                cycles: cycles.sample().wrapping_sub(began),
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
                Rf::Open(open) => open.close(&sensor).is_ok(),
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
                cycles: cycles.sample().wrapping_sub(began),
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
