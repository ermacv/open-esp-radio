//! The service's side of its seats: it hears them, gives them what the core
//! has for them, and ends with them.

use core::mem::replace;
use core::pin::pin;
use core::task::{Context, Poll};

use oer_portable_events::EventSink;
use oer_portable_time::Instant;
use oer_protocols_network_core::{
    Accepted, Block, ConnectRefused, ConnectionId, ConnectionOptions, Connects, End, EndRefused,
    Group, ListenOptions, ListenRefused, ListenerId, NetEvent, NetworkOwner, Pool, Progress, Read,
    Remote, Serves, Stored, Streams, WindowBlocks,
};
use oer_protocols_network_port::FramePort;

use super::lanes::{
    Answer, Asked, Call, Down, Ears, Grant, Mouth, StreamLanes, Up, down_lane, put, split, up_lane,
};
use super::plan::{Plan, Share, Waiting, largest};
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
pub type Listens<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
    const N: usize,
> = Result<
    [Server<'a, 'm, B, SIZE, UP, DOWN, READ>; N],
    NotListening<[Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; N]>,
>;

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
    ) -> Option<End>;
    /// `None` for a connection there is not.
    fn stands(&self, id: &ConnectionId<B>) -> Option<(Progress, Stored)>;
    fn take_end(&mut self, id: ConnectionId<B>) -> Result<End, EndRefused<B>>;
    fn take(&mut self) -> Option<Block<'m, B, SIZE>>;
    fn give(&mut self, block: Block<'m, B, SIZE>);
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
    X: Connects<'m, B, SIZE>,
> Holds<'m, B, SIZE>
    for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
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
        Self::accept(self, listener, window).ok().flatten()
    }

    fn unlisten(
        &mut self,
        now: Instant,
        listener: ListenerId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        // Not stale: this core gave it, and only this ends it.
        Self::unlisten(self, now, listener, events).unwrap_or(());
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
        // As in `unlisten`.
        Self::finish(self, now, id).unwrap_or(());
    }

    fn cut(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        events: &mut impl EventSink<NetEvent>,
    ) -> Option<End> {
        self.abort(now, id, events).ok()
    }

    fn stands(&self, id: &ConnectionId<B>) -> Option<(Progress, Stored)> {
        Some((self.progress(id).ok()?, self.stored(id).ok()?))
    }

    fn take_end(&mut self, id: ConnectionId<B>) -> Result<End, EndRefused<B>> {
        Self::take_end(self, id)
    }

    fn take(&mut self) -> Option<Block<'m, B, SIZE>> {
        self.pool().take_as(Group::streams())
    }

    fn give(&mut self, block: Block<'m, B, SIZE>) {
        self.pool().give(block);
    }
}

/// What a seat is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Role {
    /// It opens connections, or was not asked yet.
    Client,
    /// It takes those of the listener so numbered.
    Serves(u8),
}

/// Where the peer's stream is for the reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Hears {
    Stream,
    /// It was told that the peer closed.
    Finished,
}

/// What a seat has.
#[derive(Debug)]
enum Stands<B> {
    Rests,
    /// It waits for a stranger's connection, since its `u64`th asking.
    Accepts(u64),
    /// Its connection's handshake is under way.
    Opening(ConnectionId<B>, Remote),
    Runs {
        id: ConnectionId<B>,
        hears: Hears,
        asks: Asked,
    },
    /// Its connection ended, or did not begin, and it was told so: the core
    /// has nothing of it any more.
    Told,
}

/// Whether an application still has the seat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Seated {
    Here,
    Dropped,
}

/// The service's end of one seat.
struct SeatEnd<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
{
    ears: Ears<'a, 'm, B, SIZE, UP, DOWN, READ>,
    mouth: Mouth<'a, 'm, B, SIZE, UP, DOWN>,
    share: Share,
    role: Role,
    stands: Stands<B>,
    /// Blocks granted and not come back, of this connection or an earlier.
    granted: usize,
    /// Texts' blocks out, the same.
    reading: usize,
}

