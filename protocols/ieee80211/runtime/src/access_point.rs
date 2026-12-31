//! The radio's end of an access point's lanes: what its controller commands goes to the data engine,
//! and each command's end goes back with its ticket.
//!
//! An access point has four lanes, as its engine has tickets of four kinds
//! ([`AccessPointTickets`]): the BSS's, a client's each, a client's question each and a client's watch
//! each. Each is a
//! [`Circulation`](oer_portable_memory_hand_over::Circulation) split by the composition, so no end
//! of a lane can refuse, and the radio waits for nobody here. A command goes through its lane
//! parted from its ticket, and only here are the two joined again.
//!
//! A pass takes the commands before its turn over the data and gives the ends up behind it, as a
//! station's ([`crate::station`]).

use core::marker::PhantomData;

use oer_portable_memory_hand_over::{
    CirculationRaise, CirculationReceive, CirculationSend, CirculationTake, Ticket,
};
use oer_protocols_ieee80211_contracts_lower_mac::{PortBase, Signal, TxTypes};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointCommanded, AccessPointTickets, BSS_COMMANDS, BssCommand, BssEnd, BssEndWord,
    BssWord, Client, ClientCommand, ClientEnd, ClientEndWord, ClientWord, Engine, FrameEnd, Parts,
    QueryCommand, QueryEnd, QueryWord, Rest, Surrounds, Turn, WatchCommand, WatchEnd, WatchWord,
    Watched,
};
use oer_protocols_ieee80211_core_datapath::record::EnginePort;

use crate::level::{EndsGiven, RolesLanes};

/// The tickets of the four lanes of an access point of `CLIENTS` clients, whose brands are `OfBss`,
/// `OfClients`, `OfQueries` and `OfWatches`.
pub struct LaneTickets<OfBss, OfClients, OfQueries, OfWatches, const CLIENTS: usize>(
    PhantomData<(OfBss, OfClients, OfQueries, OfWatches)>,
);

impl<OfBss, OfClients, OfQueries, OfWatches, const CLIENTS: usize> AccessPointTickets
    for LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>
{
    type Bss = Ticket<OfBss, BSS_COMMANDS>;
    type Client = Ticket<OfClients, CLIENTS>;
    type Query = Ticket<OfQueries, CLIENTS>;
    type Watch = Ticket<OfWatches, CLIENTS>;
}

/// What goes through a lane of clients: whom it is of, and the word.
pub type OfClient<W, const CLIENTS: usize> = (Client<CLIENTS>, W);

/// The radio's two ends of a lane of commands `W` and ends `E`.
pub struct Receives<'place, Lane, W, E, const CELLS: usize> {
    /// The commands.
    pub commands: CirculationReceive<'place, Lane, W, E, CELLS>,
    /// Their ends.
    pub ends: CirculationRaise<'place, Lane, W, E, CELLS>,
}

/// The controller's two ends of the same.
pub struct Sends<'place, Lane, W, E, const CELLS: usize> {
    /// The commands.
    pub commands: CirculationSend<'place, Lane, W, E, CELLS>,
    /// Their ends.
    pub ends: CirculationTake<'place, Lane, W, E, CELLS>,
}

/// The radio's ends of an access point's lanes, over blocks `B` and a port of capabilities `K`.
pub struct RadioEnd<
    'place,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    B,
    K: 'static,
    const CLIENTS: usize,
> {
    pub bss: Receives<'place, OfBss, BssWord<B, K, CLIENTS>, BssEndWord<B, K>, BSS_COMMANDS>,
    pub clients: Receives<
        'place,
        OfClients,
        OfClient<ClientWord, CLIENTS>,
        OfClient<ClientEndWord, CLIENTS>,
        CLIENTS,
    >,
    pub queries: Receives<
        'place,
        OfQueries,
        OfClient<QueryWord, CLIENTS>,
        OfClient<FrameEnd, CLIENTS>,
        CLIENTS,
    >,
    pub watches: Receives<
        'place,
        OfWatches,
        OfClient<WatchWord, CLIENTS>,
        OfClient<Watched, CLIENTS>,
        CLIENTS,
    >,
}

/// The controller's ends of the same.
pub struct ControllerEnd<
    'place,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    B,
    K: 'static,
    const CLIENTS: usize,
> {
    pub bss: Sends<'place, OfBss, BssWord<B, K, CLIENTS>, BssEndWord<B, K>, BSS_COMMANDS>,
    pub clients: Sends<
        'place,
        OfClients,
        OfClient<ClientWord, CLIENTS>,
        OfClient<ClientEndWord, CLIENTS>,
        CLIENTS,
    >,
    pub queries: Sends<
        'place,
        OfQueries,
        OfClient<QueryWord, CLIENTS>,
        OfClient<FrameEnd, CLIENTS>,
        CLIENTS,
    >,
    pub watches:
        Sends<'place, OfWatches, OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>,
}

