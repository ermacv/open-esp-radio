//! The service's side of its seats: it hears them, gives them what the core
//! has for them, and ends with them.

use core::mem::{MaybeUninit, replace};
use core::task::{Context, Poll};
use heapless::Vec;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_protocols_network_core::{
    Accepted, Block, ConnectRefused, ConnectionId, ConnectionOptions, Connections, Connects, End,
    Group, Hears, ListenOptions, ListenRefused, ListenerId, Looks, NetEvent, NetworkOwner, NoTcp,
    NotEnded, Progress, Read, Remote, Serves, Stored, Streams, WindowBlocks,
};

use super::connection::Acknowledged;
use super::lanes::{
    Call, Fares, Lanes, ListenerNumber, Peer, Role, SideOf, StreamLanes, Told, Wants,
};
use super::plan::{Kept, Plan, Share, Waiting};
use super::seat::{NotOpened, Seat, Server};

/// A port to listen on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Listen {
    pub port: u16,
    /// How many strangers may wait at once, in their handshake or for a seat.
    /// Every listener's together are the plan's
    /// [`Waiting::connections`](super::Waiting::connections) at most.
    pub waiting: u8,
    /// Each connection's.
    pub options: ConnectionOptions,
}

/// Why a port is not listened on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoListener {
    Refused(ListenRefused),
    /// More would wait than the plan has memory and places for.
    Waiting,
}

/// A port is not listened on, and the `seats` for it are back. Nothing moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotListening<S> {
    pub reason: NoListener,
    pub seats: S,
}

/// The servers of a port, or its seats back.
pub type Listens<'a, 'm, B, const SIZE: usize, const N: usize> =
    Result<[Server<'a, 'm, B, SIZE>; N], NotListening<[Seat<'a, 'm, B, SIZE>; N]>>;

/// What a seat asks of the core, with the pool and the port it stands on.
pub(crate) trait Holds<'m, B, const SIZE: usize> {
    fn connect(
        &mut self,
        now: Instant,
        call: Call,
        window: WindowBlocks,
    ) -> Result<ConnectionId<B>, ConnectRefused>;
    fn listen(&mut self, port: u16, options: ListenOptions)
    -> Result<ListenerId<B>, ListenRefused>;
    fn accept(&mut self, listener: &ListenerId<B>, window: WindowBlocks) -> Option<Accepted<B>>;
    fn unlisten(
        &mut self,
        now: Instant,
        listener: ListenerId<B>,
        events: &mut impl EventSink<NetEvent>,
    );
    /// The block comes back if the stream does not take it.
    fn write(
        &mut self,
        now: Instant,
        id: &ConnectionId<B>,
        block: Block<'m, B, SIZE>,
    ) -> Result<(), Block<'m, B, SIZE>>;
    /// `None`: nothing now.
    fn read(&mut self, id: &ConnectionId<B>) -> Option<Read<'m, B, SIZE>>;
    fn finish(&mut self, now: Instant, id: &ConnectionId<B>);
    fn cut(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) -> End;
    fn stands(&self, id: &ConnectionId<B>) -> (Progress, Stored);
    fn take_end(&mut self, id: ConnectionId<B>) -> Result<End, NotEnded<B>>;
    fn take(&mut self) -> Option<Block<'m, B, SIZE>>;
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Connects<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Holds<'m, B, SIZE>
    for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    fn connect(
        &mut self,
        now: Instant,
        Call { remote, options }: Call,
        window: WindowBlocks,
    ) -> Result<ConnectionId<B>, ConnectRefused> {
        Self::connect(self, now, remote, options, window)
    }

    fn listen(
        &mut self,
        port: u16,
        options: ListenOptions,
    ) -> Result<ListenerId<B>, ListenRefused> {
        Self::listen(self, port, options)
    }

    fn accept(&mut self, listener: &ListenerId<B>, window: WindowBlocks) -> Option<Accepted<B>> {
        Self::accept(self, listener, window)
    }

    fn unlisten(
        &mut self,
        now: Instant,
        listener: ListenerId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        Self::unlisten(self, now, listener, events);
    }

    fn write(
        &mut self,
        now: Instant,
        id: &ConnectionId<B>,
        block: Block<'m, B, SIZE>,
    ) -> Result<(), Block<'m, B, SIZE>> {
        Self::write(self, now, id, block).map_err(|refused| refused.block)
    }

    fn read(&mut self, id: &ConnectionId<B>) -> Option<Read<'m, B, SIZE>> {
        Self::read(self, id).ok()
    }

    fn finish(&mut self, now: Instant, id: &ConnectionId<B>) {
        Self::finish(self, now, id);
    }

    fn cut(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) -> End {
        self.abort(now, id, events)
    }

    fn stands(&self, id: &ConnectionId<B>) -> (Progress, Stored) {
        (self.progress(id), self.stored(id))
    }

    fn take_end(&mut self, id: ConnectionId<B>) -> Result<End, NotEnded<B>> {
        Self::take_end(self, id)
    }

    fn take(&mut self) -> Option<Block<'m, B, SIZE>> {
        self.pool().take_as(Group::streams()).ok()
    }
}

