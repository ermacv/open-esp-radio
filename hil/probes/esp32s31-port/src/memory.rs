//! The memory of the port and of the engine over it, each place given for a right of the program,
//! and the types they are of.

use core::{marker::PhantomData, mem::MaybeUninit};

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use oer_ip_espressif_wifi_mac_block::transmit::{TxRoom, TxTable, longest_mpdu};
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_dma::{
    arena::{Arena, Brand, HandleSet, Home},
    placed::Placed,
};
use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_memory_placement::{
    Ground, Next, Occupied, Place, Rights as Places, Uncached, UncachedRef, zeroed::zeroed,
};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::Set;
use oer_protocols_bridges_ieee80211_ethernet::{self as bridge, Interface, Lanes, Marks};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, ChainLength, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities,
    MpduOctets, PhyFormat, RateSupport,
};
#[cfg(any(feature = "access-point", feature = "both"))]
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
#[cfg(any(feature = "access-point", feature = "both"))]
use oer_protocols_ieee80211_core_datapath::engine::{BssFacts, EmptyBssKeyRoom, EmptyBssRoom};
#[cfg(not(feature = "access-point"))]
use oer_protocols_ieee80211_core_datapath::engine::{EmptyGroupRoom, GroupWord};
use oer_protocols_ieee80211_core_datapath::network::BelowTheLevel;
use oer_protocols_ieee80211_core_datapath::{
    engine::{EmptyKeyRoom, Frame, NewKey, RoomOf},
    queues::TxList,
};
use oer_protocols_ieee80211_core_roles_ap::machine::AP_FRAME_CAPACITY;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::{FragmentContext, LEAST_CONTEXTS};
use oer_protocols_ieee80211_transmit_book::{Book, BookPlace, Chain, Room};
use oer_protocols_ieee80211_wire::{
    beacon::{AP_BEACON_CAPACITY, AP_PROBE_RESPONSE_CAPACITY},
    data::DataHeaderTemplate,
};
use oer_protocols_network_contracts_ethernet::CopyPlace;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    MacSeen, OwnRing, ReceiveQueues, RingRest,
    capabilities::CAPS,
    link::PortLink,
    staged::{LentUnit, Staging},
    transmit::{CONTENDER_QUEUES, TX_QUEUES, TxAir, TxLaid},
    units_per_interrupt,
    wifi::{Port, PortParts, PortTypes, ReceiveSide, RxSide, TxSide},
};
use oer_soc_espressif_esp32s31_drivers_radio_session::{PassFailed, PhyTargets};
use oer_soc_espressif_esp32s31_platform::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_root::layouts::DmaWindow;
use oer_soc_espressif_family_interrupt_table::Closed;
use oer_soc_espressif_family_platform_runtime::{Name, name};

use crate::ends::{Net, Steady};
use crate::image::OfPort;
use crate::network::{Network, Way};
use crate::radio::Identity;
use crate::role::{Engine, LENT, Layout, MSDU, PEERS};

/// The ring's descriptors, the staging places and a reserve of three: the product's geometry, one
/// MPDU a buffer.
pub(crate) const RING: usize = 32;
pub(crate) const STAGING: usize = if MANY { 64 } else { 21 };
/// The receive side's buffers.
const RECEIVED: usize = RING + STAGING + 3;
/// The transmit side's. Of many a dozen are more than an aggregate holds: what goes alone at first keeps some.
pub(crate) const BUFFERS: usize = if MANY { 72 } else { 8 };
/// The most frames of an aggregate: no more than a BlockAck names.
const LONGEST: usize = if BUFFERS < 64 { BUFFERS } else { 64 };
/// The octets of all of them.
pub(crate) const PLACE: usize = PortBuffers::COUNT * PortBuffers::SIZE;
const _: () = {
    if PortBuffers::COUNT != RECEIVED + BUFFERS {
        panic!("every buffer is one of a side's");
    }
};
/// The long places and the octets of each: a unit of two buffers.
const LONG: usize = 2;
pub(crate) const LONG_OCTETS: usize = 3_328;
/// A cell for every buffer beyond the ring's and for each long place.
const DOWN: usize = RECEIVED - RING + LONG;
/// The longest MPDU of a buffer, without its MIC and FCS, whichever way it goes: a longer frame is no
/// frame of the engine's.
pub(crate) const MPDU: usize = longest_mpdu(PortBuffers::SIZE);

