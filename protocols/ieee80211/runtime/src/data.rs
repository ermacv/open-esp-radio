//! The data half of the radio's pump: what came is read once, each section of the data engine
//! that has work is called, and no other.
//!
//! A pass is [`wait`], then [`turn`]:
//!
//! ```text
//! loop {
//!     let came = wait(engine, port, network, owed, timer).await;
//!     if came.port.needs_stop.is_raised() {
//!         let carried = drive(machine, Input::NeedsStop, ..);
//!         owed = owed.and(carried.data);
//!     }
//!     owed = turn(engine, owed, came, &mut lent);
//!     let carried = drive(machine, Input::Turn, ..);
//!     owed = owed.and(carried.data);
//! }
//! ```
//!
//! **The installation machine has its turn in every pass while it waits.** Its wakes are no
//! signals and nothing stands for them, so a pass without it would lose one. A start,
//! a move or a stop that answered "not yet" wakes the task when it may go on, and no fact says
//! so: the wait ends at every wake, and the machine asks again. The indication goes to it before
//! [`turn`], since from there the port's facts are of a radio that stops; a machine that waits is
//! turned after it, since a release ends by a buffer that the turn takes. The deadline of its
//! request ([`Carried::until`](crate::installation::Carried::until)) is its caller's, beside the wait.
//!
//! **The order of a turn**: what the port ended, what it received or the network has room for,
//! then the engine's deadline; then what the network has to send. A receive round reads the ring
//! before it judges a time, so nothing is given up while what would have saved it lies there.
//!
//! **One source ready calls one section.** A wake that runs every section costs each the
//! others' time, and one waker does not say what woke it: so each source is asked, and says by
//! its own state whether it has something. A pass in which nothing came calls none.
//!
//! **Nothing is kept between two passes** but the engine's own word that a round is owed. Each
//! signal is a level: it stands until its section took what it says. So [`wait`] may be let
//! go for something else that came, and no signal is lost with it. And each has a section that
//! takes it, so none stands for good and keeps the task from waiting: its level's CPU is the
//! application's while it waits.
//!
//! **What [`wait`] answers is what the pass behind it is over**: the sources are not asked twice. Each fact in it stands
//! until its section took it, whoever asks meanwhile: `tx` until a settlement finds no ended chain, `rx` until a
//! round took what lies there, `needs_stop` until the stop is asked, `sends` until an intake took the network's word and its
//! answers, `receives` until a receive round begins. What comes behind the answer is in none of them, and the
//! next [`wait`] asks each source before it waits, so it is late by one pass and not lost.

use core::future::{pending, poll_fn};
use core::task::{Context, Poll};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{Facts, PortWake, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{
    Engine, Parts, Reading, Rest, Surrounds, Turn,
};
use oer_protocols_ieee80211_core_datapath::record::EnginePort;

/// What the network has for the engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NetworkReady {
    /// It raised that something waits to be sent, or it answered a grant.
    pub sends: Signal,
    /// It takes received frames again: its room grew since an answer behind which it was given
    /// nothing ([`Receives::round_begins`]). That a lent unit came home is not said here: where
    /// somebody waits for it, it is the port's receive fact.
    ///
    /// [`Receives::round_begins`]: oer_protocols_ieee80211_core_datapath::network::Receives::round_begins
    pub receives: Signal,
}

/// What wakes the data's level task for the network.
pub trait NetworkWake {
    /// What the network has now; a signal not raised registers the waker. Each stands
    /// until the engine took what it says: `sends` by an intake ([`Sends::raised`],
    /// [`Sends::answer`]), `receives` by the next receive round ([`Receives::round_begins`]).
    ///
    /// [`Sends::raised`]: oer_protocols_ieee80211_core_datapath::network::Sends::raised
    /// [`Sends::answer`]: oer_protocols_ieee80211_core_datapath::network::Sends::answer
    /// [`Receives::round_begins`]: oer_protocols_ieee80211_core_datapath::network::Receives::round_begins
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady;
}

/// What came: each source asked once.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Came {
    /// The port's facts. That it needs a stop is no work of the data: the caller gives it to
    /// the installation machine.
    pub port: Facts,
    pub network: NetworkReady,
    pub clock: Clock,
}

/// What is known of the engine's deadline ([`Engine::deadline`]) as a pass begins. What the pass does before it reads this
/// may move the deadline: a later one costs a section that finds nothing due, and a nearer one is the next [`wait`]'s.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Clock {
    /// Nobody asked: something had come before a wait for it.
    #[default]
    NotAsked,
    /// The wait was for it, or for no time, and it had not come as the sources were asked.
    Ahead,
    /// It had come.
    Came,
}

impl Clock {
    /// What `deadline` is at `now`.
    #[optimize(speed)] fn of(deadline: Option<Instant>, now: Instant) -> Self {
        if deadline.is_some_and(|at| at <= now) {
            Self::Came
        } else {
            Self::Ahead
        }
    }
}