/// What a seat has.
enum Stands<'a, 'm, B, const SIZE: usize> {
    Rests,
    /// It waits for a stranger's connection, since its `u64`th asking.
    Accepts(u64),
    /// Its connection's handshake is under way.
    Opening(ConnectionId<B>, Remote),
    Runs(ConnectionId<B>),
    /// Its connection ended, or did not begin, and it was told so: the core
    /// has nothing of it any more.
    Told,
    /// Its application dropped it, and nothing of it is left: the application's side, for the next.
    Free(SideOf<'a, 'm, B, SIZE>),
}

/// The service's end of one seat.
struct SeatEnd<'a, 'm, B, const SIZE: usize> {
    lanes: &'a Lanes<'a, 'm, B, SIZE>,
    share: Share,
    stands: Stands<'a, 'm, B, SIZE>,
    /// Blocks granted and not come back, of this connection or an earlier.
    granted: usize,
    /// Texts' blocks out, the same.
    reading: usize,
}

/// However the service ends, its seat hears so.
impl<B, const SIZE: usize> Drop for SeatEnd<'_, '_, B, SIZE> {
    fn drop(&mut self) {
        self.lanes.ends();
    }
}

/// A listener, which ends with the last of its seats.
struct Listener<B> {
    id: ListenerId<B>,
    waiting: u8,
}

/// The service's side of one seat, in its place: none of one that is not made yet, or whose service
/// ended.
type SeatPlace<'a, 'm, B, const SIZE: usize> = Option<SeatEnd<'a, 'm, B, SIZE>>;

/// The memory of `SEATS` seats: their lanes, and the service's side of them.
/// The composition owns it, and lends it to a service whole.
///
/// The number ends here: a service is of one type however many seats it has.
pub struct SeatStorage<'a, 'm, B, const SIZE: usize, const SEATS: usize> {
    /// Each made where it lies, when the service takes them.
    lanes: [MaybeUninit<StreamLanes<'a, 'm, B, SIZE>>; SEATS],
    /// Full, each made where it lies.
    places: Vec<SeatPlace<'a, 'm, B, SIZE>, SEATS>,
    listeners: Vec<Option<Listener<B>>, SEATS>,
}

impl<B, const SIZE: usize, const SEATS: usize> SeatStorage<'_, '_, B, SIZE, SEATS> {
    /// Made in `place`, where it stays: no service has it yet.
    pub fn place(place: &mut MaybeUninit<Self>) -> &mut Self {
        let storage = place.write(Self {
            lanes: [const { MaybeUninit::uninit() }; SEATS],
            places: Vec::new(),
            listeners: Vec::new(),
        });
        // An array of them would be made on the stack and moved here.
        while storage.places.push(None).is_ok() {}
        while storage.listeners.push(None).is_ok() {}
        storage
    }
}

/// The seats of a service, over its table of connections.
pub struct Seats<'a, 'm, B, const SIZE: usize> {
    places: &'a mut [SeatPlace<'a, 'm, B, SIZE>],
    /// By number.
    listeners: &'a mut [Option<Listener<B>>],
    /// The plan's bounds on who waits.
    waiting: Waiting,
    /// How often a seat asked for a stranger's connection.
    asked: u64,
}

