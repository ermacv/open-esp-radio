//! Every connection of one interface: their places, the pairs that rest in
//! TIME-WAIT, and the answers to segments of no connection.
//!
//! SOURCE: RFC 9293, 3.5.3 (Reset Processing), 3.6.1 (TIME-WAIT) and 3.10;
//! RFC 6056, 3.3.3 for a connection's port.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;

use heapless::{Deque, Vec, VecView};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::{Entries, Filled, Length, RowIndex};
use oer_portable_values_wire::Writer;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::ipv4_pseudo_header;
use oer_protocols_network_wire::ip::{Dscp, IPV4_HEADER_LEN, IpProtocol};
use oer_protocols_network_wire::tcp::{
    Control, Header, SackBlocks, Segment, SegmentSize, SequenceNumber, Span, Then, Way, Window,
    WindowField, WindowScale, fill_checksum,
};
use oer_protocols_network_wire::transport::Ports;

use crate::block::{Block, BlockStorage, Claimed, Pool, Tag, claim};
use crate::brand::{Brand, NetworkClaim};
use crate::machine::Remote;
use crate::serial::{Serial, Serials};
use crate::tcp::connection::{
    Arrival, Cut, Delivery, Last, Open, Opening, PeerSyn, Reaction, Resting, Room, State, Stores,
};
use crate::tcp::flight::Flight;
use crate::tcp::noted::{Has, Noted, Places, Sender};
use crate::tcp::send::Given;
use crate::tcp::{
    BadChecksum, ConnectionOptions, Dropped, Ending, Pair, ReceivedText, Secret, SendStore,
    StreamLength, TcpTerms, WindowBlocks, store_span,
};

/// SOURCE: RFC 6056, 3.2: the first port that is nobody's by right.
const FIRST_PORT: u16 = 1024;
/// How many there are from it on.
const PORTS: usize = (u16::MAX - FIRST_PORT) as usize + 1;

/// The answers owed at once to segments of no connection.
///
/// They wait for a buffer of the port alone, so two are many. One past them is not made and told, and nothing is lost
/// by that: whoever sent the segment sends it again (RFC 9293, 3.8.1) and is answered then. So it is no
/// composition's to choose.
pub(crate) const ANSWERS: usize = 2;

/// The memory of one interface's connections, which its composition owns:
/// [`claim_with_tcp`] makes the table over it.
///
/// `PLACES` connections at once, each with at most `BLOCKS` blocks given and
/// not acknowledged, `SEGMENTS` segments under way, and a window of `CELLS`
/// blocks. `WAITS` pairs are in TIME-WAIT. `LISTENERS` ports are listened on at once.
///
/// A block given is a segment at least, so there are as many records of those:
///
/// ```
/// # use oer_protocols_network_core::ConnectionStorage;
/// let _ = ConnectionStorage::<'_, '_, (), 64, 2, 2, 2, 2, 1, 1>::uninit();
/// ```
///
/// ```compile_fail,E0080
/// # use oer_protocols_network_core::ConnectionStorage;
/// let _ = ConnectionStorage::<'_, '_, (), 64, 2, 2, 2, 1, 1, 1>::uninit();
/// ```
///
/// It holds nothing until a table is made over it ([`claim_with_tcp`]), which makes each of its parts where it lies: no
/// table is ever built elsewhere and moved in, and it may lie in memory the boot zeroes.
///
/// The numbers end here: a table is of one type whatever they are, so its code
/// is in an image once. One of none ([`NoConnections`]) is a network without
/// connections, of the same type as its neighbors'.
#[derive(Debug, bytemuck::Zeroable)]
#[zeroable(bound = "'m: 't, B: 't")]
pub struct ConnectionStorage<
    't,
    'm,
    B,
    const SIZE: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
    const WAITS: usize,
    const LISTENERS: usize,
> {
    /// An array of the places themselves would be made on the stack and moved here.
    lying: [Lying<'t, 'm, B, SIZE, BLOCKS, CELLS, SEGMENTS>; PLACES],
    /// Where each lies, for the table.
    row: MaybeUninit<[&'t mut Noted<Place<'t, 'm, B, SIZE>>; PLACES]>,
    waits: MaybeUninit<Vec<Wait, WAITS>>,
    answers: MaybeUninit<Vec<Answer, ANSWERS>>,
    listeners: MaybeUninit<Vec<Listening, LISTENERS>>,
    halves: MaybeUninit<Vec<Half, PLACES>>,
    table: MaybeUninit<Connections<'t, 'm, B, SIZE>>,
}

/// One place, and what its stores lie in, each by itself: put together they would be made on the stack.
#[derive(Debug, bytemuck::Zeroable)]
#[zeroable(bound = "'m: 't, B: 't")]
struct Lying<
    't,
    'm,
    B,
    const SIZE: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
> {
    given: MaybeUninit<Deque<Given<'m, B, SIZE>, BLOCKS>>,
    flight: MaybeUninit<Flight<SEGMENTS>>,
    cells: MaybeUninit<Deque<Block<'m, B, SIZE>, CELLS>>,
    place: MaybeUninit<Noted<Place<'t, 'm, B, SIZE>>>,
}

/// The storage of a network without connections, the least there is: nobody
/// listens, and its composition opens none. A table has a place at least, so
/// that a [`ConnectionId`] always finds one.
pub type NoConnections<'t, 'm, B, const SIZE: usize> =
    ConnectionStorage<'t, 'm, B, SIZE, 1, 1, 1, 1, 1, 0>;

impl<
    't,
    'm,
    B,
    const SIZE: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
    const WAITS: usize,
    const LISTENERS: usize,
> ConnectionStorage<'t, 'm, B, SIZE, PLACES, BLOCKS, CELLS, SEGMENTS, WAITS, LISTENERS>
{
    /// Its numbers, checked when this compiles.
    const CHECKED: () = {
        if WAITS == 0 {
            panic!("a table has a wait");
        }
        if SEGMENTS < BLOCKS {
            panic!("a block given is a segment at least");
        }
        if store_span(SIZE, BLOCKS).is_none() || store_span(SIZE, CELLS).is_none() {
            panic!("a store holds some octets, and less than 2^30");
        }
        if 2 * PLACES + WAITS + LISTENERS >= PORTS {
            panic!("there are more ports than pairs");
        }
    };

    /// Nothing yet.
    #[must_use]
    pub const fn uninit() -> Self {
        const { Self::CHECKED };
        Self {
            lying: [const {
                Lying {
                    given: MaybeUninit::uninit(),
                    flight: MaybeUninit::uninit(),
                    cells: MaybeUninit::uninit(),
                    place: MaybeUninit::uninit(),
                }
            }; PLACES],
            row: MaybeUninit::uninit(),
            waits: MaybeUninit::uninit(),
            answers: MaybeUninit::uninit(),
            listeners: MaybeUninit::uninit(),
            halves: MaybeUninit::uninit(),
            table: MaybeUninit::uninit(),
        }
    }

    /// The table, with nobody in it, which `listens` on these ports, and the proof of what it holds: a step of
    /// [`claim_with_tcp`], which makes it the brand's only one.
    fn open(
        &'t mut self,
        terms: TcpTerms,
        secret: Secret,
        listens: Vec<Listening, LISTENERS>,
    ) -> Opened<'t, 'm, B, SIZE, PLACES, BLOCKS, CELLS>
    where
        Entries<PLACES>: Filled<PLACES>,
    {
        const { Self::CHECKED };
        let Self {
            lying,
            row,
            waits,
            answers,
            listeners,
            halves,
            table,
        } = self;
        let row = row.write(lying.each_mut().map(|lying| {
            let given = lying.given.write(Deque::new());
            let flight = lying.flight.write(Flight::new());
            let cells = lying.cells.write(Deque::new());
            lying.place.write(Noted::empty(Place {
                standing: Standing::vacant(),
                stores: Stores::new(given, flight.view_mut(), cells),
            }))
        }));
        let table = table.write(Connections {
            terms,
            secret,
            places: Places::new(row),
            waits: waits.write(Vec::new()),
            answers: answers.write(Vec::new()),
            listeners: listeners.write(listens),
            halves: halves.write(Vec::new()),
            largest: store_span(SIZE, CELLS).unwrap_or(Span::ZERO),
            ports: 0,
            ends: 0,
            opens: 0,
        });
        (table, Holds { of: PhantomData })
    }
}

/// The table of a brand, and the proof of its numbers.
pub type Opened<
    't,
    'm,
    B,
    const SIZE: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
> = (
    &'t mut Connections<'t, 'm, B, SIZE>,
    Holds<B, PLACES, BLOCKS, CELLS>,
);

/// [`claim`], with a table of connections for the brand's cores: `secret`
/// hides its numbers and ports from everyone outside.
///
/// `right` is the brand's only one, so the brand has one table as it has one
/// pool, through every core that takes them. A second does not compile:
///
/// ```compile_fail,E0382
/// # use oer_protocols_network_core::{BlockStorage, Brand, ConnectionStorage, NetworkClaim, Secret, TcpTerms, claim_with_tcp};
/// fn twice<B: Brand>(right: NetworkClaim<B>, terms: TcpTerms, secret: Secret) {
///     let blocks = Box::leak(Box::new(BlockStorage::<64, 1>::uninit()));
///     let table: &mut ConnectionStorage<'_, '_, B, 64, 1, 1, 1, 1, 1, 1> =
///         Box::leak(Box::new(ConnectionStorage::uninit()));
///     let first = claim_with_tcp(right, blocks, table, terms, secret);
///     let blocks = Box::leak(Box::new(BlockStorage::<64, 1>::uninit()));
///     let table: &mut ConnectionStorage<'_, '_, B, 64, 2, 1, 1, 1, 1, 1> =
///         Box::leak(Box::new(ConnectionStorage::uninit()));
///     let second = claim_with_tcp(right, blocks, table, terms, secret);
/// }
/// ```
///
/// One does:
///
/// ```
/// # use oer_protocols_network_core::{BlockStorage, Brand, ConnectionStorage, NetworkClaim, Secret, TcpTerms, claim_with_tcp};
/// fn once<B: Brand>(right: NetworkClaim<B>, terms: TcpTerms, secret: Secret) {
///     let blocks = Box::leak(Box::new(BlockStorage::<64, 1>::uninit()));
///     let table: &mut ConnectionStorage<'_, '_, B, 64, 1, 1, 1, 1, 1, 1> =
///         Box::leak(Box::new(ConnectionStorage::uninit()));
///     let first = claim_with_tcp(right, blocks, table, terms, secret);
/// }
/// ```
pub fn claim_with_tcp<
    't,
    'm,
    B: Brand,
    const SIZE: usize,
    const POOL: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
    const WAITS: usize,
    const LISTENERS: usize,
>(
    right: NetworkClaim<B>,
    blocks: &'m mut BlockStorage<'m, SIZE, POOL>,
    storage: &'t mut ConnectionStorage<
        't,
        'm,
        B,
        SIZE,
        PLACES,
        BLOCKS,
        CELLS,
        SEGMENTS,
        WAITS,
        LISTENERS,
    >,
    terms: TcpTerms,
    secret: Secret,
) -> (
    Claimed<'m, B, SIZE, POOL>,
    Opened<'t, 'm, B, SIZE, PLACES, BLOCKS, CELLS>,
)
where
    Entries<PLACES>: Filled<PLACES>,
{
    (
        claim(right, blocks),
        storage.open(terms, secret, Vec::new()),
    )
}

/// What a table listens on from its birth. It has a port, so nothing of it is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FirstListener {
    pub port: NonZeroU16,
    pub options: ListenOptions,
}

