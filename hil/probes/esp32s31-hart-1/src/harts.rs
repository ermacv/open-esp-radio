//! What lies between the harts, and the tasks at both ends of it: four exchanges, whose
//! ends wake each other's tasks.

use core::{
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicU32, Ordering},
    task::{Context, Poll},
};

use oer_hil_services_hart_1::{Arbitration, Crossed, Miss, Missed, Strayed};
use oer_portable_machine_riscv::{HartCycles, OnHart};
use oer_portable_memory_hand_over::{
    AtomicWaker, QueueNotify,
    exchange::{Answering, Asked, Asking, Exchange, Given},
};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_drivers_cache::{ARBITRATION, CacheArbitration, L1Cache};

use crate::{misses, stray};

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
pub enum Ask<Q> {
    This(Q),
    End,
}

/// What hart 1 does beside answering.
pub enum Job {
    /// It asks hart 0 so many questions.
    Ask(u32),
    /// It opens a line without a row, whose source stands.
    Stray,
    /// It traps at the instant.
    Trap(Instant),
    /// It keeps its hart for good.
    Hang,
}

/// What came of a job.
pub enum Did {
    Asked(Run),
    Strayed(Strayed),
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

/// Where hart 1's asking end is: a question spends it, and its answer gives it back.
pub enum Up {
    Here(Asks<Ask<u32>, u32>),
    InWork,
}

/// The exchanges, in one place that both harts reach.
pub struct Shared {
    /// Hart 0's questions.
    down: Between<Ask<u32>, u32>,
    /// Hart 1's.
    up: Between<Ask<u32>, u32>,
    /// What hart 1 does, and how it went once it has asked.
    job: Between<Ask<Job>, Did>,
    /// Hart 1 polls its word until it is zero, and says for how many cycles it did.
    poll: Between<Ask<()>, Ticks<HartCycles, u64>>,
}

/// Hart 0's ends.
pub struct Ends0 {
    pub asking: Askings,
    pub up: Answers<Ask<u32>, u32>,
}

/// What hart 0 asks by.
pub struct Askings {
    down: Asks<Ask<u32>, u32>,
    job: Asks<Ask<Job>, Did>,
    poll: Asks<Ask<()>, Ticks<HartCycles, u64>>,
}

/// Hart 1's ends, which it is lent for each run.
pub struct Ends1 {
    pub down: Answers<Ask<u32>, u32>,
    pub job: Answers<Ask<Job>, Did>,
    pub up: Up,
    pub poll: Answers<Ask<()>, Ticks<HartCycles, u64>>,
}

impl Shared {
    pub const fn new(wakes: &Wakes) -> Self {
        let (to_hart0, to_hart1) = (wakes.to_hart0, wakes.to_hart1);
        Self {
            down: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
            up: Exchange::with_notifies(Told::new(to_hart0), Told::new(to_hart1)),
            job: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
            poll: Exchange::with_notifies(Told::new(to_hart1), Told::new(to_hart0)),
        }
    }

