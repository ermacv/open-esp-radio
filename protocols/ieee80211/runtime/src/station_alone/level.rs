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
        data: came,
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

/// MEASURE: what came, without the ring's units and the network's room, while no unit is to be taken.
#[cfg(target_arch = "riscv32")]
fn without_the_ring(came: data::Came, all_the_same: bool) -> data::Came {
    if all_the_same || oer_portable_machine_riscv::trial::takes() {
        return came;
    }
    let mut came = came;
    came.port.rx = Signal::Quiet;
    came.network.receives = Signal::Quiet;
    came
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
    #[cfg(target_arch = "riscv32")]
    let (mut left, mut waited) = ((false, None), false);
    loop {
        let passed = poll_fn(|cx| {
            // Before the lanes are looked into: what is put there from here on wakes this task.
            told.register(cx);
            #[cfg(target_arch = "riscv32")]
            oer_portable_machine_riscv::passes::begins();
            up.take_read();
            let now = timer.now();
            #[cfg(target_arch = "riscv32")]
            oer_portable_machine_riscv::trial::enters();
            // What ended the wait may be the network's own: it has its turn first, and the pass finds what it left.
            #[cfg(target_arch = "riscv32")]
            if core::mem::take(&mut waited) {
                let _ = oer_portable_machine_riscv::trial::turn(cx);
            }
            let came = data::Came::poll(port, network, cx, now);
            #[cfg(target_arch = "riscv32")]
            let came = without_the_ring(came, oer_portable_machine_riscv::trial::guard());
            #[cfg(target_arch = "riscv32")]
            let facts = {
                use oer_protocols_ieee80211_contracts_lower_mac::{HardwareIs, TxContender};
                let out = port.air(TxContender::Category(
                    oer_protocols_ieee80211_wire::qos::WmmAccessCategory::BestEffort,
                )) == HardwareIs::Out;
                u32::from(came.port.tx.is_raised())
                    | u32::from(came.port.rx.is_raised()) << 1
                    | u32::from(out) << 4
            };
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
            oer_portable_machine_riscv::passes::ends(facts);
            reads.read(port, engine, events, cx);
            #[cfg(target_arch = "riscv32")]
            {
                left = if passed.released.is_none() {
                    oer_portable_machine_riscv::trial::turn(cx)
                } else {
                    (false, None)
                };
                oer_portable_machine_riscv::trial::leaves();
            }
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
            continue;
        }
        #[cfg(target_arch = "riscv32")]
        if left.0 {
            continue;
        }
        #[cfg(target_arch = "riscv32")]
        {
            waited = true;
        }
        // The network's time is one of the level's.
        #[cfg(target_arch = "riscv32")]
        let until = {
            let now = timer.now();
            let after = |us: u32| {
                now.saturating_add(oer_portable_time_values::Duration::from_micros(us.into()))
            };
            let guard = oer_portable_machine_riscv::trial::is_shut().then(|| after(10_000));
            [between.until, left.1.map(after), guard]
                .into_iter()
                .flatten()
                .min()
        };
        #[cfg(not(target_arch = "riscv32"))]
        let until = between.until;
        #[cfg(target_arch = "riscv32")]
        if oer_portable_machine_riscv::trial::is_shut() {
            // The ring stands: whatever else comes ends the wait, and any wake that is not of a unit.
            pinned!(mut time = async {
                match until {
                    Some(at) => timer.wait_until(at).await,
                    None => core::future::pending().await,
                }
            });
            let mut woken = false;
            poll_fn(|cx| {
                let came = data::Came::poll(port, network, cx, timer.now());
                if woken || !without_the_ring(came, false).is_empty() {
                    return Poll::Ready(());
                }
                woken = true;
                time.as_mut().poll(cx)
            })
            .await;
            continue;
        }
        pinned!(mut came = data::wait(engine, port, network, between.data, timer));
        pinned!(
            mut moves = async {
                match until {
                    Some(at) => timer.wait_until(at).await,
                    None => core::future::pending().await,
                }
            }
        );
        // The first `Ready` ends the wait: neither is polled after its end. What came is asked anew.
        poll_fn(|cx| {
            if came.as_mut().poll(cx).is_ready() {
                return Poll::Ready(());
            }
            moves.as_mut().poll(cx)
        })
        .await;
    }
}
