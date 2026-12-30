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
use oer_portable_memory_hand_over::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};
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
    LevelLine, LevelNotify, LevelTimer, OwnLevel, level,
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
type OfOrders = Next<OfStart>;
type OfTold = Next<OfOrders>;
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

/// What the host asks of the level's task.
#[derive(Clone, Copy)]
enum Order {
    Wait(LevelWait),
    Restart(DisabledPend),
}

/// What came of it.
enum Told {
    Waited(LevelWaited),
    Restarted(LevelRestarted),
}

/// The host's orders on their way to the future that has the level's line, and what came of them.
static ORDERS: Place<OfOrders, WakingSpscQueue<Order, 1>> = Place::new(WakingSpscQueue::new());
static TOLD: Place<OfTold, WakingSpscQueue<Told, 1>> = Place::new(WakingSpscQueue::new());

/// The host's end of the level's task.
pub(crate) struct Level0 {
    order: WakingSpscSender<'static, Order, 1>,
    told: WakingSpscReceiver<'static, Told, 1>,
}

impl Level0 {
    /// The waits of `asked` on the level's timer.
    pub(crate) async fn wait(&mut self, asked: LevelWait) -> LevelWaited {
        match self.asks(Order::Wait(asked)).await {
            Told::Waited(waited) => waited,
            Told::Restarted(_) => LevelWaited::Refused(Refusal::LevelSilent),
        }
    }

    /// The task ended, stopped and started again with what it gave back.
    pub(crate) async fn restart(&mut self, disabled: DisabledPend) -> LevelRestarted {
        match self.asks(Order::Restart(disabled)).await {
            Told::Restarted(restarted) => restarted,
            Told::Waited(_) => LevelRestarted::Refused(Refusal::LevelSilent),
        }
    }

    async fn asks(&mut self, order: Order) -> Told {
        self.order.ready().await.send(order);
        loop {
            if let Some(told) = self.told.try_receive() {
                return told;
            }
            self.told.ready().await;
        }
    }
}

/// The device's parts that the level's task takes: its line at rest, the alarm with its line, the pend by which
/// it is told, and its clocks.
pub(crate) struct Parts {
    pub(crate) line: Line,
    pub(crate) alarm: Timg0LevelAlarm<LevelAlarm>,
    pub(crate) told: LevelPend,
    pub(crate) clock: SystemClock,
    pub(crate) cycles: CycleCounter,
}

/// The owner of the level's task, a task of the application's level.
pub(crate) struct Owner<'t> {
    asks: lent::Line<'static, 'static, Ask, Answer, Notify>,
    line: Line,
    start: Occupied<'static, LevelStart>,
    ordered: WakingSpscReceiver<'static, Order, 1>,
    tells: WakingSpscSender<'static, Told, 1>,
    hart: OnHart<0>,
    timer: Timer<'t>,
}

/// The owner of the task that has `parts`, and the host's end of it.
pub(crate) fn owned(
    rights: Rights<OfAsks>,
    parts: Parts,
    hart: OnHart<0>,
    timer: Timer<'_>,
) -> (Owner<'_>, Level0) {
    let Parts {
        line,
        alarm,
        told,
        clock,
        cycles,
    } = parts;
    let (asks, rights) = rights.next();
    let (answer, rights) = rights.next();
    let (start, rights) = rights.next();
    let (orders, rights) = rights.next();
    let (tells, _rights) = rights.next();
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
    let (order, ordered) = ORDERS.take(orders).split();
    let (tells, told) = TOLD.take(tells).split();
    let owner = Owner {
        asks: lent::Line::new(asking, lent::Blank::new(ANSWER.take(answer))),
        line,
        start,
        ordered,
        tells,
        hart,
        timer,
    };
    (owner, Level0 { order, told })
}

impl Owner<'_> {
    /// Run the level's task, one run behind another: a restart ends one, and the next begins with what it gave back. Its
    /// first entry comes once the hart takes interrupts.
    pub(crate) async fn run(self) -> ! {
        let Self {
            mut asks,
            mut line,
            mut start,
            mut ordered,
            mut tells,
            hart,
            timer,
        } = self;
        // A millisecond, in which a pended task was polled.
        let settle = async || {
            let until = timer.now().saturating_add(Duration::from_millis(1));
            timer.wait_until(until).await;
        };
        // The polls behind the late pend of the run before, which its restart is told with.
        let mut restarts: Option<u32> = None;
        loop {
            let before = POLLS.load(Relaxed);
            let mut runs = line.start(start, &hart);
            if let Some(late_polls) = restarts.take() {
                settle().await;
                let restarted = LevelRestarted::Restarted {
                    late_polls,
                    start_polls: POLLS.load(Relaxed).wrapping_sub(before),
                };
                tells.ready().await.send(Told::Restarted(restarted));
            }
            let disabled = loop {
                match next(&mut ordered).await {
                    Order::Wait(asked) => {
                        let waited = match asks.call(Ask::Wait(asked)).await {
                            Ok(Answer::Waited(waited)) => waited.clone(),
                            Ok(Answer::Ends) | Err(_) => LevelWaited::Refused(Refusal::LevelSilent),
                        };
                        tells.ready().await.send(Told::Waited(waited));
                    }
                    Order::Restart(disabled) => {
                        if let Ok(Answer::Ends) = asks.call(Ask::End).await {
                            break disabled;
                        }
                        let silent = LevelRestarted::Refused(Refusal::LevelSilent);
                        tells.ready().await.send(Told::Restarted(silent));
                    }
                }
            };
            start = runs.ended().await;
            let before = POLLS.load(Relaxed);
            // The entry finds the place ended.
            runs.pend();
            settle().await;
            restarts = Some(POLLS.load(Relaxed).wrapping_sub(before));
            drop(runs);
            if let DisabledPend::With = disabled {
                line.pend(&hart);
                settle().await;
            }
        }
    }
}

async fn next(ordered: &mut WakingSpscReceiver<'static, Order, 1>) -> Order {
    loop {
        if let Some(order) = ordered.try_receive() {
            return order;
        }
        ordered.ready().await;
    }
}
