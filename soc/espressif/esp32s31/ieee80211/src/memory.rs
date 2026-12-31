//! What the radio is made over: the types of the port and of its engine, and the memory of each, by the numbers
//! that the image chose ([`WINDOW`], [`CHAIN`], [`Gathers`], [`RING`]).

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use oer_ip_espressif_wifi_mac_block::transmit::{TxRoom, TxTable, longest_mpdu};
use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_dma::arena::{Arena, Brand, Fresh, HandleSet, Home};
use oer_portable_memory_dma::placed::Placed;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, QueueNotify};
use oer_portable_memory_placement::{Ground, Next, Rights, UncachedRef, zeroed::zeroed};
use oer_portable_values_bounded::Set;
use oer_protocols_bridges_ieee80211_ethernet::{self as bridge, Marks};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, ChainLength, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities,
    MpduOctets, PhyFormat, RateSupport, StationChannel, Support, SupportedChannel,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    EndWord, EngineOfStation, FragmentContext, GroupWord, LinkFacts, NewKey, RoomOf,
    STATION_COMMANDS, StationLayout, StationWord,
};
use oer_protocols_ieee80211_core_datapath::network::{Partial, Stands};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::LEAST_CONTEXTS;
use oer_protocols_ieee80211_runtime::heard::UnitLane;
use oer_protocols_ieee80211_runtime::secret;
use oer_protocols_ieee80211_runtime::station::StationTicket;
use oer_protocols_ieee80211_runtime::station_alone::application::{
    ArbiterOf, Composed, ControllerOf, Desk, MachineOf,
};
use oer_protocols_ieee80211_runtime::station_alone::chains::{Counted, Hears};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use oer_protocols_network_contracts_ethernet::{Bringer, CopyPlace, FrameSource};
use oer_soc_espressif_esp32s31_composition::start::{First, SystemClock};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::capabilities::CAPS;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::Link;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received::{
    LONG_PLACE, UnitMeta, longest_in,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::{LentUnit, Staging};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{TX_QUEUES, TxAir, TxLaid};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::{
    Port, PortParts, PortTypes, ReceiveSide, RxSide, TxSide,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    ClosedLine, OwnRing, ReceiveQueues, RingRest, units_per_interrupt,
};
use oer_soc_espressif_esp32s31_drivers_radio_session::{PhyTargets, Release};
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Block, Book, BookPlace, Chain, Room};

use crate::numbers::{CHAIN, Formats, Gathering, Gathers, Highest, LONG, RING, WINDOW};
use crate::parts::Sources;

/// What the radio takes of the interrupt table of its image.
pub trait Table: 'static {
    /// How a task below it, or beside it, wakes the data's level.
    type Notify: QueueNotify + 'static;
    /// The line of the MAC's handler, closed.
    type Line<'h>: ClosedLine;
    /// Where the network's task runs: below the data's level on its hart, or on the other.
    type Network: Stands;
    /// Where the data's level copies a frame for the network that it cannot lend.
    type Copied: CopyPlace + Send + 'static;
    /// What the image hears of the engine's decisions; `()` nothing.
    type Heard: Hears;
}

/// The staging places: a whole window behind a frame that is missing, the units that the network holds and those
/// of the controller, and one that is free, through which the ring is read. So none that was acknowledged is
/// refused for a missing one of its own TID.
pub const STAGING: usize = WINDOW + UNITS + HEARD + 1;
/// The receive side's buffers, one MPDU a buffer: the ring's, one for each staging place, and three spares.
const RECEIVED: usize = RING + STAGING + 3;
/// The transmit side's buffers: a chain on the air, one that is gathered meanwhile where it is, and a frame of
/// the engine's own and one of the station's.
pub const BUFFERS: usize = Gathers::CHAINS * CHAIN + OWN;
/// The buffers of one frame of the engine's own and one of the station's.
const OWN: usize = 2;
/// The octets of all of them.
pub(crate) const PLACE: usize = Buffers::COUNT * Buffers::SIZE;
/// The longest frame that is received, over several buffers: that of a long place, which the station's HT
/// Capabilities announce ([`ASSOCIATION`](crate::ASSOCIATION)).
pub const LONGEST_RECEIVED: usize = longest_in(LONG_PLACE);
/// The buffers of the receive side, for what the station announces.
pub const RECEIVE_BUFFERS: usize = RECEIVED;
/// A cell for every buffer beyond the ring's and for each long place.
const DOWN: usize = RECEIVED - RING + LONG;
/// The longest MPDU of a buffer, without its MIC and FCS.
pub const MPDU: usize = longest_mpdu(Buffers::SIZE);
/// The longest payload behind an Ethernet header.
pub const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;

