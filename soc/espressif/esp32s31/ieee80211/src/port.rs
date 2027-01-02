//! The radio of a role: the memory of its port, the way to its network, and what the data's level begins with.
//!
//! How many peers there are, how many buffers and what the port keeps of them are the role's numbers. They are constant
//! parameters here, by one name each:
//!
//! | | |
//! | --- | --- |
//! | `PEERS` | the peers of the engine |
//! | `GIVEN` | the blocks that the controller has for good |
//! | `BUFFERS` | the transmit side's buffers |
//! | `PLACE` | the octets of the buffers of both sides |
//! | `QUEUES` | the queues of the engine, [`TxList::COUNT`] of the peers |
//! | `LANE` | the cells of the lane down from the network |
//!
//! A role gives them once, by [`radio_of_a_role`]: its statics, and the names of these types over its numbers.

use crate::memory::{
    COPIES, Caps, DOWN, Fragments, HEARD, HEARD_SHARES, LENT, MPDU, MSDU, PortOn, STAGING, TOLD,
    Table, UNITS,
};
use crate::numbers::{LONG, RING, WINDOW};
use crate::own_stops::OwnStops;
use crate::parts::{self, Identity, Sources};
use crate::session::{CurveAnswer, Found, RfPolicy, Session};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::task::{Context, Poll};
use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use oer_ip_espressif_wifi_mac_block::transmit::{TxRoom, TxTable};
use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_dma::arena::{Arena, ArenaPlace, Brand, Fresh, HandleSet, Home};
use oer_portable_memory_dma::placed::{DmaStatic, Placed};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant};
use oer_portable_memory_placement::{
    Ground, Next, Occupied, Placed as OfSeries, Rights as ProgramRights, Single, Uncached as Lies,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::Marks;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{FrameRoom, Layout, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{
    FragmentContext, Peer, RxRefusals, UnitsInParts,
};
use oer_protocols_ieee80211_core_datapath::heard::UnitDesk;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, Partial, Receives, Room as HasRoom, Sends, Stands,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::LEAST_CONTEXTS;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::level::Up;
use oer_protocols_ieee80211_runtime::program::{RadioStop, RadioStopAnswers, RadioStopDesk};
use oer_protocols_ieee80211_runtime::secret;
use oer_protocols_ieee80211_runtime::secret::Asker;
use oer_protocols_ieee80211_runtime::station_alone::chains::{Counted, Hears as _};
use oer_protocols_ieee80211_transmit_book::{Block, Book, BookPlace, Chain, Room};
use oer_protocols_network_contracts_ethernet::{Bringer, FrameSource};
use oer_protocols_radio_regulatory::Mbm;
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, PortLink};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received::{LONG_PLACE, UnitMeta};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::{LentUnit, Staging};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{
    CONTENDER_QUEUES, TX_QUEUES, TxAir, TxLaid,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::{
    Port, PortTypes, ReceiveSide, RxSide, TxSide,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    MacSeen, OwnRing, ReceiveQueues, RingRest, ServedRing,
};
use oer_soc_espressif_esp32s31_drivers_radio_session::{PassFailed, PhyTargets, Release};
use oer_soc_espressif_esp32s31_platform::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_root::layouts::{DmaWindow, WifiRxDmaDescriptorControl};

/// Where a received unit of a role's buffers comes home: the buffers lie in the chip's window.
pub trait Lends: Home<Brand: Brand<Window = DmaWindow>> {}
impl<H: Home<Brand: Brand<Window = DmaWindow>>> Lends for H {}

/// The ring, where its order lies.
pub type Ring<H, const PLACE: usize> = RxRing<<H as Home>::Brand, PLACE, RING, WifiRxDmaRegisters>;
type Served<H, const PLACE: usize> = OwnRing<<H as Home>::Brand, PLACE, RING, ChipPlaces>;
/// The port's own task serves the ring.
pub type RxParts<H, const PLACE: usize> =
    RxSide<'static, H, Served<H, PLACE>, PLACE, LONG_PLACE, DOWN, LONG, STAGING>;
type RingParts<H, const PLACE: usize> =
    RxRingParts<<H as Home>::Brand, PLACE, RING, WifiRxDmaRegisters>;
type RingAtRest<H, const PLACE: usize> = RingRest<<H as Home>::Brand, PLACE, RING, ChipPlaces>;
type ServerAtRest<H, const PLACE: usize> = <RxParts<H, PLACE> as ReceiveSide>::Resting;
/// Where staged units lie, and what lies between the ring's server and the port.
pub type Stages<H> = Staging<H, LONG_PLACE, STAGING>;
pub type Between<H> = ReceiveQueues<HandleSet<<H as Home>::Brand>, LONG_PLACE, DOWN, LONG>;

type TxBuffer<H, const PLACE: usize> = TxRoom<<H as Home>::Brand, PLACE, MPDU>;
pub(crate) type TxParts<
    'p,
    H,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
> = TxSide<'p, TxList<PEERS>, Frame, <H as Home>::Brand, PLACE, BUFFERS, MPDU, QUEUES>;
pub(crate) type Air<const PEERS: usize, const BUFFERS: usize> =
    TxAir<Chain<TxList<PEERS>, BUFFERS>, BUFFERS>;
type TxBook<H, const PEERS: usize, const PLACE: usize, const BUFFERS: usize, const QUEUES: usize> =
    Book<TxList<PEERS>, Frame, TxBuffer<H, PLACE>, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
type TxBookPlace<
    H,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
> = BookPlace<TxList<PEERS>, Frame, TxBuffer<H, PLACE>, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;

/// What the port of the layout `L` is made over.
pub struct PortOf<'h, T, L>(PhantomData<&'h ()>, PhantomData<fn() -> (T, L)>);
impl<'h, T: Table, L: Layout> PortTypes for PortOf<'h, T, L> {
    type Caps = Caps;
    type Layout = L;
    type Counter = CycleCounter;
    type Clock = SystemClock;
    type Mac = ChipPlaces;
    type Line = T::Line<'h>;
    type Notify = T::Notify;
    type Platform = Sources;
    type Targets = PhyTargets;
    type Failure = PassFailed;
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt = TOLD;
}

/// A frame's room as it is lent, and a received unit.
pub(crate) type Lendable<H, const PLACE: usize, const BUFFERS: usize> =
    Room<TxBuffer<H, PLACE>, BUFFERS>;
/// The room of a frame of a controller's own, encoded whole.
pub(crate) type OwnFrame<H, const PLACE: usize, const BUFFERS: usize> =
    Block<TxBuffer<H, PLACE>, BUFFERS>;
pub(crate) type Unit<H, const PLACE: usize> = LentUnit<H, PLACE, LONG_PLACE>;
pub(crate) type Meta = UnitMeta;

type NetLanes<
    T,
    H,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> = bridge::Lanes<
    Lendable<H, PLACE, BUFFERS>,
    Unit<H, PLACE>,
    <T as Table>::Copied,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    <T as Table>::Notify,
    AtomicWaker,
    <T as Table>::Network,
>;
pub(crate) type NetRadio<
    T,
    H,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> = bridge::Radio<
    'static,
    Lendable<H, PLACE, BUFFERS>,
    Unit<H, PLACE>,
    <T as Table>::Copied,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    <T as Table>::Notify,
    AtomicWaker,
    <T as Table>::Network,
>;
/// The port that the network behind the radio has.
pub type NetPort<
    T,
    H,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> = bridge::Port<
    'static,
    Lendable<H, PLACE, BUFFERS>,
    Unit<H, PLACE>,
    <T as Table>::Copied,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    <T as Table>::Notify,
    AtomicWaker,
    <T as Table>::Network,
>;

/// The port `N` of a network says of its hart what the engine of the table `T` is told ([`Table::Network`]): for a
/// constant of the table's.
pub const fn checks_the_network_s_place<T: Table, N: FrameSource>() {
    const {
        match (N::BRINGER, T::Network::PARTIAL) {
            (Bringer::TakesTheHart, Partial::Waits) | (Bringer::WorksBeside, Partial::Goes) => {}
            _ => panic!("the network's port and the radio's engine name one place of the network"),
        }
    }
}

/// What the data's level and the network write between them: the lanes, and what is said without one. The network
/// may run on another hart, so it lies in memory that no cache serves, in a static of the image's.
pub struct Bridge<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> {
    pub(crate) lanes: MaybeUninit<NetLanes<T, H, PEERS, PLACE, BUFFERS, LANE>>,
    pub(crate) marks: Marks<PEERS>,
}

impl<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> Bridge<T, H, PEERS, PLACE, BUFFERS, LANE>
{
    /// The place, empty.
    pub const fn new() -> Self {
        Self {
            lanes: MaybeUninit::uninit(),
            marks: Marks::new(),
        }
    }
}

impl<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> Default for Bridge<T, H, PEERS, PLACE, BUFFERS, LANE>
{
    fn default() -> Self {
        Self::new()
    }
}

type CountedOf<T> = Counted<<T as Table>::Heard, OwnStops>;
type CountedDesk<T> = Exchange<(), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
pub(crate) type CountedAnswers<T> =
    Answering<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
/// The application's end that asks it.
pub type CountedAsks<T> = Asking<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;

pub(crate) type HeardLane<H, const PEERS: usize, const PLACE: usize> =
    UnitLane<Unit<H, PLACE>, Meta, PEERS, HEARD>;

type BehindThree<N> = Next<Next<Next<N>>>;

/// The memory that the hardware reads and writes, of the buffers `B`.
pub struct Dma<B: Brand<Window = DmaWindow>, const PLACE: usize, const BUFFERS: usize> {
    pub(crate) arena: Arena<B, PLACE>,
    pub(crate) fresh: Fresh<B>,
    pub(crate) rx: RxTable<DmaWindow, RING>,
    pub(crate) tx: Placed<TxTable<DmaWindow, BUFFERS>>,
}

impl<
    B: Brand<Window = DmaWindow, Place = ArenaPlace<B, PLACE>, Right: OfSeries>,
    const PLACE: usize,
    const BUFFERS: usize,
> Dma<B, PLACE, BUFFERS>
{
    /// It, for three of the program's `rights`, the buffers' first, and those behind them.
    pub(crate) fn claim(
        rights: ProgramRights<B::Right>,
        rx_table: &'static DmaStatic<Next<B::Right>, RxDescriptors<DmaWindow, RING>>,
        tx_table: &'static DmaStatic<Next<Next<B::Right>>, TxTable<DmaWindow, BUFFERS>>,
    ) -> (Self, ProgramRights<BehindThree<B::Right>>) {
        let (buffers, rights) = rights.next();
        let (rx, rights) = rights.next();
        let (tx, rights) = rights.next();
        let (arena, fresh) = Arena::claim(buffers);
        let dma = Self {
            arena,
            fresh,
            rx: RxTable::new(rx_table.share(rx)),
            tx: tx_table.take(tx),
        };
        (dma, rights)
    }
}

/// The ends that one network's [`Bridge`] is made into.
pub(crate) struct NetPlaces<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> {
    radio: MaybeUninit<NetRadio<T, H, PEERS, PLACE, BUFFERS, LANE>>,
    port: MaybeUninit<NetPort<T, H, PEERS, PLACE, BUFFERS, LANE>>,
}

impl<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const LANE: usize,
> NetPlaces<T, H, PEERS, PLACE, BUFFERS, LANE>
{
    /// The places, empty.
    pub(crate) const fn new() -> Self {
        Self {
            radio: MaybeUninit::uninit(),
            port: MaybeUninit::uninit(),
        }
    }

    /// The radio's end and the network's of the bridge `between`, for the network of `interface`. `notify` pends the
    /// data's level.
    pub(crate) fn bridged(
        &'static mut self,
        between: &'static mut Bridge<T, H, PEERS, PLACE, BUFFERS, LANE>,
        interface: bridge::Interface,
        notify: impl Fn() -> T::Notify,
    ) -> (
        &'static mut NetRadio<T, H, PEERS, PLACE, BUFFERS, LANE>,
        &'static mut NetPort<T, H, PEERS, PLACE, BUFFERS, LANE>,
    ) {
        let lanes = between.lanes.write(bridge::Lanes::new(
            AtomicWaker::new(),
            AtomicWaker::new(),
            notify(),
            notify(),
            notify(),
            notify(),
        ));
        lanes.split(
            &mut between.marks,
            (&mut self.radio, &mut self.port),
            interface,
        )
    }
}

/// The radio's end `R` of its networks, one or two, for the program's life: it lends rooms `B` and gives units `L`.
pub struct Net<R: 'static, B, L, const PEERS: usize>(&'static mut R, PhantomData<fn() -> (B, L)>);