/// However the service ends, each seat hears so: what is lent is not dropped
/// with it.
impl<B, const SIZE: usize> Drop for Seats<'_, '_, B, SIZE> {
    fn drop(&mut self) {
        for place in self.places.iter_mut() {
            *place = None;
        }
    }
}

impl<'a, 'm, B, const SIZE: usize> SeatEnd<'a, 'm, B, SIZE> {
    /// Say how the connection ended: the last of it here.
    fn ends(&mut self, end: End) {
        // Of one that its application left there is nothing to say.
        if let Told::Open { remote, peer } = self.lanes.told.get() {
            self.lanes.tells(Told::Ended { remote, peer, end });
        }
        self.stands = Stands::Told;
    }

    /// End the connection, if there is one, and answer how.
    fn aborts<O: Holds<'m, B, SIZE>>(
        &mut self,
        now: Instant,
        owner: &mut O,
        events: &mut impl EventSink<NetEvent>,
    ) -> Option<End> {
        match replace(&mut self.stands, Stands::Told) {
            Stands::Opening(id, _) | Stands::Runs(id) => Some(owner.cut(now, id, events)),
            other => {
                self.stands = other;
                None
            }
        }
    }

    /// Take what the seat said: the texts that it had rooms for, and then what it wants. The texts
    /// were sent before that, or it left them.
    fn hears<O: Holds<'m, B, SIZE>>(
        &mut self,
        now: Instant,
        owner: &mut O,
        asked: &mut u64,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let lanes = self.lanes;
        let texts = usize::try_from(lanes.read.take()).unwrap_or(usize::MAX);
        self.reading = self.reading.saturating_sub(texts);
        lanes.spoke.take();
        while let Some(block) = lanes.texts.take() {
            let refused = match &self.stands {
                Stands::Runs(id) => owner.write(now, id, block).err(),
                _ => Some(block),
            };
            // The connection ended: its end says what the peer has.
            drop(refused);
        }
        match lanes.wants.replace(Wants::Nothing) {
            Wants::Nothing => {}
            Wants::Calls(call) => {
                self.leaves(now, owner, events);
                self.calls(now, call, owner);
            }
            Wants::Accepts => {
                self.leaves(now, owner, events);
                *asked = asked.wrapping_add(1);
                self.stands = Stands::Accepts(*asked);
            }
            Wants::Finishes => {
                if let Stands::Runs(id) = &self.stands {
                    owner.finish(now, id);
                }
            }
            Wants::Aborts => {
                if let Some(end) = self.aborts(now, owner, events) {
                    self.ends(end);
                }
            }
            Wants::Leaves => self.leaves(now, owner, events),
        }
        // Behind the texts, all of which are in the stream by now: a room that was sent is counted
        // there before it is no room any more.
        let rooms = usize::try_from(lanes.rooms.take()).unwrap_or(usize::MAX);
        self.granted = self.granted.saturating_sub(rooms);
        // Its last message: nothing comes after it, in any lane. Its blocks were
        // counted back as it let them go, so the next has its whole share.
        self.drops();
    }

    /// Its application has no connection any more: however it ended, nobody is there to be told.
    fn leaves<O: Holds<'m, B, SIZE>>(
        &mut self,
        now: Instant,
        owner: &mut O,
        events: &mut impl EventSink<NetEvent>,
    ) {
        self.stands = match self.aborts(now, owner, events) {
            Some(End { .. }) | None => Stands::Rests,
        };
    }

    /// Behind an end no turn hears it, and nothing that it said is waited for.
    fn drops_over(&mut self) {
        if self.lanes.is_gone() {
            self.drops();
        }
    }

    /// Hear whether its application dropped it.
    fn drops(&mut self) {
        if let Some(side) = self.lanes.last.take() {
            self.lanes.role.set(Role::Client);
            self.stands = Stands::Free(side);
        }
    }

    /// Open the connection its client asked for.
    fn calls<O: Holds<'m, B, SIZE>>(&mut self, now: Instant, call: Call, owner: &mut O) {
        let remote = call.remote;
        self.stands = match owner.connect(now, call, self.share.window()) {
            Ok(id) => Stands::Opening(id, remote),
            Err(why) => {
                self.lanes.tells(Told::Refused(NotOpened::Refused(why)));
                Stands::Told
            }
        };
    }

    /// Give the seat what the core has for its connection.
    fn tells<O: Holds<'m, B, SIZE>>(&mut self, owner: &mut O) {
        if let Stands::Opening(id, remote) = &self.stands {
            let ((progress, _), remote) = (owner.stands(id), *remote);
            match progress {
                Progress::Opening => return,
                Progress::Open { .. } => {
                    if let Stands::Opening(id, _) = replace(&mut self.stands, Stands::Told) {
                        self.opened(id, remote);
                    }
                }
                Progress::Ended(_) => {
                    self.not_opened(owner);
                    return;
                }
            }
        }
        while let Stands::Runs(id) = &self.stands {
            let (progress, stored) = owner.stands(id);
            // An ended one's count is its end's to say.
            if let (
                Fares::Asked,
                Progress::Open {
                    acknowledged: octets,
                    delivery,
                },
            ) = (self.lanes.fares.get(), progress)
            {
                let fares = Acknowledged { octets, delivery };
                self.lanes.fares.set(Fares::Told(fares));
                self.lanes.writer.ring();
            }
            // As many as its share has, from the start: they are its own.
            if matches!(progress, Progress::Open { .. })
                && self.granted.saturating_add(stored.given) < self.share.given()
                && let Some(block) = owner.take()
            {
                self.granted = self.granted.saturating_add(1);
                self.lanes.grants.put(block);
                self.lanes.writer.ring();
                continue;
            }
            // With its texts all out, the next stays in the window: its own
            // peer waits.
            if stored.unread.octets() != 0 && self.reading >= self.share.read() {
                return;
            }
            match owner.read(id) {
                Some(Read::Text(text)) => {
                    self.reading = self.reading.saturating_add(1);
                    self.lanes.received.put(text.into_block());
                    self.lanes.reader.ring();
                    continue;
                }
                Some(Read::Finished) => {
                    if let Told::Open {
                        remote,
                        peer: Peer::Speaks,
                    } = self.lanes.told.get()
                    {
                        let peer = Peer::Closed;
                        self.lanes.tells(Told::Open { remote, peer });
                    }
                }
                Some(Read::Nothing | Read::Ended(_)) => {}
                // There is text, and no block for it now.
                None => return,
            }
            // Nothing is left to read: an end is the seat's to hear, and its
            // place in the core is free. One that goes on keeps its handle.
            if let Stands::Runs(id) = replace(&mut self.stands, Stands::Told) {
                match owner.take_end(id) {
                    Ok(end) => self.ends(end),
                    Err(NotEnded(id)) => self.stands = Stands::Runs(id),
                }
            }
            return;
        }
    }

    fn opened(&mut self, id: ConnectionId<B>, remote: Remote) {
        self.lanes.tells(Told::Open {
            remote,
            peer: Peer::Speaks,
        });
        self.stands = Stands::Runs(id);
    }

    fn not_opened<O: Holds<'m, B, SIZE>>(&mut self, owner: &mut O) {
        if let Stands::Opening(id, remote) = replace(&mut self.stands, Stands::Told) {
            match owner.take_end(id) {
                Ok(end) => self.lanes.tells(Told::Refused(NotOpened::Ended(end))),
                Err(NotEnded(id)) => self.stands = Stands::Opening(id, remote),
            }
        }
    }
}