/// The peers of a station's engine.
pub const PEERS: usize = 1;
/// The group keys and the receive agreements of its interface.
pub(crate) const GROUPS: usize = 2;
/// The receive agreements that the access point may have at once, each of a TID.
///
/// It asks for a TID as it has a frame of it, and no timeout ends what was granted. With one for all of them whoever asked
/// first had it as long as the link stood: an access point whose address server sends by TID 7 had asked for that before
/// TID 0, which was declined for good. Its data came frame by frame, 21.7 Mbit/s at 40 MHz, and 60 of 60 offered where
/// TID 0 had asked first. It asked for TID 7 first in five of six associations behind a reset of the board. The vendor's
/// driver gives a station four, of the hardware's eight (`ampdu_alloc_rx_ba_index`, entries 0 to 3).
///
/// Their windows together retain no more than one of them: past that the oldest hole gives way, so what the network and
/// the controller are lent has its places ([`STAGING`]).
/// Where each frame comes alone every request is declined.
///
/// SOURCE(esp32s31): `HW_S31_ONE_RECEIVE_AGREEMENT_FOR_ALL_TIDS_20261231`.
pub(crate) const RECEIVE_AGREEMENTS: u8 = if WINDOW > 1 { 4 } else { 0 };
/// The places for them: the engine has one where none is granted, too.
const AGREEMENTS: usize = if WINDOW > 1 {
    RECEIVE_AGREEMENTS as usize
} else {
    1
};
/// The buffers that the network fills at once: a chain's, so that one way there and back brings the next
/// one, and four for a higher category, which so waits for no chain to be written; no more than there are.
pub const LENT: usize = if CHAIN + 4 < BUFFERS - OWN {
    CHAIN + 4
} else {
    BUFFERS - OWN
};
/// How many units of a PPDU come for one interrupt.
const TOLD: RxUnitsPerInterrupt = units_per_interrupt::<RING, WINDOW>();
/// The received units that the network has at once: as many as a pass brings, so that hardly any is copied for want
/// of a cell, and four at the least. With four for a pass of eight 12 of a hundred were copied, and with eight none
/// of a hundred.
///
/// SOURCE(esp32s31): `HW_S31_NETWORK_LANE_20261229`.
pub const UNITS: usize = if TOLD as usize > 4 { TOLD as usize } else { 4 };
/// Its places to copy into: of a unit with more MSDUs the rest follows as they are free again.
pub const COPIES: usize = 4;
/// The received units that the controller has at once.
pub(crate) const HEARD: usize = 4;
const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;

oer_portable_memory_dma::arena! {
    /// The port's buffers, of both sides.
    pub Buffers: window DmaWindow, count RECEIVED + BUFFERS, size 1_664, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "wifi_buffers", for OfBuffers;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "wifi_rx_table", for OfRxTable;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static TX_TABLE: TxTable<DmaWindow, BUFFERS> = zeroed in block "wifi_tx_table", for OfTxTable;
}
type OfBuffers = First;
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