/// A listener, which ends with the last of its seats.
struct Listener<B> {
    id: ListenerId<B>,
    waiting: u8,
}

/// The service's side of one seat, in its place.
enum SeatPlace<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
{
    /// Its seat was dropped, and its lanes are empty; or none was made yet.
    Empty,
    Here(SeatEnd<'a, 'm, B, SIZE, UP, DOWN, READ>),
    /// The service ended: the seat's blocks come home by these, as its
    /// application drops them.
    Late(Ears<'a, 'm, B, SIZE, UP, DOWN, READ>),
}

/// The memory of `SEATS` seats: their lanes, and the service's side of them.
/// The composition owns it, and lends it to a service whole.
///
/// The number ends here: a service is of one type however many seats it has.
/// `UP`, `DOWN` and `READ` are the depths of the lanes, as [`up_lane`] and
/// [`down_lane`] count them for the largest share of any seat.
pub struct SeatStorage<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SEATS: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    lanes: [StreamLanes<'a, 'm, B, SIZE, UP, DOWN, READ>; SEATS],
    places: [SeatPlace<'a, 'm, B, SIZE, UP, DOWN, READ>; SEATS],
    listeners: [Option<Listener<B>>; SEATS],
}

impl<
    B,
    const SIZE: usize,
    const SEATS: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> SeatStorage<'_, '_, B, SIZE, SEATS, UP, DOWN, READ>
{
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lanes: [const { StreamLanes::new() }; SEATS],
            places: [const { SeatPlace::Empty }; SEATS],
            listeners: [const { None }; SEATS],
        }
    }
}

impl<
    B,
    const SIZE: usize,
    const SEATS: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> Default for SeatStorage<'_, '_, B, SIZE, SEATS, UP, DOWN, READ>
{
    fn default() -> Self {
        Self::new()
    }
}

/// The seats of a service, over its table of connections.
pub struct Seats<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    places: &'a mut [SeatPlace<'a, 'm, B, SIZE, UP, DOWN, READ>],
    /// By number.
    listeners: &'a mut [Option<Listener<B>>],
    /// The plan's bounds on who waits.
    waiting: Waiting,
    /// How often a seat asked for a stranger's connection.
    asked: u64,
}