impl<'a, 'm, B, const SIZE: usize> Seats<'a, 'm, B, SIZE> {
    /// The ends of `storage`, each with its share of plan `W`, whose blocks
    /// `kept` proves the pool keeps, and the seats for the applications. That the
    /// plan is within the table was known when `kept` was made ([`Kept::of`]).
    pub fn open<W: Plan<SEATS>, const SEATS: usize>(
        kept: Kept<B, W, SEATS>,
        storage: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS>,
    ) -> (Self, [Seat<'a, 'm, B, SIZE>; SEATS]) {
        // The proof is used up: the blocks it kept are these seats'.
        let Kept { .. } = kept;
        let SeatStorage {
            lanes,
            places,
            listeners,
        } = storage;
        let mut shares = places.iter_mut().zip(W::SEATS);
        let seats = lanes.each_mut().map(|lanes| {
            let (seat, lanes) = lanes.write(StreamLanes::empty()).split();
            // As many places and shares as there are lanes.
            if let Some((place, share)) = shares.next() {
                *place = Some(SeatEnd {
                    lanes,
                    share,
                    stands: Stands::Rests,
                    granted: 0,
                    reading: 0,
                });
            }
            seat
        });
        (
            Self {
                places,
                listeners,
                waiting: W::WAITING,
                asked: 0,
            },
            seats,
        )
    }

