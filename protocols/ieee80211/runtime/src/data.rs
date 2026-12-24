//! The data half of the radio's pump: what came is read once, each section of the data engine
//! that has work is called, and no other.
//!
//! A pass is [`wait`], then [`turn`]:
//!
//! ```text
//! loop {
//!     let came = wait(engine, port, network, owed, timer).await;
//!     // the port needs a stop: the installation machine's input
//!     owed = turn(engine, owed, came, &mut lent);
//! }
//! ```
//!
//! **The order of a turn**: what the port ended, what it received or the network gave back,
//! then the engine's deadline, so that nothing is given up while what would have saved it lies
//! in the ring; then what the network has to send. What a controller does with what it was told
//! comes between the reading and the deadline, with its commands.
//!
//! **One source ready calls one section.** A wake that runs every section costs each the
//! others' time, and one waker does not say what woke it: so each source is asked, and says by
//! its own state whether it has something.
//!
//! **Nothing is kept between two passes** but the engine's own word that a round is owed. Each
//! signal is a level: it stands until its section took what it says. So [`wait`] may be let
//! go for something else that came, and nothing is lost with it.

use core::future::{pending, poll_fn};
use core::pin::pin;
use core::task::{Context, Poll};

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffSource, Facts, PortWake, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{Engine, Parts, Rates, Rest, Told, Turn};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::network::Network;
use oer_protocols_ieee80211_core_datapath::record::EnginePort;

/// What the network has for the engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NetworkReady {
    /// It raised that something waits to be sent, or it answered a grant.
    pub sends: Signal,
    /// It takes received frames again: it gave a lent unit back or has room to copy, and
    /// did not before.
    pub receives: Signal,
}

/// What wakes the radio's level task for the network.
pub trait NetworkWake {
    /// What the network has now; a signal not raised registers the waker. Each stands
    /// until the engine took what it says.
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
    /// Ask the sources.
    pub fn poll<'id>(
        port: &mut impl PortWake<'id>,
        network: &mut impl NetworkWake,
        cx: &mut Context<'_>,
    ) -> Self {
        Self {
            port: port.poll_facts(cx),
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

/// Wait until a pass has work: a source has something, a round is `owed`, or the engine's or
/// the port's deadline came. What came may be nothing, when time alone did.
///
/// It takes nothing from anybody: let go, it leaves all as it was.
pub async fn wait<
    'id,
    P,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &Engine<'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES>,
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
    S: Parts<'id, P, PEERS, BYTES, FRAMES>,
{
    let deadline = wake_at(engine.deadline(), port.deadline());
    let mut time = pin!(async {
        match deadline {
            Some(at) => timer.wait_until(at).await,
            None => pending().await,
        }
    });
    poll_fn(|cx| {
        let came = Came::poll(port, network, cx);
        if owed == Rest::Round || !came.is_empty() || time.as_mut().poll(cx).is_ready() {
            Poll::Ready(came)
        } else {
            Poll::Pending
        }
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
/// Longest run: four sections, one of each kind.
pub fn turn<
    'id,
    P,
    S,
    N,
    R,
    E,
    C,
    D,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES>,
    owed: Rest,
    came: Came,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES>,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
{
    let mut rest = Rest::Event;
    if came.port.tx.is_raised() {
        rest = rest.and(engine.transmitted(turn));
    }
    // A round takes what the network gave back first, so one reads for both.
    rest = rest.and(match (came.port.rx, came.network.receives) {
        (Signal::Raised, _) => engine.received(turn),
        (Signal::Quiet, Signal::Raised) => engine.returned(turn),
        (Signal::Quiet, Signal::Quiet) => Rest::Event,
    });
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