/// The ring, where its order lies.
pub type Ring = RxRing<Buffers, PLACE, RING, WifiRxDmaRegisters>;
type Served = OwnRing<Buffers, PLACE, RING, ChipPlaces>;
/// The port's own task serves the ring.
pub(crate) type RxParts = RxSide<'static, Lent, Served, PLACE, LONG_PLACE, DOWN, LONG, STAGING>;
pub(crate) type RingParts = RxRingParts<Buffers, PLACE, RING, WifiRxDmaRegisters>;
pub(crate) type RingAtRest = RingRest<Buffers, PLACE, RING, ChipPlaces>;
pub(crate) type ServerAtRest = <RxParts as ReceiveSide>::Resting;
/// Where staged units lie, and what lies between the ring's server and the port.
pub type Stages = Staging<Lent, LONG_PLACE, STAGING>;
pub type Between = ReceiveQueues<HandleSet<Buffers>, LONG_PLACE, DOWN, LONG>;

type Queue = TxList<PEERS>;
const QUEUES: usize = Queue::COUNT;
pub(crate) type TxParts<'p> = TxSide<'p, Queue, Frame, Buffers, PLACE, BUFFERS, MPDU, QUEUES>;
pub(crate) type Air = TxAir<Chain<Queue, BUFFERS>, BUFFERS>;
type TxBuffer = TxRoom<Buffers, PLACE, MPDU>;
pub(crate) type TxBook = Book<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
type TxBookPlace = BookPlace<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;

/// What the image takes of the port: HT at 20 and 40 MHz, HE where the image chose it, aggregates of its own
/// buffers.
pub struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: FormatWidths {
            he: Highest::HE,
            ..CAPS.formats
        },
        rates: RateSupport {
            he_max_mcs: Highest::HE_MAX_MCS,
            // The station's element names no constellation of it, and its control chooses none.
            he_dcm: Support::Unsupported,
            ..CAPS.rates
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<CHAIN>(),
            formats: if CHAIN > 1 {
                Highest::IN_CHAINS
            } else {
                Set::EMPTY
            },
            ..CAPS.ampdu
        },
        max_mpdu_length: MpduOctets::constant::<MPDU>(),
        ..CAPS
    };
}

/// The formats of [`Caps`].
pub const FORMATS: Set<PhyFormat> = {
    let without_he = PhyFormat::NonHt.set().union(PhyFormat::Ht.set());
    if Highest::HE.is_empty() {
        without_he
    } else {
        without_he.union(PhyFormat::He.set())
    }
};

/// The channels of the station, and the port's.
pub type On = StationChannel<Caps>;
pub(crate) type PortOn = SupportedChannel<Caps>;

pub(crate) type Layout = StationLayout<GROUPS, AGREEMENTS>;

/// What the port is made over.
pub struct PortOf<'h, T>(PhantomData<fn() -> (&'h (), T)>);
impl<'h, T: Table> PortTypes for PortOf<'h, T> {
    type Caps = Caps;
    type Layout = Layout;
    type Counter = CycleCounter;
    type Clock = SystemClock;
    type Mac = ChipPlaces;
    type Line = T::Line<'h>;
    type Notify = T::Notify;
    type Platform = Sources;
    type Targets = PhyTargets;
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt = TOLD;
}

/// The port's parts, which every installation's port borrows.
pub type Parts<'h, T> = PortParts<PortOf<'h, T>, RxParts>;
pub(crate) type StationPort<'h, 'p, 'id, T> = Port<'p, 'id, PortOf<'h, T>, TxParts<'p>, RxParts>;

/// The brand of the station's lane.
pub(crate) type OfStation = oer_portable_memory_placement::Right<Next<OfImage>>;
pub(crate) type OfRadio = oer_portable_memory_placement::Right<OfImage>;
pub(crate) type OfUnits = oer_portable_memory_placement::Right<Next<Next<OfImage>>>;
/// The program's rights behind the radio's lanes.
pub type OfPlaces = Next<Next<Next<OfImage>>>;

/// The rates of the link, by the family's policy.
type Rates = EspressifRateControl<Caps>;
pub(crate) type Engine<'r, 'h, 'p, 'id, T> = EngineOfStation<
    'r,
    'id,
    StationPort<'h, 'p, 'id, T>,
    Rates,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    StationTicket<OfStation>,
