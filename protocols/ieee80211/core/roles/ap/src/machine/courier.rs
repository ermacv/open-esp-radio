//! What the access point's commands to its engine wait on: a ticket each, the blocks of its frames,
//! and the places in which a BSS's facts, a client's link and its key cross. Each is here, or with
//! the engine until the command's end brings it back.
//!
//! What is out says what is on its way: the machine keeps no second record of it.

use core::mem::MaybeUninit;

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
use super::renewal::NetworkKey;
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

/// The tickets of the three lanes of the clients, one a client in each.
pub struct ClientTickets<T: AccessPointTypes, const CLIENTS: usize> {
    pub words: [ClientTicket<T>; CLIENTS],
    pub queries: [QueryTicket<T>; CLIENTS],
    pub watches: [WatchTicket<T>; CLIENTS],
}

/// The places in which a client's link and its key cross, one of each a client.
pub struct ClientRooms<const CLIENTS: usize> {
    pub links: [EmptyClientRoom; CLIENTS],
    pub keys: [EmptyKeyRoom; CLIENTS],
}

/// What an access point is given of the BSS's: the tickets of its lane, the blocks of its frames, for the program's
/// life, the places in which its facts and the key of its group cross, and the right to ask the curve's engine.
pub struct BssPermits<T: AccessPointTypes, K: 'static> {
    pub tickets: BssTickets<BssTicket<T>>,
    pub blocks: [T::Block; GIVEN_FRAMES],
    pub bss: EmptyBssRoom<K>,
    pub key: EmptyBssKeyRoom,
    pub curve: T::Curve,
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
    /// Nothing was given yet.
    const AWAY: Self = Self {
        word: Permit::Out(()),
        query: Permit::Out(()),
        watch: Permit::Out(()),
        link: Permit::Out(()),
        key: Permit::Out(()),
    };

    const fn is_home(&self) -> bool {
        self.word.is_home()
            && self.query.is_home()
            && self.watch.is_home()
            && self.link.is_home()
            && self.key.is_home()
    }
}

/// What the commands of an access point wait on: the tickets of its lanes, the blocks of its frames and the places of
/// what crosses, each here or out with a command. It lies in a place of the program's for its life, as large as the clients
/// make it. An access point has its handle ([`Occupied`]) from its making until every one of them is home again
/// ([`AccessPoint::give`](super::AccessPoint::give)); so who has the handle knows that nothing is out.
pub struct AccessPointPermits<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    frames: [Permit<Block<T>, TxTag<CLIENTS>>; GIVEN_FRAMES],
    start: Permit<Ticket<bss_kind::Start, T>, ()>,
    /// The engine has it from the start until the stop.
    facts: Permit<EmptyBssRoom<K>, ()>,
    bss_key: Permit<EmptyBssKeyRoom, ()>,
    protection: Permit<Ticket<bss_kind::Protection, T>, ()>,
    switch: Permit<Ticket<bss_kind::Switch, T>, ()>,
    group_key: Permit<Ticket<bss_kind::GroupKey, T>, ()>,
    closes: Permit<Ticket<bss_kind::Closes, T>, ()>,
    stop: Permit<Ticket<bss_kind::Stop, T>, ()>,
    clients: [OfClient<T>; CLIENTS],
    /// The right to ask the curve's engine: out with an operation, back with its completion.
    curve: Permit<T::Curve, ()>,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> AccessPointPermits<T, K, CLIENTS> {
    /// Nothing was given yet.
    const AWAY: Self = Self {
        frames: [const { Permit::Out(TxTag::Reply) }; GIVEN_FRAMES],
        start: Permit::Out(()),
        facts: Permit::Out(()),
        bss_key: Permit::Out(()),
        protection: Permit::Out(()),
        switch: Permit::Out(()),
        group_key: Permit::Out(()),
        closes: Permit::Out(()),
        stop: Permit::Out(()),
        clients: [const { OfClient::AWAY }; CLIENTS],
        curve: Permit::Out(()),
    };

    /// All of them in `place`, one after another: nothing of their size is made elsewhere.
    pub fn place(
        place: &mut MaybeUninit<Self>,
        bss: BssPermits<T, K>,
        tickets: ClientTickets<T, CLIENTS>,
        rooms: ClientRooms<CLIENTS>,
    ) -> Occupied<'_, Self> {
        let mut permits = Occupied::fill(place, Self::AWAY);
        let BssPermits {
            tickets: lane,
            blocks,
            bss,
            key,
            curve,
        } = bss;
        for (frame, given) in permits
            .frames
            .iter_mut()
            .zip(lane.frames.into_iter().zip(blocks))
        {
            *frame = Permit::Home(given);
        }
        permits.start = Permit::Home(lane.start);
        permits.facts = Permit::Home(bss);
        permits.bss_key = Permit::Home(key);
        permits.protection = Permit::Home(lane.protection);
        permits.switch = Permit::Home(lane.switch);
        permits.group_key = Permit::Home(lane.group_key);
        permits.closes = Permit::Home(lane.closes);
        permits.stop = Permit::Home(lane.stop);
        permits.curve = Permit::Home(curve);
        let ClientTickets {
            words,
            queries,
            watches,
        } = tickets;
        for (client, word) in permits.clients.iter_mut().zip(words) {
            client.word = Permit::Home(word);
        }
        for (client, query) in permits.clients.iter_mut().zip(queries) {
            client.query = Permit::Home(query);
        }
        for (client, watch) in permits.clients.iter_mut().zip(watches) {
            client.watch = Permit::Home(watch);
        }
        for (client, link) in permits.clients.iter_mut().zip(rooms.links) {
            client.link = Permit::Home(link);
        }
        for (client, key) in permits.clients.iter_mut().zip(rooms.keys) {
            client.key = Permit::Home(key);
        }
        permits
    }
}