/// [`claim_with_tcp`], and `first` is listened on. Nobody listens at a new table, so its port is
/// free, and that there is a place for a listener is known when this compiles. Without, it does not:
///
/// ```compile_fail,E0080
/// # use oer_protocols_network_core::{BlockStorage, ConnectionStorage, FirstListener, ImageNetwork, NetworkClaim, Secret, TcpTerms, claim_listening};
/// type Table = ConnectionStorage<'static, 'static, ImageNetwork<()>, 64, 1, 1, 1, 1, 1, 0>;
/// fn made(
///     right: NetworkClaim<ImageNetwork<()>>,
///     blocks: &'static mut BlockStorage<'static, 64, 1>,
///     table: &'static mut Table,
///     (terms, secret, first): (TcpTerms, Secret, FirstListener),
/// ) {
///     let _made = claim_listening(right, blocks, table, terms, secret, first);
/// }
/// # let _: fn(_, _, _, _) = made;
/// ```
///
/// With one it does:
///
/// ```
/// # use oer_protocols_network_core::{BlockStorage, ConnectionStorage, FirstListener, ImageNetwork, NetworkClaim, Secret, TcpTerms, claim_listening};
/// type Table = ConnectionStorage<'static, 'static, ImageNetwork<()>, 64, 1, 1, 1, 1, 1, 1>;
/// fn made(
///     right: NetworkClaim<ImageNetwork<()>>,
///     blocks: &'static mut BlockStorage<'static, 64, 1>,
///     table: &'static mut Table,
///     (terms, secret, first): (TcpTerms, Secret, FirstListener),
/// ) {
///     let _made = claim_listening(right, blocks, table, terms, secret, first);
/// }
/// # let _: fn(_, _, _, _) = made;
/// ```
pub fn claim_listening<
    't,
    'm,
    B: Brand,
    const SIZE: usize,
    const POOL: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
    const WAITS: usize,
    const LISTENERS: usize,
>(
    right: NetworkClaim<B>,
    blocks: &'m mut BlockStorage<'m, SIZE, POOL>,
    storage: &'t mut ConnectionStorage<
        't,
        'm,
        B,
        SIZE,
        PLACES,
        BLOCKS,
        CELLS,
        SEGMENTS,
        WAITS,
        LISTENERS,
    >,
    terms: TcpTerms,
    secret: Secret,
    first: FirstListener,
) -> (
    Claimed<'m, B, SIZE, POOL>,
    Opened<'t, 'm, B, SIZE, PLACES, BLOCKS, CELLS>,
    ListenerId<B>,
)
where
    Entries<PLACES>: Filled<PLACES>,
{
    let (pool, mut brand) = claim(right, blocks);
    let serial = brand.serial.next();
    let listens = Vec::from_array([Listening {
        serial,
        port: first.port.get(),
        options: first.options,
    }]);
    let listener = ListenerId {
        serial,
        brand: PhantomData,
    };
    (
        (pool, brand),
        storage.open(terms, secret, listens),
        listener,
    )
}

/// The proof that the table of brand `B` has `PLACES` places, each with
/// `BLOCKS` blocks given and a window of `CELLS`: the numbers the table's type
/// does not have. [`claim_with_tcp`] alone gives one out, and a brand has one
/// table, so it holds for as long as the brand does.
#[derive(Debug)]
pub struct Holds<B, const PLACES: usize, const BLOCKS: usize, const CELLS: usize> {
    of: PhantomData<fn(B) -> B>,
}

impl<B, const PLACES: usize, const BLOCKS: usize, const CELLS: usize> Clone
    for Holds<B, PLACES, BLOCKS, CELLS>
{
    fn clone(&self) -> Self {
        *self
    }
}

impl<B, const PLACES: usize, const BLOCKS: usize, const CELLS: usize> Copy
    for Holds<B, PLACES, BLOCKS, CELLS>
{
}

/// The connections of one interface, lent to its core: a [`ConnectionStorage`]
/// that was opened.
#[derive(Debug)]
pub struct Connections<'t, 'm, B, const SIZE: usize> {
    terms: TcpTerms,
    secret: Secret,
    places: Places<'t, Place<'t, 'm, B, SIZE>>,
    /// Oldest first.
    waits: &'t mut VecView<Wait>,
    /// Oldest first.
    answers: &'t mut VecView<Answer>,
    listeners: &'t mut VecView<Listening>,
    /// The handshakes with strangers, oldest first: never more than there are
    /// free places, so each that ends finds one.
    halves: &'t mut VecView<Half>,
    /// The octets of the largest window a place holds.
    largest: Span,
    /// RFC 6056's `next_ephemeral`.
    ports: u32,
    /// Moves whenever a connection ends, and with it its need of a neighbor.
    ends: u32,
    /// Moves whenever a stranger's connection opens, and with it such a need.
    opens: u32,
}

#[derive(Debug)]
struct Place<'t, 'm, B, const SIZE: usize> {
    standing: Standing,
    stores: Stores<'t, 'm, B, SIZE>,
}

impl<B, const SIZE: usize> Place<'_, '_, B, SIZE> {
    /// Whether a connection has it.
    #[optimize(speed)] const fn runs(&self) -> bool {
        matches!(self.standing, Standing::Running(_))
    }
}

impl<B, const SIZE: usize> Sender for Place<'_, '_, B, SIZE> {
    #[optimize(speed)] fn has(&self) -> Has {
        match &self.standing {
            Standing::Running(running) => running.state.has(&self.stores),
            Standing::Ended { .. } => Has::Nothing,
        }
    }
}

/// Who has a place.
#[expect(
    clippy::large_enum_variant,
    reason = "a place is sized for the connection it may have, and nothing moves it"
)]
#[derive(Debug, Eq, PartialEq)]
enum Standing {
    Running(Running),
    /// The last connection here ended so. While its end is not told, its
    /// holder may read what came before a peer's close; told, the place is
    /// free.
    Ended {
        ending: Ending,
        told: EndTold,
    },
}

/// Whether the holder of a connection that ended has its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndTold {
    Yes,
    NotYet,
}

#[derive(Debug, Eq, PartialEq)]
struct Running {
    serial: Serial,
    pair: Pair,
    /// The neighbor it goes through.
    through: Ipv4Address,
    options: ConnectionOptions,
    holder: Holder,
    state: State,
}

/// Who has the right to a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holder {
    /// The application, by its [`ConnectionId`].
    Application,
    /// The listener of this serial, until it is asked for it. Its end is
    /// nobody's to take.
    Listener(Serial),
}

/// A port listened on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Listening {
    serial: Serial,
    port: u16,
    options: ListenOptions,
}

/// A handshake a stranger began: SYN-RECEIVED of a passive open. It has no
/// place and no block.
#[derive(Debug, Eq, PartialEq)]
struct Half {
    serial: Serial,
    /// Whose port it is.
    listener: Serial,
    pair: Pair,
    /// The station the SYN came from, which its answer goes to: a flood of
    /// SYNs from addresses that are nobody's asks for no neighbor.
    station: IndividualAddress,
    opening: Opening,
}

/// A pair in TIME-WAIT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Wait {
    pair: Pair,
    resting: Resting,
    until: Instant,
}

/// A segment owed to a sender that has no connection here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Answer {
    serial: Serial,
    /// The station the question came from: no neighbor is asked for it.
    to: IndividualAddress,
    pair: Pair,
    says: Says,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Says {
    /// RFC 9293, 3.5.2: with the asker's own number, or none it could know
    /// and an acknowledgement of all it sent.
    Reset {
        sequence: SequenceNumber,
        acknowledgement: Option<SequenceNumber>,
    },
    Acknowledges {
        sequence: SequenceNumber,
        acknowledgement: SequenceNumber,
    },
}