>;

/// The octets of an engine over the table `T`, with its tables: its type names an installation, so no
/// static does.
pub const fn engine_octets<T: Table>() -> usize {
    size_of::<RoomOf<Engine<'static, 'static, 'static, 'static, T>>>()
}
/// Those of the port's parts, whose type names the lines that the program lends.
pub const fn parts_octets<T: Table>() -> usize {
    size_of::<Parts<'static, T>>()
}

/// A frame's room as it is lent, and a received unit.
pub(crate) type Lendable = Room<TxBuffer, BUFFERS>;
/// The room of a frame of the station's own, encoded whole.
pub(crate) type OwnFrame = Block<TxBuffer, BUFFERS>;
pub(crate) type Unit = LentUnit<Lent, PLACE, LONG_PLACE>;
pub(crate) type Meta = UnitMeta;

type NetLanes<T> = bridge::Lanes<
    Lendable,
    Unit,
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
pub(crate) type NetRadio<T> = bridge::Radio<
    'static,
    Lendable,
    Unit,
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
/// The port that the network behind the station has.
pub type NetPort<T> = bridge::Port<
    'static,
    Lendable,
    Unit,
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

/// The port of the table `T` says of the network's hart what its engine is told ([`Table::Network`]): for a constant of
/// the table's.
pub const fn checks_the_network_s_place<T: Table>() {
    const {
        match (<NetPort<T> as FrameSource>::BRINGER, T::Network::PARTIAL) {
            (Bringer::TakesTheHart, Partial::Waits) | (Bringer::WorksBeside, Partial::Goes) => {}
            _ => panic!("the network's port and the radio's engine name one place of the network"),
        }
    }
}

/// What the data's level and the network write between them: the lanes, and what is said without one. The network
/// may run on another hart, so it lies in memory that no cache serves, in a static of the image's.
pub struct Bridge<T: Table> {
    pub(crate) lanes: MaybeUninit<NetLanes<T>>,
    pub(crate) marks: Marks<PEERS>,
}

impl<T: Table> Bridge<T> {
    /// The place, empty.
    pub const fn new() -> Self {
        Self {
            lanes: MaybeUninit::uninit(),
            marks: Marks::new(),
        }
    }
}

impl<T: Table> Default for Bridge<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// What the controller's side is over.
pub struct Station;
impl Composed for Station {
    type Channel = On;
    type Block = OwnFrame;
    type Unit = Unit;
    type Meta = Meta;
    type Down = Release;
    type OfRadio = OfRadio;
    type OfStation = OfStation;
    type OfUnits = OfUnits;
}

type CountedOf<T> = Counted<<T as Table>::Heard>;
type CountedDesk<T> = Exchange<(), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
pub(crate) type CountedAnswers<T> =
    Answering<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
/// The application's end that asks it.
pub type CountedAsks<T> = Asking<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;

pub(crate) type RadioLane = oer_protocols_ieee80211_runtime::radio::RadioLane<OfRadio, PortOn>;
pub(crate) type StationLane =
    Circulation<StationWord<OwnFrame, Caps>, EndWord<OwnFrame, Caps>, STATION_COMMANDS>;
pub(crate) type HeardLane = UnitLane<Unit, Meta, PEERS, HEARD>;

const AIR: usize = size_of::<Air>();
pub(crate) const ARBITER: usize = size_of::<ArbiterOf<'static, Station>>();
pub(crate) const MACHINE: usize = size_of::<MachineOf<'static, 'static, 'static, Station>>();
pub(crate) const CONTROLLER: usize =
    size_of::<ControllerOf<'static, 'static, 'static, 'static, Station>>();

/// The MSDUs that come in fragments, as many as a receiver has at least.
pub(crate) type Fragments = [FragmentContext; LEAST_CONTEXTS];

