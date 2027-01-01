//! The task of the data's level, over any port, network and roles.
//!
//! What it serves of the roles is their lanes ([`RolesLanes`]): a station's, an access point's, or both.

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{QueueNotify, Ticket};
use oer_portable_memory_placement::pinned;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffSource, PortWake, RadioPort, Released, Signal,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Engine, GivesBack, Parts, Rest, Surrounding, Surrounds, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::heard::{Given, Heard, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::Network;
use oer_protocols_ieee80211_core_datapath::record::EnginePort;
use oer_protocols_ieee80211_core_installation::Waited;

use crate::data::{self, NetworkWake};
use crate::heard::RadioUnits;
use crate::radio::{self, Beside, Others};

/// What [`RolesLanes::give_ends`] leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub struct EndsGiven {
    /// What is left for the data to do, with what was owed.
    pub data: Rest,
    /// Raised when an end was given, which its controller is to be woken for.
    pub controller: Signal,
}

/// The radio's ends of the lanes of the roles that the engine `E` over the port `P` has, whose turns are over `X`.
pub trait RolesLanes<E, P, X: Surrounding> {
    /// Take every command that lies in the lanes: what they and what was `owed` leave to do. It is
    /// called in every state of the data: a command of a stopped one ends at once.
    ///
    /// Longest run: a command a ticket, since a ticket comes back with [`Self::give_ends`] alone.
    fn take_commands(&mut self, engine: &mut E, owed: Rest, turn: &mut Turn<'_, P, X>) -> Rest;

    /// Do what follows the frames that ended, then give up the end of every command that ended. It is
    /// called behind each section of the data.
    ///
    /// Longest run: what follows each frame of a controller's, and an end a ticket.
    fn give_ends(&mut self, engine: &mut E, owed: Rest, turn: &mut Turn<'_, P, X>) -> EndsGiven;
}

/// The radio's ends of the lanes of a station and an access point.
pub struct BothEnds<S, A> {
    pub station: S,
    pub access_point: A,
}

impl<E, P, X: Surrounding, S: RolesLanes<E, P, X>, A: RolesLanes<E, P, X>> RolesLanes<E, P, X>
    for BothEnds<S, A>
{
    fn take_commands(&mut self, engine: &mut E, owed: Rest, turn: &mut Turn<'_, P, X>) -> Rest {
        let owed = self.station.take_commands(engine, owed, turn);
        self.access_point.take_commands(engine, owed, turn)
    }

    fn give_ends(&mut self, engine: &mut E, owed: Rest, turn: &mut Turn<'_, P, X>) -> EndsGiven {
        let station = self.station.give_ends(engine, owed, turn);
        let access_point = self.access_point.give_ends(engine, station.data, turn);
        EndsGiven {
            data: access_point.data,
            controller: match station.controller {
                Signal::Raised => Signal::Raised,
                Signal::Quiet => access_point.controller,
            },
        }
    }
}

/// The controller's end of the engine: what it hears goes up through the lane.
pub struct Up<'place, Lane, L, M, const PEERS: usize, const UNITS: usize> {
    units: RadioUnits<'place, Lane, L, M, PEERS, UNITS>,
    gave: Signal,
}

impl<'place, Lane, L: AsRef<[u8]>, M, const PEERS: usize, const UNITS: usize>
    Up<'place, Lane, L, M, PEERS, UNITS>
{
    /// Over `units`, the radio's end of the lane.
    pub const fn new(units: RadioUnits<'place, Lane, L, M, PEERS, UNITS>) -> Self {
        Self {
            units,
            gave: Signal::Quiet,
        }
    }

    /// The lane's end again.
    pub fn into_units(self) -> RadioUnits<'place, Lane, L, M, PEERS, UNITS> {
        self.units
    }

    /// The tickets that are home, and what found none.
    pub const fn desk(&self) -> &UnitDesk<Ticket<Lane, UNITS>, UNITS> {
        &self.units.desk
    }

    /// Take the ticket of each unit that was read, before a pass's turn over the data.
    #[optimize(speed)] pub fn take_read(&mut self) {
        self.units.take_read();
    }

    /// Whether something went up since this was asked last: the controller is to be woken for it.
    #[optimize(speed)] pub fn gave(&mut self) -> Signal {
        core::mem::take(&mut self.gave)
    }
}