/// A connection: the right to use it. It is not a copy, and
/// [`Core::abort`](crate::Core::abort) or a taken end consumes it. Its brand
/// has one table, where its place is its own until then, over every core: so it
/// is never refused.
#[derive(Debug, Eq, PartialEq)]
pub struct ConnectionId<B> {
    place: RowIndex,
    brand: Tag<B>,
}

/// A listener: the right to what connects to its port. It is not a copy, and
/// [`Core::unlisten`](crate::Core::unlisten) consumes it. It ends with its core:
/// nobody connects to it from then on.
#[derive(Debug, Eq, PartialEq)]
pub struct ListenerId<B> {
    serial: Serial,
    brand: Tag<B>,
}

/// What an application chooses for a port it listens on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ListenOptions {
    /// How many may wait at once, in their handshake or for
    /// [`Core::accept`](crate::Core::accept). A SYN past them takes the place
    /// of the port's oldest handshake.
    pub waiting: u8,
    /// The window of each until it is accepted: so much memory a peer may
    /// take that nobody has asked for yet.
    pub window: WindowBlocks,
    /// Each connection's.
    pub connection: ConnectionOptions,
}

/// Why a port is not listened on. Nothing moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListenRefused {
    /// Port 0 is nobody's. A final refusal.
    NotAPort,
    /// Another listener has the port, until it ends.
    PortInUse,
    /// Every listener is in use, until one ends.
    NoListener,
}

/// A connection a peer opened.
#[derive(Debug, Eq, PartialEq)]
pub struct Accepted<B> {
    pub connection: ConnectionId<B>,
    pub remote: Remote,
}

/// A SYN a listener hears.
struct Knock {
    listener: Listening,
    syn: PeerSyn,
    /// SND.NXT of the pair's last connection, if it is in TIME-WAIT: ours
    /// must begin past it.
    after: Option<SequenceNumber>,
}

/// Whether a segment has more to say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum After {
    GoesOn,
    Done,
}

/// How long a stranger's handshake is waited for: the first SYN,ACK and five
/// repeats, as Linux 6.12 has it (`TCP_SYNACK_RETRIES`).
///
/// DEPARTURE: RFC 9293, 3.8.3 (MUST-23), has a SYN repeated for three minutes.
/// The answer to one is given up after 63 seconds: the peer repeats its own, so
/// that costs it nothing, and the record serves another. The owner's word,
/// 2026-12-22.
const HANDSHAKE: Duration = Duration::from_secs(63);

/// Why a connection was not opened. Nothing moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectRefused {
    /// The remote is no single host (MUST-46). A final refusal.
    NotAHost,
    /// The interface has no address, until one is leased: the address
    /// version moves then.
    NoAddress,
    /// No route leads there. A final refusal for this configuration.
    NoRoute,
    /// Every place has a connection, until one's end is taken.
    NoPlace,
    /// Every neighbor entry is needed: as
    /// [`SendRefusal::NeighborsFull`](crate::SendRefusal::NeighborsFull).
    NeighborsFull,
}

/// A block the stream does not take, and why.
#[derive(Debug)]
pub struct WriteRefused<'m, B, const SIZE: usize> {
    pub reason: WriteRefusal,
    pub block: Block<'m, B, SIZE>,
}

/// Why a block is not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteRefusal {
    /// The handshake has not ended yet ([`Progress::Opening`]).
    Opening,
    /// The block has no octet. A final refusal.
    Empty,
    /// The connection has all its blocks, until the peer acknowledges one.
    Full,
    /// The stream was finished, or the connection ended. A final refusal.
    Over,
}

/// What a read finds.
#[derive(Debug)]
pub enum Read<'m, B, const SIZE: usize> {
    /// The next text, in a block that is the reader's until it gives it to
    /// the pool.
    Text(ReceivedText<'m, B, SIZE>),
    /// Nothing yet.
    Nothing,
    /// The peer closed its half, and all it sent was read.
    Finished,
    /// The connection ended without the peer's close.
    Ended(Ending),
}

/// A connection that has not ended, back to its holder:
/// [`Core::progress`](crate::Core::progress) says when it did.
#[derive(Debug, Eq, PartialEq)]
pub struct NotEnded<B>(pub ConnectionId<B>);

/// How a connection stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Opening,
    Open {
        /// Octets of ours the peer has: certain, whatever comes.
        acknowledged: StreamLength,
        delivery: Delivery,
    },
    Ended(End),
}

/// What a connection holds of its application's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stored {
    /// Blocks given and not acknowledged whole.
    pub given: usize,
    /// Octets received in order and not read.
    pub unread: Span,
}

/// A connection's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct End {
    pub ending: Ending,
    /// Octets of ours the peer had acknowledged. What is past them may have
    /// reached it or not.
    pub acknowledged: StreamLength,
}

/// What a table drops, for the core to count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    Malformed,
    Checksum,
    Lost(Dropped),
    AnswerDropped,
    /// A stranger's handshake was given up for want of room: its SYN, or an
    /// older one's record.
    OpeningDropped,
    /// Nothing was done: the segment opens a connection, and the core must
    /// say first where its answers go ([`Reached::back`]).
    AsksHop,
}

/// A message is about no segment of a connection that waits for its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stray;

/// Where the packets to a segment's source go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hop {
    /// Not looked for yet.
    Unknown,
    /// Through this neighbor, for which the table has an entry to keep.
    Through(Ipv4Address),
    /// No route, or no entry.
    None,
}

/// A segment as it reached the interface, for one address of it.
pub struct Reached<'a> {
    pub(crate) now: Instant,
    pub(crate) from: IndividualAddress,
    pub(crate) source: Ipv4Address,
    pub(crate) destination: Ipv4Address,
    pub(crate) segment_size: SegmentSize,
    pub(crate) back: Hop,
    pub(crate) octets: &'a [u8],
}

/// A connection to open, its route found.
pub struct Wanted {
    pub(crate) local: Ipv4Address,
    pub(crate) remote: Remote,
    pub(crate) hop: Ipv4Address,
    pub(crate) options: ConnectionOptions,
    pub(crate) window: WindowBlocks,
}

/// Which segment a grant names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Which {
    Answer(Serial),
    /// The answer to a stranger's SYN.
    Half(Serial),
    Of {
        place: RowIndex,
        serial: Serial,
        cut: Cut,
    },
}

/// A connection's segment that may go now.
pub struct DueSegment {
    pub(crate) which: Which,
    pub(crate) local: Ipv4Address,
    pub(crate) hop: Ipv4Address,
    pub(crate) dscp: Dscp,
    pub(crate) carries: Carries,
}

/// What a segment is to the order of work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carries {
    /// A handshake or an acknowledgement.
    Control,
    Text,
}

/// A segment to write.
#[derive(Debug)]
pub struct SegmentFrame<'a, 't, 'm, B, const SIZE: usize> {
    pair: Pair,
    header: Header,
    text: Option<(SequenceNumber, Span, &'a SendStore<'t, 'm, B, SIZE>)>,
}

impl<'t, 'm, B, const SIZE: usize> Connections<'t, 'm, B, SIZE> {
    /// A window of `blocks`, or of all that a place holds if that is less.
    fn room(&self, blocks: WindowBlocks) -> Room {
        let octets = Span::up_to(blocks.get().saturating_mul(SIZE));
        Room {
            most: octets.min(self.largest),
            scale: WindowScale::covering(Window::at_most(self.largest.octets())),
        }
    }

    /// Whether nobody has `pair`, a connection, a handshake or TIME-WAIT, whose
    /// peer would take a new SYN for an old one's, and no listener its port.
    fn is_free(&self, pair: &Pair) -> bool {
        let runs = |place: &Place<'t, 'm, B, SIZE>| matches!(&place.standing, Standing::Running(running) if running.pair == *pair);
        !self.places.iter().any(runs)
            && !self.halves.iter().any(|half| half.pair == *pair)
            && !self.waits.iter().any(|wait| wait.pair == *pair)
            && !self.listeners.iter().any(|heard| heard.port == pair.port)
    }

    /// RFC 6056, 3.3.3: a pair of a port nobody has with `remote`. Each pair
    /// that is taken is one connection's, handshake's or wait's, or has a
    /// listener's port, and each try is another port, so the try after as many
    /// as there are of all is free without a look.
    fn pair(&mut self, local: Ipv4Address, remote: Remote) -> Pair {
        let offset = self.secret.port_offset(&Pair {
            local,
            port: 0,
            remote,
        });
        let mut pair = self.next_pair(offset, local, remote);
        let taken = [
            self.places.len().get(),
            self.halves.capacity(),
            self.waits.capacity(),
            self.listeners.capacity(),
        ];
        for _ in 0..taken.into_iter().fold(0, usize::saturating_add) {
            if self.is_free(&pair) {
                break;
            }
            pair = self.next_pair(offset, local, remote);
        }
        pair
    }

    fn next_pair(&mut self, offset: u32, local: Ipv4Address, remote: Remote) -> Pair {
        let nth = offset.wrapping_add(self.ports) as usize;
        self.ports = self.ports.wrapping_add(1);
        Pair {
            local,
            port: FIRST_PORT.saturating_add(Index::<PORTS>::residue(nth).to_u16()),
            remote,
        }
    }

    fn owe(&mut self, answer: Answer) -> Result<(), Told> {
        self.answers.push(answer).map_err(|_| Told::AnswerDropped)
    }