impl<OfBss, OfClients, OfQueries, OfWatches, B, K, const CLIENTS: usize>
    ControllerEnd<'_, OfBss, OfClients, OfQueries, OfWatches, B, K, CLIENTS>
{
    /// Give `command` of the BSS to the radio.
    pub fn send_bss(&mut self, command: BssCommand<Ticket<OfBss, BSS_COMMANDS>, B, K, CLIENTS>) {
        let (ticket, word) = command.part();
        self.bss.commands.send(ticket, word);
    }

    /// Give `command` of a client.
    pub fn send_client(&mut self, command: ClientCommand<Ticket<OfClients, CLIENTS>, CLIENTS>) {
        let ClientCommand {
            client,
            ticket,
            word,
        } = command;
        self.clients.commands.send(ticket, (client, word));
    }

    /// Give the question `command`.
    pub fn send_query(&mut self, command: QueryCommand<Ticket<OfQueries, CLIENTS>, CLIENTS>) {
        let QueryCommand {
            client,
            ticket,
            word,
        } = command;
        self.queries.commands.send(ticket, (client, word));
    }

    /// Give the watch `command`.
    pub fn send_watch(&mut self, command: WatchCommand<Ticket<OfWatches, CLIENTS>, CLIENTS>) {
        let WatchCommand {
            client,
            ticket,
            word,
        } = command;
        self.watches.commands.send(ticket, (client, word));
    }

    /// The next end of the BSS's that the radio gave.
    pub fn take_bss(&mut self) -> Option<BssEnd<Ticket<OfBss, BSS_COMMANDS>, B, K>> {
        self.bss.ends.take().map(BssEnd::join)
    }

    /// The next of a client's.
    pub fn take_client(&mut self) -> Option<ClientEnd<Ticket<OfClients, CLIENTS>, CLIENTS>> {
        let (ticket, (client, word)) = self.clients.ends.take()?;
        Some(ClientEnd {
            client,
            ticket,
            word,
        })
    }

    /// The next of a question's.
    pub fn take_query(&mut self) -> Option<QueryEnd<Ticket<OfQueries, CLIENTS>, CLIENTS>> {
        let (ticket, (client, end)) = self.queries.ends.take()?;
        Some(QueryEnd {
            client,
            ticket,
            end,
        })
    }

    /// The next of a watch's.
    pub fn take_watch(&mut self) -> Option<WatchEnd<Ticket<OfWatches, CLIENTS>, CLIENTS>> {
        let (ticket, (client, what)) = self.watches.ends.take()?;
        Some(WatchEnd {
            client,
            ticket,
            what,
        })
    }
}

impl<
    'r,
    'id: 'r,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    P,
    S,
    X,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> RolesLanes<Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>, P, X>
    for RadioEnd<
        '_,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        <P as TxTypes>::Block,
        <P as PortBase<'id>>::Caps,
        CLIENTS,
    >
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>: AccessPointCommanded<
            'id,
            P,
            LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>,
            PEERS,
            CLIENTS,
            MSDU,
            BYTES,
            FRAMES,
        >,
    X: Surrounds<'id, P, PEERS, MSDU>,
{
    fn take_commands(
        &mut self,
        engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
        owed: Rest,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let mut rest = owed;
        while let Some(parted) = self.bss.commands.receive() {
            rest = rest.and(engine.bss(BssCommand::join(parted), turn));
        }
        while let Some((ticket, (client, word))) = self.clients.commands.receive() {
            let command = ClientCommand {
                client,
                ticket,
                word,
            };
            rest = rest.and(engine.client(command, turn));
        }
        while let Some((ticket, (client, word))) = self.queries.commands.receive() {
            let command = QueryCommand {
                client,
                ticket,
                word,
            };
            rest = rest.and(engine.query(command, turn));
        }
        while let Some((ticket, (client, word))) = self.watches.commands.receive() {
            engine.watch(WatchCommand {
                client,
                ticket,
                word,
            });
        }
        rest
    }

    /// The BSS's end is the last: its stop is told behind all others.
    fn give_ends(
        &mut self,
        engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
        owed: Rest,
        turn: &mut Turn<'_, P, X>,
    ) -> EndsGiven {
        let data = owed.and(engine.clients_follow(turn));
        let mut controller = Signal::Quiet;
        while let Some(ClientEnd {
            client,
            ticket,
            word,
        }) = engine.client_ended()
        {
            self.clients.ends.raise(ticket, (client, word));
            controller = Signal::Raised;
        }
        while let Some(QueryEnd {
            client,
            ticket,
            end,
        }) = engine.query_ended()
        {
            self.queries.ends.raise(ticket, (client, end));
            controller = Signal::Raised;
        }
        while let Some(WatchEnd {
            client,
            ticket,
            what,
        }) = engine.watch_ended()
        {
            self.watches.ends.raise(ticket, (client, what));
            controller = Signal::Raised;
        }
        while let Some(end) = engine.bss_ended(turn.port) {
            let (ticket, word) = end.part();
            self.bss.ends.raise(ticket, word);
            controller = Signal::Raised;
        }
        EndsGiven { data, controller }
    }
}
