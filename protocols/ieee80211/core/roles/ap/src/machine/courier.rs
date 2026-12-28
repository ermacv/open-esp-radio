//! What the access point's commands to its engine wait on: a ticket each, the blocks of its frames,
//! and the places in which a BSS's facts, a client's link and its key cross. Each is here, or with
//! the engine until the command's end brings it back.
//!
//! What is out says what is on its way: the machine keeps no second record of it.

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointTickets, BssCommand, BssFacts, BssKeys, BssSwitch, BssTickets, Client,
    ClientCommand, ClientEnd, ClientEndWord, ClientWord, EmptyBssKeyRoom, EmptyBssRoom,
    EmptyClientRoom, EmptyKeyRoom, EmptyRooms, FrameKeys, FrameOrder, FrameTicket, FrameTo,
    GIVEN_FRAMES, GivenFrame, Keys, NewKey, NotStarted, Permit, QueryCommand, QueryWord, Starts,
    Then, TicketOf, WatchCommand, WatchWord, bss_kind,
};
use oer_protocols_ieee80211_core_datapath::plane::ClientLink;
use oer_protocols_ieee80211_core_upper_mac::block_ack::Agreed;
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::Spp;

use super::AP_FRAME_CAPACITY;
use super::run::NetworkKey;
use crate::client::{Lies, Ready, Told};

/// What an access point shares with its engine.
pub trait AccessPointTypes {
    /// The tickets of its four lanes.
    type Tickets: AccessPointTickets;
    /// The buffer that the port lent for a frame of the access point's. The longest is of
    /// [`AP_FRAME_CAPACITY`] octets; one that does not fit does not go.
    type Block: FrameRoom;
    /// The right to ask the curve's engine: spent by an operation, and back with its completion.
    type Curve;
}

/// The ticket of a command of the BSS's lane.
pub(super) type BssTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Bss;
/// Of a client's.
pub(super) type ClientTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Client;
/// Of a question.
pub(super) type QueryTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Query;
/// Of a watch.
pub(super) type WatchTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Watch;

/// The tickets of a client's place and the places in which its link and its key cross.
pub struct ClientPermits<T: AccessPointTypes> {
    pub word: ClientTicket<T>,
    pub query: QueryTicket<T>,
    pub watch: WatchTicket<T>,
    pub link: EmptyClientRoom,
    pub key: EmptyKeyRoom,
}

/// The tickets of an access point's lanes, the blocks of its frames and the places of what crosses,
/// which lie in statics: the composition gives them with the lanes, and an idle access point gives
/// them back ([`AccessPoint::give`](super::AccessPoint::give)).
pub struct AccessPointPermits<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    pub tickets: BssTickets<BssTicket<T>>,
    /// The blocks that the port lent, one a frame.
    pub blocks: [T::Block; GIVEN_FRAMES],
    pub bss: EmptyBssRoom<K>,
    /// The place in which the key of its group crosses.
    pub key: EmptyBssKeyRoom,
    pub clients: [ClientPermits<T>; CLIENTS],
    /// The right to ask the curve's engine.
    pub curve: T::Curve,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> AccessPointPermits<T, K, CLIENTS> {
    /// Give the blocks back to the port, which lent them: [`AccessPointReturns::next_return`] has the commands.
    pub fn returns(self) -> AccessPointReturns<T, K, CLIENTS> {
        let Self {
            tickets:
                BssTickets {
                    frames: [one, two, three, four],
                    start,
                    protection,
                    switch,
                    stop,
                },
            blocks: [first, second, third, fourth],
            bss,
            key,
            clients,
            curve,
        } = self;
        AccessPointReturns {
            frames: [
                Returning::Here(one, first),
                Returning::Here(two, second),
                Returning::Here(three, third),
                Returning::Here(four, fourth),
            ],
            start,
            protection,
            switch,
            stop,
            bss,
            key,
            clients,
            curve,
        }
    }
}

/// Where a block is that goes back to the port.
enum Returning<T: AccessPointTypes> {
    Here(FrameTicket<BssTicket<T>>, T::Block),
    Out,
    Back(FrameTicket<BssTicket<T>>),
}

/// The permits of an access point whose blocks are on their way to the port.
pub struct AccessPointReturns<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    frames: [Returning<T>; GIVEN_FRAMES],
    start: Ticket<bss_kind::Start, T>,
    protection: Ticket<bss_kind::Protection, T>,
    switch: Ticket<bss_kind::Switch, T>,
    stop: Ticket<bss_kind::Stop, T>,
    bss: EmptyBssRoom<K>,
    key: EmptyBssKeyRoom,
    clients: [ClientPermits<T>; CLIENTS],
    curve: T::Curve,
}