    /// [`Self::open`] over a table that `listener` listens at, for which `waiting` may wait: each
    /// seat serves it.
    pub(super) fn serving<W: Plan<SEATS>, const SEATS: usize>(
        kept: Kept<B, W, SEATS>,
        storage: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS>,
        listener: ListenerId<B>,
        waiting: u8,
    ) -> (Self, [Server<'a, 'm, B, SIZE>; SEATS]) {
        storage.listeners = Vec::from_array([Some(Listener {
            id: listener,
            waiting,
        })]);
        // The rest are free, as many as there are seats.
        while storage.listeners.push(None).is_ok() {}
        let (this, seats) = Self::open(kept, storage);
        (this, seats.map(|seat| seat.serves(ListenerNumber(0))))
    }

    /// A seat that its application dropped, as new.
    pub(crate) fn take_seat(&mut self) -> Option<Seat<'a, 'm, B, SIZE>> {
        self.ends().find_map(|end| {
            end.drops_over();
            match replace(&mut end.stands, Stands::Rests) {
                Stands::Free(side) => {
                    side.rests();
                    end.lanes.again();
                    end.granted = 0;
                    end.reading = 0;
                    Some(Seat::new(side))
                }
                other => {
                    end.stands = other;
                    None
                }
            }
        })
    }

    /// The seats of the service.
    fn ends(&mut self) -> impl Iterator<Item = &mut SeatEnd<'a, 'm, B, SIZE>> {
        self.places.iter_mut().flatten()
    }

    /// Listen as `listen` says, for `seats`.
    pub(crate) fn listen<const N: usize>(
        &mut self,
        owner: &mut impl Holds<'m, B, SIZE>,
        listen: Listen,
        seats: [Seat<'a, 'm, B, SIZE>; N],
    ) -> Listens<'a, 'm, B, SIZE, N> {
        const {
            if N == 0 {
                panic!("a listener has a seat for who comes");
            }
        };
        let waiting = self
            .listeners
            .iter()
            .flatten()
            .fold(usize::from(listen.waiting), |sum, listener| {
                sum.saturating_add(usize::from(listener.waiting))
            });
        if waiting > self.waiting.connections() {
            return Err(NotListening {
                reason: NoListener::Waiting,
                seats,
            });
        }
        let place = (0..)
            .map(ListenerNumber)
            .zip(self.listeners.iter_mut())
            .find(|(_, place)| place.is_none());
        let Some((number, place)) = place else {
            return Err(NotListening {
                reason: NoListener::Refused(ListenRefused::NoListener),
                seats,
            });
        };
        let options = ListenOptions {
            waiting: listen.waiting,
            window: self.waiting.window(),
            connection: listen.options,
        };
        match owner.listen(listen.port, options) {
            Ok(id) => {
                *place = Some(Listener {
                    id,
                    waiting: listen.waiting,
                });
                Ok(seats.map(|seat| seat.serves(number)))
            }
            Err(why) => Err(NotListening {
                reason: NoListener::Refused(why),
                seats,
            }),
        }
    }