impl<R, B, L, const PEERS: usize> Net<R, B, L, PEERS> {
    pub(crate) const fn new(networks: &'static mut R) -> Self {
        Self(networks, PhantomData)
    }
}

impl<R, B, L, const PEERS: usize> NetworkWake for Net<R, B, L, PEERS>
where
    R: bridge::RadioEnd<B, L, PEERS, MSDU>,
{
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |ready: Poll<()>| match ready {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.0.poll_sends(cx)),
            receives: signal(self.0.poll_receives(cx)),
        }
    }
}

impl<R, B, L, const PEERS: usize> Receives<L, PEERS> for Net<R, B, L, PEERS>
where
    R: Receives<L, PEERS>,
{
    fn round_begins(&mut self) {
        self.0.round_begins();
    }
    type Cell<'n>
        = R::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = R::Places<'n>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> HasRoom {
        self.0.room(peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        self.0.give(peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        self.0.places(peer, most)
    }
}

impl<R, B, L, const PEERS: usize> Sends<B, PEERS, MSDU> for Net<R, B, L, PEERS>
where
    B: FrameRoom,
    R: Sends<B, PEERS, MSDU>,
{
    const BUFFERS: usize = R::BUFFERS;
    type Stands = R::Stands;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.0.left(peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.0.raised(into);
    }
    type Way<'n>
        = R::Way<'n>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        self.0.way(peer)
    }
    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        self.0.answer()
    }
}