impl Came {
    /// Ask the sources, at `now`.
    #[optimize(speed)] pub fn poll<'id>(
        port: &mut impl PortWake<'id>,
        network: &mut impl NetworkWake,
        cx: &mut Context<'_>,
        now: Instant,
    ) -> Self {
        Self {
            port: port.poll_facts(cx, now),
            network: network.poll_ready(cx),
            clock: Clock::NotAsked,
        }
    }

    /// What of it is work for an engine that is `reading`: a ring that it does not read is none, whatever lies
    /// there. The network's room is, and the engine's deadline.
    #[must_use]
    #[optimize(speed)] pub const fn worked_on(mut self, reading: Reading) -> Self {
        if let Reading::Drains = reading {
            self.port.rx = Signal::Quiet;
        }
        self
    }

    /// Whether nothing came.
    #[optimize(speed)] pub const fn is_empty(&self) -> bool {
        self.port.is_empty()
            && !self.network.sends.is_raised()
            && !self.network.receives.is_raised()
    }
}

/// What came by now, whatever it is.
#[optimize(speed)] pub async fn look<'id>(
    port: &mut impl PortWake<'id>,
    network: &mut impl NetworkWake,
    timer: &impl Timer,
) -> Came {
    poll_fn(|cx| Poll::Ready(Came::poll(port, network, cx, timer.now()))).await
}

/// Wait until a pass may have work: a source has something, a round is `owed`, the engine's or
/// the port's deadline came, or its task was woken. What came may be nothing, when time alone
/// did or somebody else woke: a turn over it calls no section, and what else its caller has
/// waiting is asked again.
///
/// It takes nothing from anybody: let go, it leaves all as it was.
#[optimize(speed)] pub async fn wait<
    'r,
    'id: 'r,
    P,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    engine: &Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    port: &mut P,
    network: &mut impl NetworkWake,
    owed: Rest,
    timer: &impl Timer,
) -> Came
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + PortWake<'id>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
{
    // What came already asks for no deadline: it goes over all that waits by the clock.
    // Nothing here changes what the engine reads.
    let reading = engine.reading();
    let came = look(port, network, timer).await.worked_on(reading);
    if owed == Rest::Round || !came.is_empty() {
        return came;
    }
    let due = engine.deadline();
    let deadline = wake_at(due, port.deadline());
    pinned!(mut time = async {
        match deadline {
            Some(at) => timer.wait_until(at).await,
            None => pending().await,
        }
    });
    let mut woken = false;
    // The first `Ready` of `time` ends the wait: it is not polled after its end.
    poll_fn(|cx| {
        // The sources were asked for this very poll above, and raise its waker from there on.
        if !woken && time.as_mut().poll(cx).is_pending() {
            woken = true;
            return Poll::Pending;
        }
        let now = timer.now();
        let mut came = Came::poll(port, network, cx, now).worked_on(reading);
        came.clock = Clock::of(due, now);
        Poll::Ready(came)
    })
    .await
}

/// The sooner of the engine's deadline and the port's.
#[optimize(speed)] fn wake_at(engine: Option<Instant>, port: Option<Instant>) -> Option<Instant> {
    engine.into_iter().chain(port).min()
}

/// Call each section of `engine` that has work: what `came`, a round `owed`, or its deadline
/// at the turn's instant. The answer is what this leaves to do.
///
/// It is called in every state of the data. A network gives its buffers back after the data
/// stopped too, and the installation's release waits for them.
///
/// Longest run: three sections: a receive round and the deadline's, behind the port's ends or
/// before an intake.
#[optimize(speed)] pub fn turn<
    'r,
    'id: 'r,
    P,
    S,
    X,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    owed: Rest,
    came: Came,
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    X: Surrounds<'id, P, PEERS, MSDU>,
{
    let came = came.worked_on(engine.reading());
    let mut rest = Rest::Event;
    if came.port.tx.is_raised() {
        rest = rest.and(engine.transmitted(turn));
    }
    // A round offers what waits before it reads the ring, so one serves both.
    rest = rest.and(match (came.port.rx, came.network.receives) {
        (Signal::Raised, _) => engine.received(turn),
        (Signal::Quiet, Signal::Raised) => engine.returned(turn),
        (Signal::Quiet, Signal::Quiet) => Rest::Event,
    });
    let clock = match came.clock {
        Clock::NotAsked => Clock::of(engine.deadline(), turn.now),
        asked @ (Clock::Ahead | Clock::Came) => asked,
    };
    if clock == Clock::Came {
        rest = rest.and(engine.due(turn));
    }
    // What the port ended was followed by the same.
    rest.and(match (came.port.tx, owed, came.network.sends) {
        (Signal::Quiet, Rest::Round, _) => engine.round(turn),
        (Signal::Quiet, Rest::Event, Signal::Raised) => engine.offered(turn),
        (Signal::Raised, _, _) | (Signal::Quiet, Rest::Event, Signal::Quiet) => Rest::Event,
    })
}
