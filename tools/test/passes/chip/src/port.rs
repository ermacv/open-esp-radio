//! The chip's port of an access point, with the product's ring and staging: its memory, the types that
//! it is of, and its parts put together.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use oer_ip_espressif_wifi_mac_block::transmit::{TxRoom, TxTable, longest_mpdu};
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_dma::arena::{Arena, Brand, HandleSet, Home};
use oer_portable_memory_dma::placed::Placed;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::{
    Ground, Next, Occupied, Place, Rights as Places, Uncached, UncachedRef, zeroed::zeroed,
};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Set};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, ChainLength, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities,
    MpduOctets, PhyFormat, RateSupport,
};
use oer_protocols_ieee80211_core_datapath::engine::{AccessPointLayout, Frame};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::init::MacDelayEntropy;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    MacSeen, NoHandler, OwnRing, Receive, ReceiveQueues, RingRest,
    capabilities::CAPS,
    link::PortLink,
    powers::PowerTargets,
    server::TaskServer,
    staged::{LentUnit, Staging},
    transmit::{CONTENDER_QUEUES, TX_QUEUES, TxAir, TxLaid},
    units_per_interrupt,
    wifi::{Port, PortParts, PortTypes, ReceiveSide, RxSide, TxSide},
};
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Book, BookPlace, Chain, Room};

use crate::cases::PEERS;
use crate::radio::OfPort;

/// The ring's descriptors, the staging places and a reserve of three: the product's.
const RING: usize = 32;
pub(crate) const STAGING: usize = 21;
/// The group's keys and the receive agreements, the bank's.
pub(crate) const GROUPS: usize = 1;
pub(crate) const AGREEMENTS: usize = 8;
const RECEIVED: usize = 56;
/// Two aggregates and the engine's own.
pub(crate) const BUFFERS: usize = 72;
pub(crate) const PLACE: usize = PortBuffers::COUNT * PortBuffers::SIZE;
const _: () = {
    if PortBuffers::COUNT != RECEIVED + BUFFERS {
        panic!("every buffer is one of a side's");
    }
};
const LONG: usize = 2;
const LONG_OCTETS: usize = 3_328;
const DOWN: usize = RECEIVED - RING + LONG;
pub(crate) const MPDU: usize = longest_mpdu(PortBuffers::SIZE);

oer_portable_memory_dma::arena! {
    /// The port's buffers, of both sides.
    pub(crate) PortBuffers: window DmaWindow, count 128, size 1_664, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "passes_buffers", for OfBuffers;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "passes_rx_table", for OfRxTable;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static TX_TABLE: TxTable<DmaWindow, BUFFERS> = zeroed in block "passes_tx_table", for OfTxTable;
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

type Ring = RxRing<PortBuffers, PLACE, RING, WifiRxDmaRegisters>;
type Served = OwnRing<PortBuffers, PLACE, RING, ChipPlaces>;
type Server = TaskServer<Served, LONG_OCTETS>;
type RxParts = RxSide<'static, Lent, Server, PLACE, LONG_OCTETS, DOWN, LONG, STAGING>;
type Queue = TxList<PEERS>;
const QUEUES: usize = Queue::COUNT;
type TxParts<'p> = TxSide<'p, Queue, Frame, PortBuffers, PLACE, BUFFERS, MPDU, QUEUES>;
pub(crate) type Air = TxAir<Chain<Queue>, BUFFERS>;
pub(crate) type TxBuffer = TxRoom<PortBuffers, PLACE, MPDU>;
type TxBook = Book<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
type TxBookPlace = BookPlace<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
pub(crate) type Parts = PortParts<Types, RxParts>;
/// The port that is counted.
pub(crate) type ChipPort<'p, 'id> = Port<'p, 'id, Types, TxParts<'p>, RxParts>;
/// What the port lends of a received unit, and for a frame.
pub(crate) type PortLent = LentUnit<Lent, PLACE, LONG_OCTETS>;
pub(crate) type PortRoom = Room<TxBuffer, BUFFERS>;

/// What the port is made over.
pub(crate) struct Types(PhantomData<()>);
impl PortTypes for Types {
    type Caps = Caps;
    type Layout = AccessPointLayout<{ PEERS - 1 }, GROUPS, AGREEMENTS>;
    type Counter = CycleCounter;
    type Clock = Stands;
    type Mac = ChipPlaces;
    type Line = NoHandler;
    type Notify = Nobody;
    type Platform = Sources;
    type Targets = Ceiling;
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt =
        units_per_interrupt::<RING, { crate::cases::WINDOW }>();
}

/// Of the port's, no HE and aggregates of its own buffers.
pub(crate) struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: FormatWidths {
            he: Set::EMPTY,
            ..CAPS.formats
        },
        rates: RateSupport {
            he_max_mcs: None,
            ..CAPS.rates
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<32>(),
            formats: PhyFormat::Ht.set(),
            ..CAPS.ampdu
        },
        max_mpdu_length: MpduOctets::constant::<MPDU>(),
        ..CAPS
    };
}

