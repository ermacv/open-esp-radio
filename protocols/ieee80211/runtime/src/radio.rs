//! The radio's lane and its end on the radio's level: what the controller asks of the radio as a
//! whole goes down (run, move, halt, release), and what each came to goes up, with the end of every
//! run.
//!
//! [`serve`] is that end's part of a pass. It carries what the
//! [`Keeper`] decides to the installation's machine
//! ([`drive`]) and to the one that walks a move ([`walk`]), and brings what they answer back to it. At
//! the end of a start it lets the data flow and opens the gate, by the proof that the end lends, before
//! the controller is told.
//!
//! The lane is a [`Circulation`](oer_portable_memory_hand_over::Circulation) of two tickets. No end of
//! it can refuse, and the radio waits for nobody here. What wakes the level's task for a command, and
//! the controller for an end, is the composition's.

use core::task::Context;

use oer_portable_memory_hand_over::{
    CirculationRaise, CirculationReceive, CirculationSend, CirculationTake, Ticket,
};
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::life::Released;
use oer_protocols_ieee80211_contracts_lower_mac::{
    RadioPort, Retired, RoomsHome, Running, Signal, Stopped,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Arrival, Engine, EngineData, EngineGate, EnginePort, GivesBack, Parts, Rest, Surrounding,
    Surrounds, Turn,
};
use oer_protocols_ieee80211_core_installation::keeper::{
    self, Does, Keeper, RADIO_TICKETS, RadioCommand, RadioEndWord, RadioEnded, RadioWord,
};
use oer_protocols_ieee80211_core_installation::mover::{self, Mover, Rests};
use oer_protocols_ieee80211_core_installation::{Ended, Input, Order, Tell, Waited};

use crate::installation::{MachineOf, Parties, drive};
use crate::mover::walk;

/// A ticket of the radio's lane.
pub type RadioTicket<'lane> = Ticket<'lane, RADIO_TICKETS>;

/// The radio's two ends of its lane, over channels `C`.
pub struct RadioEnd<'place, 'lane, C> {
    /// The commands.
    pub commands: CirculationReceive<'place, 'lane, RadioWord<C>, RadioEndWord, RADIO_TICKETS>,
    /// Their ends, and the runs'.
    pub ends: CirculationRaise<'place, 'lane, RadioWord<C>, RadioEndWord, RADIO_TICKETS>,
}

/// The controller's two ends of the radio's lane, over channels `C`.
pub struct ControllerEnd<'place, 'lane, C> {
    /// The commands.
    pub commands: CirculationSend<'place, 'lane, RadioWord<C>, RadioEndWord, RADIO_TICKETS>,
    /// Their ends, and the runs'.
    pub ends: CirculationTake<'place, 'lane, RadioWord<C>, RadioEndWord, RADIO_TICKETS>,
}

impl<'lane, C> ControllerEnd<'_, 'lane, C> {
    /// Give `command` to the radio.
    pub fn send(&mut self, command: RadioCommand<RadioTicket<'lane>, C>) {
        command.part(|ticket, word| self.commands.send(ticket, word));
    }

    /// The next end that the radio gave. A controller reads all that lies here before it looks into
    /// another lane, and acts on a run's end behind every other.
    pub fn take(&mut self) -> Option<RadioEnded<RadioTicket<'lane>>> {
        self.ends.take().map(RadioEnded::join)
    }
}

/// What the radio's level holds of the radio as a whole, each in its place.
pub struct Level<'a, 'place, 'lane, 'id, P: RadioPort<'id>> {
    pub keeper: &'a mut Keeper<'id, P::Channel, RadioTicket<'lane>>,
    pub mover: &'a mut Mover<'id, P::Channel>,
    pub machine: &'a mut MachineOf<'id, P>,
    pub lane: &'a mut RadioEnd<'place, 'lane, P::Channel>,
}

/// Why the level serves its lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Came {
    /// A pass over the data was made, a command was sent, somebody woke, or an instant came.
    Turn,
    /// The port needs a stop.
    NeedsStop,
    /// The network stopped, as a release asked.
    NetworkStopped,
}

