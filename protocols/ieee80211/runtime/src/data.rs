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

use core::future::{pending, poll_fn};
use core::task::{Context, Poll};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{Facts, PortWake, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{Engine, Parts, Rest, Surrounds, Turn};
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

/// What wakes the radio's level task for the network.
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
}

impl Came {
    /// Ask the sources, at `now`.
    pub fn poll<'id>(
        port: &mut impl PortWake<'id>,
        network: &mut impl NetworkWake,
        cx: &mut Context<'_>,
        now: Instant,
    ) -> Self {
        Self {
            port: port.poll_facts(cx, now),
            network: network.poll_ready(cx),
        }
    }

    /// Whether nothing came.
    pub const fn is_empty(&self) -> bool {
        self.port.is_empty()
            && !self.network.sends.is_raised()
            && !self.network.receives.is_raised()
    }
}

/// Wait until a pass may have work: a source has something, a round is `owed`, the engine's or
/// the port's deadline came, or its task was woken. What came may be nothing, when time alone
/// did or somebody else woke: a turn over it calls no section, and what else its caller has
/// waiting is asked again.
///
/// It takes nothing from anybody: let go, it leaves all as it was.
pub async fn wait<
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
    let came = poll_fn(|cx| Poll::Ready(Came::poll(port, network, cx, timer.now()))).await;
    if owed == Rest::Round || !came.is_empty() {
        return came;
    }
    let deadline = wake_at(engine.deadline(), port.deadline());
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
        Poll::Ready(Came::poll(port, network, cx, timer.now()))
    })
    .await
}

/// The sooner of the engine's deadline and the port's.
fn wake_at(engine: Option<Instant>, port: Option<Instant>) -> Option<Instant> {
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
pub fn turn<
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
    use oer_portable_machine_riscv::measure;
    // MEASURE: whether the last pass was a receive run that found no end of ours at its start.
    static RAN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let ended = came.port.tx.is_raised();
    if ended {
        measure::add(0, 12, 1);
        if RAN.load(core::sync::atomic::Ordering::Relaxed) {
            measure::add(0, 11, 1);
        }
    }
    let ran = !ended && came.port.rx.is_raised();
    RAN.store(ran, core::sync::atomic::Ordering::Relaxed);
    let began = measure::now();
    let mut rest = Rest::Event;
    if came.port.tx.is_raised() {
        rest = rest.and(engine.transmitted(turn));
        measure::add(0, 13, measure::now().wrapping_sub(began) / 64);
    }
    let began = measure::now();
    // A round offers what waits before it reads the ring, so one serves both.
    rest = rest.and(match (came.port.rx, came.network.receives) {
        (Signal::Raised, _) => engine.received(turn),
        (Signal::Quiet, Signal::Raised) => engine.returned(turn),
        (Signal::Quiet, Signal::Quiet) => Rest::Event,
    });
    if came.port.rx.is_raised() {
        let took = measure::now().wrapping_sub(began);
        measure::add(0, 0, 1);
        measure::add(0, 1, took / 64);
        // Bins of 50 us, at 320 MHz.
        measure::add(0, usize::try_from(took / 16_000).unwrap_or(8).min(8) + 2, 1);
    }
    // Asked now: the round may have moved it.
    if engine.deadline().is_some_and(|at| at <= turn.now) {
        rest = rest.and(engine.due(turn));
    }
    // What the port ended was followed by the same.
    rest.and(match (came.port.tx, owed, came.network.sends) {
        (Signal::Quiet, Rest::Round, _) => engine.round(turn),
        (Signal::Quiet, Rest::Event, Signal::Raised) => engine.offered(turn),
        (Signal::Raised, _, _) | (Signal::Quiet, Rest::Event, Signal::Quiet) => Rest::Event,
    })
}