/// Where the port lies: what of a role's places is the radio's, whatever networks are behind it.
pub(crate) struct RadioPlaces<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
> {
    link: MaybeUninit<Link<T::Notify, PassFailed>>,
    ring: MaybeUninit<RingParts<H, PLACE>>,
    long: [[u8; LONG_PLACE]; LONG],
    book: TxBookPlace<H, PEERS, PLACE, BUFFERS, QUEUES>,
    air: MaybeUninit<Air<PEERS, BUFFERS>>,
    fragments: Fragments,
    counted: MaybeUninit<CountedDesk<T>>,
    unit_lane: HeardLane<H, PEERS, PLACE>,
    secret: secret::Desk,
    making: MaybeUninit<secret::Making<'static>>,
    token: Exchange<Question<TokenAsker>, Completion<TokenAsker>>,
    down: Exchange<Release, ()>,
    stop: RadioStopDesk,
    /// Tells the controller's task of what goes up its lanes.
    told: AtomicWaker,
}

impl<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
> RadioPlaces<T, H, PEERS, PLACE, BUFFERS, QUEUES>
{
    /// The places, empty.
    pub(crate) const fn new() -> Self {
        Self {
            link: MaybeUninit::uninit(),
            ring: MaybeUninit::uninit(),
            long: [[0; LONG_PLACE]; LONG],
            book: BookPlace::EMPTY,
            air: MaybeUninit::uninit(),
            fragments: [const { FragmentContext::new() }; LEAST_CONTEXTS],
            counted: MaybeUninit::uninit(),
            unit_lane: Circulation::new(),
            secret: secret::Desk::new(),
            making: MaybeUninit::uninit(),
            token: Exchange::new(),
            down: Exchange::new(),
            stop: RadioStopDesk::new(),
            told: AtomicWaker::new(),
        }
    }
}