/// All that the radio has in memory that a cache may stand before, in one static of the image's. `ENGINE` is
/// [`engine_octets`].
pub struct Places<T: Table, const ENGINE: usize> {
    pub(crate) link: MaybeUninit<Link<T::Notify>>,
    pub(crate) ring: MaybeUninit<RingParts>,
    pub(crate) long: [[u8; LONG_PLACE]; LONG],
    pub(crate) book: TxBookPlace,
    pub(crate) engine: Ground<ENGINE>,
    pub(crate) air: Ground<AIR>,
    pub(crate) fragments: Fragments,
    pub(crate) key: MaybeUninit<NewKey>,
    pub(crate) group: MaybeUninit<GroupWord>,
    pub(crate) facts: MaybeUninit<LinkFacts<Caps>>,
    pub(crate) counted: MaybeUninit<CountedDesk<T>>,
    pub(crate) net_radio: MaybeUninit<NetRadio<T>>,
    pub(crate) net_port: MaybeUninit<NetPort<T>>,
    pub(crate) radio_lane: RadioLane,
    pub(crate) station_lane: StationLane,
    pub(crate) unit_lane: HeardLane,
    pub(crate) desk: Desk<Caps>,
    pub(crate) curve: Exchange<Question<StationAsker>, Completion<StationAsker>>,
    pub(crate) secret: secret::Desk,
    pub(crate) making: MaybeUninit<secret::Making<'static>>,
    pub(crate) token: Exchange<Question<TokenAsker>, Completion<TokenAsker>>,
    pub(crate) down: Exchange<Release, ()>,
    /// Tells the controller's task of what goes up its lanes.
    pub(crate) told: AtomicWaker,
    pub(crate) arbiter: Ground<ARBITER>,
    pub(crate) machine: Ground<MACHINE>,
    pub(crate) controller: Ground<CONTROLLER>,
}

impl<T: Table, const ENGINE: usize> Places<T, ENGINE> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            link: MaybeUninit::uninit(),
            ring: MaybeUninit::uninit(),
            long: [[0; LONG_PLACE]; LONG],
            book: BookPlace::EMPTY,
            engine: zeroed(),
            air: zeroed(),
            fragments: [const { FragmentContext::new() }; LEAST_CONTEXTS],
            key: MaybeUninit::uninit(),
            group: MaybeUninit::uninit(),
            facts: MaybeUninit::uninit(),
            counted: MaybeUninit::uninit(),
            net_radio: MaybeUninit::uninit(),
            net_port: MaybeUninit::uninit(),
            radio_lane: Circulation::new(),
            station_lane: Circulation::new(),
            unit_lane: Circulation::new(),
            desk: Desk::new(),
            curve: Exchange::new(),
            secret: secret::Desk::new(),
            making: MaybeUninit::uninit(),
            token: Exchange::new(),
            down: Exchange::new(),
            told: AtomicWaker::new(),
            arbiter: zeroed(),
            machine: zeroed(),
            controller: zeroed(),
        }
    }
}

impl<T: Table, const ENGINE: usize> Default for Places<T, ENGINE> {
    fn default() -> Self {
        Self::new()
    }
}

/// The memory that the hardware reads and writes.
pub struct Dma {
    pub(crate) arena: Arena<Buffers, PLACE>,
    pub(crate) fresh: Fresh<Buffers>,
    pub(crate) rx: RxTable<DmaWindow, RING>,
    pub(crate) tx: Placed<TxTable<DmaWindow, BUFFERS>>,
}

impl Dma {
    /// It, for the first of the program's rights, and those behind them.
    pub fn take(rights: Rights<First>) -> (Self, Rights<OfImage>) {
        let (buffers, rights) = rights.next();
        let (rx, rights) = rights.next();
        let (tx, rights) = rights.next();
        let (arena, fresh) = Arena::claim(buffers);
        let dma = Self {
            arena,
            fresh,
            rx: RxTable::new(RX_TABLE.share(rx)),
            tx: TX_TABLE.take(tx),
        };
        (dma, rights)
    }
}
