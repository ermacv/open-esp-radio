//! Private PHY transport jobs. Hardware ownership stays with the caller.
mod channel_gain;
mod io;
pub(crate) mod power;
pub(crate) mod rfpll;
pub(crate) mod wifi_i2c;
pub(crate) use io::Registers;
use oer_portable_cooperate::CooperativeTimer as Timer;

use crate::executor::wait::Waited;
use crate::tracking::observation::EngineTiming;
use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use io::Io;
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};

const EDGE_MICROS: u64 = super::wait::poll::OBSERVATION_MICROS;
const RETRY: Duration = Duration::from_micros(1);

// Leave 100 us for admission, one <=50-us atom and the return path.
const POLL_ADMISSION_MICROS: u64 = oer_portable_cooperate::POLL_ADMISSION_MICROS as u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    DeadlineOverflow,
    TimedOut,
    Binding,
    Target(crate::target_executor::PhyTargetPortError),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Runnable,
    Rfpll(crate::tracking::observation::RfpllCommandSample),
    WaitAt(Instant),
    Complete,
    Failure(Failure),
}

enum Work<'a> {
    Channel {
        binding: &'a mut Option<crate::channel::PhyChipChannelExternalBinding>,
        completion: &'a mut Option<crate::channel::PhyChipChannelCompletion>,
        gain: channel_gain::Cursor,
    },
    Rfpll(rfpll::Run<'a>),
}

pub(crate) struct Job<'a> {
    work: Work<'a>,
    // Transport answer deadline, or RFPLL's earliest status time after a
    // completed capacitor write. RFPLL never arms a timer from this field.
    deadline: Instant,
    rfpll_observed: bool,
    finished: bool,
    /// One completed edge, consumed by the poll recorder at its exit.
    ready_started: Option<Instant>,
}
impl<'a> Job<'a> {
    fn new(work: Work<'a>, now: Instant) -> Result<Self, Failure> {
        Ok(Self {
            work,
            deadline: deadline(now)?,
            rfpll_observed: false,
            finished: false,
            ready_started: None,
        })
    }
    pub(crate) fn rfpll(cursor: rfpll::Cursor<'a>, now: Instant) -> Result<Self, Failure> {
        Self::new(Work::Rfpll(rfpll::Run::new(cursor)), now)
    }
    pub(crate) fn channel(
        binding: &'a mut Option<crate::channel::PhyChipChannelExternalBinding>,
        completion: &'a mut Option<crate::channel::PhyChipChannelCompletion>,
        now: Instant,
    ) -> Result<Self, Failure> {
        let mut job = Self::new(
            Work::Channel {
                binding,
                completion,
                gain: channel_gain::Cursor::default(),
            },
            now,
        )?;
        job.deadline = Instant::from_micros(u64::MAX);
        Ok(job)
    }

    pub(crate) fn channel_maximum_entries(&self) -> [u8; 2] {
        match &self.work {
            Work::Channel { gain, .. } => gain.maximum_entries(),
            Work::Rfpll(_) => [0; 2],
        }
    }