    /// `pair` rests. A full table gives its oldest away.
    ///
    /// DEPARTURE: RFC 9293, 3.6.1 (MUST-13), has every pair wait two MSL. Here a
    /// full table gives its oldest away, and the composition says how long the
    /// wait is, where 3.4.2 says four minutes and lets experience choose. The
    /// memory is bounded, and an active open here never takes a pair a
    /// connection had lately. The owner's word, 2026-12-22.
    fn rest(&mut self, now: Instant, pair: Pair, resting: Resting) -> Result<(), Told> {
        if self.waits.is_full() && !self.waits.is_empty() {
            take_out(&mut *self.waits, 0);
        }
        self.waits
            .push(Wait {
                pair,
                resting,
                until: now.saturating_add(self.terms.time_wait()),
            })
            .map_err(|_| Told::AnswerDropped)
    }

    /// A segment of a pair in TIME-WAIT, whose checksum is right: RFC 9293,
    /// 3.10.7.4. What takes numbers is answered, and a FIN begins the wait
    /// again. An acknowledgement alone is not: it asks for nothing.
    ///
    /// DEPARTURE: RFC 9293, 3.10.7.4, ends the wait by a RST. It goes on here, as
    /// RFC 1337, 3 (F1) recommends: an old one would let a new connection of the
    /// pair meet old segments.
    fn waited(
        &mut self,
        now: Instant,
        at: usize,
        from: IndividualAddress,
        segment: &Segment<'_>,
        serials: &mut Serials,
    ) -> Result<(), Told> {
        let Some(wait) = self.waits.get(at).copied() else {
            return Ok(());
        };
        let takes = segment.span() != Ok(Span::ZERO);
        if segment.fields.control == Control::Reset || !takes {
            return Ok(());
        }
        if let Control::Stream {
            then: Then::End, ..
        } = segment.fields.control
        {
            take_out(&mut *self.waits, at);
            self.rest(now, wait.pair, wait.resting)?;
        }
        self.owe(Answer {
            serial: serials.next(),
            to: from,
            pair: wait.pair,
            says: Says::Acknowledges {
                sequence: wait.resting.next,
                acknowledgement: wait.resting.expects,
            },
        })
    }

    /// A segment of no connection, whose checksum is right: RFC 9293,
    /// 3.10.7.1.
    fn strange(
        &mut self,
        from: IndividualAddress,
        pair: Pair,
        segment: &Segment<'_>,
        serials: &mut Serials,
    ) -> Result<(), Told> {
        let fields = &segment.fields;
        if fields.control == Control::Reset {
            return Ok(());
        }
        let says = match fields.acknowledgement {
            Some(number) => Says::Reset {
                sequence: number,
                acknowledgement: None,
            },
            None => Says::Reset {
                sequence: SequenceNumber::new(0),
                acknowledgement: Some(
                    fields
                        .sequence
                        .plus(segment.span().map_err(|_| Told::Malformed)?),
                ),
            },
        };
        self.owe(Answer {
            serial: serials.next(),
            to: from,
            pair,
            says,
        })
    }

    #[optimize(speed)] fn arrives(
        &mut self,
        reached: &Reached<'_>,
        pool: &mut Pool<'m, B, SIZE>,
        serials: &mut Serials,
    ) -> Result<(), Told> {
        let now = reached.now;
        // Looked at where it lies: out of its result it would be copied.
        let parsed = Segment::parse(reached.octets);
        let Ok(segment) = &parsed else {
            return Err(Told::Malformed);
        };
        let length = u16::try_from(reached.octets.len()).map_err(|_| Told::Malformed)?;
        let sum = ipv4_pseudo_header(reached.source, reached.destination, IpProtocol::TCP, length)
            .with(segment.header);
        let Ports {
            source,
            destination,
        } = segment.fields.ports;
        let pair = Pair {
            local: reached.destination,
            port: destination,
            remote: Remote {
                address: reached.source,
                port: source,
            },
        };
        let arrival = Arrival {
            now,
            segment,
            sum,
            segment_size: reached.segment_size,
            delayed_ack: self.terms.delayed_ack(),
        };
        if self.completes(reached, pair, &arrival, pool, serials)? == After::Done {
            return Ok(());
        }
        let of_the_pair = |place: &Place<'t, 'm, B, SIZE>| matches!(&place.standing, Standing::Running(running) if running.pair == pair);
        let Some(at) = self.places.find(of_the_pair) else {
            if !sum.with(segment.text).verifies() {
                return Err(Told::Checksum);
            }
            let knock = self.knock(pair, segment);
            return match (knock, self.waits.iter().position(|wait| wait.pair == pair)) {
                (Some(knock), _) => self.knocks(reached, pair, knock, serials),
                (None, Some(at)) => self.waited(now, at, reached.from, segment, serials),
                (None, None) => self.strange(reached.from, pair, segment, serials),
            };
        };
        let (serial, reaction) = {
            let mut place = self.places.slot(at);
            let Place { standing, stores } = &mut *place;
            let Standing::Running(running) = standing else {
                return Ok(());
            };
            let reaction = running
                .state
                .arrives(&arrival, stores, &running.options, pool)
                .map_err(|BadChecksum| Told::Checksum)?;
            (running.serial, reaction)
        };
        match reaction {
            Reaction::Stays => Ok(()),
            Reaction::Lost(why) => Err(Told::Lost(why)),
            Reaction::Refuses(sequence) => self.owe(Answer {
                serial: serials.next(),
                to: reached.from,
                pair,
                says: Says::Reset {
                    sequence,
                    acknowledgement: None,
                },
            }),
            Reaction::Tells {
                sequence,
                acknowledgement,
            } => self.owe(Answer {
                serial: serials.next(),
                to: reached.from,
                pair,
                says: Says::Acknowledges {
                    sequence,
                    acknowledgement,
                },
            }),
            Reaction::Ends(ending) => {
                self.end(serial, ending, pool);
                Ok(())
            }
            Reaction::Rests(resting) => {
                self.end(serial, Ending::Finished, pool);
                self.rest(now, pair, resting)?;
                if resting.last == Last::Told {
                    return Ok(());
                }
                self.owe(Answer {
                    serial: serials.next(),
                    to: reached.from,
                    pair,
                    says: Says::Acknowledges {
                        sequence: resting.next,
                        acknowledgement: resting.expects,
                    },
                })
            }
        }
    }

    /// What `segment` of `pair` is to a listener: a SYN for its port that opens
    /// a connection there. A pair in TIME-WAIT opens anew (RFC 9293, 3.6.1,
    /// MAY-2) if the SYN's number is past every one the peer used, and our own
    /// begins past ours. The rest stays until the handshake ends, as the SYN
    /// may be an old one that nobody goes on with.
    fn knock(&self, pair: Pair, segment: &Segment<'_>) -> Option<Knock> {
        let Control::Synchronize(options) = segment.fields.control else {
            return None;
        };
        let listener = self
            .listeners
            .iter()
            .find(|listener| listener.port == pair.port)
            .filter(|_| segment.fields.acknowledgement.is_none())?;
        let rests = self.waits.iter().find(|wait| wait.pair == pair);
        let after = match rests {
            Some(wait) => {
                let expects = wait.resting.expects;
                if expects.to(segment.fields.sequence) == Way::Behind {
                    return None;
                }
                Some(wait.resting.next)
            }
            None => None,
        };
        Some(Knock {
            listener: *listener,
            syn: PeerSyn::of(&segment.fields, options),
            after,
        })
    }

    /// A SYN reached a listener: its record is kept and its answer owed. The
    /// records are at most the free places, and with the connections nobody
    /// has accepted yet at most the listener's own bound; past either the
    /// listener's oldest record goes (RFC 4987, 3.4). Without one the SYN is
    /// dropped, and its sender repeats it.
    fn knocks(
        &mut self,
        reached: &Reached<'_>,
        pair: Pair,
        knock: Knock,
        serials: &mut Serials,
    ) -> Result<(), Told> {
        match reached.back {
            Hop::Unknown => return Err(Told::AsksHop),
            Hop::None => return Err(Told::OpeningDropped),
            Hop::Through(_) => {}
        }
        let Listening {
            serial: listener,
            options,
            ..
        } = knock.listener;
        let own = |half: &Half| half.listener == listener;
        let waiting = self
            .places
            .iter()
            .filter(|place| place.holder() == Some(Holder::Listener(listener)))
            .count()
            .saturating_add(self.halves.iter().filter(|half| own(half)).count());
        let full =
            self.halves.len() >= self.free_places() || waiting >= usize::from(options.waiting);
        if full {
            let oldest = self
                .halves
                .iter()
                .position(own)
                .ok_or(Told::OpeningDropped)?;
            take_out(&mut *self.halves, oldest);
        }
        let drawn = self.secret.first_number(reached.now, &pair);
        let number = match knock.after {
            Some(used) if matches!(drawn.to(used), Way::Ahead(_)) => used.plus(Span::ONE),
            _ => drawn,
        };
        self.halves
            .push(Half {
                serial: serials.next(),
                listener,
                pair,
                station: reached.from,
                opening: Opening::answering(
                    reached.now,
                    number,
                    self.room(options.window),
                    knock.syn,
                ),
            })
            .map_err(|_| Told::OpeningDropped)?;
        if full {
            return Err(Told::OpeningDropped);
        }
        Ok(())
    }

    /// The oldest connection of the listener nobody was given yet: it is the
    /// application's now.
    fn oldest(&mut self, id: &ListenerId<B>) -> Option<Accepted<B>> {
        let (place, _) = self
            .places
            .indexed()
            .filter_map(|(at, place)| match &place.standing {
                Standing::Running(running) if running.holder == Holder::Listener(id.serial) => {
                    Some((at, running.serial))
                }
                _ => None,
            })
            .min_by_key(|(_, serial)| *serial)?;
        let mut of = self.places.slot(place);
        let Standing::Running(running) = &mut of.standing else {
            return None;
        };
        running.holder = Holder::Application;
        Some(Accepted {
            connection: ConnectionId {
                place,
                brand: PhantomData,
            },
            remote: running.pair.remote,
        })
    }

    fn free_places(&self) -> usize {
        self.places
            .iter()
            .filter(|place| place.standing.is_free())
            .count()
    }

    /// A segment of a pair in its handshake with a listener. If it ends the
    /// handshake, the connection has its place from here on, and the segment
    /// goes on to it.
    #[optimize(speed)] fn completes(
        &mut self,
        reached: &Reached<'_>,
        pair: Pair,
        arrival: &Arrival<'_>,
        pool: &mut Pool<'m, B, SIZE>,
        serials: &mut Serials,
    ) -> Result<After, Told> {
        let Some(at) = self.halves.iter().position(|half| half.pair == pair) else {
            return Ok(After::GoesOn);
        };
        let fields = &arrival.segment.fields;
        if !arrival.sum.with(arrival.segment.text).verifies() {
            return Err(Told::Checksum);
        }
        let Some(half) = self.halves.get_mut(at) else {
            return Ok(After::GoesOn);
        };
        let synchronizes = matches!(fields.control, Control::Synchronize(_));
        if synchronizes
            && fields.acknowledgement.is_none()
            && !half.opening.answers(fields.sequence)
        {
            // The peer begins anew: its SYN is a new one's.
            take_out(&mut *self.halves, at);
            return Ok(After::GoesOn);
        }
        // While the pair rests too, the SYN that began it anew may be an old
        // one or a stranger's: what is not of its handshake is the rest's to
        // answer, so that a true peer's close still ends as one.
        if self.waits.iter().any(|wait| wait.pair == pair) && !half.opening.concerns(fields) {
            return Ok(After::GoesOn);
        }
        let syn = match half.opening.arrives(arrival) {
            Ok(syn) => syn,
            Err(reaction) => {
                let says = match reaction {
                    Reaction::Refuses(sequence) => Says::Reset {
                        sequence,
                        acknowledgement: None,
                    },
                    Reaction::Tells {
                        sequence,
                        acknowledgement,
                    } => Says::Acknowledges {
                        sequence,
                        acknowledgement,
                    },
                    Reaction::Ends(_) => {
                        take_out(&mut *self.halves, at);
                        return Ok(After::Done);
                    }
                    Reaction::Stays | Reaction::Lost(_) | Reaction::Rests(_) => {
                        return Ok(After::Done);
                    }
                };
                self.reply(reached.from, pair, says, serials)?;
                return Ok(After::Done);
            }
        };
        let through = match reached.back {
            Hop::Unknown => return Err(Told::AsksHop),
            Hop::None => return Err(Told::OpeningDropped),
            Hop::Through(hop) => hop,
        };
        let listener = half.listener;
        let options = self
            .listeners
            .iter()
            .find(|heard| heard.serial == listener)
            .map(|heard| heard.options.connection)
            .ok_or(Told::OpeningDropped)?;
        let free = self
            .places
            .find(|place| place.standing.is_free())
            .ok_or(Told::OpeningDropped)?;
        let half = take_out(&mut *self.halves, at).ok_or(Told::OpeningDropped)?;
        let mut place = self.places.slot(free);
        place.stores.send.begin(half.opening.first(), pool);
        place.stores.acknowledged = StreamLength::ZERO;
        let settled = half.opening.settles(arrival, syn, &mut place.stores, pool);
        place.standing = Standing::Running(Running {
            serial: serials.next(),
            pair,
            through,
            options,
            holder: Holder::Listener(listener),
            state: State::Open(Open::of(settled)),
        });
        self.waits.retain(|wait| wait.pair != pair);
        self.opens = self.opens.wrapping_add(1);
        // A SYN's own text is not taken: its sender repeats it.
        Ok(if synchronizes {
            After::Done
        } else {
            After::GoesOn
        })
    }

    /// Owe `says` to the station `to`.
    fn reply(
        &mut self,
        to: IndividualAddress,
        pair: Pair,
        says: Says,
        serials: &mut Serials,
    ) -> Result<(), Told> {
        self.owe(Answer {
            serial: serials.next(),
            to,
            pair,
            says,
        })
    }

    /// The connection of `serial` ended as `ending`: its blocks go home, but
    /// what it received before the peer's close stays to be read.
    fn end(&mut self, serial: Serial, ending: Ending, pool: &mut Pool<'m, B, SIZE>) {
        let of_it = |place: &Place<'t, 'm, B, SIZE>| matches!(&place.standing, Standing::Running(running) if running.serial == serial);
        if let Some(at) = self.places.find(of_it) {
            self.places.slot(at).end(ending, pool);
            self.ends = self.ends.wrapping_add(1);
        }
    }

    fn end_all(&mut self, pool: &mut Pool<'m, B, SIZE>, ends: impl Fn(&Running) -> Option<Ending>) {
        self.places.each(Place::runs, |place| {
            if let Standing::Running(running) = &place.standing
                && let Some(ending) = ends(running)
            {
                place.end(ending, pool);
                self.ends = self.ends.wrapping_add(1);
            }
        });
    }
}