/// The state that the receive path and the bridge `B` to the networks read and write without the cache, each in a static of the
/// image's.
pub struct Uncached<H: Lends, B: 'static, const PLACE: usize, const PORT: usize> {
    pub ring: Lies<'static, MaybeUninit<Ring<H, PLACE>>>,
    pub stages: Lies<'static, Stages<H>>,
    pub between: Lies<'static, Between<H>>,
    pub port: Lies<'static, Ground<PORT>>,
    pub bridge: Lies<'static, B>,
}

/// It without the bridge.
pub(crate) struct OfThePort<H: Lends, const PLACE: usize, const PORT: usize> {
    ring: Lies<'static, MaybeUninit<Ring<H, PLACE>>>,
    stages: Lies<'static, Stages<H>>,
    between: Lies<'static, Between<H>>,
    port: Lies<'static, Ground<PORT>>,
}

impl<H: Lends, B, const PLACE: usize, const PORT: usize> Uncached<H, B, PLACE, PORT> {
    /// The bridge, for the networks' ends, and what is the port's.
    pub(crate) fn parts(self) -> (&'static mut B, OfThePort<H, PLACE, PORT>) {
        let Self {
            ring,
            stages,
            between,
            port,
            bridge,
        } = self;
        (
            bridge.into_mut(),
            OfThePort {
                ring,
                stages,
                between,
                port,
            },
        )
    }
}

/// The radio's ends of the lanes of the data's level: those of its own, `R`, and of the role, `E`.
pub(crate) struct LevelLanes<R, E, U> {
    pub(crate) radio: R,
    pub(crate) role: E,
    /// What goes up to the controller.
    pub(crate) up: U,
    /// Tells the controller's task.
    pub(crate) told: &'static AtomicWaker,
}

/// What of the radio is no level's yet: for whoever makes its controller.
pub(crate) struct Laid<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
    R: 'static,
    E: 'static,
    O: 'static,
    N: 'static,
    const ENGINE: usize,
    const PORT: usize,
    const GIVEN: usize,
> {
    /// In its place, where the level's task takes it.
    pub(crate) level:
        Occupied<'static, Start<T, H, PEERS, PLACE, BUFFERS, QUEUES, R, E, O, N, ENGINE, PORT>>,
    pub(crate) session: Session<T>,
    /// The controller's end of the received frames.
    pub(crate) units: ControllerUnits<'static, O, Unit<H, PLACE>, Meta, PEERS, HEARD>,
    /// The blocks of its own frames, for good.
    pub(crate) blocks: [OwnFrame<H, PLACE, BUFFERS>; GIVEN],
    pub(crate) told: &'static AtomicWaker,
    pub(crate) under_the_port: Asking<'static, Release, ()>,
    /// The secret of a network: the application's end, the task's, its right to ask the curve's engine, that one's
    /// questions, and the place of what is made.
    pub(crate) secrets: Asker<'static>,
    pub(crate) secret_answers: secret::Answers<'static>,
    pub(crate) ask_token: secret::Curve<'static>,
    pub(crate) token: CurveAnswer<TokenAsker>,
    pub(crate) making: &'static mut MaybeUninit<secret::Making<'static>>,
    pub(crate) counted: CountedAsks<T>,
    /// The radio's stop: the application's end, and the controller's.
    pub(crate) stop: RadioStop<'static>,
    pub(crate) stops: RadioStopAnswers<'static>,
}

/// What the radio is laid by, beside its places.
pub(crate) struct Laying<
    H: Lends,
    const PLACE: usize,
    const BUFFERS: usize,
    R,
    E,
    O,
    N,
    const ENGINE: usize,
    const PORT: usize,
> {
    pub(crate) uncached: OfThePort<H, PLACE, PORT>,
    pub(crate) engine: &'static mut Ground<ENGINE>,
    pub(crate) dma: Dma<H::Brand, PLACE, BUFFERS>,
    pub(crate) found: Found,
    pub(crate) of_units: O,
    /// The radio's ends of the lanes, but for the received frames'.
    pub(crate) radio: R,
    pub(crate) role: E,
    /// The radio's end of its networks.
    pub(crate) net: N,
    /// What the application says of the radio.
    pub(crate) rf: RfPolicy,
    pub(crate) cap: Option<Mbm>,
    pub(crate) first: PortOn,
}

