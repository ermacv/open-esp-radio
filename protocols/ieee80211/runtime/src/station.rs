//! The radio's end of a station's lane: what its controller commands goes to the data engine in
//! the order it was given, and each command's end goes back with its ticket.
//!
//! The lane is a [`Circulation`](oer_portable_memory_hand_over::Circulation) of a ticket a kind of
//! command, split by its composition: the station holds the tickets, the free block of its frames
//! beside one of them, and its two ends of the lane; the radio's level holds [`RadioEnd`]. So no
//! end of the lane can refuse, and the radio waits for nobody here.
//!
//! A pass takes the commands before its turn over the data and gives the ends up behind it
//! ([`crate::data`]). What wakes the level's task for a command, and the station for an end, is the
//! composition's: neither function waits.

use oer_portable_memory_hand_over::{CirculationRaise, CirculationReceive, Ticket};
use oer_portable_records_contracts_events::EventSink;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffSource, Signal, TxTypes};
use oer_protocols_ieee80211_core_datapath::engine::{
    Engine, Parts, Rates, Rest, STATION_COMMANDS, StationCommand, StationCommanded, StationEnd,
    Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::network::Network;
use oer_protocols_ieee80211_core_datapath::record::EnginePort;

/// The ticket of a station's command.
pub type StationTicket<'lane> = Ticket<'lane, STATION_COMMANDS>;

/// The radio's two ends of a station's lane, over blocks `B`.
pub struct RadioEnd<'place, 'lane, B> {
    /// The commands.
    pub commands:
        CirculationReceive<'place, 'lane, StationCommand<B>, StationEnd<B>, STATION_COMMANDS>,
    /// Their ends.
    pub ends: CirculationRaise<'place, 'lane, StationCommand<B>, StationEnd<B>, STATION_COMMANDS>,
}

/// Take every command that lies in the lane: what they and what was `owed` leave to do. It is
/// called in every state of the data: a command of a stopped one ends at once.
///
/// Longest run: a command a kind, since a ticket comes back with [`give_ends`] alone.
pub fn take_commands<
    'id,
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
>(
    engine: &mut Engine<'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES>,
    lane: &mut RadioEnd<'_, 'lane, <P as TxTypes>::Block>,
    owed: Rest,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES>
        + StationCommanded<'id, P, StationTicket<'lane>, PEERS, BYTES, FRAMES>,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
{
    let mut rest = owed;
    while let Some((ticket, command)) = lane.commands.receive() {
        rest = rest.and(engine.command(ticket, command, turn));
    }
    rest
}

/// Give up the end of every command that ended: raised when there was one, which the station is
/// to be woken for.
pub fn give_ends<
    'id,
    'lane,
    P,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES>,
    lane: &mut RadioEnd<'_, 'lane, <P as TxTypes>::Block>,
    port: &mut P,
) -> Signal
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES>
        + StationCommanded<'id, P, StationTicket<'lane>, PEERS, BYTES, FRAMES>,
{
    let mut given = Signal::Quiet;
    while let Some((ticket, end)) = engine.ended(port) {
        lane.ends.raise(ticket, end);
        given = Signal::Raised;
    }
    given
}