/// What a test takes of the permits to put the lanes together again.
#[cfg(any(test, feature = "test-support"))]
pub struct Apart<T: AccessPointTypes, const CLIENTS: usize> {
    pub tickets: BssTickets<BssTicket<T>>,
    pub blocks: [T::Block; GIVEN_FRAMES],
    pub clients: ClientTickets<T, CLIENTS>,
}

#[cfg(any(test, feature = "test-support"))]
impl<T: AccessPointTypes, K, const CLIENTS: usize> AccessPointPermits<T, K, CLIENTS> {
    /// All of the tickets and the blocks, of permits that an access point gave.
    pub fn apart(&mut self) -> Option<Apart<T, CLIENTS>> {
        let mut frames = heapless::Vec::<_, GIVEN_FRAMES>::new();
        let mut blocks = heapless::Vec::<_, GIVEN_FRAMES>::new();
        for frame in &mut self.frames {
            let (ticket, block) = frame.take(TxTag::Reply)?;
            frames.push(ticket).ok()?;
            blocks.push(block).ok()?;
        }
        let mut words = heapless::Vec::<_, CLIENTS>::new();
        let mut queries = heapless::Vec::<_, CLIENTS>::new();
        let mut watches = heapless::Vec::<_, CLIENTS>::new();
        for client in &mut self.clients {
            words.push(client.word.take(())?).ok()?;
            queries.push(client.query.take(())?).ok()?;
            watches.push(client.watch.take(())?).ok()?;
        }
        Some(Apart {
            tickets: BssTickets {
                frames: frames.into_array().ok()?,
                start: self.start.take(())?,
                protection: self.protection.take(())?,
                switch: self.switch.take(())?,
                group_key: self.group_key.take(())?,
                closes: self.closes.take(())?,
                stop: self.stop.take(())?,
            },
            blocks: blocks.into_array().ok()?,
            clients: ClientTickets {
                words: words.into_array().ok()?,
                queries: queries.into_array().ok()?,
                watches: watches.into_array().ok()?,
            },
        })
    }
}

/// The permits of an access point, as it has them.
pub(super) enum Courier<'p, T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Holds(Occupied<'p, AccessPointPermits<T, K, CLIENTS>>),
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

impl<'p, T: AccessPointTypes, K, const CLIENTS: usize> Courier<'p, T, K, CLIENTS> {
    fn permits(&self) -> Option<&AccessPointPermits<T, K, CLIENTS>> {
        match self {
            Self::Holds(permits) => Some(permits),
            Self::Empty => None,
        }
    }

    fn permits_mut(&mut self) -> Option<&mut AccessPointPermits<T, K, CLIENTS>> {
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
                && has.closes.is_home()
                && has.stop.is_home()
                && has.protection.is_home()
                && has.switch.is_home()
                && has.group_key.is_home()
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
                && has.group_key.is_home()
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

    /// Tell it the group's next key.
    pub(super) fn group_key(&mut self, key: NetworkKey) -> Option<Command<T, K, CLIENTS>> {
        let NetworkKey { key_id, key } = key;
        let has = self.permits_mut()?;
        let room = has.bss_key.take(())?;
        let ticket = has.group_key.take(())?;
        Some(BssCommand::GroupKey(
            ticket,
            key_id,
            Occupied::fill(room, key),
        ))
    }

    /// Tell it that the network closes: nothing waits for a client that sleeps any more.
    pub(super) fn closes(&mut self) -> Option<Command<T, K, CLIENTS>> {
        let ticket = self.permits_mut()?.closes.take(())?;
        Some(BssCommand::Closes(ticket))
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

    /// The word that the network closes ended.
    pub(super) fn closed(&mut self, ticket: Ticket<bss_kind::Closes, T>) -> Option<()> {
        self.permits_mut()?.closes.back(ticket)
    }

    /// The word of the members' protection ended.
    pub(super) fn protected(&mut self, ticket: Ticket<bss_kind::Protection, T>) -> Option<()> {
        self.permits_mut()?.protection.back(ticket)
    }

    /// The word of a switch ended.
    pub(super) fn switches(&mut self, ticket: Ticket<bss_kind::Switch, T>) -> Option<()> {
        self.permits_mut()?.switch.back(ticket)
    }

    /// The word of the group's new key ended, and brought the key's place.
    pub(super) fn group_keyed(
        &mut self,
        ticket: Ticket<bss_kind::GroupKey, T>,
        room: EmptyBssKeyRoom,
    ) -> Option<()> {
        let has = self.permits_mut()?;
        let _: Option<()> = has.bss_key.back(room);
        has.group_key.back(ticket)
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
    pub(super) fn give(&mut self) -> Option<Occupied<'p, AccessPointPermits<T, K, CLIENTS>>> {
        let asks = self.permits().is_some_and(|has| has.curve.is_home());
        if !(self.quiet() && self.may_start() && asks) {
            return None;
        }
        match core::mem::replace(self, Self::Empty) {
            Self::Holds(permits) => Some(permits),
            // They were given.
            Self::Empty => None,
        }
    }
}

#[cfg(test)]
impl<T: AccessPointTypes, K, const CLIENTS: usize> Courier<'_, T, K, CLIENTS> {
    /// Which frame is on its way with the ticket of `at`.
    pub(super) fn tag(&self, at: Index<GIVEN_FRAMES>) -> Option<TxTag<CLIENTS>> {
        match at.entry(&self.permits()?.frames) {
            Permit::Out(tag) => Some(*tag),
            Permit::Home(_) => None,
        }
    }
}