/// Lay the radio in `places`: its buffers, the receive side, and the lanes that hang on no role.
/// Nothing of it runs. `notify` pends the data's level.
///
/// In its one caller's frame: the program starts by it, on the stack that is the application's behind that.
#[inline(always)]
pub(crate) fn laid<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
    R: 'static,
    E: 'static,
    O: Single + 'static,
    N: 'static,
    const ENGINE: usize,
    const PORT: usize,
    const GIVEN: usize,
>(
    places: &'static mut RadioPlaces<T, H, PEERS, PLACE, BUFFERS, QUEUES>,
    level: &'static mut MaybeUninit<
        Start<T, H, PEERS, PLACE, BUFFERS, QUEUES, R, E, O, N, ENGINE, PORT>,
    >,
    laying: Laying<H, PLACE, BUFFERS, R, E, O, N, ENGINE, PORT>,
    notify: impl Fn() -> T::Notify,
) -> Laid<T, H, PEERS, PLACE, BUFFERS, QUEUES, R, E, O, N, ENGINE, PORT, GIVEN> {
    let Laying {
        uncached,
        engine,
        dma,
        found:
            Found {
                radio,
                reference,
                seen,
                identity,
                cycles,
                clock,
            },
        of_units,
        radio: radio_end,
        role,
        net,
        rf,
        cap,
        first,
    } = laying;
    let (parts, walker) = parts::split(radio, reference);
    let (link, session_link) = places.link.write(Link::new(&notify)).split();

    // The receive side: the ring's buffers first, then the blocks of the controller, then the transmit side's, and the
    // rest are spares.
    let Dma {
        arena,
        fresh,
        rx,
        tx,
    } = dma;
    let (handles, own, mut fresh) = fresh.first_two::<RING, GIVEN>();
    let book = Book::place(&mut places.book, CONTENDER_QUEUES);
    // The first are the controller's own for good, and the others are the port's to lend.
    const {
        if GIVEN > BUFFERS {
            panic!("the controller's blocks are buffers of the transmit side");
        }
    }
    let mut at = Index::<BUFFERS>::constant::<0>();
    let blocks = own.map(|room| {
        let block = book.block(at, TxRoom::of(arena.whole(room)));
        at = at.advance(1);
        block
    });
    for (at, room) in Index::<BUFFERS>::every().skip(GIVEN).zip(fresh.by_ref()) {
        book.give(at, TxRoom::of(arena.whole(room)));
    }
    let (at, down) = ReceiveQueues::open(uncached.between, places.long.each_mut(), fresh);
    let ring = RingRest::new(
        Occupied::fill(
            &mut places.ring,
            RxRingParts {
                table: rx,
                walker,
                arena,
                ring: handles,
            },
        ),
        uncached.ring,
        cycles,
    );
    let rx = RxSide::new::<BUFFERS>(arena, uncached.stages, down);

    let whole = places.unit_lane.split(Grant::of(of_units));
    let up = Up::new(RadioUnits {
        desk: UnitDesk::new::<WINDOW, STAGING>(whole.tickets, HEARD_SHARES),
        units: whole.send,
        read: whole.take,
    });
    let units = ControllerUnits {
        units: whole.receive,
        read: whole.raise,
    };
    let (secrets, secret_answers) = places.secret.split();
    let (ask_token, token) = places.token.split();
    let (under_the_port, release) = places.down.split();
    let (stop, stops) = places.stop.split();
    let told: &'static AtomicWaker = &places.told;
    let desk = places
        .counted
        .write(Exchange::with_notifies(notify(), AtomicWaker::new()));
    let (counted, counts) = desk.split();
    Laid {
        level: Occupied::fill(
            level,
            Start {
                seen,
                link,
                ring,
                at,
                rx,
                book,
                arena,
                table: tx,
                engine,
                port: uncached.port,
                air: &mut places.air,
                fragments: &mut places.fragments,
                net,
                lanes: LevelLanes {
                    radio: radio_end,
                    role,
                    up,
                    told,
                },
                counts: Counts(counts),
                notify: notify(),
                identity,
                cap,
                first,
                cycles,
                clock,
            },
        ),
        session: Session {
            parts,
            link: session_link,
            release,
            policy: rf,
            cycles,
        },
        units,
        blocks,
        told,
        under_the_port,
        secrets,
        secret_answers,
        ask_token,
        token,
        making: &mut places.making,
        counted,
        stop,
        stops,
    }
}

/// The end by which the level says what was counted in it.
pub(crate) struct Counts<T: Table>(CountedAnswers<T>);