/// The parties of an installation that are neither the engine nor the controller.
pub trait Beside {
    /// The network is to stop: [`Came::NetworkStopped`] says that it did.
    fn stop_network(&mut self);
    /// This port's binding is to end, and gives back the received units that it holds.
    fn end_binding(&mut self);
    /// What the installation's release waits for changed.
    fn held(&mut self, waiting: Waited);
}

/// Them, and who takes what the engine gives back at its end: the end of each command that was not
/// asked for, and each other room that crossed to it.
pub struct Others<B, F, G> {
    pub parties: B,
    pub end: F,
    pub room: G,
}

/// What serving the lane leaves.
#[must_use = "what it leaves to do is its caller's, and a released installation's scope returns by its right"]
#[derive(Debug)]
pub struct Served<'id> {
    /// The instant at which it wants its turn though nothing came.
    pub until: Option<Instant>,
    /// What the data is owed.
    pub data: Rest,
    /// Raised when an end was given, which the controller is to be woken for.
    pub controller: Signal,
    /// The installation is released.
    pub released: Option<Released<'id>>,
}

/// The engine as a party of the installation's machine, and what the machine told in one step: it
/// says one thing at the most to the controller.
struct Inside<'s, 'id, E, X: Surrounding, O> {
    engine: &'s mut E,
    network: &'s mut X::Network,
    rates: &'s mut X::Rates,
    events: &'s mut X::Events,
    told: &'s mut X::Told,
    draws: &'s mut X::Draws,
    now: Instant,
    others: &'s mut O,
    data: Rest,
    says: Says<'id>,
}