/// What the return of one block comes to.
pub enum BlockReturned<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    /// Another is on its way yet.
    Yet(AccessPointReturns<T, K, CLIENTS>),
    /// The port has them all.
    All(AccessPointLeft<T, K, CLIENTS>),
}

/// What an access point leaves whose blocks the port has again: every ticket of its lanes, for their
/// reunion, and the places of what crossed.
pub struct AccessPointLeft<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    pub tickets: BssTickets<BssTicket<T>>,
    pub bss: EmptyBssRoom<K>,
    pub key: EmptyBssKeyRoom,
    pub clients: [ClientPermits<T>; CLIENTS],
    /// The right to ask the curve's engine.
    pub curve: T::Curve,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> AccessPointReturns<T, K, CLIENTS> {
    /// The command that gives the next block back.
    pub fn next_return(&mut self) -> Option<BssCommand<BssTicket<T>, T::Block, K, CLIENTS>> {
        self.frames
            .iter_mut()
            .find_map(|frame| match core::mem::replace(frame, Returning::Out) {
                Returning::Here(ticket, block) => Some(BssCommand::Return(ticket, block)),
                other @ (Returning::Out | Returning::Back(_)) => {
                    *frame = other;
                    None
                }
            })
    }

    /// The port has the block of the command that ended with `ticket`.
    pub fn returned(mut self, ticket: FrameTicket<BssTicket<T>>) -> BlockReturned<T, K, CLIENTS> {
        let at = ticket.at();
        *at.slot(&mut self.frames) = Returning::Back(ticket);
        match self.frames {
            [
                Returning::Back(one),
                Returning::Back(two),
                Returning::Back(three),
                Returning::Back(four),
            ] => BlockReturned::All(AccessPointLeft {
                tickets: BssTickets {
                    frames: [one, two, three, four],
                    start: self.start,
                    protection: self.protection,
                    switch: self.switch,
                    stop: self.stop,
                },
                bss: self.bss,
                key: self.key,
                clients: self.clients,
                curve: self.curve,
            }),
            frames => BlockReturned::Yet(Self { frames, ..self }),
        }
    }
}

/// Which frame is on its way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TxTag<const CLIENTS: usize> {
    /// A frame to an address without a client's place.
    Reply,
    /// A frame of an SAE exchange.
    Sae,
    /// Of the client of this place.
    Client(Index<CLIENTS>),
}

/// The ticket of a kind `W` of the BSS's commands.
type Ticket<W, T> = TicketOf<W, BssTicket<T>>;
/// The block of a frame, with its ticket.
type Block<T> = (FrameTicket<BssTicket<T>>, <T as AccessPointTypes>::Block);

/// What the commands of one client wait on.
struct OfClient<T: AccessPointTypes> {
    word: Permit<ClientTicket<T>, ()>,
    query: Permit<QueryTicket<T>, ()>,
    watch: Permit<WatchTicket<T>, ()>,
    link: Permit<EmptyClientRoom, ()>,
    key: Permit<EmptyKeyRoom, ()>,
}

impl<T: AccessPointTypes> OfClient<T> {
    const fn is_home(&self) -> bool {
        self.word.is_home()
            && self.query.is_home()
            && self.watch.is_home()
            && self.link.is_home()
            && self.key.is_home()
    }

    /// Everything, of a client whose commands ended.
    fn give(self) -> Option<ClientPermits<T>> {
        match self {
            Self {
                word: Permit::Home(word),
                query: Permit::Home(query),
                watch: Permit::Home(watch),
                link: Permit::Home(link),
                key: Permit::Home(key),
            } => Some(ClientPermits {
                word,
                query,
                watch,
                link,
                key,
            }),
            _ => None,
        }
    }
}

/// What the commands wait on, a place a ticket.
pub(super) struct Permits<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    frames: [Permit<Block<T>, TxTag<CLIENTS>>; GIVEN_FRAMES],
    start: Permit<Ticket<bss_kind::Start, T>, ()>,
    /// The engine has it from the start until the stop.
    facts: Permit<EmptyBssRoom<K>, ()>,
    bss_key: Permit<EmptyBssKeyRoom, ()>,
    protection: Permit<Ticket<bss_kind::Protection, T>, ()>,
    switch: Permit<Ticket<bss_kind::Switch, T>, ()>,
    stop: Permit<Ticket<bss_kind::Stop, T>, ()>,
    clients: [OfClient<T>; CLIENTS],
    /// The right to ask the curve's engine: out with an operation, back with its completion.
    curve: Permit<T::Curve, ()>,
}