/// A case moves its own time.
#[derive(Clone, Copy)]
pub(crate) struct Stands;
impl Clock for Stands {
    fn now(&self) -> Instant {
        Instant::from_micros(1)
    }
}

/// Every case polls by itself: nobody is woken.
#[derive(Clone, Copy)]
pub struct Nobody;
impl QueueNotify for Nobody {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {}
}

/// What a cold start asks of the platform.
pub(crate) struct Sources;
impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        3
    }
}

/// Every power at what the domain permits: nothing here is sent.
pub(crate) struct Ceiling;
impl PowerTargets for Ceiling {
    fn pair(
        &self,
        _: oer_ip_espressif_wifi_mac_block::TxPowerEntry,
        ceiling: oer_protocols_radio_regulatory::QuarterDbm,
    ) -> oer_ip_espressif_wifi_mac_block::TxPowerPair {
        let index = oer_ip_espressif_wifi_mac_block::TxPowerIndex::new(ceiling.get());
        oer_ip_espressif_wifi_mac_block::TxPowerPair {
            primary: index,
            alternate: index,
        }
    }
}

type BetweenThem = ReceiveQueues<HandleSet<PortBuffers>, LONG_OCTETS, DOWN, LONG>;
type OfRing = OfPort;
type OfStaging = Next<OfRing>;
type OfDown = Next<OfStaging>;
type OfPlaces = Next<OfDown>;
type OfBook = Next<OfPlaces>;
type OfRest = Next<OfBook>;
type OfBuffers = Next<OfRest>;
type OfRxTable = Next<OfBuffers>;
type OfTxTable = Next<OfRxTable>;
type OfPortGround = Next<OfTxTable>;
type OfAirGround = Next<OfPortGround>;
const PORT_OCTETS: usize = size_of::<Parts>();
const AIR_OCTETS: usize = size_of::<Air>();
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static RING_PLACE: MaybeUninit<Ring> = MaybeUninit::uninit(), for OfRing, in "receive_ring";
    static STAGES: Staging<Lent, LONG_OCTETS, STAGING> = Staging::new(), for OfStaging, in "receive_stages";
    static BETWEEN: BetweenThem = ReceiveQueues::new(), for OfDown, in "receive_queues";
    static PORT: Ground<PORT_OCTETS> = zeroed, for OfPortGround, in "receive_port";
}
static LONG_PLACES: Place<OfPlaces, [[u8; LONG_OCTETS]; LONG]> =
    Place::new([[0; LONG_OCTETS]; LONG]);
static BOOK: Place<OfBook, TxBookPlace> = Place::new(BookPlace::EMPTY);
static REST: Place<OfRest, MaybeUninit<RxRingParts<PortBuffers, PLACE, RING, WifiRxDmaRegisters>>> =
    Place::new(MaybeUninit::uninit());
static AIR: Place<OfAirGround, Ground<AIR_OCTETS>> = Place::new(zeroed());

/// What the port is built over.
pub(crate) struct Memory {
    pub(crate) seen: MacSeen,
    pub(crate) link: PortLink<Nobody>,
    pub(crate) ring: RingRest<PortBuffers, PLACE, RING, ChipPlaces>,
    pub(crate) at: <RxParts as ReceiveSide>::Resting,
    pub(crate) rx: RxParts,
    pub(crate) book: &'static mut TxBook,
    pub(crate) table: Placed<TxTable<DmaWindow, BUFFERS>>,
    pub(crate) arena: Arena<PortBuffers, PLACE>,
    pub(crate) port: Uncached<'static, Ground<PORT_OCTETS>>,
    pub(crate) air: &'static mut Ground<AIR_OCTETS>,
}

impl Memory {
    pub(crate) fn take(
        rights: Places<OfPort>,
        walker: WifiRxDmaRegisters,
        seen: MacSeen,
        link: PortLink<Nobody>,
        cycles: CycleCounter,
    ) -> Self {
        let (ring, rights) = rights.next();
        let (stages, rights) = rights.next();
        let (down, rights) = rights.next();
        let (places, rights) = rights.next();
        let (book, rights) = rights.next();
        let (rest, rights) = rights.next();
        let (buffers, rights) = rights.next();
        let (rx_table, rights) = rights.next();
        let (tx_table, rights) = rights.next();
        let (port, rights) = rights.next();
        let (air, _left) = rights.next();
        let (arena, fresh) = Arena::<PortBuffers, PLACE>::claim(buffers);
        let (handles, mut fresh) = fresh.first::<RING>();
        let book = Book::place(BOOK.take(book), CONTENDER_QUEUES);
        for (at, room) in Index::every().zip(fresh.by_ref()) {
            book.give(at, TxRoom::of(arena.whole(room)));
        }
        let long = LONG_PLACES.take(places).each_mut();
        let (at, down) = ReceiveQueues::open(BETWEEN.take(down), long, fresh);
        Self {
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
            rx: RxSide::new::<BUFFERS>(
                arena,
                STAGES.take(stages),
                Receive::new(TaskServer::new(), down),
            ),
            book,
            table: TX_TABLE.take(tx_table),
            arena,
            port: PORT.take(port),
            air: AIR.take(air),
        }
    }
}