    fn hears_all(
        &mut self,
        now: Instant,
        owner: &mut impl Holds<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        for end in self.places.iter_mut().flatten() {
            end.hears(now, owner, &mut self.asked, events);
        }
        // A listener ends with the last of its seats. One that was just made
        // has them: they say so before anything else.
        for (number, place) in (0..).map(ListenerNumber).zip(self.listeners.iter_mut()) {
            let places = &self.places;
            let served = || {
                places
                    .iter()
                    .any(|place| matches!(place, Some(end) if end.lanes.role.get() == Role::Serves(number)))
            };
            #[expect(
                clippy::disallowed_methods,
                reason = "the listeners lie in a store of fixed size, and this empties a place of it"
            )]
            if place.is_some()
                && !served()
                && let Some(listener) = place.take()
            {
                owner.unlisten(now, listener.id, events);
            }
        }
    }

    fn tells_all(&mut self, owner: &mut impl Holds<'m, B, SIZE>) {
        for (number, listener) in (0..).map(ListenerNumber).zip(self.listeners.iter()) {
            let Some(listener) = listener else {
                continue;
            };
            // Each takes one, the first that asked first.
            for _ in 0..self.places.len() {
                let first = self
                    .places
                    .iter_mut()
                    .flatten()
                    .filter(|end| end.lanes.role.get() == Role::Serves(number))
                    .filter_map(|end| match end.stands {
                        Stands::Accepts(asked) => Some((asked, end)),
                        _ => None,
                    })
                    .min_by_key(|(asked, _)| *asked);
                let Some((_, end)) = first else {
                    break;
                };
                let Some(accepted) = owner.accept(&listener.id, end.share.window()) else {
                    break;
                };
                end.opened(accepted.connection, accepted.remote);
            }
        }
        for end in self.ends() {
            end.tells(owner);
        }
    }
}

/// The seats of a service: none, `()`, at no cost, or a [`Seats`].
pub trait Seating<'m, B, const SIZE: usize, X>: sealed::Sits<'m, B, SIZE, X> {}

impl<'m, B, const SIZE: usize, X: Streams<'m, B, SIZE>> Seating<'m, B, SIZE, X> for () {}

impl<'m, B, const SIZE: usize, X: Connects<'m, B, SIZE>> Seating<'m, B, SIZE, X>
    for Seats<'_, 'm, B, SIZE>
{
}

/// The TCP of a service: the table of its core and its seats, which are together or not at all.
/// [`NoTcp`] is without, at no cost, and [`WithTcp`] with.
pub trait Tcp<'m, B, const SIZE: usize> {
    /// What the core has: the lent table, or [`NoTcp`].
    type Table: Streams<'m, B, SIZE>;
    /// The service's ends of the seats, or `()`.
    type Seats: Seating<'m, B, SIZE, Self::Table>;
}

impl<'m, B, const SIZE: usize> Tcp<'m, B, SIZE> for NoTcp {
    type Table = Self;
    type Seats = ();
}

/// A service with connections: a table that it is lent, and [`Seats`] over it.
///
/// The type says nothing of how many there are, so an image's networks
/// are of one, and its code there once: with
/// [`NoSeats`](crate::NoSeats) over
/// [`NoConnections`](oer_protocols_network_core::NoConnections) one is
/// without TCP.
pub enum WithTcp {}

impl<'m, B: 'm, const SIZE: usize> Tcp<'m, B, SIZE> for WithTcp {
    type Table = &'m mut Connections<'m, 'm, B, SIZE>;
    type Seats = Seats<'m, 'm, B, SIZE>;
}

pub(crate) mod sealed {
    use core::mem::replace;
    use core::task::{Context, Poll};

    use oer_portable_records_contracts_events::EventSink;
    use oer_portable_time_values::Instant;
    use oer_protocols_network_core::{
        Connects, Hears, Looks, NetEvent, NetworkOwner, Serves, Streams,
    };

    use super::super::lanes::Told;
    use super::super::seat::NotOpened;
    use super::{Seats, Stands, Words, either};

