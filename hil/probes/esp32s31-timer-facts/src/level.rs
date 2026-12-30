//! A level's task between the handlers and the executor, with a timer of its own: how long its waits
//! take, and its restart. Beside the cases of the comparators it waits for a question and does nothing.

use core::future::Future;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use core::task::Poll;

use oer_hil_agent::lent;
use oer_hil_services_timer_facts::{
    DisabledPend, LEVEL_WAITS, LevelRestarted, LevelWait, LevelWaited, Refusal, WaitSample,
    Withdraw,
};
use oer_portable_machine_riscv::{OnHart, cycle32};
use oer_portable_memory_placement::{Next, Occupied, Place, Rights, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;
use oer_soc_espressif_esp32s31_composition::start::{self, SystemClock, Timer};
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{AlarmInterrupt, Group0};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, TaskControl};
use oer_soc_espressif_family_interrupt_table::{Here, Leaves, Pend, WithPend};
use oer_soc_espressif_family_platform_executor::{
    LevelLine, LevelNotify, LevelTimer, OwnLevel, Resting, Running, level,
};

use crate::image::{LevelAlarm, LevelTask, WakeToken};
use crate::stamp::Stamp;

// ORDERING: Relaxed for every word of this module: a diagnostic of the probe, written and read on hart
// 0, a preemption apart; it publishes nothing with it.

/// The polls of the level's task.
static POLLS: AtomicU32 = AtomicU32::new(0);
/// The alarm's handler's entries, and the hart's cycles at the last.
static ALARMS: AtomicU32 = AtomicU32::new(0);
static ALARMED_AT: Stamp = Stamp::new();

/// The line of the level's task.
type TaskPend = LinePend<'static, 17>;
/// The pend of the task, by its alarm's handler above it or by the host's task below it.
pub(crate) type LevelPend = Pend<LevelTask, LevelAlarm, WakeToken, TaskPend, 0>;
type Notify = LevelNotify<Esp32s31, LevelTask, LevelAlarm, WakeToken, TaskPend>;
/// TIMG0 T0's interrupt with the pend that it raises.
pub(crate) type AlarmPart = WithPend<AlarmInterrupt<Group0>, LevelPend>;

/// TIMG0 T0's handler: its alarm acknowledged, the task pended.
pub(crate) fn alarmed(alarm: &mut AlarmPart, here: Here<'_, LevelAlarm>) -> Leaves {
    ALARMED_AT.set(cycle32());
    ALARMS.fetch_add(1, Relaxed);
    if alarm.part.acknowledge().came() {
        alarm.pend.from_handler(&here);
    }
    Leaves::Over
}

/// What the task is asked.
#[derive(Clone, Copy)]
pub(crate) enum Ask {
    Wait(LevelWait),
    /// It ends, and gives back what it was started with.
    End,
}

/// What it answers.
pub(crate) enum Answer {
    Waited(LevelWaited),
    Ends,
}

type Asks = lent::Asks<'static, 'static, Ask, Answer, Notify>;

/// The first right of this module's places.
pub(crate) type OfAsks = Next<start::First>;
type OfAnswer = Next<OfAsks>;
type OfStart = Next<OfAnswer>;
static ASKS: Place<OfAsks, MaybeUninit<lent::Lent<'static, Ask, Answer, Notify>>> =
    Place::new(MaybeUninit::uninit());
/// What lies there first is nobody's answer.
static ANSWER: Place<OfAnswer, Answer> = Place::new(Answer::Ends);
/// The task's start, there but for the task's life.
static START: Place<OfStart, MaybeUninit<LevelStart>> = Place::new(MaybeUninit::uninit());

/// What the task is started with, and what its end gives back whole.
pub(crate) struct LevelStart {
    asks: Asks,
    alarm: Timg0LevelAlarm<LevelAlarm>,
    clock: SystemClock,
    cycles: CycleCounter,
}