impl Standing {
    /// Nobody's: as after a connection of a core that is gone.
    /// No constant: one is copied whole into its place, with the octets of a connection that
    /// is not there.
    #[inline(always)]
    const fn vacant() -> Self {
        Self::Ended {
            ending: Ending::Retired,
            told: EndTold::Yes,
        }
    }

    const fn is_free(&self) -> bool {
        matches!(
            self,
            Self::Ended {
                told: EndTold::Yes,
                ..
            }
        )
    }
}

impl Half {
    fn header(&self, segment_size: SegmentSize) -> Header {
        self.opening.header(&self.pair, segment_size)
    }
}

impl<'t, 'm, B, const SIZE: usize> Place<'t, 'm, B, SIZE> {
    const fn holder(&self) -> Option<Holder> {
        match &self.standing {
            Standing::Running(running) => Some(running.holder),
            Standing::Ended { .. } => None,
        }
    }

    /// How the connection here ended: so, or before.
    fn end(&mut self, ending: Ending, pool: &mut Pool<'m, B, SIZE>) -> Ending {
        let holder = match &self.standing {
            Standing::Running(running) => running.holder,
            Standing::Ended { ending, .. } => return *ending,
        };
        self.stores.send.release(pool);
        if ending != Ending::Finished {
            // RFC 9293, 3.10.7.4 and 3.10.8: "all segment queues should be
            // flushed".
            self.stores.receive.release(pool);
        }
        let told = match holder {
            Holder::Application => EndTold::NotYet,
            Holder::Listener(_) => {
                // Nobody was given it, so nobody takes its end.
                self.stores.receive.release(pool);
                EndTold::Yes
            }
        };
        self.standing = Standing::Ended { ending, told };
        ending
    }

    /// The place is free, and its end told. A running connection is aborted.
    fn leave(&mut self, pool: &mut Pool<'m, B, SIZE>) -> End {
        let ending = self.end(Ending::Aborted, pool);
        self.stores.receive.release(pool);
        self.standing = Standing::Ended {
            ending,
            told: EndTold::Yes,
        };
        End {
            ending,
            acknowledged: self.stores.acknowledged,
        }
    }
}

impl<B, const SIZE: usize> SegmentText for SegmentFrame<'_, '_, '_, B, SIZE> {
    #[optimize(speed)] fn length(&self) -> SegmentLength {
        let text = self.text.map_or(Span::ZERO, |(_, length, _)| length);
        segment_length(&self.header, text)
    }

    #[optimize(speed)] fn write(&self, room: &mut [u8]) -> Result<(), SegmentShort> {
        let length = self.length();
        let room = room.get_mut(..length.get()).ok_or(SegmentShort)?;
        let (head, text) = room
            .split_at_mut_checked(self.header.length().get())
            .ok_or(SegmentShort)?;
        self.header
            .write(&mut Writer::new(head))
            .map_err(|_| SegmentShort)?;
        let mut sum = ipv4_pseudo_header(
            self.pair.local,
            self.pair.remote.address,
            IpProtocol::TCP,
            length.to_u16(),
        )
        .with(head);
        if let Some((at, _, store)) = self.text {
            sum = store.cut(at, text, sum).map_err(|_| SegmentShort)?;
        }
        fill_checksum(head, sum).map_err(|_| SegmentShort)
    }
}

// A frame holds a reference to the store, whatever the brand is.
impl<B, const SIZE: usize> Clone for SegmentFrame<'_, '_, '_, B, SIZE> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B, const SIZE: usize> Copy for SegmentFrame<'_, '_, '_, B, SIZE> {}

/// The octets of a segment, its header with it: what one datagram carries behind the least
/// header of IPv4 (RFC 791, 3.1).
pub type SegmentLength = Length<{ u16::MAX as usize - IPV4_HEADER_LEN }>;

/// `header` with `text` behind it. The text is a segment's, so the MTU that gave its size holds
/// both.
#[optimize(speed)] fn segment_length(header: &Header, text: Span) -> SegmentLength {
    SegmentLength::clamped(header.length().get().saturating_add(text.octets()))
}

/// A segment as the core writes it.
pub trait SegmentText {
    /// Its octets, header and text.
    fn length(&self) -> SegmentLength;
    /// Write it at the front of `room`, its checksum with it.
    ///
    /// # Errors
    /// [`SegmentShort`].
    fn write(&self, room: &mut [u8]) -> Result<(), SegmentShort>;
}