    /// One admitted hardware checkpoint, or terminal software-only recognition.
    /// RFPLL retains partial helpers across complete bus-command checkpoints
    /// and keeps complete memory entries inside a checkpoint;
    /// temperature conversion, state publication and observers are outside it.
    #[inline(never)]
    fn advance_one<
        D: super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock
            + oer_portable_settle::SettleCounter
            + crate::executor::wait::WaitTally,
    >(
        &mut self,
        io: Io<'_>,
        clock: &C,
        now: Instant,
    ) -> Step {
        match self.advance::<D, _>(io, clock, now) {
            Ok(mut step) => {
                if matches!(step, Step::Rfpll(_)) && !self.rfpll_observed {
                    step = Step::Runnable;
                }
                if matches!(step, Step::Complete) {
                    self.finished = true;
                }
                step
            }
            Err(error) => Step::Failure(error),
        }
    }
    fn advance<
        D: super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock
            + oer_portable_settle::SettleCounter
            + crate::executor::wait::WaitTally,
    >(
        &mut self,
        mut io: Io<'_>,
        clock: &C,
        now: Instant,
    ) -> Result<Step, Failure> {
        self.ready_started = None;
        match &mut self.work {
            Work::Channel {
                binding,
                completion,
                gain,
            } => {
                if binding.is_none() {
                    return Ok(Step::Complete);
                }
                self.ready_started = Some(clock.now());
                if io.channel::<D, _>(clock, binding, completion, gain)? {
                    Ok(Step::WaitAt(
                        now.checked_add(RETRY).ok_or(Failure::DeadlineOverflow)?,
                    ))
                } else {
                    Ok(Step::Runnable)
                }
            }
            Work::Rfpll(run) => {
                io.advance_rfpll::<D, _>(clock, run, &mut self.deadline, self.rfpll_observed)
            }
        }
    }
}
fn deadline(now: Instant) -> Result<Instant, Failure> {
    now.checked_add(Duration::from_micros(EDGE_MICROS))
        .ok_or(Failure::DeadlineOverflow)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Gate {
    Idle,
    Waiting,
    Ready,
    Yield,
}

pin_project_lite::pin_project! {
    #[project = RouteProj]
    enum Route<'a, 'j, F> {
        Transport {
            job: &'a mut Job<'j>,
            stats: Option<&'a mut EngineTiming>,
            #[pin]
            wait: Option<F>,
            wait_at: Instant,
            // When the engine last gave the executor up, for a timer that
            // counts its waits.
            waited_from: Instant,
        },
        Power {
            child: Option<crate::tracking::parameters::PhyParamTrackingTxPowerTransition<'a>>,
            timing: EngineTiming,
            gain: power::Cursor,
            measured: bool,
        },
    }
}
enum Input<'a, 'j> {
    Transport {
        job: &'a mut Job<'j>,
        stats: Option<&'a mut EngineTiming>,
    },
    Power {
        child: crate::tracking::parameters::PhyParamTrackingTxPowerTransition<'a>,
        measured: bool,
    },
}

pin_project_lite::pin_project! {
    struct Driver<'a, 'j, R, T, F, M, D> {
        delay: core::marker::PhantomData<D>,
        #[pin]
        route: Route<'a, 'j, F>,
        registers: &'a mut R,
        timer: &'a T,
        rfpll: Option<&'a mut crate::tracking::observation::RfpllEngineTrace>,
        make_wait: M,
        gate: Gate,
    }
}

/// The power adapter only converts the shared engine's terminal result.
/// Its owner and observations live inside Driver, never in an outer async frame.
trait Engine: Future<Output = Result<(), Failure>> {
    fn observe_calibration(self: Pin<&mut Self>);
    fn finish_power(
        self: Pin<&mut Self>,
        result: Result<(), Failure>,
    ) -> (
        Result<crate::tracking::parameters::PhyParamTrackingCompletion, Failure>,
        EngineTiming,
        crate::tracking::observation::GainTiming,
    );
}
impl<
    'a,
    R: Registers,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    F: Future<Output = ()>,
    M: Fn(&'a T, Instant) -> F,
    D: super::wait::PhyShortDelay,
> Engine for Driver<'a, '_, R, T, F, M, D>
{
    fn observe_calibration(self: Pin<&mut Self>) {
        if let RouteProj::Transport {
            job,
            stats: Some(timing),
            ..
        } = self.project().route.project()
        {
            let terminal = job.finished;
            if let Work::Channel { gain, .. } = &mut job.work {
                gain.observe(timing, terminal)
            }
        }
    }
    fn finish_power(
        self: Pin<&mut Self>,
        result: Result<(), Failure>,
    ) -> (
        Result<crate::tracking::parameters::PhyParamTrackingCompletion, Failure>,
        EngineTiming,
        crate::tracking::observation::GainTiming,
    ) {
        match self.project().route.project() {
            RouteProj::Power {
                child,
                timing,
                gain,
                ..
            } => {
                let result = result.and_then(|()| {
                    child
                        .take()
                        .ok_or(Failure::Binding)?
                        .commit()
                        .map_err(|_| Failure::Binding)
                });
                (result, *timing, gain.timing)
            }
            RouteProj::Transport { .. } => (
                Err(Failure::Binding),
                EngineTiming::default(),
                Default::default(),
            ),
        }
    }
}
impl<
    'a,
    R: Registers,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    F: Future<Output = ()>,
    M: Fn(&'a T, Instant) -> F,
    D: super::wait::PhyShortDelay,
> Future for Driver<'a, '_, R, T, F, M, D>
{
    type Output = Result<(), Failure>;
    /// One engine poll per timer/register type, shared by all families.
    #[oer_portable_hot::hot(1)]
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let mut route = this.route.as_mut().project();
        let clock = &rfpll::OutlinedClock(*this.timer);
        let started = match &route {
            RouteProj::Transport { stats, .. } => stats.as_ref().map(|_| clock.now()),
            RouteProj::Power { measured, .. } => measured.then(|| clock.now()),
        };
        let mut resumed = None;
        let mut advanced = false;
        let mut ready_elapsed = None;
        let mut ready_started = None;
        let mut rfpll_sample = None;
        let batch_started = started.unwrap_or_else(|| clock.now());
        let result = loop {
            if *this.gate == Gate::Yield {
                if T::COUNTS
                    && let RouteProj::Transport { waited_from, .. } = &route
                {
                    let taken = clock.now().saturating_duration_since(**waited_from);
                    this.timer.waited(Waited::Yield, 0, taken.as_micros());
                }
                *this.gate = Gate::Idle;
            }
            if *this.gate != Gate::Idle {
                let RouteProj::Transport { wait_at, .. } = &route else {
                    break Poll::Ready(Err(Failure::Binding));
                };
                let at = **wait_at;
                let ready = if *this.gate == Gate::Ready {
                    true
                } else if let RouteProj::Transport { wait, .. } = &mut route {
                    if let Some(wait) = wait.as_mut().as_pin_mut() {
                        poll_timer(wait, context).is_ready()
                    } else {
                        break Poll::Ready(Err(Failure::Binding));
                    }
                } else {
                    break Poll::Ready(Err(Failure::Binding));
                };
                if advanced {
                    *this.gate = if ready { Gate::Ready } else { Gate::Waiting };
                    if ready {
                        context.waker().wake_by_ref();
                    }
                    break Poll::Pending;
                }
                if !ready {
                    break Poll::Pending;
                }
                resumed = Some((at, clock.now()));
                if T::COUNTS
                    && let RouteProj::Transport { waited_from, .. } = &route
                {
                    let asked = at.saturating_duration_since(**waited_from);
                    let taken = clock.now().saturating_duration_since(**waited_from);
                    this.timer
                        .waited(Waited::EngineRetry, asked.as_micros(), taken.as_micros());
                }
                *this.gate = Gate::Idle;
            }
            let (step, now) = match &mut route {
                RouteProj::Transport { job, stats, .. } => {
                    let now = if matches!(&job.work, Work::Rfpll(_)) {
                        Instant::EPOCH
                    } else {
                        clock.now()
                    };
                    let step = this.registers.advance::<D, _>(job, *this.timer, now);
                    if stats.is_some()
                        && let Some(at) = job.ready_started.take()
                    {
                        let at = *ready_started.get_or_insert(at);
                        ready_elapsed = Some(clock.now().saturating_duration_since(at));
                    }
                    (step, now)
                }
                RouteProj::Power {
                    child,
                    measured,
                    gain: cursor,
                    ..
                } => {
                    let Some(child) = child.as_mut() else {
                        break Poll::Ready(Err(Failure::Binding));
                    };
                    use crate::tracking::power::PhyTxPowerTrackingAction as Action;
                    let action = child.action();
                    let gain = **measured && matches!(action, Action::RegenerateWifiGain { .. });
                    let at = gain.then(|| clock.now());
                    // This owning route calls stepped control/gain atoms directly;
                    // no monolithic gain-image lowering is reachable here.
                    let step = this
                        .registers
                        .advance_power::<D, _>(child, cursor, action, clock, gain);
                    if let Some(at) = at {
                        ready_elapsed = Some(clock.now().saturating_duration_since(at));
                    }
                    (step, Instant::EPOCH)
                }
            };
            let at = match step {
                Step::Complete => break Poll::Ready(Ok(())),
                Step::Failure(error) => break Poll::Ready(Err(error)),
                Step::Rfpll(_) | Step::Runnable => {
                    if let Step::Rfpll(sample) = step {
                        rfpll_sample = Some(sample);
                    }
                    if this.rfpll.is_none()
                        && !this.timer.should_yield()
                        && clock
                            .now()
                            .saturating_duration_since(batch_started)
                            .as_micros()
                            < POLL_ADMISSION_MICROS
                    {
                        continue;
                    }
                    *this.gate = Gate::Yield;
                    context.waker().wake_by_ref();
                    if T::COUNTS
                        && let RouteProj::Transport { waited_from, .. } = &mut route
                    {
                        **waited_from = clock.now();
                    }
                    break Poll::Pending;
                }
                Step::WaitAt(at) => {
                    let completed = clock.now();
                    let Some(at) = completed.checked_add(at.saturating_duration_since(now)) else {
                        break Poll::Ready(Err(Failure::DeadlineOverflow));
                    };
                    let RouteProj::Transport { job, .. } = &route else {
                        break Poll::Ready(Err(Failure::Binding));
                    };
                    at.min(job.deadline)
                }
            };
            let RouteProj::Transport {
                wait_at,
                waited_from,
                ..
            } = &mut route
            else {
                break Poll::Ready(Err(Failure::Binding));
            };
            **wait_at = at;
            if T::COUNTS {
                **waited_from = clock.now();
            }
            if at <= clock.now() {
                *this.gate = Gate::Ready;
            } else {
                let RouteProj::Transport { wait, .. } = &mut route else {
                    break Poll::Ready(Err(Failure::Binding));
                };
                wait.as_mut().set(Some((this.make_wait)(*this.timer, at)));
                *this.gate = Gate::Waiting;
            }
            advanced = true;
        };
        let stats = match route {
            RouteProj::Transport { stats, .. } => stats.as_deref_mut(),
            RouteProj::Power {
                timing, measured, ..
            } => measured.then_some(timing),
        };
        if let (Some(stats), Some(started)) = (stats, started) {
            stats.poll_finished(
                clock,
                started,
                result.is_pending(),
                resumed,
                ready_elapsed,
                this.rfpll.as_deref_mut().zip(rfpll_sample),
            );
        }
        result
    }
}

#[inline(never)]
fn poll_timer<F: Future<Output = ()>>(wait: Pin<&mut F>, context: &mut Context<'_>) -> Poll<()> {
    wait.poll(context)
}

fn driver<
    'a,
    'j,
    D: super::wait::PhyShortDelay + 'a,
    R: Registers,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
>(
    input: Input<'a, 'j>,
    registers: &'a mut R,
    timer: &'a T,
    rfpll: Option<&'a mut crate::tracking::observation::RfpllEngineTrace>,
) -> impl Engine + 'a {
    let route = match input {
        Input::Transport { job, stats } => {
            job.rfpll_observed = rfpll.is_some();
            Route::Transport {
                job,
                stats,
                wait: None,
                wait_at: Instant::EPOCH,
                waited_from: Instant::EPOCH,
            }
        }
        Input::Power { child, measured } => Route::Power {
            child: Some(child),
            timing: EngineTiming::default(),
            gain: power::Cursor::default(),
            measured,
        },
    };
    Driver {
        delay: core::marker::PhantomData::<D>,
        route,
        registers,
        timer,
        rfpll,
        make_wait: |timer: &'a T, at| timer.wait_until(at),
        gate: Gate::Idle,
    }
}
pub(crate) fn drive<
    'a,
    'j,
    D: super::wait::PhyShortDelay + 'a,
    R: Registers,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
>(
    job: &'a mut Job<'j>,
    registers: &'a mut R,
    timer: &'a T,
    stats: Option<&'a mut EngineTiming>,
    rfpll: Option<&'a mut crate::tracking::observation::RfpllEngineTrace>,
) -> impl Future<Output = Result<(), Failure>> + 'a {
    driver::<D, _, _>(Input::Transport { job, stats }, registers, timer, rfpll)
}

pin_project_lite::pin_project! {
    struct CalibrationTrace<F> { #[pin] inner: F }
}
impl<F: Engine> Future for CalibrationTrace<F> {
    type Output = Result<(), Failure>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let result = this.inner.as_mut().poll(cx);
        this.inner.observe_calibration();
        result
    }
}

pub(crate) fn drive_calibration<
    'a,
    'j,
    D: super::wait::PhyShortDelay + 'a,
    R: Registers,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
>(
    job: &'a mut Job<'j>,
    registers: &'a mut R,
    timer: &'a T,
    stats: Option<&'a mut EngineTiming>,
) -> impl Future<Output = Result<(), Failure>> + 'a {
    CalibrationTrace {
        inner: driver::<D, _, _>(Input::Transport { job, stats }, registers, timer, None),
    }
}

#[cfg(test)]
pub(crate) mod tests;