/// The future of the level's task.
pub(crate) type LevelRun = impl Future<Output = Occupied<'static, LevelStart>>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) Level: LevelTask, Esp32s31 {
        start: Occupied<'static, LevelStart>,
        future: LevelRun,
        output: Occupied<'static, LevelStart>,
    } = run;
}

/// The task: a wait as it is asked, until its end is.
#[define_opaque(LevelRun)]
fn run(start: Occupied<'static, LevelStart>, own: OwnLevel) -> LevelRun {
    async move {
        let (mut start, place) = start.vacate();
        {
            let timer = LevelTimer::new(start.clock);
            pinned!(body = serve(&mut start.asks, &timer, start.cycles));
            let mut on = start.alarm.on(own.hart());
            pinned!(mut driven = level::drive(&timer, &mut on, body));
            // `Ready` is handed on, so `driven` is not polled after its end.
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, Relaxed);
                driven.as_mut().poll(cx)
            })
            .await;
        }
        Occupied::fill(place, start)
    }
}

async fn serve(asks: &mut Asks, timer: &LevelTimer<SystemClock>, cycles: CycleCounter) {
    let mut asks = asks;
    loop {
        let (ask, owes) = lent::next(asks).await;
        asks = match ask {
            Ask::Wait(asked) => {
                let waited = waits(timer, cycles, asked).await;
                owes.answer(Answer::Waited(waited))
            }
            Ask::End => {
                owes.answer(Answer::Ends);
                return;
            }
        };
    }
}

/// The waits of `asked`, each read on the system timer's clock and on the hart's cycles.
async fn waits(
    timer: &LevelTimer<SystemClock>,
    cycles: CycleCounter,
    asked: LevelWait,
) -> LevelWaited {
    let mut waits = heapless::Vec::new();
    for _ in 0..usize::from(asked.count).min(LEVEL_WAITS) {
        let alarms = ALARMS.load(Relaxed);
        // An alarm before this wait is none of its own.
        let _earlier = ALARMED_AT.take();
        let began = timer.now();
        let began_cycles = cycles.sample();
        let full = began.saturating_add(Duration::from_micros(asked.micros.into()));
        let half = began.saturating_add(Duration::from_micros((asked.micros / 2).into()));
        match asked.withdraw {
            Withdraw::Alone => timer.wait_until(full).await,
            Withdraw::Kept => {
                pinned!(mut first = timer.wait_until(half));
                pinned!(mut last = timer.wait_until(full));
                // The first is asked until its end, and the last's, which is the later, ends the
                // wait: neither is polled after its end.
                let mut waits = true;
                core::future::poll_fn(|cx| {
                    if waits {
                        waits = first.as_mut().poll(cx).is_pending();
                    }
                    last.as_mut().poll(cx)
                })
                .await;
            }
            Withdraw::Dropped => {
                {
                    pinned!(mut first = timer.wait_until(half));
                    // Asked in this entry, once; the next entry lets it go.
                    let mut was_asked = false;
                    core::future::poll_fn(|cx| {
                        if was_asked {
                            return Poll::Ready(());
                        }
                        was_asked = true;
                        if first.as_mut().poll(cx).is_ready() {
                            return Poll::Ready(());
                        }
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    })
                    .await;
                }
                timer.wait_until(full).await;
            }
        }
        let ended_cycles = cycles.sample();
        let ended = timer.now();
        let sample = WaitSample {
            systimer_micros: ended.saturating_duration_since(began).record_micros(),
            cycles: ended_cycles.since(began_cycles).count(),
            alarm_to_poll_cycles: ALARMED_AT
                .take()
                .map(|alarmed| ended_cycles.since(alarmed).count()),
            alarms: ALARMS.load(Relaxed).wrapping_sub(alarms),
        };
        // No more are asked than it has room for.
        if waits.push(sample).is_err() {
            break;
        }
    }
    LevelWaited::Waited(waits)
}

pub(crate) type Line = LevelLine<Level, TaskControl>;

/// Where the level's task is.
enum Where {
    Runs(Running<Level>),
    /// A restart of it has the proof. One that was let go in its middle leaves it so, and there is no other.
    Restarts,
}