    /// What a turn of the service asks of its seats.
    pub trait Sits<'m, B, const SIZE: usize, X> {
        /// Whether a seat said something that no turn has taken.
        fn said(&self) -> Words;
        /// Whether something is there; `cx` hears the next.
        fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()>;
        /// Take what the seats said.
        fn hears<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            now: Instant,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
            events: &mut impl EventSink<NetEvent>,
        );
        /// Give them what the core has for them.
        fn tells<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        );
        /// The network ended: each seat hears its connection's end, and then the service's.
        fn ends<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        );
        /// Ready once every seat may be taken; if not, `cx` hears of one that is dropped.
        fn poll_rests(&mut self, cx: &mut Context<'_>) -> Poll<()>;
    }

    impl<'m, B, const SIZE: usize, X: Streams<'m, B, SIZE>> Sits<'m, B, SIZE, X> for () {
        fn said(&self) -> Words {
            Words::None
        }

        fn poll(&mut self, _: &mut Context<'_>) -> Poll<()> {
            Poll::Pending
        }

        fn hears<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            _: Instant,
            _: &mut NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
            _: &mut impl EventSink<NetEvent>,
        ) {
        }

        fn tells<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            _: &mut NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
        ) {
        }

        fn ends<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            _: &mut NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
        ) {
        }

        fn poll_rests(&mut self, _: &mut Context<'_>) -> Poll<()> {
            Poll::Ready(())
        }
    }

    impl<'a, 'm, B, const SIZE: usize, X: Connects<'m, B, SIZE>> Sits<'m, B, SIZE, X>
        for Seats<'a, 'm, B, SIZE>
    {
        fn said(&self) -> Words {
            let silent = self.places.iter().all(|place| match place {
                Some(end) => {
                    let lanes = end.lanes;
                    [&lanes.spoke, &lanes.rooms, &lanes.read]
                        .iter()
                        .all(|bell| bell.count() == 0)
                        && lanes.last.is_out()
                }
                None => true,
            });
            if silent { Words::None } else { Words::Some }
        }

        fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
            // Each hears its next.
            self.ends().fold(Poll::Pending, |ready, end| {
                either(ready, end.lanes.poll(cx))
            })
        }

        fn hears<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            now: Instant,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
            events: &mut impl EventSink<NetEvent>,
        ) {
            self.hears_all(now, owner, events);
        }

        fn tells<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        ) {
            self.tells_all(owner);
        }

        fn ends<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            N: Looks,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        ) {
            for end in self.places.iter_mut().flatten() {
                // It heard an earlier end, and has nothing of this run.
                if end.lanes.is_gone() {
                    continue;
                }
                match replace(&mut end.stands, Stands::Told) {
                    Stands::Opening(id, _) => {
                        let last = owner.leave(id);
                        end.lanes.tells(Told::Refused(NotOpened::Ended(last)));
                    }
                    Stands::Runs(id) => {
                        let last = owner.leave(id);
                        end.ends(last);
                    }
                    // Nobody has it: it is as it was.
                    Stands::Free(side) => {
                        end.stands = Stands::Free(side);
                        continue;
                    }
                    Stands::Rests | Stands::Accepts(_) | Stands::Told => {}
                }
                end.lanes.ends();
            }
            for listener in self.listeners.iter_mut() {
                *listener = None;
            }
        }

        fn poll_rests(&mut self, cx: &mut Context<'_>) -> Poll<()> {
            let mut rests = Poll::Ready(());
            for end in self.ends() {
                // Asked until it has nothing: `cx` hears its next from there on.
                while end.lanes.last.poll(cx).is_ready() {
                    end.drops();
                }
                if !matches!(end.stands, Stands::Free(_)) {
                    rests = Poll::Pending;
                }
            }
            rests
        }
    }
}

impl<B, const SIZE: usize> Lanes<'_, '_, B, SIZE> {
    /// Whether something was said; `cx` hears the next.
    fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        let spoke = either(self.spoke.poll(cx), self.last.poll(cx));
        either(spoke, either(self.rooms.poll(cx), self.read.poll(cx)))
    }
}

/// Ready if one is.
const fn either(one: Poll<()>, other: Poll<()>) -> Poll<()> {
    match (one, other) {
        (Poll::Pending, Poll::Pending) => Poll::Pending,
        _ => Poll::Ready(()),
    }
}

/// Whether the lanes hold something for a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    None,
    Some,
}
