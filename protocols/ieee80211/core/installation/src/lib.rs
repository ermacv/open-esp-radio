#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_untyped, clippy::wildcard_enum_match_arm)
)]

//! The installation machine: one sans-IO machine a port, which decides
//! every transition of the port's installation for every role, over the
//! radio's life of the port's contract (`design/port-contract-2026-11-16.md`,
//! section 3).
//!
//! It touches no port, no frame and no clock. [`Machine::step`] takes one
//! [`Input`], something that comes later, and returns a [`Step`] that
//! borrows the machine. A step that asks carries the right the call takes
//! and a [`Resume`], whose one method takes the port's answer, the
//! contract's own value, and returns the next step, until the step rests
//! ([`Step::Rest`]). No answer is an error: a start or a retune that failed
//! answers the radio stopped, and a stop always ends.
//!
//! The machine is the one holder of the radio's rights and of the stop's
//! right. It holds no data rights: the data's places stay with the data for
//! the installation's life, flowing exactly while the radio is opened, and
//! at each stop's end the machine lends them the radio's `Stopped` to rest
//! ([`Step::PlacesRest`]). A position holds exactly the right its name says; a right a step carries out is
//! the step's, and the machine's position is then out until the answer
//! gives the next one. A step that is dropped leaves its right with it.
//!
//! A controller asks from its [`Permit`], which it has from the machine (one
//! at its placement, one at each end but a release's), typed by the radio's
//! position. It asks and proves nothing: that the radio runs is [`Running`], which lies in the
//! machine's position and is lent for the permit ([`Machine::live`], [`Resume::live`]).
//! A run of a running radio, a retune but under the installation's shut
//! gate, a request while another is open, a run, a retune or a halt
//! after a release's request, and a request after a release cannot be
//! written, the machine refuses nothing, and each request
//! is closed by exactly one [`Ended`].
//!
//! The port's one indication, "the port needs a stop" ([`Input::NeedsStop`]),
//! is answered by the stop the machine has: a start, a retune, a close or a waking in progress
//! is given up and its request ends; the run of a running radio or of a sleeping one is interrupted,
//! the controller is told, the data stops and then the radio.
//!
//! A radio that sleeps ([`Request::close`]) has a permit of its own, for which no proof is lent, so nothing opens the
//! gate over a closed RF. Its one way back is [`Request::wake`].

pub mod keeper;
pub mod mover;
#[cfg(test)]
mod tests;

use core::marker::PhantomData;
use core::mem::{self, MaybeUninit};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::ShutGate;
use oer_protocols_ieee80211_contracts_lower_mac::life::{
    Asleep, ClosePoll, Closing, Released, Retired, RetuneCause, RetuneFailed, RetuneFailure,
    RetunePoll, Retuning, Running, StartFailed, StartFailure, StartPoll, Starting, StopPoll,
    StopRight, Stopped, Stopping, UnitsHome, WakePoll, Waking,
};

/// The brand of one port's installations, invariant in `'id`.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

/// The controller's right to ask anything of a stopped radio: a run, a
/// halt, a release. Affine, of no size, made by the machine alone.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub struct LiveStopped<'id> {
    brand: Brand<'id>,
}

/// The controller's right to ask anything of a radio whose start or retune was confirmed: a retune, a
/// halt, a release. Affine, of no size, made by the machine alone.
///
/// It says that a run began and not that it goes on: what is asked by the permit of a run that is over
/// has an end that says so ([`Unreached::Interrupted`]). The proof is lent for it, so while it is in a
/// request nobody opens the gate.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub struct LiveRuns<'id> {
    brand: Brand<'id>,
}

/// The controller's right to ask anything of a radio that was confirmed to sleep: its waking, a halt, a
/// release. Affine, of no size, made by the machine alone. No proof is lent for it, so nothing opens the gate.
///
/// As a run's, it says that the sleep began and not that it goes on.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub struct LiveAsleep<'id> {
    brand: Brand<'id>,
}

/// The controller's right to ask anything: its installation's tokens are
/// held. Typed by the radio's position when it was made.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub enum Live<'id> {
    /// The radio is not running.
    Stopped(LiveStopped<'id>),
    /// The radio was confirmed to run.
    Running(LiveRuns<'id>),
    /// It was confirmed to sleep.
    Asleep(LiveAsleep<'id>),
}

/// The controller's right to ask a release, and nothing else: a release was
/// asked of its installation, which then has one future, its release; or
/// it is retired.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub struct Spent<'id> {
    brand: Brand<'id>,
}

/// What the controller may ask next.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub enum Permit<'id> {
    /// Anything.
    Live(Live<'id>),
    /// A release.
    Spent(Spent<'id>),
}

/// Whether a release stops the network first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Network {
    /// The network stays.
    Stays,
    /// The network is told to stop, and the release waits for its stop.
    Stops,
}

/// What a request asks.
#[derive(Debug)]
enum Aim<C> {
    Run(C),
    Retune(C),
    Close,
    Wake,
    Halt,
    Release(Network),
}

/// One request of the controller, made from its permit, with a deadline of
/// its choice or none.
#[must_use = "a request holds the controller's permit"]
#[derive(Debug)]
pub struct Request<'id, C> {
    aim: Aim<C>,
    deadline: Option<Instant>,
    brand: Brand<'id>,
}

impl<'id, C> Request<'id, C> {
    /// The radio running on `channel`: a start of the radio, which is not
    /// running.
    pub const fn run(permit: LiveStopped<'id>, channel: C, deadline: Option<Instant>) -> Self {
        let LiveStopped { brand } = permit;
        Self {
            aim: Aim::Run(channel),
            deadline,
            brand,
        }
    }

