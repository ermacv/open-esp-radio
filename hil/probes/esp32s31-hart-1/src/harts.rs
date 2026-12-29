//! What lies between the harts, and the tasks at both ends of it: five exchanges, whose
//! ends wake each other's tasks.

use core::{
    future::{Future, poll_fn},
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    task::{Context, Poll},
};
use oer_hil_services_hart_1::{
    Arbitration, COPIED, COPY_READS, Clocked, Copied, Copy, Crossed, Entered, Half, Harts, Lies,
    Miss, Missed, Other, ReadBy, Ring, RingBoth, Rung, Strayed, Wait, Waited, WaitsBy, Walk,
    WalkBy, Walked, Whole, Wrote,
};
use oer_ip_espressif_systimer_access_order::CounterLatch;
use oer_portable_machine_riscv::{HartCycles, OnHart, cycle64};
use oer_portable_memory_hand_over::{
    AtomicWaker, QueueNotify,
    exchange::{Answering, Asked, Asking, Exchange},
};
use oer_portable_memory_placement::Occupied;
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_composition::{secondary, start::SystemClock};
use oer_soc_espressif_esp32s31_drivers_cache::{ARBITRATION, CacheArbitration, L1Cache};

use crate::{
    clock::{self, Seen},
    copies::{self, Controller},
    doors, misses, stray, waits, whole,
};

/// How an end of an exchange waits: by its task's waker, each wake of which is counted.
pub struct Told {
    waker: AtomicWaker,
    wakes: &'static AtomicU32,
}

impl Told {
    const fn new(wakes: &'static AtomicU32) -> Self {
        Self {
            waker: AtomicWaker::new(),
            wakes,
        }
    }
}

impl QueueNotify for Told {
    fn register(&self, cx: &mut Context<'_>) {
        self.waker.register(cx.waker());
    }
    fn notify(&self) {
        if let Some(waker) = self.waker.take() {
            // ORDERING: Relaxed: a count, read once the questions it counts are over.
            self.wakes.fetch_add(1, Ordering::Relaxed);
            waker.wake();
        }
    }
}

/// The wakes that crossed, one count a hart they reached.
pub struct Wakes {
    pub to_hart0: &'static AtomicU32,
    pub to_hart1: &'static AtomicU32,
}

impl Wakes {
    /// Those since the last time it was asked.
    fn taken(&self) -> (u32, u32) {
        // ORDERING: Relaxed: the answers that came over the exchanges order the counts
        // before them.
        let taken = |wakes: &AtomicU32| wakes.swap(0, Ordering::Relaxed);
        (taken(self.to_hart0), taken(self.to_hart1))
    }
}

type Between<Q, A> = Exchange<Q, A, Told, Told>;
type Asks<Q, A> = Asking<'static, Q, A, Told, Told>;
type InWork<Q, A> = Asked<'static, Q, A, Told, Told>;
type Answers<Q, A> = Answering<'static, Q, A, Told, Told>;

/// What an end of an exchange is asked: a question, or that its task ends with the run.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Ask<Q> {
    This(Q),
    End,
}

/// What hart 1 does beside answering.
#[derive(Clone, Copy)]
pub enum Job {
    /// It asks hart 0 so many questions.
    Ask(u32),
    /// It asks the task of hart 0's level so many.
    AskLevel(u32),
    /// It opens a line without a row, whose source stands.
    Stray,
    /// Its part of a run at the doors between the harts.
    Door(Part),
    /// It traps at the instant.
    Trap(Instant),
    /// It traps in a handler that was entered from another.
    TrapNested,
    /// It keeps its hart for good.
    Hang,
}

/// Hart 1's part at the doors.
#[derive(Clone, Copy)]
pub enum Part {
    /// It says what it reads of its own words.
    Look,
    /// It stands as asked and is rung.
    Stand(Ring),
    /// It rings hart 0.
    Give(Ring),
    /// Both ring.
    Both(RingBoth),
}

/// How that went.
pub enum Came {
    Through,
    Rung(Rung),
    Half(Half),
}