/// The longest frames of each kind fit it; the engine compares its own, an Action the longest, with
/// it itself.
const _: () = {
    // The network's: 1 500 octets behind the longest header with its CCMP header, LLC and SNAP.
    if DataHeaderTemplate::MAX_PREFIX_LEN + 1_500 > MPDU {
        panic!("a network's frame fits a buffer");
    }
    if AP_BEACON_CAPACITY > MPDU {
        panic!("a beacon fits a buffer");
    }
    if AP_PROBE_RESPONSE_CAPACITY > MPDU {
        panic!("a Probe Response fits a buffer");
    }
    // The longest of the access point's others, a Message 3.
    if AP_FRAME_CAPACITY > MPDU {
        panic!("a Message 3 fits a buffer");
    }
};

#[cfg(not(feature = "long-aggregates"))]
oer_portable_memory_dma::arena! {
    /// The port's buffers, of both sides.
    pub(crate) PortBuffers: window DmaWindow, count 64, size 1_664, floor 56,
        placed by oer_soc_espressif_esp32s31_root::dma_static in block "port_probe_buffers", for OfBuffers;
}
#[cfg(feature = "long-aggregates")]
oer_portable_memory_dma::arena! {
    /// The same of the build with many.
    pub(crate) PortBuffers: window DmaWindow, count 171, size 1_664, floor 56,
        placed by oer_soc_espressif_esp32s31_root::dma_static in block "port_probe_buffers", for OfBuffers;
}
oer_soc_espressif_esp32s31_root::dma_static! {
    static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "port_probe_rx_table", for OfRxTable;
}
oer_soc_espressif_esp32s31_root::dma_static! {
    static TX_TABLE: TxTable<DmaWindow, BUFFERS> = zeroed in block "port_probe_tx_table", for OfTxTable;
}

/// Where a loan of the port's comes home.
pub(crate) struct Lent;
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static HOME: HandleSet<PortBuffers> = HandleSet::new(), shared, in "receive_home";
}
impl Home for Lent {
    type Brand = PortBuffers;
    const SET: UncachedRef<HandleSet<PortBuffers>> = HOME.shared();
}

pub(crate) type Ring = RxRing<PortBuffers, PLACE, RING, WifiRxDmaRegisters>;
type Served = OwnRing<PortBuffers, PLACE, RING, ChipPlaces>;
/// The ring is served by the port's own task: the simpler of the two servers. What a level of its
/// own buys is measured by the probe of the data path.
pub(crate) type RxParts = RxSide<'static, Lent, Served, PLACE, LONG_OCTETS, DOWN, LONG, STAGING>;
type Queue = TxList<PEERS>;
/// The port's lists: the engine's.
const QUEUES: usize = Queue::COUNT;
pub(crate) type TxParts<'p> = TxSide<'p, Queue, Frame, PortBuffers, PLACE, BUFFERS, MPDU, QUEUES>;
pub(crate) type Air = TxAir<Chain<Queue, BUFFERS>, BUFFERS>;
/// A frame's room.
pub(crate) type TxBuffer = TxRoom<PortBuffers, PLACE, MPDU>;
pub(crate) type TxBook = Book<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
type TxBookPlace = BookPlace<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
/// The port's parts, which every installation's port borrows.
pub(crate) type ProbeParts<'e> = PortParts<Types<'e>, RxParts>;
pub(crate) type ProbePort<'e, 'p, 'id> = Port<'p, 'id, Types<'e>, TxParts<'p>, RxParts>;

/// What the port is made over.
pub(crate) struct Types<'e>(PhantomData<&'e ()>);
impl<'e> PortTypes for Types<'e> {
    type Caps = Caps;
    type Layout = Layout;
    type Counter = CycleCounter;
    type Clock = crate::LevelClock;
    type Mac = ChipPlaces;
    type Line = Closed<'e, crate::image::WifiIrq, 0>;
    type Notify = crate::image::DataNotify;
    type Platform = crate::radio::Sources;
    type Targets = PhyTargets;
    type Failure = PassFailed;
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt =
        units_per_interrupt::<RING, { crate::role::WINDOW }>();
}