/// The room does not hold the segment, or what it was cut from is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SegmentShort;

/// The connections of a core that carries none: it holds nothing and has
/// nothing to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoTcp;

/// The segment of a core without connections: there is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoSegment {}

impl SegmentText for NoSegment {
    fn length(&self) -> SegmentLength {
        match *self {}
    }

    fn write(&self, _room: &mut [u8]) -> Result<(), SegmentShort> {
        match *self {}
    }
}

/// What a core carries of TCP: [`NoTcp`], or a table lent to it.
pub trait Streams<'m, B, const SIZE: usize>: sealed::Streams<'m, B, SIZE> {}

/// A core's TCP that opens connections: a table lent to it.
pub trait Connects<'m, B, const SIZE: usize>:
    Streams<'m, B, SIZE> + sealed::Connects<'m, B, SIZE>
{
}

impl<'m, B, const SIZE: usize> Streams<'m, B, SIZE> for NoTcp {}

impl<'t, 'm, B, const SIZE: usize> Streams<'m, B, SIZE> for &mut Connections<'t, 'm, B, SIZE> {}

impl<'t, 'm, B, const SIZE: usize> Connects<'m, B, SIZE> for &mut Connections<'t, 'm, B, SIZE> {}

pub(crate) mod sealed {
    use core::marker::PhantomData;

    use oer_portable_time_values::Instant;
    use oer_portable_values_bounded::RowIndex;
    use oer_protocols_ieee802_wire::IndividualAddress;
    use oer_protocols_network_wire::address::Ipv4Address;
    use oer_protocols_network_wire::tcp::{SegmentSize, SequenceNumber, Span};

    use super::{
        Accepted, Answer, Carries, ConnectRefused, ConnectionId, Connections, DueSegment, End,
        HANDSHAKE, Holder, ListenOptions, ListenRefused, ListenerId, Listening, NoSegment, NoTcp,
        NotEnded, Place, Progress, Reached, Read, Running, Says, SegmentFrame, SegmentText,
        Standing, Stored, Stray, StreamLength, Told, Wanted, Which, WriteRefusal, WriteRefused,
    };
    use crate::block::{Block, Group, Pool};
    use crate::interface::Ipv4;
    use crate::serial::{Serial, Serials};
    use crate::tcp::connection::{Cut, Hears, Heeded, Owes, Room, Speaks, State, Works};
    use crate::tcp::noted::Has;
    use crate::tcp::{Ending, GiveRefusal, NoBlock, Pair, Trouble, WindowBlocks};

    /// What the core asks of its connections. The names in it are public in
    /// private modules, so nobody outside this crate can call it.
    pub trait Streams<'m, B, const SIZE: usize> {
        /// A segment, borrowed from the table: nothing of it lives past the
        /// port's answer.
        type Segment<'a>: SegmentText + Copy
        where
            Self: 'a;

