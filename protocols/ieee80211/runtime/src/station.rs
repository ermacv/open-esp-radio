//! The radio's end of a station's lane: what its controller commands goes to the data engine in
//! the order it was given, and each command's end goes back with its ticket.
//!
//! The lane is a [`Circulation`](oer_portable_memory_hand_over::Circulation) of a ticket a kind of
//! command, split by its composition: the station holds the tickets, the free block of its frames
//! beside one of them, and its two ends of the lane ([`ControllerEnd`]); the radio's level holds
//! [`RadioEnd`]. So no end of the lane can refuse, and the radio waits for nobody here. A command
//! goes through the lane parted from its ticket, and only here are the two joined again.
//!
//! A pass takes the commands before its turn over the data and gives the ends up behind it
//! ([`crate::data`]). What wakes the level's task for a command, and the station for an end, is the
//! composition's: neither function waits.

use oer_portable_memory_hand_over::{
    CirculationRaise, CirculationReceive, CirculationSend, CirculationTake, Ticket,
};
use oer_portable_records_contracts_events::EventSink;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffSource, PortBase, Signal, TxTypes};
use oer_protocols_ieee80211_core_datapath::engine::{
    EndWord, Engine, Parts, Rates, Rest, STATION_COMMANDS, StationCommand, StationCommanded,
    StationEnd, StationWord, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::network::Network;
use oer_protocols_ieee80211_core_datapath::record::EnginePort;

/// The ticket of a station's command.
pub type StationTicket<'lane> = Ticket<'lane, STATION_COMMANDS>;

/// The radio's two ends of a station's lane, over blocks `B` and a port of capabilities `K`.
pub struct RadioEnd<'place, 'lane, B, K: 'static> {
    /// The commands.
    pub commands:
        CirculationReceive<'place, 'lane, StationWord<B, K>, EndWord<B, K>, STATION_COMMANDS>,
    /// Their ends.
    pub ends: CirculationRaise<'place, 'lane, StationWord<B, K>, EndWord<B, K>, STATION_COMMANDS>,
}

/// The station's two ends of its lane, over blocks `B` and a port of capabilities `K`.
pub struct ControllerEnd<'place, 'lane, B, K: 'static> {
    /// The commands.
    pub commands:
        CirculationSend<'place, 'lane, StationWord<B, K>, EndWord<B, K>, STATION_COMMANDS>,
    /// Their ends.
    pub ends: CirculationTake<'place, 'lane, StationWord<B, K>, EndWord<B, K>, STATION_COMMANDS>,
}

impl<'lane, B, K> ControllerEnd<'_, 'lane, B, K> {
    /// Give `command` to the radio.
    pub fn send(&mut self, command: StationCommand<StationTicket<'lane>, B, K>) {
        let (ticket, word) = command.part();
        self.commands.send(ticket, word);
    }

    /// The next end that the radio gave.
    pub fn take(&mut self) -> Option<StationEnd<StationTicket<'lane>, B, K>> {
        self.ends.take().map(StationEnd::join)
    }
}

/// Take every command that lies in the lane: what they and what was `owed` leave to do. It is
/// called in every state of the data: a command of a stopped one ends at once.
///
/// Longest run: a command a kind, since a ticket comes back with [`give_ends`] alone.
pub fn take_commands<
    'r,
    'id: 'r,
    'lane,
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
    const STAGING: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    lane: &mut RadioEnd<'_, 'lane, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps>,
    owed: Rest,
    turn: &mut Turn<'_, P, (N, R, E, C, D)>,
) -> Rest
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>:
        StationCommanded<'id, P, StationTicket<'lane>, PEERS, MSDU, BYTES, FRAMES>,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id, P::Lent, P::Meta, PEERS>,
    D: BackoffSource,
{
    let mut rest = owed;
    while let Some(parted) = lane.commands.receive() {
        rest = rest.and(engine.command(StationCommand::join(parted), turn));
    }
    rest
}

/// What [`give_ends`] leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub struct Given {
    /// What is left for the data to do, with what was owed.
    pub data: Rest,
    /// Raised when an end was given, which the station is to be woken for.
    pub station: Signal,
}

/// Do what follows the frames that ended, then give up the end of every command that ended. It is
/// called behind each section of the data, since a key goes on once the air is quiet and what
/// waits for it behind it.
///
/// Longest run: what follows one frame of the station's, and an end a kind of command.
pub fn give_ends<
    'r,
    'id: 'r,
    'lane,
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
    const STAGING: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    lane: &mut RadioEnd<'_, 'lane, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps>,
    owed: Rest,
    turn: &mut Turn<'_, P, (N, R, E, C, D)>,
) -> Given
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>:
        StationCommanded<'id, P, StationTicket<'lane>, PEERS, MSDU, BYTES, FRAMES>,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id, P::Lent, P::Meta, PEERS>,
    D: BackoffSource,
{
    let data = owed.and(engine.follows(turn));
    let mut station = Signal::Quiet;
    while let Some(end) = engine.ended(turn.port) {
        let (ticket, word) = end.part();
        lane.ends.raise(ticket, word);
        station = Signal::Raised;
    }
    Given { data, station }
}