/// What hart 1 does beside hart 0, for as long as that one does its own.
#[derive(Clone, Copy)]
pub enum Beside {
    /// It polls its word until it is zero.
    Poll,
    /// It reads the counter.
    Clock,
    /// It walks a memory.
    Walk,
    /// It writes and reads its part of the whole PSRAM.
    Whole(whole::Pass),
    /// It waits as asked, from the instant.
    Wait(Wait, Instant),
}

/// How that went.
pub enum Was {
    Polled(Ticks<HartCycles, u64>),
    Read(ReadBy),
    Walked(misses::Walk),
    Wrote,
    Waited(WaitsBy),
    Ended,
}

/// What both harts reach while one works beside the other. It lies in the SRAM, so that
/// hart 1 may look at it without rest.
pub struct AtOnce {
    pub seen: Seen,
    /// Whether hart 0 is through.
    pub over: &'static AtomicBool,
}

impl AtOnce {
    fn is_over(&self) -> bool {
        // ORDERING: Relaxed: it carries nothing but itself; what hart 1 did comes over an
        // exchange.
        self.over.load(Ordering::Relaxed)
    }
    fn begin(&self) {
        // ORDERING: Relaxed: as above, and hart 1 is asked over an exchange after this.
        self.over.store(false, Ordering::Relaxed);
    }
    fn end(&self) {
        // ORDERING: Relaxed: as above.
        self.over.store(true, Ordering::Relaxed);
    }
}

/// What came of a job.
pub enum Did {
    Asked(Run),
    Entered(Entries),
    Strayed(Strayed),
    Came(Came),
    Ended,
}

/// How a hart's questions went.
#[derive(Default)]
pub struct Run {
    /// The longest, from asked to answered.
    longest: Duration,
    /// Those whose answer was another's.
    wrong: u32,
}

/// Whose wakes cross, and how many questions make them.
pub enum Crossing {
    /// Both harts ask each other at the same time.
    Executors(u32),
    /// Hart 1 asks the task of hart 0's level.
    Level(u32),
}

/// What came of a [`Crossing`].
pub enum HasCrossed {
    Executors(Crossed),
    Level(Entered),
}

impl HasCrossed {
    /// The questions whose answer was not theirs.
    pub const fn wrong(&self) -> u32 {
        match self {
            Self::Executors(crossed) => crossed.wrong,
            Self::Level(entered) => entered.wrong,
        }
    }
}

/// How the questions to the level's task went.
#[derive(Default)]
pub struct Entries {
    /// From before a question to the task that has it.
    longest_micros: u32,
    all_micros: u32,
    wrong: u32,
}

/// When a question was asked, and when the level's task had it.
pub struct Had {
    asked: Instant,
    at: Instant,
}

/// Where an asking end of hart 1 is: a question spends it, and its answer gives it back.
pub enum Up<Q: 'static, A: 'static> {
    Here(Asks<Q, A>),
    InWork,
}

/// The exchanges, in one place that both harts reach.
pub struct Shared {
    /// Hart 0's questions.
    down: Between<Ask<u32>, u32>,
    /// Hart 1's.
    up: Between<Ask<u32>, u32>,
    /// Hart 1's to the task of hart 0's level.
    level: Between<Ask<Instant>, Had>,
    /// What hart 1 does, and how it went once it has asked.
    job: Between<Ask<Job>, Did>,
    /// Hart 1 does something beside hart 0, and says how it went.
    beside: Between<Ask<Beside>, Was>,
}

/// Hart 0's ends.
pub struct Ends0 {
    pub asking: Askings,
    pub up: Answers<Ask<u32>, u32>,
    pub level: LevelEnd,
}

/// What hart 0 asks by.
pub struct Askings {
    down: Asks<Ask<u32>, u32>,
    job: Asks<Ask<Job>, Did>,
    beside: Asks<Ask<Beside>, Was>,
}

/// Hart 1's ends, which it is lent for each run.
pub struct Ends1 {
    pub down: Answers<Ask<u32>, u32>,
    pub job: Answers<Ask<Job>, Did>,
    pub up: Up<Ask<u32>, u32>,
    pub level: Up<Ask<Instant>, Had>,
    pub beside: Answers<Ask<Beside>, Was>,
}