    /// The running radio moved to `channel`, asked under this
    /// installation's shut gate, lent: the data stays as it is, and nothing
    /// is told to the data plane. The gate stays shut until the request's
    /// end: the proof that opens it is lent for the permit, which this takes.
    pub const fn retune(
        permit: LiveRuns<'id>,
        channel: C,
        _gate: &ShutGate<'_, 'id>,
        deadline: Option<Instant>,
    ) -> Self {
        let LiveRuns { brand } = permit;
        Self {
            aim: Aim::Retune(channel),
            deadline,
            brand,
        }
    }

    /// RF of the running radio closed, asked under this installation's shut gate, lent, as a retune is. What the
    /// request's end gives back lends no proof, so the gate stays shut until the radio was woken.
    pub const fn close(
        permit: LiveRuns<'id>,
        _gate: &ShutGate<'_, 'id>,
        deadline: Option<Instant>,
    ) -> Self {
        let LiveRuns { brand } = permit;
        Self {
            aim: Aim::Close,
            deadline,
            brand,
        }
    }

    /// The sleeping radio woken, on the channel that it ran on.
    pub const fn wake(permit: LiveAsleep<'id>, deadline: Option<Instant>) -> Self {
        let LiveAsleep { brand } = permit;
        Self {
            aim: Aim::Wake,
            deadline,
            brand,
        }
    }

    /// The radio stopped and the data home; the installation kept.
    pub const fn halt(_permit: Live<'id>, deadline: Option<Instant>) -> Self {
        Self {
            aim: Aim::Halt,
            deadline,
            brand: PhantomData,
        }
    }

    /// The port without an installation, the network staying or stopping.
    pub const fn release(
        _permit: Permit<'id>,
        network: Network,
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            aim: Aim::Release(network),
            deadline,
            brand: PhantomData,
        }
    }
}

/// What the controller needs to end its tokens: their end is made only
/// from it.
#[must_use = "the controller ends its tokens from the order"]
#[derive(Debug)]
pub struct Order<'id> {
    brand: Brand<'id>,
}

impl<'id> Order<'id> {
    /// The controller ended its installation's tokens.
    pub const fn ended(self) -> TokensEnded<'id> {
        let Self { brand } = self;
        TokensEnded { brand }
    }
}

/// The controller's tokens of this installation are ended.
#[derive(Debug)]
pub struct TokensEnded<'id> {
    brand: Brand<'id>,
}

/// What comes later.
#[derive(Debug)]
pub enum Input<'id, C> {
    /// A request of the controller.
    Request(Request<'id, C>),
    /// "Look again": the pump's turn. It alone sees a request's deadline,
    /// when the step's `now` is not before it.
    Turn,
    /// The port's one indication: the port needs a stop. It carries
    /// nothing.
    NeedsStop,
    /// The controller ended its tokens.
    TokensEnded(TokensEnded<'id>),
    /// The network stopped.
    NetworkStopped,
}

/// What the machine waits for: a status, never an end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waited {
    /// Nothing.
    Nothing,
    /// The network's receive units, which a retirement waits for.
    Memory,
}

/// What a request reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// The radio runs, on the channel asked or the one that it fell asleep on.
    Started,
    /// RF is closed.
    Asleep,
    /// The radio is stopped and the data's places rest.
    Halted,
}

/// Why a request did not reach what it asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreached {
    /// The start failed, and the radio is stopped.
    StartFailed(StartFailure),
    /// The retune failed, or the close or the waking, and the radio's stop follows.
    RetuneFailed(RetuneCause),
    /// The port needed a stop: what was under way is given up, or the run was over before it was asked.
    Interrupted,
    /// The deadline passed, while the machine waited for this.
    Deadline(Waited),
}

/// The one end of the open request.
#[derive(Debug)]
pub enum Ended<'id> {
    /// The request ended, and the permit it returns.
    Request(Result<End, Unreached>, Permit<'id>),
    /// The port is released: the end of the port, and of the stop's right.
    /// It returns no permit, and brings the right with which the
    /// installation's scope ends.
    Released(Released<'id>),
}

/// A message to another party; it has no answer.
#[derive(Debug)]
pub enum Tell<'id> {
    /// To the controller: end your tokens of this installation.
    EndTokens(Order<'id>),
    /// To the network: stop.
    StopNetwork,
    /// To this port's binding: end. It stops sending down and gives the
    /// receive units it holds back; the retirement waits for them. Told at each release's request of
    /// an installation not yet retired, after [`Self::StopNetwork`] when
    /// the network stops.
    EndBinding,
}

/// What comes after a step that rests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    /// An input, or the wake of whoever answered "not yet", or a turn at
    /// the request's deadline.
    Wake(Option<Instant>),
    /// A turn at once ([`Input::Turn`]), which whoever carries the steps makes: the port moved,
    /// and nobody will wake the machine.
    Round,
}