    pub fn split(&'static mut self) -> (Ends0, Ends1) {
        let (asks_down, answers_down) = self.down.split();
        let (asks_up, answers_up) = self.up.split();
        let (asks_job, answers_job) = self.job.split();
        let (asks_poll, answers_poll) = self.poll.split();
        (
            Ends0 {
                asking: Askings {
                    down: asks_down,
                    job: asks_job,
                    poll: asks_poll,
                },
                up: answers_up,
            },
            Ends1 {
                down: answers_down,
                job: answers_job,
                up: Up::Here(asks_up),
                poll: answers_poll,
            },
        )
    }
}

/// Answer every question with its complement, until the end.
pub async fn answer(end: &mut Answers<Ask<u32>, u32>) {
    loop {
        match end.next().await {
            (Ask::This(question), reply) => {
                reply.answer(!question);
            }
            (Ask::End, reply) => {
                reply.answer(0);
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
        if answer != !question {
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
    up: &mut Up,
    timer: impl Timer,
    on: &OnHart<1>,
) {
    loop {
        match jobs.next().await {
            (Ask::This(Job::Ask(rounds)), reply) => {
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
                reply.answer(Did::Asked(run));
            }
            (Ask::This(Job::Stray), reply) => {
                reply.answer(Did::Strayed(stray::on_hart1(on)));
            }
            (Ask::This(Job::Trap(at)), _reply) => trap(&timer, at),
            (Ask::This(Job::Hang), _reply) => keep(&timer),
            (Ask::End, reply) => {
                reply.answer(Did::Ended);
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

/// Read the time, and give the hart to nobody.
fn keep(clock: &impl Clock) -> ! {
    loop {
        let _ = clock.now();
    }
}

/// Hart 1 polls its word each time hart 0 asks, and gives its hart to nobody meanwhile;
/// until the end.
pub async fn poll(end: &mut Answers<Ask<()>, Ticks<HartCycles, u64>>) {
    loop {
        match end.next().await {
            (Ask::This(()), reply) => {
                reply.answer(misses::poll());
            }
            (Ask::End, reply) => {
                reply.answer(Ticks::ZERO);
                return;
            }
        }
    }
}

/// The answer did not come in time. Its question is in work still, so nothing is left to
/// do with the hart that has it.
pub struct Late;

/// Wait for `first`, but no longer than until `deadline`.
pub async fn before(first: impl Future<Output = ()>, timer: &impl Timer, deadline: Instant) {
    let mut first = pin!(first);
    let mut late = pin!(timer.wait_until(deadline));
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
) -> Result<Given<'static, Q, A, Told, Told>, Late> {
    before(asked.arrived(), timer, deadline).await;
    asked.try_answered().map_err(|_in_work| Late)
}

impl Askings {
    /// Ask hart 1 one question, to know that it lives.
    ///
    /// # Errors
    /// No answer before `deadline`.
    pub async fn lives(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let Self { down, job, poll } = self;
        let (_, down) = within(down.ask(Ask::This(0)), timer, deadline).await?;
        Ok(Self { down, job, poll })
    }

    /// Have both harts ask each other `rounds` questions at the same time.
    ///
    /// # Errors
    /// They did not end before `deadline`.
    pub async fn cross(
        self,
        rounds: u32,
        wakes: &Wakes,
        timer: &impl Timer,
        deadline: Instant,
    ) -> Result<(Crossed, Self), Late> {
        let Self { down, job, poll } = self;
        wakes.taken();
        let began = timer.now();
        let asked = job.ask(Ask::This(Job::Ask(rounds)));
        let (run0, down) = {
            let mut asking = pin!(ask(down, rounds, timer));
            let mut late = pin!(timer.wait_until(deadline));
            poll_fn(|cx| match asking.as_mut().poll(cx) {
                Poll::Ready(asked) => Poll::Ready(Ok(asked)),
                Poll::Pending => late.as_mut().poll(cx).map(|()| Err(Late)),
            })
            .await?
        };
        let (did, job) = within(asked, timer, deadline).await?;
        let Did::Asked(run1) = did else {
            return Err(Late);
        };
        let took = timer.now().saturating_duration_since(began);
        let (to_hart0, to_hart1) = wakes.taken();
        Ok((
            Crossed {
                to_hart0,
                to_hart1,
                wrong: run0.wrong.saturating_add(run1.wrong),
                slowest0_micros: micros(run0.longest),
                slowest1_micros: micros(run1.longest),
                took_micros: micros(took),
            },
            Self { down, job, poll },
        ))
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
        let Self { down, job, poll } = self;
        misses::begin_polling();
        let polling = poll.ask(Ask::This(()));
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
        let (polled_cycles, poll) = within(polling, timer, deadline).await?;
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
            Self { down, job, poll },
        ))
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
        let Self { down, job, poll } = self;
        let (did, job) = within(job.ask(Ask::This(Job::Stray)), timer, deadline).await?;
        let Did::Strayed(strayed) = did else {
            return Err(Late);
        };
        Ok((strayed, Self { down, job, poll }))
    }

    /// Have every task of hart 1's run end.
    ///
    /// # Errors
    /// One did not before `deadline`.
    pub async fn end(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let Self { down, job, poll } = self;
        let (_, down) = within(down.ask(Ask::End), timer, deadline).await?;
        let (_, job) = within(job.ask(Ask::End), timer, deadline).await?;
        let (_, poll) = within(poll.ask(Ask::End), timer, deadline).await?;
        Ok(Self { down, job, poll })
    }

    /// Have hart 1 trap `at` that instant, and ask it nothing any more.
    pub fn trap(self, at: Instant) {
        let _in_work = self.job.ask(Ask::This(Job::Trap(at)));
    }

    /// Have hart 1 keep itself, and ask it nothing by this end any more.
    pub fn hang(self) -> Hung {
        let Self { down, job, poll: _ } = self;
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

/// What a report has room for.
pub const fn micros(time: Duration) -> u32 {
    time.record_micros()
}