impl Shared {
    pub const fn new(wakes: &Wakes) -> Self {
        let (to_hart0, to_hart1) = (wakes.to_hart0, wakes.to_hart1);
        Self {
            down: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
            up: Exchange::with_notifies(Told::new(to_hart0), Told::new(to_hart1)),
            level: Exchange::with_notifies(Told::new(to_hart0), Told::new(to_hart1)),
            job: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
            beside: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
        }
    }

    pub fn split(&'static mut self) -> (Ends0, Ends1) {
        let (asks_down, answers_down) = self.down.split();
        let (asks_up, answers_up) = self.up.split();
        let (asks_level, answers_level) = self.level.split();
        let (asks_job, answers_job) = self.job.split();
        let (asks_beside, answers_beside) = self.beside.split();
        (
            Ends0 {
                asking: Askings {
                    down: asks_down,
                    job: asks_job,
                    beside: asks_beside,
                },
                up: answers_up,
                level: answers_level,
            },
            Ends1 {
                down: answers_down,
                job: answers_job,
                up: Up::Here(asks_up),
                level: Up::Here(asks_level),
                beside: answers_beside,
            },
        )
    }
}

/// The level's task's end.
pub type LevelEnd = Answers<Ask<Instant>, Had>;

/// What the level's task starts with, in its place for the program's life.
pub type LevelStart = (LevelEnd, SystemClock);

/// Say of every question when it was had, until the end: what the level's task does.
pub async fn had(mut start: Occupied<'static, LevelStart>) {
    let (end, clock) = &mut *start;
    loop {
        let reply = end.next().await;
        let Ask::This(asked) = reply.question() else {
            return;
        };
        reply.give(Had {
            asked,
            at: clock.now(),
        });
    }
}

/// Ask the level's task `rounds` questions, each after the answer of the one before.
async fn ask_level(
    mut end: Asks<Ask<Instant>, Had>,
    rounds: u32,
    clock: &impl Clock,
) -> (Entries, Asks<Ask<Instant>, Had>) {
    let mut entries = Entries::default();
    for _ in 0..rounds {
        let asked = clock.now();
        let came;
        (came, end) = end.ask(Ask::This(asked)).answered().await;
        let Ok(had) = came else {
            entries.wrong = entries.wrong.saturating_add(1);
            continue;
        };
        if had.asked != asked || had.at < asked {
            entries.wrong = entries.wrong.saturating_add(1);
        }
        let entry = micros(had.at.saturating_duration_since(asked));
        entries.longest_micros = entries.longest_micros.max(entry);
        entries.all_micros = entries.all_micros.saturating_add(entry);
    }
    (entries, end)
}

/// Answer every question with its complement, until the end.
pub async fn answer(end: &mut Answers<Ask<u32>, u32>) {
    loop {
        let reply = end.next().await;
        match reply.question() {
            Ask::This(question) => {
                reply.give(!question);
            }
            Ask::End => {
                reply.give(0);
                return;
            }
        }
    }
}

/// Ask `rounds` questions, each after the answer of the one before.
async fn ask(
    mut end: Asks<Ask<u32>, u32>,
    rounds: u32,
    clock: &impl Clock,
) -> (Run, Asks<Ask<u32>, u32>) {
    let mut run = Run::default();
    for question in 0..rounds {
        let asked = clock.now();
        let answer;
        (answer, end) = end.ask(Ask::This(question)).answered().await;
        if answer != Ok(!question) {
            run.wrong = run.wrong.saturating_add(1);
        }
        run.longest = run
            .longest
            .max(clock.now().saturating_duration_since(asked));
    }
    (run, end)
}