impl<T: Table> Counts<T> {
    /// Answer the question that lies there, and else have `cx` woken by one: with what `port` and `heard` counted, and what
    /// the engine did, `flowing` as its data flows.
    pub(crate) fn answer<
        C: PortTypes<Failure = PassFailed>,
        X,
        W: ReceiveSide<Ring: ServedRing<Control = WifiRxDmaDescriptorControl>>,
    >(
        &mut self,
        port: &Port<'_, '_, C, X, W>,
        flowing: impl FnOnce() -> Option<(RxRefusals, UnitsInParts)>,
        heard: &mut T::Heard,
        cx: &mut Context<'_>,
    ) {
        if self.0.poll_arrived(cx).is_ready()
            && let Some(reply) = self.0.try_next()
        {
            let (refused, in_parts) = flowing().unzip();
            reply.give(Counted {
                refused,
                in_parts,
                joined: port.joined_units(),
                mac: port.mac_counts(),
                heard: heard.word(),
                own_stops: *port.own_stops(),
            });
        }
    }
}

/// What the level's task is started with, `ENGINE` octets for its engine and `PORT` for the port's parts.
pub struct Start<
    T: Table,
    H: Lends,
    const PEERS: usize,
    const PLACE: usize,
    const BUFFERS: usize,
    const QUEUES: usize,
    R,
    E,
    O,
    N,
    const ENGINE: usize,
    const PORT: usize,
> {
    pub(crate) seen: MacSeen,
    pub(crate) link: PortLink<T::Notify, PassFailed>,
    pub(crate) ring: RingAtRest<H, PLACE>,
    pub(crate) at: ServerAtRest<H, PLACE>,
    pub(crate) rx: RxParts<H, PLACE>,
    pub(crate) book: &'static mut TxBook<H, PEERS, PLACE, BUFFERS, QUEUES>,
    pub(crate) arena: Arena<H::Brand, PLACE>,
    pub(crate) table: Placed<TxTable<DmaWindow, BUFFERS>>,
    pub(crate) engine: &'static mut Ground<ENGINE>,
    pub(crate) port: Lies<'static, Ground<PORT>>,
    pub(crate) air: &'static mut MaybeUninit<Air<PEERS, BUFFERS>>,
    pub(crate) fragments: &'static mut Fragments,
    pub(crate) net: N,
    pub(crate) lanes: LevelLanes<R, E, Up<'static, O, Unit<H, PLACE>, Meta, PEERS, HEARD>>,
    pub(crate) counts: Counts<T>,
    /// This task is pended by it: of the controller's commands, and of a frame that it read.
    pub(crate) notify: T::Notify,
    pub(crate) identity: Identity,
    pub(crate) cap: Option<Mbm>,
    pub(crate) first: PortOn,
    pub(crate) cycles: CycleCounter,
    pub(crate) clock: SystemClock,
}