/// However the service ends, each seat hears so: what is lent is not dropped
/// with it.
impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> Drop
    for Seats<'_, '_, B, SIZE, UP, DOWN, READ>
{
    fn drop(&mut self) {
        for place in self.places.iter_mut() {
            *place = SeatPlace::Empty;
        }
    }
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    SeatEnd<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    /// Say how the connection ended: the last of it here, but its last word.
    fn ends(&mut self, end: End) {
        put(&self.mouth.down, Down::Ended(end));
        put(&self.mouth.grants, Grant::Over);
        put(&self.mouth.answers, Answer::Over);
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
            Stands::Opening(id, _) | Stands::Runs { id, .. } => owner.cut(now, id, events),
            other => {
                self.stands = other;
                None
            }
        }
    }

    /// Take what the seat said: as many words as its lane holds, so a turn is
    /// bounded.
    fn hears<O: Holds<'m, B, SIZE>>(
        &mut self,
        now: Instant,
        owner: &mut O,
        asked: &mut u64,
        events: &mut impl EventSink<NetEvent>,
    ) -> Seated {
        for _ in 0..READ {
            let Some(block) = self.ears.read.try_receive() else {
                break;
            };
            self.reading = self.reading.saturating_sub(1);
            owner.give(block);
        }
        for _ in 0..UP {
            let Some(up) = self.ears.up.try_receive() else {
                break;
            };
            self.hear(now, up, owner, asked, events);
        }
        // Its last message: nothing comes after it, in any lane.
        if self.ears.up.is_empty()
            && self.ears.read.is_empty()
            && let Some(side) = self.ears.last.try_receive()
        {
            side.empties(|block| owner.give(block));
            return Seated::Dropped;
        }
        Seated::Here
    }

    fn hear<O: Holds<'m, B, SIZE>>(
        &mut self,
        now: Instant,
        up: Up<'m, B, SIZE>,
        owner: &mut O,
        asked: &mut u64,
        events: &mut impl EventSink<NetEvent>,
    ) {
        match up {
            Up::Serves(listener) => self.role = Role::Serves(listener),
            Up::Opens => match self.role {
                Role::Client => self.calls(now, owner),
                Role::Serves(_) => {
                    *asked = asked.wrapping_add(1);
                    self.stands = Stands::Accepts(*asked);
                }
            },
            Up::Text(block) => {
                self.granted = self.granted.saturating_sub(1);
                let refused = match &self.stands {
                    Stands::Runs { id, .. } => owner.write(now, id, block).err(),
                    _ => Some(block),
                };
                // The connection ended: its end says what the peer has.
                if let Some(block) = refused {
                    owner.give(block);
                }
            }
            Up::Unused(block) => {
                self.granted = self.granted.saturating_sub(1);
                owner.give(block);
            }
            // Answered once the turn has read its frames. Of an ended one the
            // lane has its answer already.
            Up::Asks => {
                if let Stands::Runs { asks, .. } = &mut self.stands {
                    *asks = Asked::Progress;
                }
            }
            Up::Finishes => {
                if let Stands::Runs { id, .. } = &self.stands {
                    owner.finish(now, id);
                }
            }
            Up::Aborts => {
                if let Some(end) = self.aborts(now, owner, events) {
                    self.ends(end);
                }
            }
            Up::Left => {
                // However it ended, nobody is there to be told.
                self.stands = match self.aborts(now, owner, events) {
                    Some(End { .. }) | None => Stands::Rests,
                };
                put(&self.mouth.grants, Grant::Rested);
                put(&self.mouth.down, Down::Rested);
            }
        }
    }

    /// Open the connection its client asked for.
    fn calls<O: Holds<'m, B, SIZE>>(&mut self, now: Instant, owner: &mut O) {
        // It lies beside the word that says so.
        let Some(call) = self.ears.call.try_receive() else {
            return;
        };
        let remote = call.remote;
        self.stands = match owner.connect(now, call, self.share.window()) {
            Ok(id) => Stands::Opening(id, remote),
            Err(why) => {
                put(&self.mouth.down, Down::Refused(NotOpened::Refused(why)));
                Stands::Told
            }
        };
    }

    /// Give the seat what the core has for its connection.
    fn tells<O: Holds<'m, B, SIZE>>(&mut self, owner: &mut O) {
        if let Stands::Opening(id, remote) = &self.stands {
            let (stands, remote) = (owner.stands(id), *remote);
            match stands {
                Some((Progress::Opening, _)) => return,
                Some((Progress::Open { .. }, _)) => {
                    if let Stands::Opening(id, _) = replace(&mut self.stands, Stands::Told) {
                        self.opened(id, remote);
                    }
                }
                Some((Progress::Ended(end), _)) => {
                    self.not_opened(owner, end);
                    return;
                }
                None => return,
            }
        }
        while let Stands::Runs { id, hears, asks } = &mut self.stands {
            let Some((progress, stored)) = owner.stands(id) else {
                return;
            };
            // An ended one's count is its end's to say.
            if let (
                Asked::Progress,
                Progress::Open {
                    acknowledged,
                    delivery,
                },
            ) = (*asks, progress)
            {
                *asks = Asked::Nothing;
                put(
                    &self.mouth.answers,
                    Answer::Open {
                        acknowledged,
                        delivery,
                    },
                );
            }
            // As many as its share has, from the start: they are its own.
            if matches!(progress, Progress::Open { .. })
                && self.granted.saturating_add(stored.given) < self.share.given()
                && let Some(block) = owner.take()
            {
                self.granted = self.granted.saturating_add(1);
                put(&self.mouth.grants, Grant::Room(block));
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
                    put(&self.mouth.down, Down::Text(text));
                    continue;
                }
                Some(Read::Finished) if *hears == Hears::Stream => {
                    *hears = Hears::Finished;
                    put(&self.mouth.down, Down::Finished);
                }
                Some(Read::Finished | Read::Nothing | Read::Ended(_)) | None => {}
            }
            // Nothing is left to read: an end is the seat's to hear, and its
            // place in the core is free.
            if matches!(progress, Progress::Ended(_))
                && let Stands::Runs { id, .. } = replace(&mut self.stands, Stands::Told)
                && let Ok(end) = owner.take_end(id)
            {
                self.ends(end);
            }
            return;
        }
    }

    fn opened(&mut self, id: ConnectionId<B>, remote: Remote) {
        put(&self.mouth.down, Down::Opened(remote));
        self.stands = Stands::Runs {
            id,
            hears: Hears::Stream,
            asks: Asked::Nothing,
        };
    }

    fn not_opened<O: Holds<'m, B, SIZE>>(&mut self, owner: &mut O, end: End) {
        if let Stands::Opening(id, _) = replace(&mut self.stands, Stands::Told) {
            // It said it ended, so the same end is there.
            let end = owner.take_end(id).unwrap_or(end);
            put(&self.mouth.down, Down::Refused(NotOpened::Ended(end)));
        }
    }
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Seats<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    /// The ends of `storage`, each with its share of plan `W`, and the seats
    /// for the applications.
    pub(crate) fn new<W: Plan<SEATS>, const SEATS: usize>(
        storage: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS, UP, DOWN, READ>,
    ) -> (Self, [Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; SEATS]) {
        const {
            let (given, read) = largest(&W::SEATS);
            if read > READ {
                panic!("a seat has no more read texts than its lanes' READ");
            }
            if SEATS != 0 && (UP < up_lane(given) || DOWN < down_lane(READ)) {
                panic!("a lane has a slot for all that can enter it");
            }
        };
        let SeatStorage {
            lanes,
            places,
            listeners,
        } = storage;
        let mut shares = places.iter_mut().zip(W::SEATS);
        let seats = lanes.each_mut().map(|lanes| {
            let (seat, ears, mouth) = split(lanes);
            // As many places and shares as there are lanes.
            if let Some((place, share)) = shares.next() {
                *place = SeatPlace::Here(SeatEnd {
                    ears,
                    mouth,
                    share,
                    role: Role::Client,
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

    /// The seats that have their application.
    fn ends(&mut self) -> impl Iterator<Item = &mut SeatEnd<'a, 'm, B, SIZE, UP, DOWN, READ>> {
        self.places.iter_mut().filter_map(SeatPlace::end)
    }

    /// Listen as `listen` says, for `seats`.
    pub(crate) fn listen<const N: usize>(
        &mut self,
        owner: &mut impl Holds<'m, B, SIZE>,
        listen: Listen,
        seats: [Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; N],
    ) -> Listens<'a, 'm, B, SIZE, UP, DOWN, READ, N> {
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
        let place = (0_u8..)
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
        for place in self.places.iter_mut() {
            if let SeatPlace::Here(end) = place
                && end.hears(now, owner, &mut self.asked, events) == Seated::Dropped
            {
                *place = SeatPlace::Empty;
            }
        }
        // A listener ends with the last of its seats. One that was just made
        // has them: they say so before anything else.
        for (number, place) in (0_u8..).zip(self.listeners.iter_mut()) {
            let places = &self.places;
            let served = || {
                places.iter().any(|place| {
                    matches!(place, SeatPlace::Here(end) if end.role == Role::Serves(number))
                })
            };
            if place.is_some()
                && !served()
                && let Some(listener) = place.take()
            {
                owner.unlisten(now, listener.id, events);
            }
        }
    }

    fn tells_all(&mut self, owner: &mut impl Holds<'m, B, SIZE>) {
        for (number, listener) in (0_u8..).zip(self.listeners.iter()) {
            let Some(listener) = listener else {
                continue;
            };
            // Each takes one, the first that asked first.
            for _ in 0..self.places.len() {
                let first = self
                    .places
                    .iter_mut()
                    .filter_map(SeatPlace::end)
                    .filter(|end| end.role == Role::Serves(number))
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

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    SeatPlace<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    const fn end(&mut self) -> Option<&mut SeatEnd<'a, 'm, B, SIZE, UP, DOWN, READ>> {
        match self {
            Self::Here(end) => Some(end),
            Self::Empty | Self::Late(_) => None,
        }
    }
}

/// What a stopped service leaves of its seats: their applications' blocks
/// come home by it, as each is dropped.
pub struct SeatsLeft<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    places: &'a mut [SeatPlace<'a, 'm, B, SIZE, UP, DOWN, READ>],
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    SeatsLeft<'_, '_, B, SIZE, UP, DOWN, READ>
{
    /// Whether every seat was dropped, and nothing is awaited of any.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.places
            .iter()
            .all(|place| matches!(place, SeatPlace::Empty))
    }
}

/// What a service's end leaves of its seats.
pub trait LateSeats<'m, B, const SIZE: usize> {
    /// Bring home what applications gave back since.
    fn collect<const BLOCKS: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>);
    /// Whether some is there; `cx` hears the next.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()>;
}

impl<'m, B, const SIZE: usize> LateSeats<'m, B, SIZE> for () {
    fn collect<const BLOCKS: usize>(&mut self, _: &mut Pool<'m, B, SIZE, BLOCKS>) {}

    fn poll(&mut self, _: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }
}

impl<'m, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    LateSeats<'m, B, SIZE> for SeatsLeft<'_, 'm, B, SIZE, UP, DOWN, READ>
{
    fn collect<const BLOCKS: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>) {
        for place in self.places.iter_mut() {
            if let SeatPlace::Late(ears) = place
                && ears.collect(pool) == Seated::Dropped
            {
                *place = SeatPlace::Empty;
            }
        }
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        // Each hears its next.
        self.places
            .iter_mut()
            .fold(Poll::Pending, |ready, place| match place {
                SeatPlace::Late(ears) => either(ready, ears.poll(cx)),
                SeatPlace::Empty | SeatPlace::Here(_) => ready,
            })
    }
}

/// The seats of a service: none, `()`, at no cost, or a [`Seats`].
pub trait Seating<'m, B, const SIZE: usize, X>: sealed::Seating<'m, B, SIZE, X> {}

impl<'m, B, const SIZE: usize, X: Streams<'m, B, SIZE>> Seating<'m, B, SIZE, X> for () {}

impl<
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
    X: Connects<'m, B, SIZE>,
> Seating<'m, B, SIZE, X> for Seats<'_, 'm, B, SIZE, UP, DOWN, READ>
{
}

pub(crate) mod sealed {
    use core::mem::{replace, take};
    use core::task::{Context, Poll};

    use oer_portable_events::EventSink;
    use oer_portable_time::Instant;
    use oer_protocols_network_core::{Connects, NetEvent, NetworkOwner, Retired, Serves, Streams};
    use oer_protocols_network_port::FramePort;

    use super::super::lanes::{Down, put};
    use super::super::seat::NotOpened;
    use super::{LateSeats, SeatEnd, SeatPlace, Seated, Seats, SeatsLeft, Stands, Words, either};

    /// What a turn of the service asks of its seats.
    pub trait Seating<'m, B, const SIZE: usize, X> {
        type Late: LateSeats<'m, B, SIZE>;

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
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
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
                BLOCKS,
                P,
                T,
                S,
                X,
            >,
            events: &mut impl EventSink<NetEvent>,
        );
        /// Give them what the core has for them.
        fn tells<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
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
                BLOCKS,
                P,
                T,
                S,
                X,
            >,
        );
        /// The core retired: each seat hears its connection's end, and the
        /// service's.
        fn retire<const SOCKETS: usize, const CREDITS: usize, const BLOCKS: usize, P, T, S>(
            self,
            retired: &mut Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>,
        ) -> Self::Late;
    }

    impl<'m, B, const SIZE: usize, X: Streams<'m, B, SIZE>> Seating<'m, B, SIZE, X> for () {
        type Late = ();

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
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
        >(
            &mut self,
            _: Instant,
            _: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                BLOCKS,
                P,
                T,
                S,
                X,
            >,
            _: &mut impl EventSink<NetEvent>,
        ) {
        }

        fn tells<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
        >(
            &mut self,
            _: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                BLOCKS,
                P,
                T,
                S,
                X,
            >,
        ) {
        }

        fn retire<const SOCKETS: usize, const CREDITS: usize, const BLOCKS: usize, P, T, S>(
            self,
            _: &mut Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>,
        ) {
        }
    }

    impl<
        'a,
        'm,
        B,
        const SIZE: usize,
        const UP: usize,
        const DOWN: usize,
        const READ: usize,
        X: Connects<'m, B, SIZE>,
    > Seating<'m, B, SIZE, X> for Seats<'a, 'm, B, SIZE, UP, DOWN, READ>
    {
        type Late = SeatsLeft<'a, 'm, B, SIZE, UP, DOWN, READ>;

        fn said(&self) -> Words {
            let silent = self.places.iter().all(|place| match place {
                SeatPlace::Here(end) => {
                    end.ears.up.is_empty() && end.ears.read.is_empty() && end.ears.last.is_empty()
                }
                SeatPlace::Empty | SeatPlace::Late(_) => true,
            });
            if silent { Words::None } else { Words::Some }
        }

        fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
            // Each hears its next.
            self.ends()
                .fold(Poll::Pending, |ready, end| either(ready, end.ears.poll(cx)))
        }

        fn hears<
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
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
                BLOCKS,
                P,
                T,
                S,
                X,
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
            const BLOCKS: usize,
            P: FramePort,
            T: Copy,
            S: Serves,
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
                BLOCKS,
                P,
                T,
                S,
                X,
            >,
        ) {
            self.tells_all(owner);
        }

        fn retire<const SOCKETS: usize, const CREDITS: usize, const BLOCKS: usize, P, T, S>(
            mut self,
            retired: &mut Retired<'m, B, SIZE, SOCKETS, CREDITS, BLOCKS, P, T, S, X>,
        ) -> Self::Late {
            retired.pool.keep_none();
            for place in self.places.iter_mut() {
                let SeatPlace::Here(mut end) = replace(place, SeatPlace::Empty) else {
                    continue;
                };
                match replace(&mut end.stands, Stands::Told) {
                    Stands::Opening(id, _) => {
                        if let Ok(end_of) = retired.take_end(id) {
                            put(&end.mouth.down, Down::Refused(NotOpened::Ended(end_of)));
                        }
                    }
                    Stands::Runs { id, .. } => {
                        if let Ok(end_of) = retired.take_end(id) {
                            end.ends(end_of);
                        }
                    }
                    Stands::Rests | Stands::Accepts(_) | Stands::Told => {}
                }
                // The service's last word goes as `mouth` is dropped.
                let SeatEnd { mut ears, .. } = end;
                if ears.collect(&mut retired.pool) == Seated::Here {
                    *place = SeatPlace::Late(ears);
                }
            }
            SeatsLeft {
                places: take(&mut self.places),
            }
        }
    }
}

impl<'m, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Ears<'_, 'm, B, SIZE, UP, DOWN, READ>
{
    /// Bring home what the application gave back since.
    fn collect<const BLOCKS: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>) -> Seated {
        while let Some(block) = self.read.try_receive() {
            pool.give(block);
        }
        while let Some(up) = self.up.try_receive() {
            if let Up::Text(block) | Up::Unused(block) = up {
                pool.give(block);
            }
        }
        if let Some(side) = self.last.try_receive() {
            side.empties(|block| pool.give(block));
            return Seated::Dropped;
        }
        Seated::Here
    }

    /// Whether something was said; `cx` hears the next.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let up = pin!(self.up.ready()).poll(cx);
        let read = pin!(self.read.ready()).poll(cx);
        let last = pin!(self.last.ready()).poll(cx);
        either(up, either(read, last))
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