/// The owner of the level's task, a task of the application's level.
pub(crate) struct Owner<'t> {
    asks: lent::Line<'static, 'static, Ask, Answer, Notify>,
    line: Line,
    task: Where,
    hart: OnHart<0>,
    timer: Timer<'t>,
}

/// The device's parts that the level's task takes: its line at rest, the alarm with its line, the pend by which
/// it is told, and its clocks.
pub(crate) struct Parts {
    pub(crate) line: Line,
    pub(crate) resting: Resting<Level>,
    pub(crate) alarm: Timg0LevelAlarm<LevelAlarm>,
    pub(crate) told: LevelPend,
    pub(crate) clock: SystemClock,
    pub(crate) cycles: CycleCounter,
}

impl<'t> Owner<'t> {
    /// The level's task started with `parts`; its first entry comes once the hart takes interrupts.
    pub(crate) fn start(
        rights: Rights<OfAsks>,
        parts: Parts,
        hart: OnHart<0>,
        timer: Timer<'t>,
    ) -> Self {
        let Parts {
            mut line,
            resting,
            alarm,
            told,
            clock,
            cycles,
        } = parts;
        let (asks, rights) = rights.next();
        let (answer, rights) = rights.next();
        let (start, _rights) = rights.next();
        let (asking, asks) = ASKS
            .take(asks)
            .write(lent::exchange(LevelNotify::new(told)))
            .split();
        let start = Occupied::fill(
            START.take(start),
            LevelStart {
                asks,
                alarm,
                clock,
                cycles,
            },
        );
        let running = line.start(resting, start, &hart);
        Self {
            asks: lent::Line::new(asking, lent::Blank::new(ANSWER.take(answer))),
            line,
            task: Where::Runs(running),
            hart,
            timer,
        }
    }

    /// The waits of `asked` on the level's timer.
    pub(crate) async fn wait(&mut self, asked: LevelWait) -> LevelWaited {
        match self.asks.call(Ask::Wait(asked)).await {
            Ok(Answer::Waited(waited)) => waited.clone(),
            Ok(Answer::Ends) | Err(_) => LevelWaited::Refused(Refusal::LevelSilent),
        }
    }

    /// The task ended, retired and started again with what it gave back: its polls counted behind a late pend of
    /// the line that is open still, and behind the start.
    pub(crate) async fn restart(&mut self, disabled: DisabledPend) -> LevelRestarted {
        const SILENT: LevelRestarted = LevelRestarted::Refused(Refusal::LevelSilent);
        let Ok(Answer::Ends) = self.asks.call(Ask::End).await else {
            return SILENT;
        };
        let Where::Runs(running) = &self.task else {
            return SILENT;
        };
        self.line.arrived(running).await;
        let Where::Runs(running) = core::mem::replace(&mut self.task, Where::Restarts) else {
            return SILENT;
        };
        let (ended, start) = match self.line.try_ended(running) {
            Ok(ended) => ended,
            Err(running) => {
                self.task = Where::Runs(running);
                return SILENT;
            }
        };
        let before = POLLS.load(Relaxed);
        // The entry finds the place ended.
        self.line.pend(&self.hart);
        self.settle().await;
        let late_polls = POLLS.load(Relaxed).wrapping_sub(before);
        let resting = self.line.retire(ended, &self.hart);
        if let DisabledPend::With = disabled {
            self.line.pend(&self.hart);
            self.settle().await;
        }
        let before = POLLS.load(Relaxed);
        self.task = Where::Runs(self.line.start(resting, start, &self.hart));
        self.settle().await;
        LevelRestarted::Restarted {
            late_polls,
            start_polls: POLLS.load(Relaxed).wrapping_sub(before),
        }
    }

    /// A millisecond, in which a pended task was polled.
    async fn settle(&self) {
        let until = self.timer.now().saturating_add(Duration::from_millis(1));
        self.timer.wait_until(until).await;
    }
}