/// The statics of a role's radio and the types of this module over its numbers: of what it asks of its table, what its port keeps
/// ([`Layout`]), its peers, the buffers of the engine's own frames, the blocks that its controller has for good, its engine,
/// the radio's ends of its lanes, the bridge to its networks with the radio's end of them, its addresses with what the data of
/// each interface goes by, and an interface of the engine, which counts for all of it.
///
/// A static takes its type's numbers as constants, so they are here. The module that calls it has the brands `OfRadio` and
/// `OfUnits` of the lanes, and the engine's type over them.
macro_rules! radio_of_a_role {
    (
        table: $Table:ident,
        layout: $Layout:ty,
        peers: $peers:expr,
        engine_s_own: $own:expr,
        given: $given:expr,
        engine: $Engine:ident,
        lanes: $RoleEnd:ty,
        bridge: $Bridges:ident,
        network: $Network:ident,
        interfaces: |$identity:ident| $interfaces:expr,
        counted: |$engine:ident| $counted:expr,
    ) => {
        use core::convert::Infallible;
        use core::mem::MaybeUninit;
        use core::task::Context;
        use crate::draws::Draws;
        use crate::memory::{LENDING, PortOn, RECEIVE, Table};
        use crate::numbers::{Gathering as _, Gathers};
        use crate::{parts, port};
        use oer_ip_espressif_wifi_mac_block::receive::RxDescriptors;
        use oer_ip_espressif_wifi_mac_block::transmit::{TxInstallation, TxTable};
        use oer_portable_memory_dma::arena::{Brand, HandleSet, Home};
        use oer_portable_memory_placement::{Next, Occupied, Rights as ProgramRights, UncachedRef, pinned};
        use oer_portable_memory_placement::zeroed::zeroed;
        use oer_portable_time_contracts_clock::Timer;
        use oer_protocols_ieee80211_contracts_lower_mac::{Install, PortPools};
        use oer_protocols_ieee80211_core_datapath::engine::InterfacePolicy;
        use oer_protocols_ieee80211_core_datapath::plane::BssData;
        use oer_protocols_ieee80211_core_datapath::queues::TxList;
        use oer_protocols_ieee80211_core_installation::keeper::Keeper;
        use oer_protocols_ieee80211_core_installation::mover::Mover;
        use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
        use oer_protocols_ieee80211_runtime::radio;
        use oer_protocols_ieee80211_runtime::installation::MachineOf as InstallationOf;
        use oer_protocols_ieee80211_runtime::level::{self, Around, Reads};
        use oer_protocols_ieee80211_runtime::station_alone::chains::Hears as _;
        use oer_protocols_radio_contracts_installation::branded;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::TxAir;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::{Cold, Port, PortParts, TxSide};
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::radio::RestParts;
        use oer_soc_espressif_esp32s31_drivers_radio_session::PhyTargets;
        use oer_soc_espressif_esp32s31_root::layouts::DmaWindow;

        /// What the data of an interface goes by as no network runs, its peer with `agreements`.
        fn of_an_interface(agreements: BankShare) -> InterfacePolicy<Caps, ()> {
            InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements,
                rates: (),
            }
        }

        /// The peers of the engine.
        pub const PEERS: usize = $peers;
        /// The blocks that its controller has for good.
        const GIVEN: usize = $given;
        /// The transmit side's buffers: a chain on the air, one that is gathered meanwhile where it is, the frames of the
        /// engine's own, and those of the controller.
        pub const BUFFERS: usize = crate::memory::IN_CHAINS + $own + GIVEN;
        /// The octets of all of them, of both sides.
        const PLACE: usize = <Buffers as Brand>::COUNT * <Buffers as Brand>::SIZE;
        const LANE: usize = crate::memory::LENT + PEERS + crate::memory::UNITS + crate::memory::COPIES + 1;
        const QUEUES: usize = TxList::<PEERS>::COUNT;

        oer_portable_memory_dma::arena! {
            /// The port's buffers, of both sides.
            pub Buffers: window DmaWindow, count crate::memory::RECEIVED + BUFFERS, size 1_664, floor 56,
                placed by oer_soc_espressif_esp32s31_root::dma_static in block "wifi_buffers", for OfBuffers;
        }
        oer_soc_espressif_esp32s31_root::dma_static! {
            static RX_TABLE: RxDescriptors<DmaWindow, { crate::numbers::RING }> = zeroed in block "wifi_rx_table", for OfRxTable;
        }
        oer_soc_espressif_esp32s31_root::dma_static! {
            static TX_TABLE: TxTable<DmaWindow, BUFFERS> = zeroed in block "wifi_tx_table", for OfTxTable;
        }
        type OfBuffers = oer_soc_espressif_esp32s31_composition::start::First;
        type OfRxTable = Next<OfBuffers>;
        type OfTxTable = Next<OfRxTable>;
        /// The program's rights behind this package's own.
        pub type OfImage = Next<OfTxTable>;

        /// Where a received unit comes home.
        pub struct Lent;
        oer_soc_espressif_family_contracts_layout::uncached_static! {
            static HOME: HandleSet<Buffers> = HandleSet::new(), shared, in "wifi_home";
        }
        impl Home for Lent {
            type Brand = Buffers;
            const SET: UncachedRef<HandleSet<Buffers>> = HOME.shared();
        }

        /// The memory that the hardware reads and writes.
        pub type Dma = port::Dma<Buffers, PLACE, BUFFERS>;
        /// It, for the first of the program's rights, and those behind them.
        pub fn dma(rights: ProgramRights<OfBuffers>) -> (Dma, ProgramRights<OfImage>) {
            Dma::claim(rights, &RX_TABLE, &TX_TABLE)
        }

        pub type Ring = port::Ring<Lent, PLACE>;
        pub type Stages = port::Stages<Lent>;
        pub type Between = port::Between<Lent>;
        /// What one network and the data's level write between them.
        type OneBridge<T> = port::Bridge<T, Lent, PEERS, PLACE, BUFFERS, LANE>;
        pub type Uncached<T, const PORT: usize> = port::Uncached<Lent, $Bridges<T>, PLACE, PORT>;
        type NetPlaces<T> = port::NetPlaces<T, Lent, PEERS, PLACE, BUFFERS, LANE>;
        type NetRadio<T> = port::NetRadio<T, Lent, PEERS, PLACE, BUFFERS, LANE>;
        /// The port that a network behind the radio has.
        pub type NetPort<T> = port::NetPort<T, Lent, PEERS, PLACE, BUFFERS, LANE>;
        type Net<T> = port::Net<$Network<T>, port::Lendable<Lent, PLACE, BUFFERS>, Unit, PEERS>;
        type RadioPlaces<T> = port::RadioPlaces<T, Lent, PEERS, PLACE, BUFFERS, QUEUES>;
        type RxParts = port::RxParts<Lent, PLACE>;
        type PortOf<'h, T> = port::PortOf<'h, T, $Layout>;
        /// The port's parts, which every installation's port borrows. Their type names the lines that the program lends.
        pub type Parts<'h, T> = PortParts<PortOf<'h, T>, RxParts>;
        type RolePort<'h, 'p, 'id, T> = Port<
            'p,
            'id,
            PortOf<'h, T>,
            port::TxParts<'p, Lent, PEERS, PLACE, BUFFERS, QUEUES>,
            RxParts,
        >;
        type OwnFrame = port::OwnFrame<Lent, PLACE, BUFFERS>;
        type Unit = port::Unit<Lent, PLACE>;
        /// What the level's task is started with, `ENGINE` octets for its engine and `PORT` for the port's parts.
        pub type Start<T, const ENGINE: usize, const PORT: usize> = port::Start<
            T,
            Lent,
            PEERS,
            PLACE,
            BUFFERS,
            QUEUES,
            radio::RadioEnd<'static, OfRadio, PortOn>,
            $RoleEnd,
            OfUnits,
            Net<T>,
            ENGINE,
            PORT,
        >;

        // The two operations below are the macro's: the type of an engine has the brand of its installation, which is
        // made in the second and none before, and the parts of the role over it. No parameter of a function says that of
        // the engine that `level::serve` takes, whatever its role is.
        impl<T: $Table> Reads<RolePort<'_, '_, '_, T>, $Engine<'_, '_, '_, '_, T>, T::Heard>
            for port::Counts<T>
        {
            fn read(
                &mut self,
                port: &RolePort<'_, '_, '_, T>,
                engine: &mut $Engine<'_, '_, '_, '_, T>,
                heard: &mut T::Heard,
                cx: &mut Context<'_>,
            ) {
                let flowing = || {
                    let $engine = engine;
                    $counted.map(|flowing| (flowing.refusals(), flowing.units_in_parts()))
                };
                self.answer(port, flowing, heard, cx);
            }
        }

        /// The data's level: an installation of the port, served until the controller has it released, and then the
        /// next, for good. `line` is that of the MAC's handler, closed.
        ///
        /// **What makes an installation touches no register of the radio.** The last one's release has the MAC back at
        /// the session, and the port of the next one is over the parts of a radio that rests: it reaches a register
        /// behind the MAC alone, which its first start asks the session for. So it may be made while the session takes
        /// the PHY down.
        pub fn data_level<T: $Table, const ENGINE: usize, const PORT: usize>(
            start: Occupied<'static, Start<T, ENGINE, PORT>>,
            line: T::Line<'_>,
            timer: &impl Timer,
        ) -> impl Future<Output = Infallible> {
            let (start, _place) = start.vacate();
            let Start {
                seen,
                link,
                ring,
                at,
                rx,
                book,
                arena,
                table,
                engine,
                port,
                air,
                fragments,
                mut net,
                lanes,
                mut counts,
                notify,
                identity,
                cap,
                first,
                cycles,
                clock,
            } = start;
            // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
            async move {
                let (platform, mac) = parts::cold(&identity);
                let mut parts = Parts::<'_, T>::build(
                    port.lay(),
                    (rx, RestParts { ring, at, line }),
                    (
                        Cold {
                            platform,
                            mac,
                            ready_within: parts::READY_WITHIN,
                        },
                        PhyTargets(parts::TARGETS),
                        parts::power_limits(cap),
                    ),
                    (seen, link),
                    (cycles, clock),
                    first,
                );
                let mut installation = MaybeUninit::uninit();
                let mut installation = TxInstallation::claim(&mut installation, arena, table);
                let mut draws = Draws::of(identity.seed);
                let port::LevelLanes {
                    mut radio,
                    mut role,
                    mut up,
                    told,
                } = lanes;
                loop {
                    let (parts, book, installation) = (&mut *parts, &mut *book, &mut *installation);
                    let (engine, air, fragments) = (&mut *engine, &mut *air, &mut *fragments);
                    let (radio, role, up) = (&mut radio, &mut role, &mut up);
                    let (net, draws) = (&mut net, &mut draws);
                    let (identity, notify) = (&identity, &notify);
                    let counts = &mut counts;
                    pinned!(
                        installed = branded::<PortPools<$Layout>, _>(async move |mint, _grant| {
                            let Install {
                                key,
                                stopped,
                                right,
                                data,
                                gate,
                            } = mint.into_pools();
                            let tx = TxSide {
                                book,
                                installation,
                                air: TxAir::build(air),
                            };
                            let mut port = RolePort::<'_, '_, '_, T>::over(Rights::new(key), tx, parts);
                            let mut engine = $Engine::<'_, '_, '_, '_, T>::place(
                                engine.lay(),
                                (Gathers::SHARES, LENDING),
                                RECEIVE,
                                {
                                    let $identity = identity;
                                    $interfaces
                                },
                                data,
                                gate,
                                fragments,
                            );
                            let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
                            let mut keeper = MaybeUninit::uninit();
                            let (machine, live) = InstallationOf::<RolePort<'_, '_, '_, T>>::place(
                                &mut machine,
                                stopped,
                                right,
                            );
                            let mut level = radio::Level {
                                keeper: Keeper::place(&mut keeper, live),
                                mover: Mover::<PortOn>::place(&mut mover),
                                machine,
                                lane: radio,
                            };
                            let mut heard = T::Heard::NEW;
                            pinned!(
                                served = level::serve(
                                    &mut level,
                                    role,
                                    &mut engine,
                                    Around {
                                        port: &mut port,
                                        network: net,
                                        events: &mut heard,
                                        draws,
                                        reads: counts,
                                    },
                                    up,
                                    (notify, told),
                                    timer,
                                )
                            );
                            (served.await, ())
                        })
                    );
                    installed.await;
                }
            }
        }
    };
}
pub(crate) use radio_of_a_role;