        /// How many places there are.
        fn places(&self) -> usize;
        /// The `nth` of them, if there are so many.
        fn place(&self, nth: usize) -> Option<RowIndex>;
        /// How many come before `place`.
        fn before(&self, place: RowIndex) -> usize;
        /// A segment reached the interface; its address is ours, and its
        /// source a host's.
        fn input(
            &mut self,
            reached: &Reached<'_>,
            pool: &mut Pool<'m, B, SIZE>,
            serials: &mut Serials,
        ) -> Result<(), Told>;
        /// The `nth` answer owed to a stranger, the station it goes to and its
        /// length: to segments of no connection first, then to SYNs.
        fn answer(&self, nth: usize) -> Option<(Which, IndividualAddress)>;
        /// Whether any connection has something to send, or may have.
        fn any(&self) -> Has;
        /// Whether the one at `place` has, or may have. With [`Has::Nothing`] [`Self::due`] is none.
        fn has(&self, place: RowIndex) -> Has;
        /// What the connection at `place` would send now.
        fn due(&self, place: RowIndex) -> Option<DueSegment>;
        /// How many segments the connection of `which` could send one behind another, that one among
        /// them.
        fn segments(&self, which: Which) -> u8;
        /// The segment `which` names, while it is still that one, and where
        /// it goes.
        fn segment(
            &self,
            which: Which,
            segment_size: SegmentSize,
        ) -> Option<(Pair, Self::Segment<'_>)>;
        /// The port took it.
        fn went(&mut self, now: Instant, which: Which);
        /// The port refused it for good.
        fn refused(&mut self, now: Instant, which: Which);
        /// The neighbor of the connection at `place`, and whether it has
        /// something for it.
        fn hop(&self, place: RowIndex) -> Option<(Ipv4Address, Works)>;
        /// Take what time brings at `now`, with `free` blocks in the pool.
        fn tick(&mut self, now: Instant, segment_size: SegmentSize, pool: &mut Pool<'m, B, SIZE>);
        /// When [`Self::tick`] has something.
        fn deadline(&self) -> Option<Instant>;
        /// A wrapping count that moves whenever a connection ends by itself.
        fn ends(&self) -> u32;
        /// One that moves whenever a stranger's connection opens.
        fn opens(&self) -> u32;
        /// No neighbor answers at `hop`: what is being opened through it
        /// ends.
        fn unreachable(&mut self, hop: Ipv4Address, pool: &mut Pool<'m, B, SIZE>);
        /// A message tells of `trouble` with a segment of ours: the one of
        /// `pair` that began at `at`.
        fn troubled(
            &mut self,
            now: Instant,
            pair: Pair,
            at: SequenceNumber,
            trouble: Trouble,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<(), Stray>;
        /// The interface's address is `ipv4` now.
        fn readdressed(&mut self, ipv4: &Ipv4, pool: &mut Pool<'m, B, SIZE>);
        /// The core ends, and every connection with it.
        fn retire(&mut self, pool: &mut Pool<'m, B, SIZE>);
    }

    /// What an application asks of a table, through the core.
    pub trait Connects<'m, B, const SIZE: usize> {
        /// Listen on `port`.
        fn listen(
            &mut self,
            port: u16,
            options: ListenOptions,
            serial: Serial,
        ) -> Result<ListenerId<B>, ListenRefused>;
        /// The oldest connection of the listener nobody was given yet: its
        /// window may grow to `window`.
        fn accept(
            &mut self,
            id: &ListenerId<B>,
            window: WindowBlocks,
            segment_size: SegmentSize,
            pool: &Pool<'m, B, SIZE>,
        ) -> Option<Accepted<B>>;
        /// End the listener, its handshakes and the connections nobody was
        /// given: `Ok(Err(_))` if a peer could not be told.
        fn unlisten(
            &mut self,
            id: ListenerId<B>,
            station: impl Fn(Ipv4Address) -> Option<IndividualAddress>,
            serials: &mut Serials,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<(), Told>;
        /// Whether a place is free.
        ///
        /// # Errors
        /// [`ConnectRefused::NoPlace`].
        fn vacant(&self) -> Result<RowIndex, ConnectRefused>;
        fn open(
            &mut self,
            now: Instant,
            place: RowIndex,
            wanted: Wanted,
            serial: Serial,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> ConnectionId<B>;
        fn write(
            &mut self,
            now: Instant,
            id: &ConnectionId<B>,
            block: Block<'m, B, SIZE>,
        ) -> Result<(), WriteRefused<'m, B, SIZE>>;
        fn read(
            &mut self,
            id: &ConnectionId<B>,
            segment_size: SegmentSize,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<Read<'m, B, SIZE>, NoBlock>;
        fn finish(&mut self, now: Instant, id: &ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>);
        fn abort(
            &mut self,
            id: ConnectionId<B>,
            station: impl FnOnce(Ipv4Address) -> Option<IndividualAddress>,
            serials: &mut Serials,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> (End, Result<(), Told>);
        /// The end of a connection, which it has now if it had none: its peer is
        /// not told.
        fn leave(&mut self, id: ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) -> End;
        fn progress(&self, id: &ConnectionId<B>) -> Progress;
        fn stored(&self, id: &ConnectionId<B>) -> Stored;
        fn take_end(
            &mut self,
            id: ConnectionId<B>,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<End, NotEnded<B>>;
    }

    impl<'m, B, const SIZE: usize> Streams<'m, B, SIZE> for NoTcp {
        type Segment<'a> = NoSegment;

        fn places(&self) -> usize {
            0
        }
        fn place(&self, _: usize) -> Option<RowIndex> {
            None
        }
        fn before(&self, _: RowIndex) -> usize {
            0
        }
        fn input(
            &mut self,
            _: &Reached<'_>,
            _: &mut Pool<'m, B, SIZE>,
            _: &mut Serials,
        ) -> Result<(), Told> {
            Ok(())
        }
        fn answer(&self, _: usize) -> Option<(Which, IndividualAddress)> {
            None
        }
        fn any(&self) -> Has {
            Has::Nothing
        }
        fn has(&self, _: RowIndex) -> Has {
            Has::Nothing
        }
        fn due(&self, _: RowIndex) -> Option<DueSegment> {
            None
        }
        fn segments(&self, _: Which) -> u8 {
            1
        }
        fn segment(&self, _: Which, _: SegmentSize) -> Option<(Pair, NoSegment)> {
            None
        }
        fn went(&mut self, _: Instant, _: Which) {}
        fn refused(&mut self, _: Instant, _: Which) {}
        fn hop(&self, _: RowIndex) -> Option<(Ipv4Address, Works)> {
            None
        }
        fn tick(&mut self, _: Instant, _: SegmentSize, _: &mut Pool<'m, B, SIZE>) {}
        fn deadline(&self) -> Option<Instant> {
            None
        }
        fn ends(&self) -> u32 {
            0
        }
        fn opens(&self) -> u32 {
            0
        }
        fn unreachable(&mut self, _: Ipv4Address, _: &mut Pool<'m, B, SIZE>) {}
        fn troubled(
            &mut self,
            _: Instant,
            _: Pair,
            _: SequenceNumber,
            _: Trouble,
            _: &mut Pool<'m, B, SIZE>,
        ) -> Result<(), Stray> {
            Err(Stray)
        }
        fn readdressed(&mut self, _: &Ipv4, _: &mut Pool<'m, B, SIZE>) {}
        fn retire(&mut self, _: &mut Pool<'m, B, SIZE>) {}
    }

    impl<'t, 'm, B, const SIZE: usize> Streams<'m, B, SIZE> for &mut Connections<'t, 'm, B, SIZE> {
        type Segment<'a>
            = SegmentFrame<'a, 't, 'm, B, SIZE>
        where
            Self: 'a;

        #[optimize(speed)] fn places(&self) -> usize {
            self.places.len().get()
        }

        #[optimize(speed)] fn place(&self, nth: usize) -> Option<RowIndex> {
            self.places.index(nth)
        }

        #[optimize(speed)] fn before(&self, place: RowIndex) -> usize {
            self.places.before(place)
        }

        #[optimize(speed)] fn input(
            &mut self,
            reached: &Reached<'_>,
            pool: &mut Pool<'m, B, SIZE>,
            serials: &mut Serials,
        ) -> Result<(), Told> {
            self.arrives(reached, pool, serials)
        }

        #[optimize(speed)] fn answer(&self, nth: usize) -> Option<(Which, IndividualAddress)> {
            let answers = self
                .answers
                .iter()
                .map(|answer| (Which::Answer(answer.serial), answer.to));
            let halves = self
                .halves
                .iter()
                .filter(|half| half.opening.owes() == Owes::Syn)
                .map(|half| (Which::Half(half.serial), half.station));
            answers.chain(halves).nth(nth)
        }

        #[optimize(speed)] fn segments(&self, which: Which) -> u8 {
            let Which::Of { place, cut, .. } = which else {
                return 1;
            };
            let place = self.places.entry(place);
            match (&place.standing, cut) {
                (Standing::Running(running), Cut::Piece(_)) => {
                    running.state.segments(&place.stores)
                }
                _ => 1,
            }
        }

        #[optimize(speed)] fn any(&self) -> Has {
            self.places.any()
        }

        #[optimize(speed)] fn has(&self, place: RowIndex) -> Has {
            self.places.has(place)
        }

        #[optimize(speed)] fn due(&self, place: RowIndex) -> Option<DueSegment> {
            let place_of = self.places.entry(place);
            let Standing::Running(running) = &place_of.standing else {
                return None;
            };
            let cut = running.state.cut(&place_of.stores, &running.options)?;
            let carries = match cut {
                Cut::Synchronize | Cut::Acknowledge | Cut::Ask => Carries::Control,
                Cut::Piece(_) => Carries::Text,
            };
            Some(DueSegment {
                which: Which::Of {
                    place,
                    serial: running.serial,
                    cut,
                },
                local: running.pair.local,
                hop: running.through,
                dscp: running.options.dscp,
                carries,
            })
        }

        #[optimize(speed)] fn segment(
            &self,
            which: Which,
            segment_size: SegmentSize,
        ) -> Option<(Pair, Self::Segment<'_>)> {
            match which {
                Which::Answer(serial) => {
                    let answer = self.answers.iter().find(|answer| answer.serial == serial)?;
                    Some((
                        answer.pair,
                        SegmentFrame {
                            pair: answer.pair,
                            header: answer.header(),
                            text: None,
                        },
                    ))
                }
                Which::Half(serial) => {
                    let half = self
                        .halves
                        .iter()
                        .find(|half| half.serial == serial)
                        .filter(|half| half.opening.owes() == Owes::Syn)?;
                    Some((
                        half.pair,
                        SegmentFrame {
                            pair: half.pair,
                            header: half.header(segment_size),
                            text: None,
                        },
                    ))
                }
                Which::Of { place, serial, cut } => {
                    let place = self.places.entry(place);
                    let Standing::Running(running) = &place.standing else {
                        return None;
                    };
                    let current = running.state.cut(&place.stores, &running.options);
                    if running.serial != serial || current != Some(cut) {
                        return None;
                    }
                    let text = match cut {
                        Cut::Piece(piece) => Some((piece.at, piece.length, &place.stores.send)),
                        Cut::Synchronize | Cut::Acknowledge | Cut::Ask => None,
                    };
                    Some((
                        running.pair,
                        SegmentFrame {
                            pair: running.pair,
                            header: running.state.header(
                                cut,
                                &running.pair,
                                segment_size,
                                &place.stores,
                            ),
                            text,
                        },
                    ))
                }
            }
        }

        #[optimize(speed)] fn went(&mut self, now: Instant, which: Which) {
            match which {
                Which::Answer(serial) => self.answers.retain(|answer| answer.serial != serial),
                Which::Half(serial) => {
                    let half = self.halves.iter_mut().find(|half| half.serial == serial);
                    if let Some(half) = half {
                        half.opening.went(now);
                    }
                }
                Which::Of { place, serial, cut } => {
                    let mut place = self.places.slot(place);
                    let Place { standing, stores } = &mut *place;
                    if let Standing::Running(running) = standing
                        && running.serial == serial
                    {
                        running.state.went(now, cut, stores, &running.options);
                    }
                }
            }
        }

        // A segment refused for good is one the air lost: its timer sends it
        // again, and its user timeout ends that.
        fn refused(&mut self, now: Instant, which: Which) {
            self.went(now, which);
        }

        #[optimize(speed)] fn hop(&self, place: RowIndex) -> Option<(Ipv4Address, Works)> {
            let place = self.places.entry(place);
            let Standing::Running(running) = &place.standing else {
                return None;
            };
            let works = running.state.works(&place.stores, &running.options);
            Some((running.through, works))
        }

        #[optimize(speed)] fn tick(&mut self, now: Instant, segment_size: SegmentSize, pool: &mut Pool<'m, B, SIZE>) {
            self.waits.retain(|wait| now < wait.until);
            self.halves
                .retain_mut(|half| half.opening.tick(now, HANDSHAKE).is_ok());
            let ends = &mut self.ends;
            self.places.each(Place::runs, |place| {
                let free = pool.free_for(Group::streams());
                if let Standing::Running(running) = &mut place.standing
                    && let Err(ending) = running.state.tick(
                        now,
                        &mut place.stores,
                        &running.options,
                        segment_size,
                        free,
                    )
                {
                    place.end(ending, pool);
                    *ends = ends.wrapping_add(1);
                }
            });
        }

