//! What lies between the harts, and the tasks at both ends of it: four exchanges, whose
//! ends wake each other's tasks.

use core::{
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicU32, Ordering},
    task::{Context, Poll},
};

use oer_hil_services_hart_1::{Arbitration, Crossed, Miss, Missed};
use oer_portable_memory_hand_over::{
    AtomicWaker, QueueNotify,
    exchange::{Answering, Asked, Asking, Exchange, Given},
};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_drivers_cache::{ARBITRATION, CacheArbitration, L1Cache};

use crate::misses;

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

/// What hart 1 does beside answering.
pub enum Job {
    /// It asks hart 0 so many questions.
    Ask(u32),
    /// It keeps its hart for good.
    Hang,
}

/// How a hart's questions went.
pub struct Run {
    /// The longest, from asked to answered.
    longest: Duration,
    /// Those whose answer was another's.
    wrong: u32,
}

/// The exchanges, in one place that both harts reach.
pub struct Shared {
    /// Hart 0's questions.
    down: Between<u32, u32>,
    /// Hart 1's.
    up: Between<u32, u32>,
    /// What hart 1 does, and how it went once it has asked.
    job: Between<Job, Run>,
    /// Hart 1 polls its word until it is zero, and says for how many cycles it did.
    poll: Between<(), u64>,
}

/// Hart 0's ends.
pub struct Ends0 {
    pub asking: Askings,
    pub up: Answers<u32, u32>,
}

/// What hart 0 asks by.
pub struct Askings {
    down: Asks<u32, u32>,
    job: Asks<Job, Run>,
    poll: Asks<(), u64>,
}

/// Hart 1's ends.
pub struct Ends1 {
    pub down: Answers<u32, u32>,
    pub job: Answers<Job, Run>,
    pub up: Asks<u32, u32>,
    pub poll: Answers<(), u64>,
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
                up: asks_up,
                poll: answers_poll,
            },
        )
    }
}

/// Answer every question with its complement.
pub async fn answer(mut end: Answers<u32, u32>) -> ! {
    loop {
        let (question, reply) = end.next().await;
        reply.answer(!question);
    }
}

/// Ask `rounds` questions, each after the answer of the one before.
async fn ask(mut end: Asks<u32, u32>, rounds: u32, clock: &impl Clock) -> (Run, Asks<u32, u32>) {
    let mut run = Run {
        longest: Duration::ZERO,
        wrong: 0,
    };
    for question in 0..rounds {
        let asked = clock.now();
        let answer;
        (answer, end) = end.ask(question).answered().await;
        if answer != !question {
            run.wrong = run.wrong.saturating_add(1);
        }
        run.longest = run
            .longest
            .max(clock.now().saturating_duration_since(asked));
    }
    (run, end)
}

/// Hart 1's part beside its answers. Before it asks, it waits by its own timer.
pub async fn work(mut jobs: Answers<Job, Run>, mut up: Asks<u32, u32>, timer: impl Timer) -> ! {
    loop {
        let (job, reply) = jobs.next().await;
        match job {
            Job::Ask(rounds) => {
                timer
                    .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
                    .await;
                let run;
                (run, up) = ask(up, rounds, &timer).await;
                reply.answer(run);
            }
            Job::Hang => loop {
                // It reads the time and gives the hart to nobody.
                let _ = timer.now();
            },
        }
    }
}

/// Hart 1 polls its word each time hart 0 asks, and gives its hart to nobody meanwhile.
pub async fn poll(mut end: Answers<(), u64>) -> ! {
    loop {
        let ((), reply) = end.next().await;
        reply.answer(misses::poll());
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
        let (_, down) = within(down.ask(0), timer, deadline).await?;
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
        let asked = job.ask(Job::Ask(rounds));
        let (run0, down) = {
            let mut asking = pin!(ask(down, rounds, timer));
            let mut late = pin!(timer.wait_until(deadline));
            poll_fn(|cx| match asking.as_mut().poll(cx) {
                Poll::Ready(asked) => Poll::Ready(Ok(asked)),
                Poll::Pending => late.as_mut().poll(cx).map(|()| Err(Late)),
            })
            .await?
        };
        let (run1, job) = within(asked, timer, deadline).await?;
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
        let polling = poll.ask(());
        // Hart 1 is at its word long before this: a wake takes microseconds.
        timer
            .wait_until(timer.now().saturating_add(Duration::from_millis(1)))
            .await;
        cache.arbitrate(match asked.arbitration {
            Arbitration::Safe => ARBITRATION,
            Arbitration::Random => CacheArbitration::Random,
        });
        let began = timer.now();
        let walk = misses::walk(asked.reads);
        let took = timer.now().saturating_duration_since(began);
        cache.arbitrate(ARBITRATION);
        misses::end_polling();
        let (polled_cycles, poll) = within(polling, timer, deadline).await?;
        let (polled, walked) = misses::places();
        Ok((
            Missed {
                reads: walk.reads,
                longest_cycles: walk.longest,
                cycles: walk.cycles,
                took_micros: micros(took),
                polled_cycles,
                polled,
                walked,
            },
            Self { down, job, poll },
        ))
    }

    /// Have hart 1 keep itself, and ask it nothing by this end any more.
    pub fn hang(self) -> Hung {
        let Self { down, job, poll: _ } = self;
        let _in_work = job.ask(Job::Hang);
        Hung { down }
    }
}

/// What is left to ask by once hart 1 was told to hang.
pub struct Hung {
    down: Asks<u32, u32>,
}

impl Hung {
    /// Ask hart 1 one question, to know that it lives.
    ///
    /// # Errors
    /// No answer before `deadline`.
    pub async fn lives(self, timer: &impl Timer, deadline: Instant) -> Result<Self, Late> {
        let (_, down) = within(self.down.ask(0), timer, deadline).await?;
        Ok(Self { down })
    }
}

/// What a report has room for.
fn micros(time: Duration) -> u32 {
    u32::try_from(time.as_micros()).unwrap_or(u32::MAX)
}