impl<Lane, L: AsRef<[u8]>, M, const PEERS: usize, const UNITS: usize> Told<'_, L, M, PEERS>
    for Up<'_, Lane, L, M, PEERS, UNITS>
{
    type Units = UnitDesk<Ticket<Lane, UNITS>, UNITS>;

    fn units(&self) -> &Self::Units {
        &self.units.desk
    }
    fn units_mut(&mut self) -> &mut Self::Units {
        &mut self.units.desk
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<Ticket<Lane, UNITS>, UNITS>, PEERS>) {
        self.units.give(Given::Frame(unit));
        self.gave = Signal::Raised;
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<Ticket<Lane, UNITS>, UNITS>>) {
        self.units.give(Given::Stranger(stranger));
        self.gave = Signal::Raised;
    }
}

/// What a level keeps from one pass to the next.
#[must_use = "the next pass goes on from it"]
#[derive(Clone, Copy, Debug)]
pub struct Between {
    /// What the data is owed.
    pub data: Rest,
    /// When a move that is under way wants its turn.
    pub until: Option<Instant>,
    /// The network was asked to stop, and did.
    network: Signal,
}

impl Between {
    /// Before the first pass of an installation.
    pub const FIRST: Self = Self {
        data: Rest::Event,
        until: None,
        network: Signal::Quiet,
    };

    /// Whether the next pass has work already.
    #[optimize(speed)] fn goes_on(self) -> bool {
        self.data == Rest::Round || self.network.is_raised()
    }
}

/// A network that has nothing of the port's once its links have ended: it answers each buffer that it was
/// lent and lets go of each unit as it hears of that. So a release has nothing to ask it for, and waits
/// for the buffers and the units themselves.
struct EndsWithItsLinks(Signal);

impl Beside for EndsWithItsLinks {
    fn stop_network(&mut self) {
        self.0 = Signal::Raised;
    }
    fn end_binding(&mut self) {}
    fn held(&mut self, _: Waited) {}
}

/// What a pass did.
#[must_use = "the controller is to be woken, and a released installation's scope returns"]
#[derive(Debug)]
pub struct Passed<'id> {
    /// Raised when something came, or something is left for the next pass at once.
    pub acted: Signal,
    /// What the next pass goes on from.
    pub between: Between,
    /// Raised when something went up: the controller is to be woken.
    pub controller: Signal,
    /// The installation is released: there is no pass behind this one.
    pub released: Option<Released<'id>>,
}

/// A pass: the tickets that came back, the commands of the roles' lanes, [`radio::pass`], and the ends of
/// the roles'. `turn` is over `up` and the network, `came` what they had.
///
/// Longest run: that of [`radio::pass`] and of the two of [`RolesLanes`].
#[optimize(speed)] pub fn pass<
    'r,
    'id: 'r,
    OfRadio,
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
    level: &mut radio::Level<'_, '_, 'id, OfRadio, P>,
    roles: &mut impl RolesLanes<Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>, P, X>,
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    between: Between,
    came: data::Came,
    turn: &mut Turn<'_, P, X>,
    cx: &mut Context<'_>,
) -> Passed<'id>
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + RadioPort<'id>,
    P::Channel: Copy,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + GivesBack,
    X: Surrounds<'id, P, PEERS, MSDU>,
{
    let came = radio::Came {
        data: came.worked_on(engine.reading()),
        network_stopped: between.network,
    };
    let owed = roles.take_commands(engine, between.data, turn);
    // A controller asks for a release with every ticket and every room of its own at home: a release finds
    // nothing of its commands in the engine.
    let mut others = Others {
        parties: EndsWithItsLinks(Signal::Quiet),
        end: |_| {},
        room: |_| {},
    };
    let served = radio::pass(level, came, engine, owed, turn, &mut others, cx);
    let given = roles.give_ends(engine, served.data, turn);
    let between = Between {
        data: given.data,
        until: served.until,
        network: others.parties.0,
    };
    let controller = either(served.controller, given.controller);
    Passed {
        acted: if between.goes_on() || came != radio::Came::default() {
            Signal::Raised
        } else {
            controller
        },
        between,
        controller,
        released: served.released,
    }
}

const fn either(one: Signal, other: Signal) -> Signal {
    match one {
        Signal::Raised => one,
        Signal::Quiet => other,
    }
}