/// Hart 1's part beside its answers, until the end. Before it asks, it waits by its own
/// timer.
pub async fn work(
    jobs: &mut Answers<Ask<Job>, Did>,
    up: &mut Up<Ask<u32>, u32>,
    level: &mut Up<Ask<Instant>, Had>,
    timer: impl Timer,
    on: &OnHart<1>,
) {
    loop {
        let reply = jobs.next().await;
        match reply.question() {
            Ask::This(Job::Ask(rounds)) => {
                timer
                    .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
                    .await;
                // It is there: this task alone takes it, and gives it back below.
                let mut run = Run::default();
                if let Up::Here(end) = core::mem::replace(up, Up::InWork) {
                    let back;
                    (run, back) = ask(end, rounds, &timer).await;
                    *up = Up::Here(back);
                }
                reply.give(Did::Asked(run));
            }
            Ask::This(Job::AskLevel(rounds)) => {
                // It is there, as the one above.
                let mut entries = Entries::default();
                if let Up::Here(end) = core::mem::replace(level, Up::InWork) {
                    let back;
                    (entries, back) = ask_level(end, rounds, &timer).await;
                    *level = Up::Here(back);
                }
                reply.give(Did::Entered(entries));
            }
            Ask::This(Job::Stray) => {
                reply.give(Did::Strayed(stray::on_hart1(on)));
            }
            Ask::This(Job::Door(part)) => {
                reply.give(Did::Came(match part {
                    Part::Look => {
                        doors::look(on);
                        Came::Through
                    }
                    Part::Stand(asked) => {
                        doors::stand(asked, on);
                        Came::Through
                    }
                    Part::Give(asked) => Came::Rung(doors::give::<1, 0>(asked, on)),
                    Part::Both(asked) => Came::Half(doors::both::<1, 0>(asked, on)),
                }));
            }
            Ask::This(Job::Trap(at)) => trap(&timer, at),
            Ask::This(Job::TrapNested) => doors::trap_nested(on),
            Ask::This(Job::Hang) => keep(&timer),
            Ask::End => {
                reply.give(Did::Ended);
                return;
            }
        }
    }
}

/// Give the hart to nobody until `at`, and execute an illegal instruction then.
pub fn trap(clock: &impl Clock, at: Instant) -> ! {
    while clock.now() < at {}
    oer_portable_machine_riscv::illegal_instruction()
}

/// Give the hart to nobody until `at`, and panic then.
#[expect(clippy::panic, reason = "a panic is what is asked, to see it told")]
pub fn panic_at(clock: &impl Clock, at: Instant) -> ! {
    while clock.now() < at {}
    panic!("asked to panic beside a trap")
}

/// Read the time, and give the hart to nobody.
fn keep(clock: &impl Clock) -> ! {
    loop {
        let _ = clock.now();
    }
}

/// Hart 1 works beside hart 0 each time that one asks, and gives its hart to nobody
/// meanwhile; until the end.
pub async fn beside(
    end: &mut Answers<Ask<Beside>, Was>,
    between: &AtOnce,
    timer: secondary::Timer<'_>,
    clock: SystemClock,
) {
    loop {
        let reply = end.next().await;
        let was = match reply.question() {
            Ask::This(Beside::Poll) => Was::Polled(misses::poll()),
            Ask::This(Beside::Clock) => Was::Read(clock::read_on(
                clock.latch(),
                between.seen.by_hart1,
                between.seen.by_hart0,
                |_| between.is_over(),
            )),
            Ask::This(Beside::Wait(asked, from)) => {
                Was::Waited(waits::wait(&timer, asked, from).await)
            }
            Ask::This(Beside::Walk) => Was::Walked(misses::walk_beside(|| between.is_over())),
            Ask::This(Beside::Whole(pass)) => {
                whole::beside(pass);
                Was::Wrote
            }
            Ask::End => {
                reply.give(Was::Ended);
                return;
            }
        };
        reply.give(was);
    }
}

/// The answer did not come in time. Its question is in work still, so nothing is left to
/// do with the hart that has it.
pub struct Late;

/// Wait for `first`, but no longer than until `deadline`.
pub async fn before(
    mut first: Pin<&mut impl Future<Output = ()>>,
    timer: &impl Timer,
    deadline: Instant,
) {
    pinned!(mut late = timer.wait_until(deadline));
    // The first `Ready` ends the wait: neither is polled after its end.
    poll_fn(|cx| {
        if first.as_mut().poll(cx).is_ready() {
            Poll::Ready(())
        } else {
            late.as_mut().poll(cx)
        }
    })
    .await;
}

/// The answer to `asked`, if it comes before `deadline`.
async fn within<Q, A>(
    mut asked: InWork<Q, A>,
    timer: &impl Timer,
    deadline: Instant,
) -> Result<(A, Asks<Q, A>), Late> {
    {
        pinned!(arrived = asked.arrived());
        before(arrived, timer, deadline).await;
    }
    match asked.try_answered() {
        Ok((Ok(answer), end)) => Ok((answer, end)),
        // In work still, or let go: there is no answer.
        Ok((Err(_), _)) | Err(_) => Err(Late),
    }
}

