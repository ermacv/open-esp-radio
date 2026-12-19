#![no_std]
#![forbid(unsafe_code)]
#![deny(
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::struct_excessive_bools,
    clippy::fn_params_excessive_bools,
    clippy::wildcard_enum_match_arm
)]
#![cfg_attr(
    test,
    allow(
        clippy::let_underscore_must_use,
        clippy::let_underscore_untyped,
        clippy::wildcard_enum_match_arm,
        clippy::type_complexity,
        clippy::else_if_without_else,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::iter_over_hash_type,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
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
//! A controller asks from its [`Permit`], which only the machine makes (one
//! at its placement, one at each end but a release's), typed by the radio's
//! position: a run of a running radio, a retune without the installation's
//! closed gate, a request while another is open, a run, a retune or a halt
//! after a release's request, and a request after a release cannot be
//! written, the machine refuses nothing, and each request
//! is closed by exactly one [`Ended`].
//!
//! The port's one indication, "the port needs a stop" ([`Input::NeedsStop`]),
//! is answered by the stop the machine has: a start or a retune in progress
//! is given up and its request ends; a running radio's run is interrupted,
//! the controller is told, the data stops and then the radio.

#[cfg(test)]
mod tests;

use core::marker::PhantomData;
use core::mem::{self, MaybeUninit};

use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::GateClosed;
use oer_protocols_ieee80211_contracts_port::life::{
    MemoryWhole, Retired, RetuneFailed, RetuneFailure, RetunePoll, Retuning, Running, StartFailed,
    StartFailure, StartPoll, Starting, StopPoll, StopRight, Stopped, Stopping,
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

/// The controller's right to ask anything of a running radio: a retune, a
/// halt, a release.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub struct LiveRunning<'id> {
    brand: Brand<'id>,
}

/// The controller's right to ask anything: its installation's tokens are
/// held. Typed by the radio's position when it was made.
#[must_use = "a permit is the controller's only way to ask"]
#[derive(Debug)]
pub enum Live<'id> {
    /// The radio is not running.
    Stopped(LiveStopped<'id>),
    /// The radio runs.
    Running(LiveRunning<'id>),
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
enum Aim<'id, C> {
    Run(C),
    /// A retune, under the closed gate it is given.
    Retune(C, GateClosed<'id>),
    Halt,
    Release(Network),
}

/// One request of the controller, made from its permit, with a deadline of
/// its choice or none.
#[must_use = "a request holds the controller's permit"]
#[derive(Debug)]
pub struct Request<'id, C> {
    aim: Aim<'id, C>,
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

    /// The running radio moved to `channel`, asked under the transmit gate
    /// of this installation the caller closed and gives: the data stays as
    /// it is, and nothing is told to the data plane. The gate comes back
    /// ([`Tell::Gate`]) before a confirmed retune's end, or with the stop
    /// that a failed or given-up retune leads to.
    pub const fn retune(
        permit: LiveRunning<'id>,
        channel: C,
        gate: GateClosed<'id>,
        deadline: Option<Instant>,
    ) -> Self {
        let LiveRunning { brand } = permit;
        Self {
            aim: Aim::Retune(channel, gate),
            deadline,
            brand,
        }
    }

    /// The radio stopped and the data home; the installation kept.
    pub const fn halt(permit: Live<'id>, deadline: Option<Instant>) -> Self {
        Self {
            aim: Aim::Halt,
            deadline,
            brand: live_brand(permit),
        }
    }

    /// The port without an installation, the network staying or stopping.
    pub const fn release(permit: Permit<'id>, network: Network, deadline: Option<Instant>) -> Self {
        let brand = match permit {
            Permit::Live(live) => live_brand(live),
            Permit::Spent(Spent { brand }) => brand,
        };
        Self {
            aim: Aim::Release(network),
            deadline,
            brand,
        }
    }
}

const fn live_brand(permit: Live<'_>) -> Brand<'_> {
    match permit {
        Live::Stopped(LiveStopped { brand }) | Live::Running(LiveRunning { brand }) => brand,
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
    /// The memory the network holds, its receive units and its transmit
    /// buffers, which a retirement waits for.
    Memory,
}

/// What a request reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// The radio runs on the channel asked.
    Started,
    /// The radio is stopped and the data's places rest.
    Halted,
}

/// Why a request did not reach what it asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreached {
    /// The start or the retune failed, and the radio is stopped.
    StartRefused(StartFailure),
    /// The port needed a stop: the start or the retune is given up.
    StartInterrupted,
    /// The deadline passed, while the machine waited for this.
    Deadline(Waited),
}

/// The one end of the open request.
#[derive(Debug)]
pub enum Ended<'id> {
    /// The request ended, and the permit it returns.
    Request(Result<End, Unreached>, Permit<'id>),
    /// The port is released: the end of the port, and of the stop's right.
    /// It returns no permit.
    Released,
}

/// A message to another party; it has no answer.
#[derive(Debug)]
pub enum Tell<'id, O> {
    /// To the controller: end your tokens of this installation.
    EndTokens(Order<'id>),
    /// To the network: stop.
    StopNetwork,
    /// To this port's binding: end. It stops sending down, gives every
    /// transmit buffer it holds up and the receive units it holds back;
    /// the retirement waits for both. Told at each release's request of
    /// an installation not yet retired, after [`Self::StopNetwork`] when
    /// the network stops.
    EndBinding,
    /// To the data plane: the data flows, with the port's opening.
    DataFlows(O),
    /// To the controller: its closed gate back, from a retune.
    Gate(GateClosed<'id>),
}

/// What comes after a step that rests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    /// An input, or the wake of whoever answered "not yet", or a turn at
    /// the request's deadline.
    Wake(Option<Instant>),
    /// A turn in the pump's next bounded round: the port moved, and the
    /// pass is made again.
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

/// A retune the port is asked: begun from the running radio under the
/// closed gate the request gave ([`Resume::gate`] lends it), or polled.
#[derive(Debug)]
pub enum RetuneAsk<'id, C> {
    /// Begin it on the channel.
    Begin(Running<'id>, C),
    /// The retune in progress, asked again.
    Going(Retuning<'id>),
}

/// A stop the port is asked: begun from a start in progress or an opened
/// radio, or polled. An opened radio's stop carries `K`, what the data's
/// stop gave back; a retune's carries the closed gate its request gave,
/// for the controller.
#[derive(Debug)]
pub enum StopAsk<'id, K> {
    /// Begin the stop of a start in progress.
    Starting(Starting<'id>),
    /// Begin the stop of a running radio.
    Running(Running<'id>, K),
    /// Begin the stop of a retune in progress.
    Retuning(Retuning<'id>, K, GateClosed<'id>),
    /// Begin the stop of a failed retune.
    RetuneFailed(RetuneFailed<'id>, K, GateClosed<'id>),
    /// The stop in progress, asked again.
    Going(Stopping<'id>),
}

/// A step of the machine: one thing asked, told or said, or its rest.
#[must_use = "a step goes on only through its resume"]
pub enum Step<'m, 'id, C, O, K> {
    /// Ask the port's start.
    Start(StartAsk<'id, C>, Resume<'m, 'id, C, O, K, AskStart>),
    /// Ask the port's retune.
    Retune(RetuneAsk<'id, C>, Resume<'m, 'id, C, O, K, AskRetune<'id>>),
    /// Ask the port's stop, with the stop's right [`Resume::right`] lends.
    Stop(StopAsk<'id, K>, Resume<'m, 'id, C, O, K, AskStop>),
    /// Ask the data plane to stop the data: it answers at once with what
    /// it gave back of the port's opening, which the radio's stop then
    /// takes in the same step.
    StopData(Resume<'m, 'id, C, O, K, AskStopData<'id>>),
    /// Lend the radio's `Stopped` ([`Resume::stopped`]) to the data's
    /// places, each of which writes its rest: once at each stop's end.
    PlacesRest(Resume<'m, 'id, C, O, K, AskRest<'id>>),
    /// Ask whether the memory is whole: the port whether the network's
    /// receive units are home, the binding whether every transmit buffer
    /// came up.
    MemoryHome(Resume<'m, 'id, C, O, K, AskMemory>),
    /// Retire the installation.
    Retire(
        Stopped<'id>,
        MemoryWhole<'id>,
        Resume<'m, 'id, C, O, K, AskRetire>,
    ),
    /// Release the port: it takes the stop's right too.
    Release(Retired<'id>, StopRight<'id>, Releasing<'m, 'id, C, O, K>),
    /// The release's end: the end of the port, and of the stop's right. It
    /// returns no permit, and the step rests.
    Released(Ended<'id>, Rest),
    /// Pass this on to its party, and go on.
    Tell(Tell<'id, O>, Resume<'m, 'id, C, O, K, Told>),
    /// The one end of the open request: to the controller, and go on.
    Ended(Ended<'id>, Resume<'m, 'id, C, O, K, Told>),
    /// To the controller: the run is interrupted, and go on.
    Interrupted(Resume<'m, 'id, C, O, K, Told>),
    /// What is waited for changed: [`Resume::waiting`] reads it.
    Held(Resume<'m, 'id, C, O, K, Said>),
    /// The step is over, and what comes next.
    Rest(Rest),
}

/// The port that holds an installation, held until the ask `K` is answered
/// or the message passed.
#[must_use = "a step goes on only through its resume"]
pub struct Resume<'m, 'id, C, O, K, A> {
    port: Port<'m, 'id, C, O, K>,
    now: Instant,
    kind: A,
}

/// The whole machine, held while its release is asked.
#[must_use = "a step goes on only through its resume"]
pub struct Releasing<'m, 'id, C, O, K> {
    machine: &'m mut Machine<'id, C, O, K>,
}

/// A start is asked.
pub struct AskStart(());

/// A retune is asked: the closed gate waits with it.
pub struct AskRetune<'id> {
    gate: GateClosed<'id>,
}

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
pub struct Machine<'id, C, O, K> {
    life: Life<'id>,
    goal: Goal<C>,
    waiting: Waited,
    /// The port's opening passes through a step to the data
    /// ([`Tell::DataFlows`]), and what the data's stop gives back of it
    /// through a step to the radio's stop; the machine holds neither.
    opened: PhantomData<fn() -> (O, K)>,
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
    Retuning(Retuning<'id>, GateClosed<'id>),
    RetuneFailed(RetuneFailed<'id>, GateClosed<'id>),
}

/// The radio's position, each holding the right its name says; a retune
/// holds the closed gate its request gave.
enum At<'id> {
    Stopped(Stopped<'id>),
    Starting(Starting<'id>),
    Running(Running<'id>),
    Retuning(Retuning<'id>, GateClosed<'id>),
    RetuneFailed(RetuneFailed<'id>, GateClosed<'id>),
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
    Stopping,
    Retired,
}

impl At<'_> {
    const fn position(&self) -> Position {
        match self {
            Self::Stopped(_) => Position::Stopped,
            Self::Starting(_) => Position::Starting,
            Self::Running(_) => Position::Running,
            Self::Retuning(..) => Position::Retuning,
            Self::RetuneFailed(..) => Position::RetuneFailed,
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
                want: Want::Run(_), ..
            } => false,
        }
    }
}

/// What the open request wants.
#[derive(Clone, Copy, Debug)]
enum Want<C> {
    Run(C),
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    /// Towards the goal.
    Advance,
    /// The step rests with a wake.
    Wake,
    /// The start's end, after the data was told it flows.
    EndStarted,
    /// The stopped installation's release, after its tokens were asked.
    Retirement,
    /// The binding's end, after the network was told to stop.
    EndBinding,
}

impl<'id, C: Copy, O, K> Machine<'id, C, O, K> {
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
            opened: PhantomData,
        });
        (machine, LiveStopped { brand: PhantomData })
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
    pub fn step<'s>(&'s mut self, input: Input<'id, C>, now: Instant) -> Step<'s, 'id, C, O, K> {
        if self.release_due(&input, now) {
            self.prepare_release(input);
            return self.release();
        }
        let Self {
            life,
            goal,
            waiting,
            opened,
        } = self;
        match life {
            Life::Port { right, at, tokens } => Port {
                right,
                at,
                tokens,
                goal,
                waiting,
                opened: *opened,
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
    fn release(&mut self) -> Step<'_, 'id, C, O, K> {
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
struct Port<'m, 'id, C, O, K> {
    right: &'m mut StopRight<'id>,
    at: &'m mut At<'id>,
    tokens: &'m mut Tokens,
    goal: &'m mut Goal<C>,
    waiting: &'m mut Waited,
    opened: PhantomData<fn() -> (O, K)>,
}

impl<'m, 'id, C: Copy, O, K> Port<'m, 'id, C, O, K> {
    fn resume<A>(self, now: Instant, kind: A) -> Resume<'m, 'id, C, O, K, A> {
        Resume {
            port: self,
            now,
            kind,
        }
    }

    fn wake(&self) -> Step<'m, 'id, C, O, K> {
        Step::Rest(Rest::Wake(self.goal.deadline()))
    }

    /// The permit an end returns: what may be asked next.
    const fn permit(&self) -> Permit<'id> {
        match (*self.tokens, self.at.position()) {
            (Tokens::Held, Position::Running) => {
                Permit::Live(Live::Running(LiveRunning { brand: PhantomData }))
            }
            (
                Tokens::Held,
                Position::Stopped
                | Position::Starting
                | Position::Retuning
                | Position::RetuneFailed
                | Position::Stopping,
            ) => Permit::Live(Live::Stopped(LiveStopped { brand: PhantomData })),
            (Tokens::Held, Position::Retired)
            | (Tokens::HeldReleasing | Tokens::Asked | Tokens::Ended, _) => {
                Permit::Spent(Spent { brand: PhantomData })
            }
        }
    }

    /// The open request ends.
    fn end(
        self,
        result: Result<End, Unreached>,
        next: Next,
        now: Instant,
    ) -> Step<'m, 'id, C, O, K> {
        *self.goal = Goal::None;
        let permit = self.permit();
        Step::Ended(
            Ended::Request(result, permit),
            self.resume(now, Told { next }),
        )
    }

    fn go(self, next: Next, now: Instant) -> Step<'m, 'id, C, O, K> {
        match next {
            Next::Advance => self.advance(now),
            Next::Wake => self.wake(),
            Next::EndStarted => self.end(Ok(End::Started), Next::Wake, now),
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

    fn step(self, input: Input<'id, C>, now: Instant) -> Step<'m, 'id, C, O, K> {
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

    fn request(self, request: Request<'id, C>, now: Instant) -> Step<'m, 'id, C, O, K> {
        let Request {
            aim,
            deadline,
            brand: _,
        } = request;
        let want = match &aim {
            Aim::Run(channel) | Aim::Retune(channel, _) => Want::Run(*channel),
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
            | At::Retuning(..)
            | At::RetuneFailed(..)
            | At::Stopping(_)
            | At::Out(_) => Next::EndBinding,
        };
        match aim {
            Aim::Release(Network::Stops) => {
                Step::Tell(Tell::StopNetwork, self.resume(now, Told { next: binding }))
            }
            Aim::Release(Network::Stays) => self.go(binding, now),
            Aim::Retune(channel, gate) => self.retune(channel, gate, now),
            Aim::Run(_) | Aim::Halt => self.advance(now),
        }
    }

    /// A retune asked of the running radio: begun in the request's step,
    /// under the gate it gave. A radio that no longer runs gives the gate
    /// back at once and goes towards the run.
    fn retune(mut self, channel: C, gate: GateClosed<'id>, now: Instant) -> Step<'m, 'id, C, O, K> {
        match self.take() {
            At::Running(running) => Step::Retune(
                RetuneAsk::Begin(running, channel),
                self.resume(now, AskRetune { gate }),
            ),
            at @ (At::Stopped(_)
            | At::Starting(_)
            | At::Retuning(..)
            | At::RetuneFailed(..)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *self.at = at;
                Step::Tell(
                    Tell::Gate(gate),
                    self.resume(
                        now,
                        Told {
                            next: Next::Advance,
                        },
                    ),
                )
            }
        }
    }

    /// The port needs a stop: a start or a retune is given up and its
    /// request ends; a running radio's run is interrupted; a failed retune
    /// and a stop go on to the stop.
    fn needs_stop(self, now: Instant) -> Step<'m, 'id, C, O, K> {
        let open = matches!(self.goal, Goal::Open { .. });
        match self.at.position() {
            // A start or a retune still asked is given up and its request
            // ends; one given up already goes on to its stop.
            Position::Starting | Position::Retuning if open => {
                self.end(Err(Unreached::StartInterrupted), Next::Advance, now)
            }
            // A running radio has no request open: an ending's stop is
            // asked in its request's step. The run is interrupted and the
            // controller told.
            Position::Running => {
                *self.goal = Goal::Service;
                Step::Interrupted(self.resume(
                    now,
                    Told {
                        next: Next::Advance,
                    },
                ))
            }
            Position::Starting | Position::Retuning => self.advance(now),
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
    fn advance(mut self, now: Instant) -> Step<'m, 'id, C, O, K> {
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
            At::Retuning(retuning, gate) => match goal {
                Goal::Open {
                    want: Want::Run(_), ..
                } => Step::Retune(
                    RetuneAsk::Going(retuning),
                    self.resume(now, AskRetune { gate }),
                ),
                Goal::None | Goal::Service | Goal::Open { .. } => {
                    self.opened_stop(Opened::Retuning(retuning, gate), now)
                }
            },
            // Only a stop leaves a failed retune, whatever the goal.
            At::RetuneFailed(failed, gate) => {
                self.opened_stop(Opened::RetuneFailed(failed, gate), now)
            }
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
    fn opened_stop(self, opened: Opened<'id>, now: Instant) -> Step<'m, 'id, C, O, K> {
        Step::StopData(self.resume(now, AskStopData { opened }))
    }

    /// A stopped radio towards the goal.
    fn toward(mut self, now: Instant) -> Step<'m, 'id, C, O, K> {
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
                | At::Retuning(..)
                | At::RetuneFailed(..)
                | At::Stopping(_)
                | At::Retired(_)
                | At::Out(_)) => {
                    *self.at = at;
                    self.wake()
                }
            },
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
    fn retirement(self, now: Instant) -> Step<'m, 'id, C, O, K> {
        if *self.tokens != Tokens::Ended {
            return self.wake();
        }
        Step::MemoryHome(self.resume(now, AskMemory(())))
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskStart> {
    /// The port's answer to the start: a running radio's opening goes to
    /// the data; a failed start ends the request with its cause.
    pub fn answer(
        self,
        answer: Result<StartPoll<'id, O>, StartFailed<'id>>,
    ) -> Step<'m, 'id, C, O, K> {
        let Self { port, now, .. } = self;
        match answer {
            Ok(StartPoll::Running(running, opened)) => {
                *port.at = At::Running(running);
                *port.goal = Goal::None;
                Step::Tell(
                    Tell::DataFlows(opened),
                    port.resume(
                        now,
                        Told {
                            next: Next::EndStarted,
                        },
                    ),
                )
            }
            Ok(StartPoll::Pending(starting)) => {
                *port.at = At::Starting(starting);
                port.wake()
            }
            Err(StartFailed { stopped, cause }) => {
                *port.at = At::Stopped(stopped);
                port.end(Err(Unreached::StartRefused(cause)), Next::Wake, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskRetune<'id>> {
    /// The closed gate the request gave, lent for the port's retune.
    pub const fn gate(&self) -> &GateClosed<'id> {
        &self.kind.gate
    }

    /// The port's answer to the retune: the data stays as it is. A
    /// confirmed retune gives the gate back, then ends the request; a
    /// failed one waits for the stop, which gives it back.
    pub fn answer(
        self,
        answer: Result<RetunePoll<'id>, RetuneFailure<'id>>,
    ) -> Step<'m, 'id, C, O, K> {
        let Self {
            port,
            now,
            kind: AskRetune { gate },
        } = self;
        match answer {
            Ok(RetunePoll::Running(running)) => {
                *port.at = At::Running(running);
                Step::Tell(
                    Tell::Gate(gate),
                    port.resume(
                        now,
                        Told {
                            next: Next::EndStarted,
                        },
                    ),
                )
            }
            Ok(RetunePoll::Pending(retuning)) => {
                *port.at = At::Retuning(retuning, gate);
                port.wake()
            }
            Err(RetuneFailure { failed, cause }) => {
                *port.at = At::RetuneFailed(failed, gate);
                port.end(Err(Unreached::StartRefused(cause)), Next::Advance, now)
            }
        }
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskStop> {
    /// The stop's right, lent for the port's stop.
    pub fn right(&mut self) -> &mut StopRight<'id> {
        &mut *self.port.right
    }

    /// The port's answer to the stop: an end lends its `Stopped` to the
    /// data's places first.
    pub fn answer(self, answer: StopPoll<'id>) -> Step<'m, 'id, C, O, K> {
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

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskStopData<'id>> {
    /// The data plane's answer, at once: what it gave back of the port's
    /// opening, which the radio's stop takes, asked in this step; a
    /// retune's closed gate goes back with that stop.
    pub fn answer(self, closing: K) -> Step<'m, 'id, C, O, K> {
        let Self {
            port,
            now,
            kind: AskStopData { opened },
        } = self;
        let ask = match opened {
            Opened::Running(running) => StopAsk::Running(running, closing),
            Opened::Retuning(retuning, gate) => StopAsk::Retuning(retuning, closing, gate),
            Opened::RetuneFailed(failed, gate) => StopAsk::RetuneFailed(failed, closing, gate),
        };
        Step::Stop(ask, port.resume(now, AskStop(())))
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskRest<'id>> {
    /// The radio's `Stopped`, lent to the data's places for their rest.
    pub const fn stopped(&self) -> &Stopped<'id> {
        &self.kind.stopped
    }

    /// The places rest: the stopped radio goes on towards the goal.
    pub fn go(self) -> Step<'m, 'id, C, O, K> {
        let Self {
            port,
            now,
            kind: AskRest { stopped },
        } = self;
        *port.at = At::Stopped(stopped);
        port.toward(now)
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskMemory> {
    /// The memory is not whole yet; the port's facts or the binding wake.
    pub fn pending(self) -> Step<'m, 'id, C, O, K> {
        let Self { port, now, .. } = self;
        if *port.waiting == Waited::Memory {
            port.wake()
        } else {
            *port.waiting = Waited::Memory;
            Step::Held(port.resume(now, Said(())))
        }
    }

    /// The memory is whole: the retirement is asked.
    pub fn home(self, memory: MemoryWhole<'id>) -> Step<'m, 'id, C, O, K> {
        let Self { mut port, now, .. } = self;
        if *port.waiting == Waited::Memory {
            *port.waiting = Waited::Nothing;
        }
        match port.take() {
            At::Stopped(stopped) => Step::Retire(stopped, memory, port.resume(now, AskRetire(()))),
            other @ (At::Starting(_)
            | At::Running(_)
            | At::Retuning(..)
            | At::RetuneFailed(..)
            | At::Stopping(_)
            | At::Retired(_)
            | At::Out(_)) => {
                *port.at = other;
                port.wake()
            }
        }
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, AskRetire> {
    /// The port's answer to the retirement: the retired installation goes
    /// on from the next step's beginning, in the next round.
    pub fn answer(self, retired: Retired<'id>) -> Step<'m, 'id, C, O, K> {
        let Self { port, .. } = self;
        *port.at = At::Retired(retired);
        Step::Rest(Rest::Round)
    }
}

impl<'m, 'id, C: Copy, O, K> Releasing<'m, 'id, C, O, K> {
    /// The port released: the end of the port, and of the stop's right.
    pub fn answer(self) -> Step<'m, 'id, C, O, K> {
        let Self { machine } = self;
        machine.life = Life::Released;
        machine.goal = Goal::None;
        Step::Released(Ended::Released, Rest::Wake(None))
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, Told> {
    /// The message is passed on: the step goes on.
    pub fn go(self) -> Step<'m, 'id, C, O, K> {
        let Self {
            port,
            now,
            kind: Told { next },
        } = self;
        port.go(next, now)
    }
}

impl<'m, 'id, C: Copy, O, K> Resume<'m, 'id, C, O, K, Said> {
    /// What is waited for.
    pub const fn waiting(&self) -> Waited {
        *self.port.waiting
    }

    /// The status is said: the step rests.
    pub fn go(self) -> Step<'m, 'id, C, O, K> {
        self.port.wake()
    }
}