/// Whether the build has buffers for the longest aggregates that a port of ours takes, both ways.
pub(crate) const MANY: bool = cfg!(feature = "long-aggregates");

/// Whether the build has HE.
const HE: bool = cfg!(feature = "he");

/// What the probe takes of the port: HT, and HE where the build has it, aggregates of its own buffers.
pub(crate) struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: FormatWidths {
            he: if HE { CAPS.formats.he } else { Set::EMPTY },
            ..CAPS.formats
        },
        rates: RateSupport {
            he_max_mcs: if HE { CAPS.rates.he_max_mcs } else { None },
            ..CAPS.rates
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<LONGEST>(),
            formats: if HE {
                PhyFormat::Ht.set().union(PhyFormat::He.set())
            } else {
                PhyFormat::Ht.set()
            },
            ..CAPS.ampdu
        },
        max_mpdu_length: MpduOctets::constant::<MPDU>(),
        ..CAPS
    };
}

type BetweenThem = ReceiveQueues<HandleSet<PortBuffers>, LONG_OCTETS, DOWN, LONG>;
type OfRing = OfPort;
type OfStaging = Next<OfRing>;
type OfDown = Next<OfStaging>;
type OfPlaces = Next<OfDown>;
// What the receive ring's walk and the staging behind it read and write: they run without the
// cache.
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static RING_PLACE: MaybeUninit<Ring> = MaybeUninit::uninit(), for OfRing, in "receive_ring";
    static STAGES: Staging<Lent, LONG_OCTETS, STAGING> = Staging::new(), for OfStaging, in "receive_stages";
    static BETWEEN: BetweenThem = ReceiveQueues::new(), for OfDown, in "receive_queues";
    /// Where the port's parts lie: their type names the lines that the program lends. The ring's
    /// server is among them, and what a unit is judged by.
    static PORT: Ground<PORT_OCTETS> = zeroed, for OfPortGround, in "receive_port";
}
static LONG_PLACES: Place<OfPlaces, [[u8; LONG_OCTETS]; LONG]> =
    Place::new([[0; LONG_OCTETS]; LONG]);
type OfBook = Next<OfPlaces>;
static BOOK: Place<OfBook, TxBookPlace> = Place::new(BookPlace::EMPTY);
type OfRest = Next<OfBook>;
static REST: Place<OfRest, MaybeUninit<RingParts>> = Place::new(MaybeUninit::uninit());

type OfGround = Next<OfRest>;
/// Where the engine lies with its tables: its type names an installation, so no static does.
static GROUND: Place<OfGround, Ground<ENGINE_OCTETS>> = Place::new(zeroed());
pub(crate) const ENGINE_OCTETS: usize =
    size_of::<RoomOf<Engine<'static, 'static, 'static, 'static>>>();
type OfBuffers = Next<OfKey>;
type OfRxTable = Next<OfBuffers>;
type OfTxTable = Next<OfRxTable>;
type OfKey = Next<OfGround>;
type OfBss = Next<OfTxTable>;
#[cfg(not(feature = "access-point"))]
type OfGroupKey = Next<OfBss>;
#[cfg(any(feature = "access-point", feature = "both"))]
type OfBssKey = Next<Next<OfBss>>;
type OfNet = Next<Next<Next<OfBss>>>;
type OfPortGround = Next<OfNet>;
pub(crate) const PORT_OCTETS: usize = size_of::<ProbeParts<'static>>();
type OfAirGround = Next<OfPortGround>;
/// Where what each queue carries lies.
static AIR: Place<OfAirGround, Ground<AIR_OCTETS>> = Place::new(zeroed());
pub(crate) const AIR_OCTETS: usize = size_of::<Air>();
type OfFragments = Next<OfAirGround>;
/// The MSDUs that come in fragments, as many as a receiver has at least.
static FRAGMENTS: Place<OfFragments, Fragments> =
    Place::new([const { FragmentContext::new() }; LEAST_CONTEXTS]);