impl Askings {
    /// Ask hart 1 one question, to know that it lives.
    ///
    /// # Errors
    /// No answer before `deadline`.
    pub async fn lives(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let Self { down, job, beside } = self;
        let (_, down) = within(down.ask(Ask::This(0)), timer, deadline).await?;
        Ok(Self { down, job, beside })
    }

    /// Have the harts wake each other's tasks as `asked`.
    ///
    /// # Errors
    /// They did not end before `deadline`.
    pub async fn cross(
        self,
        asked: Crossing,
        wakes: &Wakes,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(HasCrossed, Self), Late> {
        let Self { down, job, beside } = self;
        wakes.taken();
        let began = timer.now();
        let (its, own) = match asked {
            Crossing::Executors(rounds) => (Job::Ask(rounds), rounds),
            // This hart asks nothing.
            Crossing::Level(rounds) => (Job::AskLevel(rounds), 0),
        };
        let asked = job.ask(Ask::This(its));
        let (run0, down) = {
            pinned!(mut asking = ask(down, own, timer));
            pinned!(mut late = timer.wait_until(deadline));
            // The first `Ready` ends the wait: neither is polled after its end.
            poll_fn(|cx| match asking.as_mut().poll(cx) {
                Poll::Ready(asked) => Poll::Ready(Ok(asked)),
                Poll::Pending => late.as_mut().poll(cx).map(|()| Err(Late)),
            })
            .await?
        };
        let (did, job) = within(asked, timer, deadline).await?;
        let took = timer.now().saturating_duration_since(began);
        let (to_hart0, to_hart1) = wakes.taken();
        let crossed = match did {
            Did::Asked(run1) => HasCrossed::Executors(Crossed {
                to_hart0,
                to_hart1,
                wrong: run0.wrong.saturating_add(run1.wrong),
                slowest0_micros: micros(run0.longest),
                slowest1_micros: micros(run1.longest),
                took_micros: micros(took),
            }),
            Did::Entered(entries) => HasCrossed::Level(Entered {
                wakes: to_hart0,
                wrong: entries.wrong,
                longest_micros: entries.longest_micros,
                all_micros: entries.all_micros,
            }),
            _ => return Err(Late),
        };
        Ok((crossed, Self { down, job, beside }))
    }

    /// Have hart 1 poll its word while this hart walks its memory, `reads` times, with the
    /// data cache's arbitration as asked. The arbitration is the image's own again before
    /// hart 1 is told to end.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`.
    pub async fn miss(
        self,
        asked: Miss,
        cache: &mut L1Cache,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Missed, Self), Late> {
        let Self { down, job, beside } = self;
        misses::begin_polling();
        let polling = beside.ask(Ask::This(Beside::Poll));
        // Hart 1 is at its word long before this: a wake takes microseconds.
        timer
            .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
            .await;
        cache.arbitrate(match asked.arbitration {
            Arbitration::Image => ARBITRATION,
            Arbitration::Held => CacheArbitration::HoldUntilFetched,
        });
        let began = timer.now();
        let walk = misses::walk(asked.reads);
        let took = timer.now().saturating_duration_since(began);
        cache.arbitrate(ARBITRATION);
        misses::end_polling();
        let (was, beside) = within(polling, timer, deadline).await?;
        let Was::Polled(polled_cycles) = was else {
            return Err(Late);
        };
        let (polled, walked) = misses::places();
        let lies = misses::lies();
        Ok((
            Missed {
                reads: walk.reads,
                longest_cycles: walk.longest.count(),
                cycles: walk.cycles.count(),
                took_micros: micros(took),
                polled_cycles: polled_cycles.count(),
                polled,
                walked,
                lies,
            },
            Self { down, job, beside },
        ))
    }

    /// Have both harts read the counter without rest, this one `reads` times and hart 1 as
    /// long as it does.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`.
    pub async fn clock(
        self,
        reads: u32,
        between: &AtOnce,
        latch: &impl CounterLatch,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Clocked, Self), Late> {
        let Self { down, job, beside } = self;
        between.begin();
        between.seen.begin(latch);
        let other = beside.ask(Ask::This(Beside::Clock));
        timer
            .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
            .await;
        let hart0 = clock::read_on(
            latch,
            between.seen.by_hart0,
            between.seen.by_hart1,
            |so_far| so_far >= reads,
        );
        between.end();
        let (was, beside) = within(other, timer, deadline).await?;
        let Was::Read(hart1) = was else {
            return Err(Late);
        };
        Ok((Clocked { hart0, hart1 }, Self { down, job, beside }))
    }

    /// Have both harts wait as `asked`, from one instant.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`, or this one did not.
    pub async fn wait(
        self,
        asked: Wait,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Waited, Self), Late> {
        let Self { down, job, beside } = self;
        let from = timer.now().saturating_add(Duration::from_millis(2));
        let other = beside.ask(Ask::This(Beside::Wait(asked, from)));
        let mut mine = None;
        {
            pinned!(waited = async { mine = Some(waits::wait(timer, asked, from).await) });
            before(waited, timer, deadline).await;
        }
        let (was, beside) = within(other, timer, deadline).await?;
        let (Some(hart0), Was::Waited(hart1)) = (mine, was) else {
            return Err(Late);
        };
        Ok((Waited { hart0, hart1 }, Self { down, job, beside }))
    }

    /// Walk this hart's memory, alone or while hart 1 walks its own.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`.
    pub async fn walk(
        self,
        asked: Walk,
        between: &AtOnce,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Walked, Self), Late> {
        let Self {
            down,
            job,
            mut beside,
        } = self;
        let (walk, hart1) = match asked.other {
            Other::Rests => (misses::walk(asked.reads), None),
            Other::Walks => {
                between.begin();
                let other = beside.ask(Ask::This(Beside::Walk));
                timer
                    .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
                    .await;
                let walk = misses::walk(asked.reads);
                between.end();
                let was;
                (was, beside) = within(other, timer, deadline).await?;
                let Was::Walked(other) = was else {
                    return Err(Late);
                };
                (walk, Some(by(&other)))
            }
        };
        Ok((
            Walked {
                hart0: by(&walk),
                hart1,
                lies: misses::lies(),
            },
            Self { down, job, beside },
        ))
    }

    /// Have the DMA controller copy while the harts do as asked.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`.
    pub async fn copy(
        self,
        asked: Copy,
        by_whom: (&mut Controller, &mut L1Cache),
        between: &AtOnce,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Copied, Self), Late> {
        let Self { down, job, beside } = self;
        let (controller, cache) = by_whom;
        // The copy goes first, so that hart 1 walks beside it alone: it lasts five
        // milliseconds at the least.
        let copying = controller.start(asked.way, cache);
        let hart1 = match asked.harts {
            Harts::Rest | Harts::Hart0Walks => Second::Rests(beside),
            Harts::BothWalk => {
                between.begin();
                let walks = beside.ask(Ask::This(Beside::Walk));
                timer
                    .wait_until(timer.now().saturating_add(Duration::from_micros(100)))
                    .await;
                Second::Walks(walks)
            }
        };
        let (hart0, octets, cycles, outlasted) = if matches!(asked.harts, Harts::Rest) {
            let cycles = copying.wait().map_or(0, |cycles| cycles.count());
            (None, COPIED, cycles, false)
        } else {
            let (began, before) = (cycle64(), copying.done(0));
            let walk = misses::walk(COPY_READS);
            let (cycles, after) = (cycle64().since(began), copying.done(before));
            let octets = after.saturating_sub(before);
            (Some(by(&walk)), octets, cycles.count(), !copying.is_over())
        };
        between.end();
        let left = copying.left(cache);
        let (hart1, beside) = match hart1 {
            Second::Rests(beside) => (None, beside),
            Second::Walks(walks) => {
                let (was, beside) = within(walks, timer, deadline).await?;
                let Was::Walked(walk) = was else {
                    return Err(Late);
                };
                (Some(by(&walk)), beside)
            }
        };
        let copied = Copied {
            hart0,
            hart1,
            octets,
            cycles,
            outlasted,
            end: left.end,
            stale: left.stale,
            wrong: left.wrong,
            beside: left.beside,
            lies: if copies::lies_behind() {
                misses::lies()
            } else {
                Lies::Elsewhere
            },
        };
        Ok((copied, Self { down, job, beside }))
    }

    /// Have both harts write the whole PSRAM and read it back. They meet inside, each with
    /// its hart to itself: a hart 1 that does not come leaves this one there, and the
    /// watchdog ends the program.
    ///
    /// # Errors
    /// Hart 1 did not answer before `deadline`.
    pub async fn whole(
        self,
        asked: Whole,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Wrote, Self), Late> {
        let Self { down, job, beside } = self;
        let pass = whole::asked(asked);
        let other = beside.ask(Ask::This(Beside::Whole(pass)));
        let cycles = whole::pass(pass);
        let (was, beside) = within(other, timer, deadline).await?;
        let Was::Wrote = was else {
            return Err(Late);
        };
        Ok((whole::found(cycles), Self { down, job, beside }))
    }

    /// Have hart 1 open a line without a row, whose source stands.
    ///
    /// # Errors
    /// It did not go on before `deadline`.
    pub async fn stray(
        self,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Strayed, Self), Late> {
        let Self { down, job, beside } = self;
        let (did, job) = within(job.ask(Ask::This(Job::Stray)), timer, deadline).await?;
        let Did::Strayed(strayed) = did else {
            return Err(Late);
        };
        Ok((strayed, Self { down, job, beside }))
    }

    /// Have hart 1 do its `part` at the doors while this hart does `mine`, which keeps it.
    ///
    /// # Errors
    /// Hart 1 did not end before `deadline`.
    pub async fn door<R>(
        self,
        part: Part,
        mine: impl FnOnce() -> R,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(R, Came, Self), Late> {
        let Self { down, job, beside } = self;
        let theirs = job.ask(Ask::This(Job::Door(part)));
        let mine = mine();
        let (did, job) = within(theirs, timer, deadline).await?;
        let Did::Came(came) = did else {
            return Err(Late);
        };
        Ok((mine, came, Self { down, job, beside }))
    }

    /// Have hart 1 stand as `asked`, and ask it nothing any more.
    pub fn stand(self, asked: Ring) {
        let _in_work = self.job.ask(Ask::This(Job::Door(Part::Stand(asked))));
    }

    /// Have every task of hart 1's run end.
    ///
    /// # Errors
    /// One did not before `deadline`.
    pub async fn end(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let Self { down, job, beside } = self;
        let (_, down) = within(down.ask(Ask::End), timer, deadline).await?;
        let (_, job) = within(job.ask(Ask::End), timer, deadline).await?;
        let (_, beside) = within(beside.ask(Ask::End), timer, deadline).await?;
        Ok(Self { down, job, beside })
    }

    /// Have hart 1 trap `at` that instant, and ask it nothing any more.
    pub fn trap(self, at: Instant) {
        let _in_work = self.job.ask(Ask::This(Job::Trap(at)));
    }

    /// Have hart 1 trap in nested interrupts, and ask it nothing any more.
    pub fn trap_nested(self) {
        let _in_work = self.job.ask(Ask::This(Job::TrapNested));
    }

    /// Have hart 1 keep itself, and ask it nothing by this end any more.
    pub fn hang(self) -> Hung {
        let Self {
            down,
            job,
            beside: _,
        } = self;
        let _in_work = job.ask(Ask::This(Job::Hang));
        Hung { down }
    }
}

/// What is left to ask by once hart 1 was told to hang.
pub struct Hung {
    down: Asks<Ask<u32>, u32>,
}

impl Hung {
    /// Ask hart 1 one question, to know that it lives.
    ///
    /// # Errors
    /// No answer before `deadline`.
    pub async fn lives(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let (_, down) = within(self.down.ask(Ask::This(0)), timer, deadline).await?;
        Ok(Self { down })
    }
}

/// Hart 1 beside a copy.
enum Second {
    Rests(Asks<Ask<Beside>, Was>),
    Walks(InWork<Ask<Beside>, Was>),
}

/// A walk as a report has it.
const fn by(walk: &misses::Walk) -> WalkBy {
    WalkBy {
        reads: walk.reads,
        longest_cycles: walk.longest.count(),
        cycles: walk.cycles.count(),
    }
}

/// What a report has room for.
pub const fn micros(time: Duration) -> u32 {
    time.record_micros()
}