        #[optimize(speed)] fn deadline(&self) -> Option<Instant> {
            let waits = self.waits.first().map(|wait| wait.until);
            let running = self.places.iter().filter_map(|place| {
                let Standing::Running(running) = &place.standing else {
                    return None;
                };
                running.state.deadline(&running.options)
            });
            let halves = self
                .halves
                .iter()
                .map(|half| half.opening.deadline(HANDSHAKE));
            waits.into_iter().chain(running).chain(halves).min()
        }

        #[optimize(speed)] fn ends(&self) -> u32 {
            self.ends
        }

        #[optimize(speed)] fn opens(&self) -> u32 {
            self.opens
        }

        fn unreachable(&mut self, hop: Ipv4Address, pool: &mut Pool<'m, B, SIZE>) {
            self.end_all(pool, |running| {
                let opening = matches!(running.state, State::Opening(_));
                (opening && running.through == hop).then_some(Ending::Unreachable)
            });
        }

        fn troubled(
            &mut self,
            now: Instant,
            pair: Pair,
            at: SequenceNumber,
            trouble: Trouble,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<(), Stray> {
            let of_the_pair = |place: &Place<'t, 'm, B, SIZE>| matches!(&place.standing, Standing::Running(running) if running.pair == pair);
            if let Some(found) = self.places.find(of_the_pair) {
                let mut place = self.places.slot(found);
                let Place { standing, stores } = &mut *place;
                let Standing::Running(running) = standing else {
                    return Err(Stray);
                };
                return match running
                    .state
                    .troubled(now, trouble, at, stores, &running.options)
                {
                    Heeded::Stays => Ok(()),
                    Heeded::Stray => Err(Stray),
                    Heeded::Ends(ending) => {
                        place.end(ending, pool);
                        self.ends = self.ends.wrapping_add(1);
                        Ok(())
                    }
                };
            }
            // A handshake nobody accepted and a pair at rest go by their own
            // time.
            Err(Stray)
        }

        fn readdressed(&mut self, ipv4: &Ipv4, pool: &mut Pool<'m, B, SIZE>) {
            // MUST-45: a connection has one local address for its life.
            self.end_all(pool, |running| {
                (running.pair.local != ipv4.address()).then_some(Ending::AddressLost)
            });
            self.halves.retain(|half| half.pair.local == ipv4.address());
            self.places.each(Place::runs, |place| {
                if let Standing::Running(running) = &mut place.standing
                    && let Some(hop) = ipv4.next_hop(running.pair.remote.address)
                {
                    running.through = hop;
                }
            });
        }

        fn retire(&mut self, pool: &mut Pool<'m, B, SIZE>) {
            self.end_all(pool, |_| Some(Ending::Retired));
            self.places.each(
                |_| true,
                |place| {
                    // Its holder read not all of it, and now never will: it does
                    // not hear that it has everything.
                    if let Standing::Ended { ending, .. } = &mut place.standing
                        && place.stores.receive.unread() != Span::ZERO
                    {
                        *ending = Ending::Retired;
                    }
                    place.stores.receive.release(pool);
                },
            );
            self.answers.clear();
            self.halves.clear();
            self.listeners.clear();
        }
    }

    impl<'t, 'm, B, const SIZE: usize> Connects<'m, B, SIZE> for &mut Connections<'t, 'm, B, SIZE> {
        fn listen(
            &mut self,
            port: u16,
            options: ListenOptions,
            serial: Serial,
        ) -> Result<ListenerId<B>, ListenRefused> {
            if port == 0 {
                return Err(ListenRefused::NotAPort);
            }
            if self.listeners.iter().any(|heard| heard.port == port) {
                return Err(ListenRefused::PortInUse);
            }
            self.listeners
                .push(Listening {
                    serial,
                    port,
                    options,
                })
                .map_err(|_| ListenRefused::NoListener)?;
            Ok(ListenerId {
                serial,
                brand: PhantomData,
            })
        }

        fn accept(
            &mut self,
            id: &ListenerId<B>,
            window: WindowBlocks,
            segment_size: SegmentSize,
            pool: &Pool<'m, B, SIZE>,
        ) -> Option<Accepted<B>> {
            let Room { most, .. } = self.room(window);
            let accepted = self.oldest(id)?;
            let mut of = self.places.slot(accepted.connection.place);
            let place = &mut *of;
            if let Standing::Running(Running {
                state: State::Open(open),
                ..
            }) = &mut place.standing
            {
                place.stores.receive.grow(most);
                open.widen(
                    &mut place.stores,
                    segment_size,
                    pool.free_for(Group::streams()),
                );
            }
            Some(accepted)
        }

        fn unlisten(
            &mut self,
            id: ListenerId<B>,
            station: impl Fn(Ipv4Address) -> Option<IndividualAddress>,
            serials: &mut Serials,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<(), Told> {
            let mut told = Ok(());
            while let Some(Accepted { connection, .. }) = self.oldest(&id) {
                let (_, reset) = self.abort(connection, &station, serials, pool);
                told = told.and(reset);
            }
            self.halves.retain(|half| half.listener != id.serial);
            self.listeners.retain(|heard| heard.serial != id.serial);
            told
        }

        fn vacant(&self) -> Result<RowIndex, ConnectRefused> {
            self.places
                .indexed()
                .find(|(_, place)| place.standing.is_free())
                .map(|(at, _)| at)
                .ok_or(ConnectRefused::NoPlace)
        }

        fn open(
            &mut self,
            now: Instant,
            place: RowIndex,
            wanted: Wanted,
            serial: Serial,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> ConnectionId<B> {
            let Wanted {
                local,
                remote,
                hop,
                options,
                window,
            } = wanted;
            let pair = self.pair(local, remote);
            let room = self.room(window);
            let number = self.secret.first_number(now, &pair);
            let mut of = self.places.slot(place);
            let at = &mut *of;
            at.stores.send.begin(number.plus(Span::ONE), pool);
            at.stores.acknowledged = StreamLength::ZERO;
            at.standing = Standing::Running(Running {
                serial,
                pair,
                through: hop,
                options,
                holder: Holder::Application,
                state: State::open(now, number, room),
            });
            drop(of);
            // The place was a handshake's to come: the oldest gives way.
            if self.halves.len() > self.free_places() {
                super::take_out(&mut *self.halves, 0);
            }
            ConnectionId {
                place,
                brand: PhantomData,
            }
        }

        #[optimize(speed)] fn write(
            &mut self,
            now: Instant,
            id: &ConnectionId<B>,
            block: Block<'m, B, SIZE>,
        ) -> Result<(), WriteRefused<'m, B, SIZE>> {
            let refused = |reason, block| Err(WriteRefused { reason, block });
            let mut of = self.places.slot(id.place);
            let place = &mut *of;
            let Standing::Running(running) = &mut place.standing else {
                return refused(WriteRefusal::Over, block);
            };
            let open = match &mut running.state {
                State::Opening(_) => return refused(WriteRefusal::Opening, block),
                State::Open(open) => open,
            };
            if open.speaks() == Speaks::Nothing {
                return refused(WriteRefusal::Over, block);
            }
            match place.stores.send.give(block) {
                Ok(()) => {
                    let beside = open.beside(&place.stores.receive);
                    open.gave(now, &place.stores.send, &running.options, beside);
                    Ok(())
                }
                Err(given) => refused(
                    match given.reason {
                        GiveRefusal::Empty => WriteRefusal::Empty,
                        GiveRefusal::Full => WriteRefusal::Full,
                    },
                    given.block,
                ),
            }
        }

        #[optimize(speed)] fn read(
            &mut self,
            id: &ConnectionId<B>,
            segment_size: SegmentSize,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<Read<'m, B, SIZE>, NoBlock> {
            let mut of = self.places.slot(id.place);
            let place = &mut *of;
            let text = place.stores.receive.read(pool)?;
            if let Standing::Running(Running {
                state: State::Open(open),
                ..
            }) = &mut place.standing
            {
                open.widen(
                    &mut place.stores,
                    segment_size,
                    pool.free_for(Group::streams()),
                );
            }
            if let Some(text) = text {
                return Ok(Read::Text(text));
            }
            Ok(match &place.standing {
                Standing::Running(Running {
                    state: State::Open(open),
                    ..
                }) if open.hears() == Hears::Nothing => Read::Finished,
                Standing::Running(_) => Read::Nothing,
                Standing::Ended {
                    ending: Ending::Finished,
                    ..
                } => Read::Finished,
                Standing::Ended { ending, .. } => Read::Ended(*ending),
            })
        }

        fn finish(&mut self, now: Instant, id: &ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) {
            let mut of = self.places.slot(id.place);
            let place = &mut *of;
            let Standing::Running(running) = &mut place.standing else {
                return;
            };
            match &mut running.state {
                // RFC 9293, 3.10.4: SYN-SENT is deleted.
                State::Opening(_) => {
                    place.end(Ending::Aborted, pool);
                }
                State::Open(open) => {
                    let beside = open.beside(&place.stores.receive);
                    open.finish(now, &place.stores.send, &running.options, beside);
                }
            }
        }

        fn abort(
            &mut self,
            id: ConnectionId<B>,
            station: impl FnOnce(Ipv4Address) -> Option<IndividualAddress>,
            serials: &mut Serials,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> (End, Result<(), Told>) {
            let mut of = self.places.slot(id.place);
            let place = &mut *of;
            // RFC 9293, 3.10.5: a synchronized peer is told. If its station
            // is not known, its next segment is.
            let told = match &place.standing {
                Standing::Running(Running {
                    state: State::Open(open),
                    pair,
                    through,
                    ..
                }) => station(*through).map(|to| Answer {
                    serial: serials.next(),
                    to,
                    pair: *pair,
                    says: Says::Reset {
                        sequence: open.next(&place.stores.send),
                        acknowledgement: None,
                    },
                }),
                _ => None,
            };
            let end = place.leave(pool);
            drop(of);
            (end, told.map_or(Ok(()), |answer| self.owe(answer)))
        }

        fn leave(&mut self, id: ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) -> End {
            self.places.slot(id.place).leave(pool)
        }

        #[optimize(speed)] fn stored(&self, id: &ConnectionId<B>) -> Stored {
            let stores = &self.places.entry(id.place).stores;
            Stored {
                given: stores.send.blocks(),
                unread: stores.receive.unread(),
            }
        }

        #[optimize(speed)] fn progress(&self, id: &ConnectionId<B>) -> Progress {
            let place = self.places.entry(id.place);
            let acknowledged = place.stores.acknowledged;
            match &place.standing {
                Standing::Running(running) => match &running.state {
                    State::Opening(_) => Progress::Opening,
                    State::Open(open) => Progress::Open {
                        acknowledged,
                        delivery: open.delivery(),
                    },
                },
                Standing::Ended { ending, .. } => Progress::Ended(End {
                    ending: *ending,
                    acknowledged,
                }),
            }
        }

        #[optimize(speed)] fn take_end(
            &mut self,
            id: ConnectionId<B>,
            pool: &mut Pool<'m, B, SIZE>,
        ) -> Result<End, NotEnded<B>> {
            let mut of = self.places.slot(id.place);
            let place = &mut *of;
            if matches!(place.standing, Standing::Running(_)) {
                return Err(NotEnded(id));
            }
            Ok(place.leave(pool))
        }
    }
}

impl Answer {
    fn header(&self) -> Header {
        let (sequence, acknowledgement, control) = match self.says {
            Says::Reset {
                sequence,
                acknowledgement,
            } => (sequence, acknowledgement, Control::Reset),
            Says::Acknowledges {
                sequence,
                acknowledgement,
            } => (
                sequence,
                Some(acknowledgement),
                Control::Stream {
                    then: Then::More,
                    sacks: SackBlocks::NONE,
                },
            ),
        };
        Header {
            ports: self.pair.ports(),
            sequence,
            acknowledgement,
            window: WindowField::new(0),
            control,
        }
    }
}

/// Take the entry at `at` out of `list`; those behind it keep their order.
fn take_out<T>(list: &mut VecView<T>, at: usize) -> Option<T> {
    let (first, behind) = list.get_mut(at..)?.split_first_mut()?;
    for entry in behind.iter_mut().rev() {
        core::mem::swap(first, entry);
    }
    list.pop()
}

#[cfg(test)]
mod tests;