/// The engine's places for MSDUs in fragments.
pub(crate) type Fragments = [FragmentContext; LEAST_CONTEXTS];
/// The network that the engine serves, and what its links' rates go by.
static NET: Place<OfNet, MaybeUninit<(Net, Steady)>> = Place::new(MaybeUninit::uninit());
/// The board's interfaces, each with a network behind it.
pub(crate) const SIDES: usize = if cfg!(feature = "both") { 2 } else { 1 };
/// The received units that a network has at once, and the places that it gives to copy into.
pub(crate) const UNITS: usize = 4;
pub(crate) const COPIES: usize = 2;
const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
/// The octets of a place to copy into: the longest payload of an Ethernet frame.
const BLOCK: usize = 1_500;
/// Every such place of the board.
type Blocks = [[u8; BLOCK]; SIDES * COPIES];

/// A place of the network's to copy into.
pub(crate) struct Block(pub(crate) &'static mut [u8; BLOCK]);
impl CopyPlace for Block {
    const OCTETS: usize = BLOCK;
    fn octets(&mut self) -> &mut [u8] {
        self.0
    }
}

/// A buffer as the port lends it, and a received unit.
type Lendable = Room<TxBuffer, BUFFERS>;
pub(crate) type Unit = LentUnit<Lent, PLACE, LONG_OCTETS>;
/// How the network's task is told, and the radio's.
type Told = AtomicWaker;
type Radio = crate::image::DataNotify;
/// What lies between the engine and one interface's network, and the two ends of it.
type NetLanes = Lanes<
    Lendable,
    Unit,
    Block,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    Radio,
    Told,
    BelowTheLevel,
>;
type NetRadio = bridge::Radio<
    'static,
    Lendable,
    Unit,
    Block,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    Radio,
    Told,
    BelowTheLevel,
>;
pub(crate) type NetPort = bridge::Port<
    'static,
    Lendable,
    Unit,
    Block,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    Radio,
    Told,
    BelowTheLevel,
>;
/// A received unit that the network keeps.
pub(crate) type Held = bridge::Kept<Unit, PEERS>;
/// The radio's ends, until its task joins them ([`net_end`]).
pub(crate) type NetRadios = [&'static mut NetRadio; SIDES];
/// They, as one network.
#[cfg(not(feature = "both"))]
pub(crate) type NetEnd = &'static mut NetRadio;
/// What it is, where a reference may lead to it.
#[cfg(not(feature = "both"))]
pub(crate) type NetIs = NetRadio;
#[cfg(feature = "both")]
pub(crate) type NetIs = NetEnd;
#[cfg(feature = "both")]
pub(crate) type NetEnd = bridge::Both<'static, NetRadio, NetRadio, { crate::role::CLIENTS }>;

#[cfg(not(feature = "both"))]
pub(crate) const fn net_end([radio]: NetRadios) -> NetEnd {
    radio
}
#[cfg(feature = "both")]
pub(crate) const fn net_end([station, access_point]: NetRadios) -> NetEnd {
    bridge::Both::new(station, access_point)
}

type OfLanes = Next<OfFragments>;
static LANES: Place<OfLanes, [MaybeUninit<NetLanes>; SIDES]> =
    Place::new([const { MaybeUninit::uninit() }; SIDES]);
type OfMarks = Next<OfLanes>;
static MARKS: Place<OfMarks, [Marks<PEERS>; SIDES]> = Place::new([const { Marks::new() }; SIDES]);
type OfNetEnds = Next<OfMarks>;
/// The places of the two ends of an interface's lanes.
type NetEnds = (MaybeUninit<NetRadio>, MaybeUninit<NetPort>);
static NET_ENDS: Place<OfNetEnds, [NetEnds; SIDES]> =
    Place::new([const { (MaybeUninit::uninit(), MaybeUninit::uninit()) }; SIDES]);
type OfBlocks = Next<OfNetEnds>;
static BLOCKS: Place<OfBlocks, Blocks> = Place::new([[0; BLOCK]; SIDES * COPIES]);

/// What the network's task is made over.
pub(crate) struct Behind {
    pub(crate) ports: [&'static mut NetPort; SIDES],
    pub(crate) blocks: &'static mut Blocks,
    /// Where the frames of a relay wait.
    pub(crate) ways: &'static mut [Way; 2],
}

/// Which way a frame goes in each interface's network.
const WAYS: [Interface; SIDES] = {
    let mut ways = [Interface::AccessPoint; SIDES];
    if cfg!(not(feature = "access-point")) {
        ways[0] = Interface::Station;
    }
    ways
};

type OfBeside = Next<OfBlocks>;
/// Where everybody beside the port and the engine lies: made on the port's task, whose alone they are.
static ENDS: Place<OfBeside, Ground<ENDS_OCTETS>> = Place::new(zeroed());
type OfRelay = Next<OfBeside>;
static RELAY: Place<OfRelay, [Way; 2]> = Place::new([const { Way::new() }; 2]);
pub(crate) const ENDS_OCTETS: usize = size_of::<crate::ends::Ends>();
/// The place in which a pairwise key crosses to the engine.
static KEY: Place<OfKey, MaybeUninit<NewKey>> = Place::new(MaybeUninit::uninit());

/// The place in which the access point's BSS crosses to the engine.
#[cfg(any(feature = "access-point", feature = "both"))]
static BSS: Place<OfBss, MaybeUninit<BssFacts<Caps>>> = Place::new(MaybeUninit::uninit());
/// The place in which the key of its group does.
#[cfg(any(feature = "access-point", feature = "both"))]
static BSS_KEY: Place<OfBssKey, MaybeUninit<Ccmp128Key>> = Place::new(MaybeUninit::uninit());
/// The place in which the station's group key does.
#[cfg(not(feature = "access-point"))]
static GROUP_KEY: Place<OfGroupKey, MaybeUninit<GroupWord>> = Place::new(MaybeUninit::uninit());

/// The places in which a controller's words cross, beside the pairwise key's.
pub(crate) struct Words {
    #[cfg(any(feature = "access-point", feature = "both"))]
    pub(crate) bss: EmptyBssRoom<Caps>,
    #[cfg(any(feature = "access-point", feature = "both"))]
    pub(crate) bss_key: EmptyBssKeyRoom,
    #[cfg(not(feature = "access-point"))]
    pub(crate) group: EmptyGroupRoom,
}

/// The ring's parts while it is not published.
type RingParts = RxRingParts<PortBuffers, PLACE, RING, WifiRxDmaRegisters>;

/// The buffers of the frames, and the two descriptor tables: the address of each and its octets.
pub(crate) fn of_the_hardware() -> ([usize; 2], [[usize; 2]; 2]) {
    fn lies<T>(at: &'static T) -> [usize; 2] {
        [core::ptr::from_ref(at).expose_provenance(), size_of::<T>()]
    }
    (lies(PortBuffers::PLACE), [lies(&RX_TABLE), lies(&TX_TABLE)])
}

/// The ring at rest.
pub(crate) type RingAtRest = RingRest<PortBuffers, PLACE, RING, ChipPlaces>;
/// Its server at rest.
pub(crate) type ServerAtRest = <RxParts as ReceiveSide>::Resting;

/// What the port is built over, taken at the program's start, so that nothing behind it can miss a place.
pub(crate) struct Memory {
    pub(crate) seen: MacSeen,
    pub(crate) link: PortLink<crate::image::DataNotify, PassFailed>,
    /// The ring at rest, and its server.
    pub(crate) ring: RingAtRest,
    pub(crate) at: ServerAtRest,
    pub(crate) rx: RxParts,
    pub(crate) book: &'static mut TxBook,
    /// The transmit descriptors, which become the installation on the port's task over the arena.
    pub(crate) table: Placed<TxTable<DmaWindow, BUFFERS>>,
    pub(crate) arena: Arena<PortBuffers, PLACE>,
    pub(crate) ground: &'static mut Ground<ENGINE_OCTETS>,
    pub(crate) port: Uncached<'static, Ground<PORT_OCTETS>>,
    pub(crate) air: &'static mut Ground<AIR_OCTETS>,
    pub(crate) fragments: &'static mut Fragments,
    pub(crate) net: &'static mut MaybeUninit<(Net, Steady)>,
    pub(crate) radios: NetRadios,
    pub(crate) ends: &'static mut Ground<ENDS_OCTETS>,
    pub(crate) key: EmptyKeyRoom,
    pub(crate) words: Words,
}

impl Memory {
    /// Every place of the port's, with the walker's registers, what the MAC's handler latches, the
    /// session's link and the settles' counter. What is behind the bridge is written into
    /// `network`, where it stays, as the network that `identity`'s sides have.
    ///
    /// # Errors
    /// The arena has fewer buffers than the ring: by its name.
    pub(crate) fn take(
        rights: Places<OfPort>,
        walker: WifiRxDmaRegisters,
        seen: MacSeen,
        link: PortLink<crate::image::DataNotify, PassFailed>,
        cycles: CycleCounter,
        notify: impl Fn() -> Radio,
        (network, identity): (&'static mut MaybeUninit<Network>, &Identity),
    ) -> Result<(Self, &'static mut Network), Name<32>> {
        let (ring, rights) = rights.next();
        let (stages, rights) = rights.next();
        let (down, rights) = rights.next();
        let (places, rights) = rights.next();
        let (book, rights) = rights.next();
        let (rest, rights) = rights.next();
        let (ground, rights) = rights.next();
        let (key, rights) = rights.next();
        let (buffers, rights) = rights.next();
        let (rx_table, rights) = rights.next();
        let (tx_table, rights) = rights.next();
        let (_bss, rights) = rights.next();
        let (_group, rights) = rights.next();
        let (_bss_key, rights) = rights.next();
        let (net, rights) = rights.next();
        let (port, rights) = rights.next();
        let (air, rights) = rights.next();
        let (fragments, rights) = rights.next();
        let (lanes, rights) = rights.next();
        let (marks, rights) = rights.next();
        let (net_ends, rights) = rights.next();
        let (blocks, rights) = rights.next();
        let (ends, rights) = rights.next();
        let (ways, _left) = rights.next();
        let mut radios = heapless::Vec::<_, SIDES>::new();
        let mut ports = heapless::Vec::<_, SIDES>::new();
        let sides = LANES.take(lanes).iter_mut().zip(MARKS.take(marks));
        for (((lanes, marks), (radio, port)), way) in sides.zip(NET_ENDS.take(net_ends)).zip(WAYS) {
            let (told, home) = (Told::new(), Told::new());
            let (answers, room) = (notify(), notify());
            let lanes = lanes.write(Lanes::new(told, home, answers, room, notify(), notify()));
            let (radio, port) = lanes.split(marks, (radio, port), way);
            // One of each a side.
            let _full = (radios.push(radio).is_err(), ports.push(port).is_err());
        }
        let radios = radios.into_array().map_err(|_| name!("net-sides"; 32))?;
        let ports = ports.into_array().map_err(|_| name!("net-sides"; 32))?;
        let blocks = BLOCKS.take(blocks);
        let network = network.write(Network::new(
            identity,
            Behind {
                ports,
                blocks,
                ways: RELAY.take(ways),
            },
        ));
        let words = Words {
            #[cfg(any(feature = "access-point", feature = "both"))]
            bss: BSS.take(_bss),
            #[cfg(any(feature = "access-point", feature = "both"))]
            bss_key: BSS_KEY.take(_bss_key),
            #[cfg(not(feature = "access-point"))]
            group: GROUP_KEY.take(_group),
        };
        let (arena, fresh) = Arena::<PortBuffers, PLACE>::claim(buffers);
        let (handles, mut fresh) = fresh.first();
        let book = Book::place(BOOK.take(book), CONTENDER_QUEUES);
        for (at, room) in Index::every().zip(fresh.by_ref()) {
            book.give(at, TxRoom::of(arena.whole(room)));
        }
        // The rest are the ring's spares.
        let long = LONG_PLACES.take(places).each_mut();
        let (at, down) = ReceiveQueues::open(BETWEEN.take(down), long, fresh);
        let memory = Self {
            seen,
            link,
            ring: RingRest::new(
                Occupied::fill(
                    REST.take(rest),
                    RxRingParts {
                        table: RxTable::new(RX_TABLE.share(rx_table)),
                        walker,
                        arena,
                        ring: handles,
                    },
                ),
                RING_PLACE.take(ring),
                cycles,
            ),
            at,
            rx: RxSide::new::<BUFFERS>(arena, STAGES.take(stages), down),
            book,
            table: TX_TABLE.take(tx_table),
            arena,
            ground: GROUND.take(ground),
            port: PORT.take(port),
            air: AIR.take(air),
            fragments: FRAGMENTS.take(fragments),
            net: NET.take(net),
            radios,
            ends: ENDS.take(ends),
            key: KEY.take(key),
            words,
        };
        Ok((memory, network))
    }
}