/// The commands of an access point.
pub(super) enum Courier<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Holds(Permits<T, K, CLIENTS>),
    /// The access point gave its permits back.
    Empty,
}

/// A frame that was encoded, with its ticket.
pub(super) struct Made<T: AccessPointTypes, const CLIENTS: usize>(
    FrameTicket<BssTicket<T>>,
    FrameTo<CLIENTS>,
    GivenFrame<T::Block>,
);

/// No frame was made: its block was away or too short, or its writer wrote none. It ends as one
/// that did not go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct NotMade;

/// A command of the BSS's.
pub(super) type Command<T, K, const CLIENTS: usize> =
    BssCommand<BssTicket<T>, <T as AccessPointTypes>::Block, K, CLIENTS>;

impl<T: AccessPointTypes, const CLIENTS: usize> Made<T, CLIENTS> {
    /// The same, followed by `then`.
    pub(super) fn then(self, then: Then) -> Self {
        let Self(ticket, to, frame) = self;
        Self(ticket, to, frame.then(then))
    }

    /// The same behind `keys`.
    pub(super) fn behind(self, keys: FrameKeys) -> Self {
        let Self(ticket, to, frame) = self;
        Self(ticket, to, frame.behind(keys))
    }

    pub(super) fn command<K>(self) -> Command<T, K, CLIENTS> {
        let Self(ticket, to, frame) = self;
        BssCommand::Frame(ticket, to, frame)
    }
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> Courier<T, K, CLIENTS> {
    pub(super) fn new(permits: AccessPointPermits<T, K, CLIENTS>) -> Self {
        let AccessPointPermits {
            tickets,
            blocks,
            bss,
            key,
            clients,
            curve,
        } = permits;
        let [first, second, third, fourth] = blocks;
        let [one, two, three, four] = tickets.frames;
        Self::Holds(Permits {
            frames: [(one, first), (two, second), (three, third), (four, fourth)].map(Permit::Home),
            start: Permit::Home(tickets.start),
            facts: Permit::Home(bss),
            bss_key: Permit::Home(key),
            protection: Permit::Home(tickets.protection),
            switch: Permit::Home(tickets.switch),
            stop: Permit::Home(tickets.stop),
            clients: clients.map(|client| OfClient {
                word: Permit::Home(client.word),
                query: Permit::Home(client.query),
                watch: Permit::Home(client.watch),
                link: Permit::Home(client.link),
                key: Permit::Home(client.key),
            }),
            curve: Permit::Home(curve),
        })
    }

    const fn permits(&self) -> Option<&Permits<T, K, CLIENTS>> {
        match self {
            Self::Holds(permits) => Some(permits),
            Self::Empty => None,
        }
    }

    const fn permits_mut(&mut self) -> Option<&mut Permits<T, K, CLIENTS>> {
        match self {
            Self::Holds(permits) => Some(permits),
            Self::Empty => None,
        }
    }

    /// Whether a frame may be made: a block is here.
    pub(super) fn has_block(&self) -> bool {
        self.permits()
            .is_some_and(|has| has.frames.iter().any(Permit::is_home))
    }

    /// Whether the frame of `tag` is on its way.
    pub(super) fn is_out(&self, tag: TxTag<CLIENTS>) -> bool {
        self.permits().is_some_and(|has| {
            has.frames
                .iter()
                .any(|frame| matches!(frame, Permit::Out(out) if *out == tag))
        })
    }

    /// What may be done for the client of `place` now.
    pub(super) fn ready(&self, place: Index<CLIENTS>) -> Ready {
        let quiet = !self.is_out(TxTag::Client(place));
        let Some(client) = self.permits().map(|has| place.entry(&has.clients)) else {
            return Ready::NOTHING;
        };
        let lies = |home| if home { Lies::Here } else { Lies::Away };
        Ready {
            block: lies(self.has_block()),
            // The place of its key comes home with a frame.
            frame: lies(quiet && client.key.is_home()),
            word: lies(client.word.is_home() && client.link.is_home()),
            query: lies(client.query.is_home()),
            watch: lies(client.watch.is_home()),
        }
    }

    /// Whether a run may start: the last one's start, its stop and its protection ended, and every
    /// word and watch of its clients. No order holds between the lanes and their cells, so what of the last
    /// run was read behind the start would be the new one's: a link of nobody's, a protection that
    /// no member asks for.
    pub(super) fn may_start(&self) -> bool {
        self.permits().is_some_and(|has| {
            has.start.is_home()
                && has.facts.is_home()
                && has.bss_key.is_home()
                && has.stop.is_home()
                && has.protection.is_home()
                && has.switch.is_home()
                && has
                    .clients
                    .iter()
                    .all(|client| client.word.is_home() && client.watch.is_home())
        })
    }

    /// Whether every command ended but one that starts or stops the BSS.
    pub(super) fn quiet(&self) -> bool {
        self.permits().is_none_or(|has| {
            has.frames.iter().all(Permit::is_home)
                && has.protection.is_home()
                && has.switch.is_home()
                && has.clients.iter().all(OfClient::is_home)
        })
    }

    /// Whether the right to ask the curve's engine is here: no operation is on its way.
    pub(super) fn may_compute(&self) -> bool {
        self.permits().is_some_and(|has| has.curve.is_home())
    }

    /// The right to ask the curve's engine; `None` while an operation is on its way.
    pub(super) fn curve(&mut self) -> Option<T::Curve> {
        self.permits_mut()?.curve.take(())
    }

    /// An operation ended, and the right is here again.
    pub(super) fn curve_ended(&mut self, right: T::Curve) {
        if let Some(has) = self.permits_mut() {
            let _: Option<()> = has.curve.back(right);
        }
    }

    /// Whether the protection of the members may be told.
    pub(super) fn may_protect(&self) -> bool {
        self.permits().is_some_and(|has| has.protection.is_home())
    }

    /// The frame `tag` that `write` encodes for `to`, as `order` says.
    ///
    /// # Errors
    ///
    /// There is none.
    pub(super) fn frame(
        &mut self,
        (tag, to): (TxTag<CLIENTS>, FrameTo<CLIENTS>),
        order: FrameOrder,
        write: impl FnOnce(&mut [u8; AP_FRAME_CAPACITY]) -> Option<Length<AP_FRAME_CAPACITY>>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let mut frames = self.permits_mut().ok_or(NotMade)?.frames.iter_mut();
        let slot = frames.find(|frame| frame.is_home()).ok_or(NotMade)?;
        let (ticket, block) = slot.take(tag).ok_or(NotMade)?;
        let given = GivenFrame::encode(block, order, |octets| {
            let place = octets.first_chunk_mut()?;
            let length = write(place)?;
            Some(length.prefix_mut(place))
        });
        match given {
            Ok(given) => Ok(Made(ticket, to, given)),
            Err(block) => {
                let _: Option<TxTag<CLIENTS>> = slot.back((ticket, block));
                Err(NotMade)
            }
        }
    }

    /// `key` in the place in which the key of the client at `place` crosses.
    pub(super) fn key(&mut self, place: Index<CLIENTS>, key: NewKey) -> FrameKeys {
        let room = self
            .permits_mut()
            .and_then(|has| place.slot(&mut has.clients).key.take(()));
        Keys {
            pairwise: room.map(|room| Occupied::fill(room, key)),
            group: None,
        }
    }

    /// Start the BSS of `facts`, with the `key` of its group.
    pub(super) fn start(
        &mut self,
        facts: BssFacts<K>,
        key: Option<NetworkKey>,
    ) -> Option<Command<T, K, CLIENTS>> {
        let has = self.permits_mut()?;
        let keys = match key {
            None => BssKeys::Open,
            Some(NetworkKey { key_id, key }) => BssKeys::Ccmp128 {
                // The RSN elements announce no such handling.
                spp: Spp::NotNegotiated,
                key_id,
                key: Occupied::fill(has.bss_key.take(())?, key),
            },
        };
        let room = has.facts.take(())?;
        let ticket = has.start.take(())?;
        Some(BssCommand::Start(ticket, Occupied::fill(room, facts), keys))
    }

    /// Tell what its members ask of every transmitter.
    pub(super) fn protect(
        &mut self,
        protection: ApBssProtection,
    ) -> Option<Command<T, K, CLIENTS>> {
        let ticket = self.permits_mut()?.protection.take(())?;
        Some(BssCommand::Protection(ticket, protection))
    }

    /// Whether a switch may be told.
    pub(super) fn may_switch(&self) -> bool {
        self.permits().is_some_and(|has| has.switch.is_home())
    }

    /// Tell it where the BSS moves.
    pub(super) fn switch(&mut self, switch: BssSwitch) -> Option<Command<T, K, CLIENTS>> {
        let ticket = self.permits_mut()?.switch.take(())?;
        Some(BssCommand::Switch(ticket, switch))
    }

    /// Leave the interface empty, the last command of a run.
    pub(super) fn stop(&mut self) -> Option<Command<T, K, CLIENTS>> {
        let ticket = self.permits_mut()?.stop.take(())?;
        Some(BssCommand::Stop(ticket))
    }

    /// Tell `word` of the client at `place`; `None` while another is on its way.
    fn word(
        &mut self,
        place: Index<CLIENTS>,
        word: ClientWord,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        let has = self.permits_mut()?;
        let ticket = place.slot(&mut has.clients).word.take(())?;
        Some(ClientCommand {
            client: Client::of_index(place),
            ticket,
            word,
        })
    }

    /// Make the client's `link`.
    pub(super) fn link(
        &mut self,
        place: Index<CLIENTS>,
        link: ClientLink,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        let has = self.permits_mut()?;
        let room = place.slot(&mut has.clients).link.take(())?;
        self.word(place, ClientWord::Link(Occupied::fill(room, link)))
    }

    /// Let its data go.
    pub(super) fn release(
        &mut self,
        place: Index<CLIENTS>,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        self.word(place, ClientWord::Release)
    }

    /// End its link.
    pub(super) fn unlink(
        &mut self,
        place: Index<CLIENTS>,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        self.word(place, ClientWord::Unlink)
    }

    /// Read what the engine knows of it.
    pub(super) fn reads(
        &mut self,
        place: Index<CLIENTS>,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        self.word(place, ClientWord::Reads)
    }

    /// Tell what `tid` of it has.
    pub(super) fn agreement(
        &mut self,
        place: Index<CLIENTS>,
        tid: WmmUserPriority,
        agreed: Agreed,
    ) -> Option<ClientCommand<ClientTicket<T>, CLIENTS>> {
        self.word(place, ClientWord::Agreement(tid, agreed))
    }

    /// Have the TIDs `of` of it watched; `None` while they are.
    pub(super) fn watch(
        &mut self,
        place: Index<CLIENTS>,
        of: Priorities,
    ) -> Option<WatchCommand<WatchTicket<T>, CLIENTS>> {
        let has = self.permits_mut()?;
        let ticket = place.slot(&mut has.clients).watch.take(())?;
        Some(WatchCommand {
            client: Client::of_index(place),
            ticket,
            word: WatchWord { of },
        })
    }

    /// Ask it something, or tell it the end of an agreement; `None` while a question is on its way.
    pub(super) fn ask(
        &mut self,
        place: Index<CLIENTS>,
        word: QueryWord,
    ) -> Option<QueryCommand<QueryTicket<T>, CLIENTS>> {
        let has = self.permits_mut()?;
        let ticket = place.slot(&mut has.clients).query.take(())?;
        Some(QueryCommand {
            client: Client::of_index(place),
            ticket,
            word,
        })
    }

    /// The frame of `ticket` ended, and its block and the place of its key came home: which it
    /// was.
    pub(super) fn frame_ended(
        &mut self,
        ticket: FrameTicket<BssTicket<T>>,
        block: T::Block,
        rooms: EmptyRooms,
    ) -> Option<TxTag<CLIENTS>> {
        let has = self.permits_mut()?;
        let at = ticket.at();
        let tag = at.slot(&mut has.frames).back((ticket, block))?;
        if let (TxTag::Client(place), Some(room)) = (tag, rooms.pairwise) {
            let _: Option<()> = place.slot(&mut has.clients).key.back(room);
        }
        Some(tag)
    }

    /// The start ended: what it came to.
    pub(super) fn started(
        &mut self,
        ticket: Ticket<bss_kind::Start, T>,
        starts: Starts<K>,
        key: Option<EmptyBssKeyRoom>,
    ) -> Option<Result<Instant, NotStarted>> {
        let has = self.permits_mut()?;
        if let Some(room) = key {
            let _: Option<()> = has.bss_key.back(room);
        }
        let starts = match starts {
            Starts::Started(zero) => Ok(zero),
            Starts::Refused(why, room) => {
                let _: Option<()> = has.facts.back(room);
                Err(why)
            }
        };
        has.start.back(ticket).map(|()| starts)
    }

    /// The word of the members' protection ended.
    pub(super) fn protected(&mut self, ticket: Ticket<bss_kind::Protection, T>) -> Option<()> {
        self.permits_mut()?.protection.back(ticket)
    }

    /// The word of a switch ended.
    pub(super) fn switches(&mut self, ticket: Ticket<bss_kind::Switch, T>) -> Option<()> {
        self.permits_mut()?.switch.back(ticket)
    }

    /// The stop ended, and brought the place of the BSS's facts.
    pub(super) fn stopped(
        &mut self,
        ticket: Ticket<bss_kind::Stop, T>,
        room: Option<EmptyBssRoom<K>>,
    ) -> Option<()> {
        let has = self.permits_mut()?;
        if let Some(room) = room {
            let _: Option<()> = has.facts.back(room);
        }
        has.stop.back(ticket)
    }

    /// A client's word ended: whose it was, and what it came to.
    pub(super) fn client_ended(
        &mut self,
        end: ClientEnd<ClientTicket<T>, CLIENTS>,
    ) -> Option<(Index<CLIENTS>, Told)> {
        let ClientEnd {
            client,
            ticket,
            word,
        } = end;
        let place = client.index();
        let has = place.slot(&mut self.permits_mut()?.clients);
        let () = has.word.back(ticket)?;
        let told = match word {
            ClientEndWord::Linked(done, room) => {
                let () = has.link.back(room)?;
                Told::Linked(done)
            }
            ClientEndWord::Reads(reading) => Told::Read(reading),
            ClientEndWord::Released(_) | ClientEndWord::Unlinked | ClientEndWord::Agreed => {
                Told::Nothing
            }
        };
        Some((place, told))
    }

    /// A question ended: whose it was.
    pub(super) fn query_ended(
        &mut self,
        client: Client<CLIENTS>,
        ticket: QueryTicket<T>,
    ) -> Option<Index<CLIENTS>> {
        let place = client.index();
        let () = place
            .slot(&mut self.permits_mut()?.clients)
            .query
            .back(ticket)?;
        Some(place)
    }

    /// A watch ended: whose it was.
    pub(super) fn watch_ended(
        &mut self,
        client: Client<CLIENTS>,
        ticket: WatchTicket<T>,
    ) -> Option<Index<CLIENTS>> {
        let place = client.index();
        let () = place
            .slot(&mut self.permits_mut()?.clients)
            .watch
            .back(ticket)?;
        Some(place)
    }

    /// Everything, once nothing is on its way.
    pub(super) fn give(&mut self) -> Option<AccessPointPermits<T, K, CLIENTS>> {
        let asks = self.permits().is_some_and(|has| has.curve.is_home());
        if !(self.quiet() && self.may_start() && asks) {
            return None;
        }
        let Self::Holds(Permits {
            frames:
                [
                    Permit::Home((one, first)),
                    Permit::Home((two, second)),
                    Permit::Home((three, third)),
                    Permit::Home((four, fourth)),
                ],
            start: Permit::Home(start),
            facts: Permit::Home(bss),
            bss_key: Permit::Home(key),
            protection: Permit::Home(protection),
            switch: Permit::Home(switch),
            stop: Permit::Home(stop),
            clients,
            curve: Permit::Home(curve),
        }) = core::mem::replace(self, Self::Empty)
        else {
            // Everything is home, or was given.
            return None;
        };
        let clients: heapless::Vec<_, CLIENTS> =
            clients.into_iter().filter_map(OfClient::give).collect();
        Some(AccessPointPermits {
            tickets: BssTickets {
                frames: [one, two, three, four],
                start,
                protection,
                switch,
                stop,
            },
            blocks: [first, second, third, fourth],
            bss,
            key,
            clients: clients.into_array().ok()?,
            curve,
        })
    }
}

#[cfg(test)]
impl<T: AccessPointTypes, K, const CLIENTS: usize> Courier<T, K, CLIENTS> {
    /// Which frame is on its way with the ticket of `at`.
    pub(super) fn tag(&self, at: Index<GIVEN_FRAMES>) -> Option<TxTag<CLIENTS>> {
        match at.entry(&self.permits()?.frames) {
            Permit::Out(tag) => Some(*tag),
            Permit::Home(_) => None,
        }
    }
}