/// What the installation's machine says to the controller.
enum Says<'id> {
    Nothing,
    Ended(Ended<'id>),
    Interrupted,
    EndTokens(Order<'id>),
}

impl<
    'r,
    'id: 'r,
    P,
    S,
    X,
    B,
    F,
    G,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Parties<'id, P>
    for Inside<
        '_,
        'id,
        Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
        X,
        Others<B, F, G>,
    >
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + RadioPort<'id>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + GivesBack,
    X: Surrounds<'id, P, PEERS, MSDU>,
    B: Beside,
    F: FnMut(S::End),
    G: FnMut(S::Room),
{
    fn stop_data(&mut self, port: &mut P) -> Rest {
        match self.engine.data() {
            EngineData::Flowing(data) => data.stop(&mut Turn::<P, X> {
                port,
                network: self.network,
                rates: self.rates,
                events: self.events,
                told: self.told,
                draws: self.draws,
                now: self.now,
            }),
            EngineData::Stopped(_) | EngineData::Rested(_) => Rest::Event,
        }
    }

    fn rest(&mut self, stopped: &Stopped<'id>, port: &mut P) {
        match self.engine.data() {
            EngineData::Stopped(data) => data.rest(stopped, port, self.events),
            EngineData::Flowing(_) | EngineData::Rested(_) => {}
        }
    }

    fn rooms_home(&mut self, retired: Retired<'id>) -> RoomsHome<'id> {
        self.engine
            .ends(retired, &mut self.others.end, &mut self.others.room)
    }

    fn tell(&mut self, tell: Tell<'id>) {
        match tell {
            Tell::EndTokens(order) => self.says = Says::EndTokens(order),
            Tell::StopNetwork => self.others.parties.stop_network(),
            Tell::EndBinding => self.others.parties.end_binding(),
        }
    }

    fn ended(&mut self, ended: Ended<'id>, running: Option<&Running<'id>>, port: &mut P) {
        // A start's end finds the data at rest. A retune's finds it flowing, and its gate is the
        // mover's to open.
        if let Some(running) = running
            && let EngineData::Rested(data) = self.engine.data()
        {
            data.flows(running);
            if let EngineGate::Shut(shut) = self.engine.gate_now() {
                let (_, rest) = shut.arrives(&Arrival::Stayed, running, port, self.now);
                self.data = self.data.and(rest);
            }
        }
        self.says = Says::Ended(ended);
    }

    fn interrupted(&mut self) {
        self.says = Says::Interrupted;
    }

    fn held(&mut self, waiting: Waited) {
        self.others.parties.held(waiting);
    }
}

/// What is carried next.
enum Next<'id, C> {
    Machine(Input<'id, C>),
    Mover(mover::Input<'id, C>),
    Keeper(keeper::Input<'id, C>),
    /// Nothing is left of what came: the lane is looked into.
    Lane,
}

/// The radio's part of a pass, behind [`crate::data::turn`]: what `came` goes to the installation's
/// machine, a move under way has its turn, and then every command that lies in the lane is taken, as
/// long as the radio is at rest between them.
///
/// Longest run: a stop of the data and of the radio, or a start, and a command a ticket: none comes
/// again before its end was read.
pub fn serve<
    'r,
    'id: 'r,
    'lane,
    P,
    S,
    X,
    B,
    F,
    G,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    level: &mut Level<'_, '_, 'lane, 'id, P>,
    came: Came,
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    turn: &mut Turn<'_, P, X>,
    others: &mut Others<B, F, G>,
    cx: &mut Context<'_>,
) -> Served<'id>
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES> + RadioPort<'id>,
    P::Channel: Copy,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + GivesBack,
    X: Surrounds<'id, P, PEERS, MSDU>,
    B: Beside,
    F: FnMut(S::End),
    G: FnMut(S::Room),
{
    let Level {
        keeper,
        mover,
        machine,
        lane: RadioEnd { commands, ends },
    } = level;
    let now = turn.now;
    let (mut until, mut released, mut data) = (None, None, Rest::Event);
    let mut controller = Signal::Quiet;
    let mut up = |ticket, word| {
        ends.raise(ticket, word);
        controller = Signal::Raised;
    };
    let came = match came {
        Came::Turn => Input::Turn,
        Came::NeedsStop => Input::NeedsStop,
        Came::NetworkStopped => Input::NetworkStopped,
    };
    for first in [Next::Machine(came), Next::Mover(mover::Input::Turn)] {
        let mut next = first;
        loop {
            let does = match next {
                Next::Machine(input) => {
                    let mut inside = Inside::<_, X, _> {
                        engine: &mut *engine,
                        network: turn.network,
                        rates: turn.rates,
                        events: turn.events,
                        told: turn.told,
                        draws: turn.draws,
                        now,
                        others: &mut *others,
                        data: Rest::Event,
                        says: Says::Nothing,
                    };
                    let carried = drive(machine, input, turn.port, &mut inside, cx, now);
                    data = data.and(carried.data).and(inside.data);
                    next = match inside.says {
                        // A request may be the move's.
                        Says::Ended(Ended::Request(end, permit)) => {
                            Next::Mover(mover::Input::Ended(end, permit))
                        }
                        Says::Ended(ended @ Ended::Released(_)) => {
                            Next::Keeper(keeper::Input::Ended(ended))
                        }
                        Says::Interrupted => Next::Keeper(keeper::Input::Interrupted),
                        Says::EndTokens(order) => Next::Keeper(keeper::Input::EndTokens(order)),
                        Says::Nothing => Next::Lane,
                    };
                    continue;
                }
                Next::Mover(input) => {
                    let (rests, owed) = walk(mover, input, machine, engine, turn.port, now);
                    data = data.and(owed);
                    until = None;
                    next = match rests {
                        Rests::Retune(request) => Next::Machine(Input::Request(request)),
                        Rests::Ended(end) => Next::Keeper(keeper::Input::Moved(end)),
                        Rests::Others(end, permit) => {
                            Next::Keeper(keeper::Input::Ended(Ended::Request(end, permit)))
                        }
                        Rests::Away { back, .. } => {
                            until = Some(back);
                            Next::Lane
                        }
                        Rests::Until(at) => {
                            until = at;
                            Next::Lane
                        }
                    };
                    continue;
                }
                Next::Keeper(input) => keeper.step(input, &mut up),
                Next::Lane => match keeper.take(|| commands.receive(), &mut up) {
                    Some(does) => does,
                    None => break,
                },
            };
            next = match does {
                Does::Nothing => Next::Lane,
                Does::Ask(request) => Next::Machine(Input::Request(request)),
                Does::Walk(input) => Next::Mover(input),
                Does::TokensEnded(ended) => Next::Machine(Input::TokensEnded(ended)),
                Does::Released(right) => {
                    released = Some(right);
                    Next::Lane
                }
            };
        }
    }
    Served {
        until,
        data,
        controller,
        released,
    }
}
