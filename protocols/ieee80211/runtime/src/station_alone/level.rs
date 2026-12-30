//! The task of the radio's level, over any port and network.

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{QueueNotify, Ticket};
use oer_portable_memory_placement::pinned;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffSource, PortBase, PortWake, RadioPort, Released, Signal, TxTypes,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Engine, GivesBack, Parts, Rest, StationCommanded, Surrounds, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::heard::{Given, Heard, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::Network;
use oer_protocols_ieee80211_core_datapath::record::EnginePort;
use oer_protocols_ieee80211_core_installation::Waited;
use oer_protocols_ieee80211_core_installation::keeper::RadioStands;

use crate::data::{self, NetworkWake};
use crate::heard::RadioUnits;
use crate::radio::{self, Beside, Others};
use crate::station::{self, StationTicket, give_ends, take_commands};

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
    pub fn take_read(&mut self) {
        self.units.take_read();
    }

    /// Whether something went up since this was asked last: the controller is to be woken for it.
    pub fn gave(&mut self) -> Signal {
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
    fn goes_on(self) -> bool {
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

/// A pass: the tickets that came back, the commands of the station's lane, [`radio::pass`], and the ends of
/// the station's. `turn` is over `up` and the network, `came` what they had.
///
/// Longest run: that of [`radio::pass`], of [`take_commands`] and of [`give_ends`].
pub fn pass<
    'r,
    'id: 'r,
    OfRadio,
    OfStation,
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
    station: &mut station::RadioEnd<
        '_,
        OfStation,
        <P as TxTypes>::Block,
        <P as PortBase<'id>>::Caps,
    >,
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
    Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>:
        StationCommanded<'id, P, StationTicket<OfStation>, PEERS, MSDU, BYTES, FRAMES>,
    X: Surrounds<'id, P, PEERS, MSDU>,
{
    let came = radio::Came {
        data: came.worked_on(engine.reading()),
        network_stopped: between.network,
    };
    let owed = take_commands(engine, station, between.data, turn);
    // A controller asks for a release with every ticket and every room of its own at home: a release finds
    // nothing of its commands in the engine.
    let mut others = Others {
        parties: EndsWithItsLinks(Signal::Quiet),
        end: |_| {},
        room: |_| {},
    };
    let served = radio::pass(level, came, engine, owed, turn, &mut others, cx);
    let given = give_ends(engine, station, served.data, turn);
    let between = Between {
        data: given.data,
        until: served.until,
        network: others.parties.0,
    };
    let controller = either(served.controller, given.station);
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
    /// Raised while a question lies there; else `cx` is woken by one.
    fn asked(&mut self, cx: &mut Context<'_>) -> Signal;
    /// Behind a pass: a question that lies there is answered, and else `cx` is woken by one.
    fn read(&mut self, port: &P, engine: &mut E, events: &mut V, cx: &mut Context<'_>);
}

/// Nobody.
impl<P, E, V> Reads<P, E, V> for () {
    fn asked(&mut self, _: &mut Context<'_>) -> Signal {
        Signal::Quiet
    }
    fn read(&mut self, _: &P, _: &mut E, _: &mut V, _: &mut Context<'_>) {}
}

/// What a wake of the level is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Woken {
    /// A pass has work, or may have.
    Pass,
    /// Nothing that a pass would do: the wait goes on. So wakes the MAC's handler for units in a ring that is
    /// not read now ([`Reading::Drains`](oer_protocols_ieee80211_core_datapath::engine::Reading)).
    Nothing,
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
pub async fn serve<
    'r,
    'id: 'r,
    OfRadio,
    OfStation,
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
    station: &mut station::RadioEnd<
        '_,
        OfStation,
        <P as TxTypes>::Block,
        <P as PortBase<'id>>::Caps,
    >,
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    around: Around<'_, P, N, V, D, A>,
    up: &mut Up<'_, OfUnits, P::Lent, P::Meta, PEERS, UNITS>,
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
    Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>:
        StationCommanded<'id, P, StationTicket<OfStation>, PEERS, MSDU, BYTES, FRAMES>,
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
    let mut why = 0;
    loop {
        let passed = poll_fn(|cx| {
            // Before the lanes are looked into: what is put there from here on wakes this task.
            told.register(cx);
            up.take_read();
            let now = timer.now();
            #[cfg(target_arch = "riscv32")]
            let from = oer_portable_machine_riscv::instret64();
            let came = data::Came::poll(port, network, cx, now);
            #[cfg(target_arch = "riscv32")]
            let what = why + 16 * usize::from(!came.worked_on(engine.reading()).is_empty());
            let mut turn = Turn::<P, (N, V, Up<'_, OfUnits, P::Lent, P::Meta, PEERS, UNITS>, D)> {
                port,
                network,
                events,
                told: up,
                draws,
                now,
            };
            let passed = pass(level, station, engine, between, came, &mut turn, cx);
            #[cfg(target_arch = "riscv32")]
            oer_portable_machine_riscv::passes::passed(
                what,
                oer_portable_machine_riscv::instret64().wrapping_sub(from),
            );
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
        if between.goes_on() {
            why = 0;
            continue;
        }
        loop {
            let deadline = data::wake_at(engine.deadline(), port.deadline());
            pinned!(mut came = data::wait(engine, port, network, between.data, timer));
            pinned!(
                mut moves = async {
                    match between.until {
                        Some(at) => timer.wait_until(at).await,
                        None => core::future::pending().await,
                    }
                }
            );
            // The first `Ready` ends the wait: neither is polled after its end. What came is asked anew.
            let woken = poll_fn(|cx| {
                let Poll::Ready(came) = came.as_mut().poll(cx) else {
                    return moves.as_mut().poll(cx).map(|()| {
                        why = 9;
                        Woken::Pass
                    });
                };
                // Whoever put something into a lane before this was asked is found, and who does it behind
                // this wakes the task.
                told.register(cx);
                // A radio that is on its way, or stopped, goes on by wakes that no fact tells of.
                let quiet = came.is_empty()
                    && deadline.is_none_or(|at| timer.now() < at)
                    && level.keeper.stands() == RadioStands::Runs
                    && level.lane.commands.is_empty()
                    && station.commands.is_empty()
                    && up.units.read.is_empty()
                    && !reads.asked(cx).is_raised();
                why = if quiet {
                    1
                } else if !came.is_empty() {
                    2
                } else if !deadline.is_none_or(|at| timer.now() < at) {
                    3
                } else if level.keeper.stands() != RadioStands::Runs {
                    4
                } else if !level.lane.commands.is_empty() {
                    5
                } else if !station.commands.is_empty() {
                    6
                } else if !up.units.read.is_empty() {
                    7
                } else {
                    8
                };
                #[cfg(target_arch = "riscv32")]
                if quiet {
                    oer_portable_machine_riscv::passes::passed(1, 0);
                }
                Poll::Ready(if quiet { Woken::Nothing } else { Woken::Pass })
            })
            .await;
            if woken == Woken::Pass {
                break;
            }
        }
    }
}