/// Who asks the level of its port `P`, its engine `E` and the sink of its events `V`: what they counted,
/// which stays theirs.
pub trait Reads<P, E, V> {
    /// Behind a pass: a question that lies there is answered, and else `cx` is woken by one.
    fn read(&mut self, port: &P, engine: &mut E, events: &mut V, cx: &mut Context<'_>);
}

/// Nobody.
impl<P, E, V> Reads<P, E, V> for () {
    fn read(&mut self, _: &P, _: &mut E, _: &mut V, _: &mut Context<'_>) {}
}

/// What a level lends each of its passes: the port, and those about the engine but for the controller.
pub struct Around<'t, P, N, V, D, A> {
    pub port: &'t mut P,
    pub network: &'t mut N,
    pub events: &'t mut V,
    pub draws: &'t mut D,
    pub reads: &'t mut A,
}

/// Serve an installation until it is released: a pass, and the wait for the next one ([`data::wait`]).
///
/// The controller tells this task by `told` of a command, and of a frame that it read; `controller` tells
/// it of what goes up.
#[optimize(speed)] pub async fn serve<
    'r,
    'id: 'r,
    'up,
    OfRadio,
    OfUnits,
    P,
    S,
    N,
    V,
    D,
    A,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const UNITS: usize,
>(
    level: &mut radio::Level<'_, '_, 'id, OfRadio, P>,
    roles: &mut impl RolesLanes<
        Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
        P,
        (N, V, Up<'up, OfUnits, P::Lent, P::Meta, PEERS, UNITS>, D),
    >,
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    around: Around<'_, P, N, V, D, A>,
    up: &mut Up<'up, OfUnits, P::Lent, P::Meta, PEERS, UNITS>,
    (told, controller): (&impl QueueNotify, &impl QueueNotify),
    timer: &impl Timer,
) -> Released<'id>
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + RadioPort<'id> + PortWake<'id>,
    P::Channel: Copy,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + GivesBack,
    N: Network<P::Room, P::Lent, PEERS, MSDU> + NetworkWake,
    V: EventSink<DataEvent>,
    D: BackoffSource,
    A: Reads<P, Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>, V>,
{
    let Around {
        port,
        network,
        events,
        draws,
        reads,
    } = around;
    let mut between = Between::FIRST;
    let mut came = data::look(port, network, timer).await;
    loop {
        let passed = poll_fn(|cx| {
            // Before the lanes are looked into: what is put there from here on wakes this task.
            told.register(cx);
            up.take_read();
            let now = timer.now();
            let mut turn = Turn::<P, (N, V, Up<'up, OfUnits, P::Lent, P::Meta, PEERS, UNITS>, D)> {
                port,
                network,
                events,
                told: up,
                draws,
                now,
            };
            let passed = pass(level, roles, engine, between, came, &mut turn, cx);
            reads.read(port, engine, events, cx);
            Poll::Ready(passed)
        })
        .await;
        if either(passed.controller, up.gave()).is_raised() {
            controller.notify();
        }
        if let Some(released) = passed.released {
            return released;
        }
        between = passed.between;
        came = next(engine, port, network, between, timer).await;
    }
}

/// What the pass behind the one that left `between` is over: what came by now, where that has work already, and else
/// what ends the wait for it.
#[optimize(speed)] async fn next<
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
    between: Between,
    timer: &impl Timer,
) -> data::Came
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + PortWake<'id>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
{
    if between.goes_on() {
        return data::look(port, network, timer).await;
    }
    {
        pinned!(mut waited = data::wait(engine, port, network, between.data, timer));
        pinned!(
            mut moves = async {
                match between.until {
                    Some(at) => timer.wait_until(at).await,
                    None => core::future::pending().await,
                }
            }
        );
        // The first `Ready` ends the wait: neither is polled after its end.
        let ended = poll_fn(|cx| match waited.as_mut().poll(cx) {
            Poll::Ready(came) => Poll::Ready(Ended::Came(came)),
            Poll::Pending => moves.as_mut().poll(cx).map(|()| Ended::Moves),
        })
        .await;
        if let Ended::Came(came) = ended {
            return came;
        }
    }
    data::look(port, network, timer).await
}

/// What ended the wait for a pass.
enum Ended {
    /// A source, a deadline or a wake, and what the sources said then.
    Came(data::Came),
    /// The instant of a move that is under way.
    Moves,
}