/// A start the port is asked: begun from the stopped radio, or polled.
#[derive(Debug)]
pub enum StartAsk<'id, C> {
    /// Begin it on the channel.
    Begin(Stopped<'id>, C),
    /// The start in progress, asked again.
    Going(Starting<'id>),
}

/// A retune the port is asked: begun from the running radio, or polled.
#[derive(Debug)]
pub enum RetuneAsk<'id, C> {
    /// Begin it on the channel.
    Begin(Running<'id>, C),
    /// The retune in progress, asked again.
    Going(Retuning<'id>),
}

/// A close the port is asked: begun from the running radio, or polled.
#[derive(Debug)]
pub enum CloseAsk<'id> {
    /// Begin it.
    Begin(Running<'id>),
    /// The close in progress, asked again.
    Going(Closing<'id>),
}

/// A waking the port is asked: begun from the sleeping radio, or polled.
#[derive(Debug)]
pub enum WakeAsk<'id> {
    /// Begin it.
    Begin(Asleep<'id>),
    /// The waking in progress, asked again.
    Going(Waking<'id>),
}

/// A stop the port is asked: begun from a start in progress or an opened
/// radio, or polled.
#[derive(Debug)]
pub enum StopAsk<'id> {
    /// Begin the stop of a start in progress.
    Starting(Starting<'id>),
    /// Begin the stop of a running radio.
    Running(Running<'id>),
    /// Begin the stop of a retune in progress.
    Retuning(Retuning<'id>),
    /// Begin the stop of a failed retune.
    RetuneFailed(RetuneFailed<'id>),
    /// Begin the stop of a close in progress.
    Closing(Closing<'id>),
    /// Begin the stop of a sleeping radio.
    Asleep(Asleep<'id>),
    /// Begin the stop of a waking in progress.
    Waking(Waking<'id>),
    /// The stop in progress, asked again.
    Going(Stopping<'id>),
}

/// A step of the machine: one thing asked, told or said, or its rest.
#[must_use = "a step goes on only through its resume"]
pub enum Step<'m, 'id, C> {
    /// Ask the port's start.
    Start(StartAsk<'id, C>, Resume<'m, 'id, C, AskStart>),
    /// Ask the port's retune.
    Retune(RetuneAsk<'id, C>, Resume<'m, 'id, C, AskRetune>),
    /// Ask the port's close of RF.
    Close(CloseAsk<'id>, Resume<'m, 'id, C, AskClose>),
    /// Ask the port's waking.
    Wake(WakeAsk<'id>, Resume<'m, 'id, C, AskWake>),
    /// Ask the port's stop, with the stop's right [`Resume::right`] lends.
    Stop(StopAsk<'id>, Resume<'m, 'id, C, AskStop>),
    /// Ask the data plane to stop the data: it answers at once, and the
    /// radio's stop is asked in the same step.
    StopData(Resume<'m, 'id, C, AskStopData<'id>>),
    /// Lend the radio's `Stopped` ([`Resume::stopped`]) to the data's
    /// places, each of which writes its rest: once at each stop's end.
    PlacesRest(Resume<'m, 'id, C, AskRest<'id>>),
    /// Ask the port whether the network's receive units are home.
    MemoryHome(Resume<'m, 'id, C, AskMemory>),
    /// Retire the installation.
    Retire(Stopped<'id>, UnitsHome<'id>, Resume<'m, 'id, C, AskRetire>),
    /// Release the port: it takes the stop's right too.
    Release(Retired<'id>, StopRight<'id>, Releasing<'m, 'id, C>),
    /// The release's end: the end of the port, and of the stop's right. It
    /// returns no permit, and the step rests.
    Released(Ended<'id>, Rest),
    /// Pass this on to its party, and go on.
    Tell(Tell<'id>, Resume<'m, 'id, C, Told>),
    /// The one end of the open request: to the controller, and go on.
    Ended(Ended<'id>, Resume<'m, 'id, C, Told>),
    /// To the controller: the run is interrupted, and go on.
    Interrupted(Resume<'m, 'id, C, Told>),
    /// What is waited for changed: [`Resume::waiting`] reads it.
    Held(Resume<'m, 'id, C, Said>),
    /// The step is over, and what comes next.
    Rest(Rest),
}

/// The port that holds an installation, held until the ask `A` is answered
/// or the message passed.
#[must_use = "a step goes on only through its resume"]
pub struct Resume<'m, 'id, C, A> {
    port: Port<'m, 'id, C>,
    now: Instant,
    kind: A,
}

/// The whole machine, held while its release is asked.
#[must_use = "a step goes on only through its resume"]
pub struct Releasing<'m, 'id, C> {
    machine: &'m mut Machine<'id, C>,
}

/// A start is asked.
pub struct AskStart(());

/// A retune is asked.
pub struct AskRetune(());

/// A close is asked.
pub struct AskClose(());

/// A waking is asked.
pub struct AskWake(());

/// A stop is asked.
pub struct AskStop(());

/// The data's stop is asked: the opened radio's right waits with it, for
/// the radio's stop the answer asks.
pub struct AskStopData<'id> {
    opened: Opened<'id>,
}

/// The places' rest is asked: the radio's `Stopped` waits with it, lent.
pub struct AskRest<'id> {
    stopped: Stopped<'id>,
}

/// Whether the network's units are home is asked.
pub struct AskMemory(());

/// A retirement is asked.
pub struct AskRetire(());

/// A message is passed on; the step goes on.
pub struct Told {
    next: Next,
}

/// A status is said; the step goes on.
pub struct Said(());

/// The machine of one port's installation. Built in its place, reached by
/// `&mut`.
pub struct Machine<'id, C> {
    life: Life<'id>,
    goal: Goal<C>,
    waiting: Waited,
}

/// The port's installation, and the stop's right while it lasts.
enum Life<'id> {
    /// The port holds the installation; the machine holds the stop's right.
    Port {
        right: StopRight<'id>,
        at: At<'id>,
        tokens: Tokens,
    },
    /// A release is asked: the right is out with the retirement.
    Releasing,
    /// The port is released.
    Released,
}

/// An opened radio's position, taken out for its stop.
enum Opened<'id> {
    Running(Running<'id>),
    Retuning(Retuning<'id>),
    RetuneFailed(RetuneFailed<'id>),
    Closing(Closing<'id>),
    Asleep(Asleep<'id>),
    Waking(Waking<'id>),
}

/// The radio's position, each holding the right its name says.
enum At<'id> {
    Stopped(Stopped<'id>),
    Starting(Starting<'id>),
    Running(Running<'id>),
    Retuning(Retuning<'id>),
    RetuneFailed(RetuneFailed<'id>),
    Closing(Closing<'id>),
    Asleep(Asleep<'id>),
    Waking(Waking<'id>),
    Stopping(Stopping<'id>),
    Retired(Retired<'id>),
    /// The position's right is out with a step's ask.
    Out(Position),
}

/// A position's name, without its right.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Position {
    Stopped,
    Starting,
    Running,
    Retuning,
    RetuneFailed,
    Closing,
    Asleep,
    Waking,
    Stopping,
    Retired,
}

/// The proof that the radio runs, while it does and nothing ends the run.
const fn proof<'p, 'id, C>(at: &'p At<'id>, goal: &Goal<C>) -> Option<&'p Running<'id>> {
    match at {
        At::Running(running) if !goal.ends() => Some(running),
        At::Running(_)
        | At::Stopped(_)
        | At::Starting(_)
        | At::Retuning(_)
        | At::RetuneFailed(_)
        | At::Closing(_)
        | At::Asleep(_)
        | At::Waking(_)
        | At::Stopping(_)
        | At::Retired(_)
        | At::Out(_) => None,
    }
}

impl At<'_> {
    const fn position(&self) -> Position {
        match self {
            Self::Stopped(_) => Position::Stopped,
            Self::Starting(_) => Position::Starting,
            Self::Running(_) => Position::Running,
            Self::Retuning(_) => Position::Retuning,
            Self::RetuneFailed(_) => Position::RetuneFailed,
            Self::Closing(_) => Position::Closing,
            Self::Asleep(_) => Position::Asleep,
            Self::Waking(_) => Position::Waking,
            Self::Stopping(_) => Position::Stopping,
            Self::Retired(_) => Position::Retired,
            Self::Out(position) => *position,
        }
    }
}

/// The installation's tokens with the controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tokens {
    Held,
    /// Held, and a release was asked: the installation's one future is its
    /// release, and every permit asks a release alone.
    HeldReleasing,
    Asked,
    Ended,
}

/// The open request, or the stop the port asked for.
#[derive(Clone, Copy, Debug)]
enum Goal<C> {
    None,
    /// No request: the stop the port asked for is under way.
    Service,
    Open {
        want: Want<C>,
        deadline: Option<Instant>,
    },
}

impl<C> Goal<C> {
    const fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Open { deadline, .. } => *deadline,
            Self::None | Self::Service => None,
        }
    }

    /// Whether the goal ends the run: a halt, a release, or the stop the
    /// port asked for.
    const fn ends(&self) -> bool {
        match self {
            Self::Service
            | Self::Open {
                want: Want::Halt | Want::Release(_),
                ..
            } => true,
            Self::None
            | Self::Open {
                want: Want::Run(_) | Want::Close | Want::Wake,
                ..
            } => false,
        }
    }
}

/// What the open request wants.
#[derive(Clone, Copy, Debug)]
enum Want<C> {
    Run(C),
    Close,
    Wake,
    Halt,
    Release(NetworkStep),
}

/// The network, for a release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NetworkStep {
    /// It stays.
    Stays,
    /// It was told to stop.
    Told,
    /// It stopped.
    Stopped,
}

/// How a step goes on after a message.
#[derive(Debug)]
enum Next {
    /// Towards the goal.
    Advance,
    /// The step rests with a wake.
    Wake,
    /// The stopped installation's release, after its tokens were asked.
    Retirement,
    /// The binding's end, after the network was told to stop.
    EndBinding,
}

impl<'id, C: Copy> Machine<'id, C> {
    /// The machine of the port's installation, stopped as `stopped` proves,
    /// with the stop's right the install gave beside it, written into
    /// `place`; and the controller's first permit.
    pub fn place<'p>(
        place: &'p mut MaybeUninit<Self>,
        stopped: Stopped<'id>,
        right: StopRight<'id>,
    ) -> (&'p mut Self, LiveStopped<'id>) {
        let machine = place.write(Self {
            life: Life::Port {
                right,
                at: At::Stopped(stopped),
                tokens: Tokens::Held,
            },
            goal: Goal::None,
            waiting: Waited::Nothing,
        });
        (machine, LiveStopped { brand: PhantomData })
    }

    /// The proof that the radio runs, lent to who holds the permit of a run; `None` once the run is
    /// over. The permit is one: while a request has it, nobody asks for the proof.
    pub const fn live(&self, _permit: &LiveRuns<'id>) -> Option<&Running<'id>> {
        match &self.life {
            Life::Port { at, .. } => proof(at, &self.goal),
            Life::Releasing | Life::Released => None,
        }
    }

    /// What is waited for: a status, read at any time.
    pub const fn waiting(&self) -> Waited {
        self.waiting
    }

    /// One input, then towards the goal as far as the answers allow.
    ///
    /// A retired installation's release, which takes the stop's right out
    /// of the machine, is decided here, before the step: a release is only
    /// ever asked by a step that begins retired, and nothing is said before
    /// it in that step.
    pub fn step<'s>(&'s mut self, input: Input<'id, C>, now: Instant) -> Step<'s, 'id, C> {
        if self.release_due(&input, now) {
            self.prepare_release(input);
            return self.release();
        }
        let Self {
            life,
            goal,
            waiting,
        } = self;
        match life {
            Life::Port { right, at, tokens } => Port {
                right,
                at,
                tokens,
                goal,
                waiting,
            }
            .step(input, now),
            Life::Releasing | Life::Released => Step::Rest(Rest::Wake(goal.deadline())),
        }
    }

    /// Whether this input leaves a retired installation due for its
    /// release in this step: its goal releases with the network staying or
    /// stopped, and no deadline passed.
    fn release_due(&self, input: &Input<'id, C>, now: Instant) -> bool {
        let Life::Port {
            at: At::Retired(_), ..
        } = &self.life
        else {
            return false;
        };
        let passed = |deadline: Option<Instant>| deadline.is_some_and(|deadline| deadline <= now);
        match input {
            Input::Request(Request {
                aim: Aim::Release(Network::Stays),
                ..
            }) => true,
            Input::Request(_) => false,
            Input::NetworkStopped => matches!(
                self.goal,
                Goal::Open {
                    want: Want::Release(_),
                    ..
                }
            ),
            Input::Turn | Input::TokensEnded(_) | Input::NeedsStop => match self.goal {
                Goal::Open {
                    want: Want::Release(NetworkStep::Stays | NetworkStep::Stopped),
                    deadline,
                } => matches!(input, Input::TokensEnded(_) | Input::NeedsStop) || !passed(deadline),
                Goal::Open { .. } | Goal::None | Goal::Service => false,
            },
        }
    }

    /// The input's effect on a retired installation whose release is due.
    fn prepare_release(&mut self, input: Input<'id, C>) {
        match input {
            Input::Request(Request { aim, deadline, .. }) => {
                if let Aim::Release(Network::Stays) = aim {
                    self.goal = Goal::Open {
                        want: Want::Release(NetworkStep::Stays),
                        deadline,
                    };
                }
            }
            Input::NetworkStopped => {
                if let Goal::Open {
                    want: Want::Release(network @ (NetworkStep::Told | NetworkStep::Stopped)),
                    ..
                } = &mut self.goal
                {
                    *network = NetworkStep::Stopped;
                }
            }
            Input::Turn | Input::TokensEnded(_) | Input::NeedsStop => {}
        }
    }

    /// The release of a retired installation, which takes the right with
    /// the retirement.
    fn release(&mut self) -> Step<'_, 'id, C> {
        match mem::replace(&mut self.life, Life::Releasing) {
            Life::Port {
                right,
                at: At::Retired(retired),
                ..
            } => Step::Release(retired, right, Releasing { machine: self }),
            // `release_due` named a retired installation: anything else is
            // given back as it was.
            life @ (Life::Port { .. } | Life::Releasing | Life::Released) => {
                self.life = life;
                Step::Rest(Rest::Round)
            }
        }
    }
}

/// A view of a port that holds an installation.
struct Port<'m, 'id, C> {
    right: &'m mut StopRight<'id>,
    at: &'m mut At<'id>,
    tokens: &'m mut Tokens,
    goal: &'m mut Goal<C>,
    waiting: &'m mut Waited,
}

impl<'m, 'id, C: Copy> Port<'m, 'id, C> {
    fn resume<A>(self, now: Instant, kind: A) -> Resume<'m, 'id, C, A> {
        Resume {
            port: self,
            now,
            kind,
        }
    }

    fn wake(&self) -> Step<'m, 'id, C> {
        Step::Rest(Rest::Wake(self.goal.deadline()))
    }

    const fn live(&self) -> Option<&Running<'id>> {
        proof(self.at, self.goal)
    }

    /// The permit an end that did not come to a running radio returns: what
    /// may be asked next. The radio is stopped, or goes on to its stop.
    const fn permit(&self) -> Permit<'id> {
        match (*self.tokens, self.at.position()) {
            (
                Tokens::Held,
                Position::Stopped
                | Position::Running
                | Position::Starting
                | Position::Retuning
                | Position::RetuneFailed
                | Position::Closing
                | Position::Asleep
                | Position::Waking
                | Position::Stopping,
            ) => Permit::Live(Live::Stopped(LiveStopped { brand: PhantomData })),
            (Tokens::Held, Position::Retired)
            | (Tokens::HeldReleasing | Tokens::Asked | Tokens::Ended, _) => {
                Permit::Spent(Spent { brand: PhantomData })
            }
        }
    }

    /// The open request ends, its run not reached or over.
    fn end(self, result: Result<End, Unreached>, next: Next, now: Instant) -> Step<'m, 'id, C> {
        let permit = self.permit();
        self.ended(result, permit, next, now)
    }

    /// The open request ends in a running radio, and its end lends the proof, by which the controller
    /// lets the data flow and opens the gate.
    fn end_started(self, now: Instant) -> Step<'m, 'id, C> {
        let permit = Permit::Live(Live::Running(LiveRuns { brand: PhantomData }));
        self.ended(Ok(End::Started), permit, Next::Wake, now)
    }

    /// The open request ends in a sleeping radio: its permit asks a waking, and no proof is lent for it.
    fn end_asleep(self, now: Instant) -> Step<'m, 'id, C> {
        let permit = Permit::Live(Live::Asleep(LiveAsleep { brand: PhantomData }));
        self.ended(Ok(End::Asleep), permit, Next::Wake, now)
    }

    fn ended(
        self,
        result: Result<End, Unreached>,
        permit: Permit<'id>,
        next: Next,
        now: Instant,
    ) -> Step<'m, 'id, C> {
        *self.goal = Goal::None;
        Step::Ended(
            Ended::Request(result, permit),
            self.resume(now, Told { next }),
        )
    }

    fn go(self, next: Next, now: Instant) -> Step<'m, 'id, C> {
        match next {
            Next::Advance => self.advance(now),
            Next::Wake => self.wake(),
            Next::Retirement => self.retirement(now),
            Next::EndBinding => Step::Tell(
                Tell::EndBinding,
                self.resume(
                    now,
                    Told {
                        next: Next::Advance,
                    },
                ),
            ),
        }
    }

    fn step(self, input: Input<'id, C>, now: Instant) -> Step<'m, 'id, C> {
        match input {
            Input::Request(request) => self.request(request, now),
            Input::Turn => match *self.goal {
                Goal::Open {
                    deadline: Some(deadline),
                    ..
                } if deadline <= now => {
                    *self.goal = Goal::None;
                    let waited = *self.waiting;
                    self.end(Err(Unreached::Deadline(waited)), Next::Advance, now)
                }
                Goal::Open { .. } | Goal::None | Goal::Service => self.advance(now),
            },
            Input::NeedsStop => self.needs_stop(now),
            Input::TokensEnded(TokensEnded { brand: _ }) => {
                *self.tokens = Tokens::Ended;
                self.advance(now)
            }
            Input::NetworkStopped => {
                if let Goal::Open {
                    want: Want::Release(network @ (NetworkStep::Told | NetworkStep::Stopped)),
                    ..
                } = self.goal
                {
                    *network = NetworkStep::Stopped;
                }
                self.advance(now)
            }
        }
    }

    fn request(self, request: Request<'id, C>, now: Instant) -> Step<'m, 'id, C> {
        let Request {
            aim,
            deadline,
            brand: _,
        } = request;
        let want = match &aim {
            Aim::Run(channel) | Aim::Retune(channel) => Want::Run(*channel),
            Aim::Close => Want::Close,
            Aim::Wake => Want::Wake,
            Aim::Halt => Want::Halt,
            Aim::Release(Network::Stays) => Want::Release(NetworkStep::Stays),
            Aim::Release(Network::Stops) => Want::Release(NetworkStep::Told),
        };
        *self.goal = Goal::Open { want, deadline };
        // After a release's request the installation's one future is its
        // release: the tokens held are marked, and every permit asks a
        // release alone.
        if let (Aim::Release(_), Tokens::Held) = (&aim, *self.tokens) {
            *self.tokens = Tokens::HeldReleasing;
        }
        // A release tells this port's binding to end: beside the network's
        // stop, or alone. A retired installation's binding ended at the
        // release that retired it.
        let binding = match self.at {
            At::Retired(_) => Next::Advance,
            At::Stopped(_)
            | At::Starting(_)
            | At::Running(_)
            | At::Retuning(_)
            | At::RetuneFailed(_)
            | At::Closing(_)
            | At::Asleep(_)
            | At::Waking(_)
            | At::Stopping(_)
            | At::Out(_) => Next::EndBinding,
        };
        match aim {
            Aim::Release(Network::Stops) => {
                Step::Tell(Tell::StopNetwork, self.resume(now, Told { next: binding }))
            }
            Aim::Release(Network::Stays) => self.go(binding, now),
            Aim::Retune(channel) => self.retune(channel, now),
            Aim::Close => self.close(now),
            Aim::Wake => self.wakes(now),
            Aim::Run(_) | Aim::Halt => self.advance(now),
        }
    }

    /// A retune asked of the running radio: begun in the request's step. A
    /// radio whose run was over by then is started for nobody: the request ends.
    fn retune(mut self, channel: C, now: Instant) -> Step<'m, 'id, C> {
        match self.take() {
            At::Running(running) => Step::Retune(
                RetuneAsk::Begin(running, channel),
                self.resume(now, AskRetune(())),
            ),
            at @ (At::Stopped(_)
            | At::Starting(_)
            | At::Retuning(_)
            | At::RetuneFailed(_)
            | At::Closing(_)
            | At::Asleep(_)
            | At::Waking(_)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *self.at = at;
                self.end(Err(Unreached::Interrupted), Next::Advance, now)
            }
        }
    }

    /// A close of RF asked of the running radio, as a retune is.
    fn close(mut self, now: Instant) -> Step<'m, 'id, C> {
        match self.take() {
            At::Running(running) => {
                Step::Close(CloseAsk::Begin(running), self.resume(now, AskClose(())))
            }
            at @ (At::Stopped(_)
            | At::Starting(_)
            | At::Retuning(_)
            | At::RetuneFailed(_)
            | At::Closing(_)
            | At::Asleep(_)
            | At::Waking(_)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *self.at = at;
                self.end(Err(Unreached::Interrupted), Next::Advance, now)
            }
        }
    }

    /// A waking asked of the sleeping radio. One whose run was over by then is started for nobody.
    fn wakes(mut self, now: Instant) -> Step<'m, 'id, C> {
        match self.take() {
            At::Asleep(asleep) => Step::Wake(WakeAsk::Begin(asleep), self.resume(now, AskWake(()))),
            at @ (At::Stopped(_)
            | At::Starting(_)
            | At::Running(_)
            | At::Retuning(_)
            | At::RetuneFailed(_)
            | At::Closing(_)
            | At::Waking(_)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *self.at = at;
                self.end(Err(Unreached::Interrupted), Next::Advance, now)
            }
        }
    }

    /// The port needs a stop: a start, a retune, a close or a waking is given up and its
    /// request ends; the run of a running radio or of a sleeping one is interrupted; a failed retune
    /// and a stop go on to the stop.
    fn needs_stop(self, now: Instant) -> Step<'m, 'id, C> {
        let open = matches!(self.goal, Goal::Open { .. });
        match self.at.position() {
            // A start or a retune still asked is given up and its request
            // ends; one given up already goes on to its stop.
            Position::Starting | Position::Retuning | Position::Closing | Position::Waking
                if open =>
            {
                self.end(Err(Unreached::Interrupted), Next::Advance, now)
            }
            // A running radio has no request open: an ending's stop is
            // asked in its request's step. The run is interrupted and the
            // controller told.
            Position::Running | Position::Asleep => {
                *self.goal = Goal::Service;
                Step::Interrupted(self.resume(
                    now,
                    Told {
                        next: Next::Advance,
                    },
                ))
            }
            Position::Starting | Position::Retuning | Position::Closing | Position::Waking => {
                self.advance(now)
            }
            Position::RetuneFailed | Position::Stopping | Position::Stopped | Position::Retired => {
                self.advance(now)
            }
        }
    }

    /// Take the position's right out for an ask.
    fn take(&mut self) -> At<'id> {
        let position = self.at.position();
        mem::replace(self.at, At::Out(position))
    }

    /// Towards the goal, as far as the answers allow.
    fn advance(mut self, now: Instant) -> Step<'m, 'id, C> {
        let goal = *self.goal;
        match self.take() {
            At::Running(running) => {
                // A run of the running radio is a retune, begun in its
                // request's step (`Port::retune`); it is not asked again.
                if !goal.ends() {
                    *self.at = At::Running(running);
                    self.wake()
                } else {
                    self.opened_stop(Opened::Running(running), now)
                }
            }
            At::Starting(starting) => match goal {
                Goal::Open { .. } => {
                    Step::Start(StartAsk::Going(starting), self.resume(now, AskStart(())))
                }
                // Nothing is opened yet: the start is stopped.
                Goal::None | Goal::Service => {
                    Step::Stop(StopAsk::Starting(starting), self.resume(now, AskStop(())))
                }
            },
            // A retune given up is not taken up again: only a stop leaves
            // it.
            At::Retuning(retuning) => match goal {
                Goal::Open {
                    want: Want::Run(_), ..
                } => Step::Retune(RetuneAsk::Going(retuning), self.resume(now, AskRetune(()))),
                Goal::None | Goal::Service | Goal::Open { .. } => {
                    self.opened_stop(Opened::Retuning(retuning), now)
                }
            },
            // So is a close, and a waking.
            At::Closing(closing) => match goal {
                Goal::Open {
                    want: Want::Close, ..
                } => Step::Close(CloseAsk::Going(closing), self.resume(now, AskClose(()))),
                Goal::None | Goal::Service | Goal::Open { .. } => {
                    self.opened_stop(Opened::Closing(closing), now)
                }
            },
            At::Waking(waking) => match goal {
                Goal::Open {
                    want: Want::Wake, ..
                } => Step::Wake(WakeAsk::Going(waking), self.resume(now, AskWake(()))),
                Goal::None | Goal::Service | Goal::Open { .. } => {
                    self.opened_stop(Opened::Waking(waking), now)
                }
            },
            // It sleeps until a waking is asked, in that request's step.
            At::Asleep(asleep) => {
                if goal.ends() {
                    self.opened_stop(Opened::Asleep(asleep), now)
                } else {
                    *self.at = At::Asleep(asleep);
                    self.wake()
                }
            }
            // Only a stop leaves a failed retune, whatever the goal.
            At::RetuneFailed(failed) => self.opened_stop(Opened::RetuneFailed(failed), now),
            At::Stopping(stopping) => {
                Step::Stop(StopAsk::Going(stopping), self.resume(now, AskStop(())))
            }
            At::Stopped(stopped) => {
                *self.at = At::Stopped(stopped);
                self.toward(now)
            }
            At::Retired(retired) => {
                *self.at = At::Retired(retired);
                // A release is decided at a step's beginning
                // (`Machine::step`); anything else waits.
                self.wake()
            }
            At::Out(position) => {
                *self.at = At::Out(position);
                self.wake()
            }
        }
    }

    /// An opened radio leaves its position, its right taken out: the data
    /// stops first and answers at once with what it gave back of the
    /// port's opening, which the radio's stop takes in the same step.
    fn opened_stop(self, opened: Opened<'id>, now: Instant) -> Step<'m, 'id, C> {
        Step::StopData(self.resume(now, AskStopData { opened }))
    }

    /// A stopped radio towards the goal.
    fn toward(mut self, now: Instant) -> Step<'m, 'id, C> {
        match *self.goal {
            Goal::None => self.wake(),
            Goal::Open {
                want: Want::Run(channel),
                ..
            } => match self.take() {
                At::Stopped(stopped) => Step::Start(
                    StartAsk::Begin(stopped, channel),
                    self.resume(now, AskStart(())),
                ),
                at @ (At::Starting(_)
                | At::Running(_)
                | At::Retuning(_)
                | At::RetuneFailed(_)
                | At::Closing(_)
                | At::Asleep(_)
                | At::Waking(_)
                | At::Stopping(_)
                | At::Retired(_)
                | At::Out(_)) => {
                    *self.at = at;
                    self.wake()
                }
            },
            // The run that was to sleep or to wake is over.
            Goal::Open {
                want: Want::Close | Want::Wake,
                ..
            } => self.end(Err(Unreached::Interrupted), Next::Wake, now),
            // The stop the port asked for is done; the controller, told at
            // its beginning, says what comes next.
            Goal::Service => {
                *self.goal = Goal::None;
                self.wake()
            }
            Goal::Open {
                want: Want::Halt, ..
            } => self.end(Ok(End::Halted), Next::Wake, now),
            Goal::Open {
                want: Want::Release(_),
                ..
            } => {
                if *self.tokens == Tokens::HeldReleasing {
                    *self.tokens = Tokens::Asked;
                    Step::Tell(
                        Tell::EndTokens(Order { brand: PhantomData }),
                        self.resume(
                            now,
                            Told {
                                next: Next::Retirement,
                            },
                        ),
                    )
                } else {
                    self.retirement(now)
                }
            }
        }
    }

    /// The retirement of a stopped radio, asked only with the tokens ended
    /// and the memory whole.
    fn retirement(self, now: Instant) -> Step<'m, 'id, C> {
        if *self.tokens != Tokens::Ended {
            return self.wake();
        }
        Step::MemoryHome(self.resume(now, AskMemory(())))
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskStart> {
    /// The port's answer to the start: a confirmed one ends the request at once, as a retune does,
    /// and its end alone says that the radio runs; a failed one ends it with its cause.
    pub fn answer(self, answer: Result<StartPoll<'id>, StartFailed<'id>>) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        match answer {
            Ok(StartPoll::Running(running)) => {
                *port.at = At::Running(running);
                port.end_started(now)
            }
            Ok(StartPoll::Pending(starting)) => {
                *port.at = At::Starting(starting);
                port.wake()
            }
            Err(StartFailed { stopped, cause }) => {
                *port.at = At::Stopped(stopped);
                port.end(Err(Unreached::StartFailed(cause)), Next::Wake, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskRetune> {
    /// The port's answer to the retune: the data stays as it is. A
    /// confirmed retune ends the request; a failed one ends it too and goes
    /// on to the stop.
    pub fn answer(self, answer: Result<RetunePoll<'id>, RetuneFailure<'id>>) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        match answer {
            Ok(RetunePoll::Running(running)) => {
                *port.at = At::Running(running);
                port.end_started(now)
            }
            Ok(RetunePoll::Pending(retuning)) => {
                *port.at = At::Retuning(retuning);
                port.wake()
            }
            Err(RetuneFailure { failed, cause }) => {
                *port.at = At::RetuneFailed(failed);
                port.end(Err(Unreached::RetuneFailed(cause)), Next::Advance, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskClose> {
    /// The port's answer to the close, as [`Resume::answer`] of a retune's.
    pub fn answer(self, answer: Result<ClosePoll<'id>, RetuneFailure<'id>>) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        match answer {
            Ok(ClosePoll::Asleep(asleep)) => {
                *port.at = At::Asleep(asleep);
                port.end_asleep(now)
            }
            Ok(ClosePoll::Pending(closing)) => {
                *port.at = At::Closing(closing);
                port.wake()
            }
            Err(RetuneFailure { failed, cause }) => {
                *port.at = At::RetuneFailed(failed);
                port.end(Err(Unreached::RetuneFailed(cause)), Next::Advance, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskWake> {
    /// The port's answer to the waking, as [`Resume::answer`] of a retune's: its end lends the proof again.
    pub fn answer(self, answer: Result<WakePoll<'id>, RetuneFailure<'id>>) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        match answer {
            Ok(WakePoll::Running(running)) => {
                *port.at = At::Running(running);
                port.end_started(now)
            }
            Ok(WakePoll::Pending(waking)) => {
                *port.at = At::Waking(waking);
                port.wake()
            }
            Err(RetuneFailure { failed, cause }) => {
                *port.at = At::RetuneFailed(failed);
                port.end(Err(Unreached::RetuneFailed(cause)), Next::Advance, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskStop> {
    /// The stop's right, lent for the port's stop.
    pub fn right(&mut self) -> &mut StopRight<'id> {
        &mut *self.port.right
    }

    /// The port's answer to the stop: an end lends its `Stopped` to the
    /// data's places first.
    pub fn answer(self, answer: StopPoll<'id>) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        match answer {
            StopPoll::Pending(stopping) => {
                *port.at = At::Stopping(stopping);
                port.wake()
            }
            StopPoll::Stopped(stopped) => {
                *port.at = At::Out(Position::Stopped);
                Step::PlacesRest(port.resume(now, AskRest { stopped }))
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskStopData<'id>> {
    /// The data plane's answer, at once: the radio's stop is asked in this
    /// step.
    pub fn answer(self) -> Step<'m, 'id, C> {
        let Self {
            port,
            now,
            kind: AskStopData { opened },
        } = self;
        let ask = match opened {
            Opened::Running(running) => StopAsk::Running(running),
            Opened::Retuning(retuning) => StopAsk::Retuning(retuning),
            Opened::RetuneFailed(failed) => StopAsk::RetuneFailed(failed),
            Opened::Closing(closing) => StopAsk::Closing(closing),
            Opened::Asleep(asleep) => StopAsk::Asleep(asleep),
            Opened::Waking(waking) => StopAsk::Waking(waking),
        };
        Step::Stop(ask, port.resume(now, AskStop(())))
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskRest<'id>> {
    /// The radio's `Stopped`, lent to the data's places for their rest.
    pub const fn stopped(&self) -> &Stopped<'id> {
        &self.kind.stopped
    }

    /// The places rest: the stopped radio goes on towards the goal.
    pub fn go(self) -> Step<'m, 'id, C> {
        let Self {
            port,
            now,
            kind: AskRest { stopped },
        } = self;
        *port.at = At::Stopped(stopped);
        port.toward(now)
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskMemory> {
    /// The memory is not whole yet; the port's facts or the binding wake.
    pub fn pending(self) -> Step<'m, 'id, C> {
        let Self { port, now, .. } = self;
        if *port.waiting == Waited::Memory {
            port.wake()
        } else {
            *port.waiting = Waited::Memory;
            Step::Held(port.resume(now, Said(())))
        }
    }

    /// The network's units are home: the retirement is asked.
    pub fn home(self, units: UnitsHome<'id>) -> Step<'m, 'id, C> {
        let Self { mut port, now, .. } = self;
        if *port.waiting == Waited::Memory {
            *port.waiting = Waited::Nothing;
        }
        match port.take() {
            At::Stopped(stopped) => Step::Retire(stopped, units, port.resume(now, AskRetire(()))),
            other @ (At::Starting(_)
            | At::Running(_)
            | At::Retuning(_)
            | At::RetuneFailed(_)
            | At::Closing(_)
            | At::Asleep(_)
            | At::Waking(_)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *port.at = other;
                port.wake()
            }
        }
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, AskRetire> {
    /// The port's answer to the retirement: the retired installation goes
    /// on from the next step's beginning, in the next round.
    pub fn answer(self, retired: Retired<'id>) -> Step<'m, 'id, C> {
        let Self { port, .. } = self;
        *port.at = At::Retired(retired);
        Step::Rest(Rest::Round)
    }
}

impl<'m, 'id, C: Copy> Releasing<'m, 'id, C> {
    /// The port released: the end of the port, and of the stop's right.
    pub fn answer(self, released: Released<'id>) -> Step<'m, 'id, C> {
        let Self { machine } = self;
        machine.life = Life::Released;
        machine.goal = Goal::None;
        Step::Released(Ended::Released(released), Rest::Wake(None))
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, Told> {
    /// The proof that the radio runs, as [`Machine::live`]: a start's end has it in its step, and an
    /// interruption has none.
    pub const fn live(&self, _permit: &LiveRuns<'id>) -> Option<&Running<'id>> {
        self.port.live()
    }

    /// The message is passed on: the step goes on.
    pub fn go(self) -> Step<'m, 'id, C> {
        let Self {
            port,
            now,
            kind: Told { next },
        } = self;
        port.go(next, now)
    }
}

impl<'m, 'id, C: Copy> Resume<'m, 'id, C, Said> {
    /// What is waited for.
    pub const fn waiting(&self) -> Waited {
        *self.port.waiting
    }

    /// The status is said: the step rests.
    pub fn go(self) -> Step<'m, 'id, C> {
        self.port.wake()
    }
}
