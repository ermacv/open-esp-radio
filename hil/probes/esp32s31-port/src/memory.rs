//! The memory of the port and of the engine over it, each place given for a right of the program,
//! and the types they are of.

use core::{marker::PhantomData, mem::MaybeUninit};

use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_portable_memory_dma::{
    arena::{Arena, Brand, Handle, HandleSet, Home},
    placed::Placed,
};
use oer_portable_memory_hand_over::AffineSpscQueue;
use oer_portable_memory_placement::{
    Ground, Next, Occupied, Place, Rights as Places, zeroed::zeroed,
};
use oer_portable_values_bounded::{Index, bits::U8};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, Band, ChainLength, FormatWidths, Ieee80211Capabilities,
    LongestAmpdu, LowerMacCapabilities, MpduOctets, PhyFormat, RateSupport, ReceiveFilter,
    ReceiveRule, Support, Width,
};
#[cfg(any(feature = "access-point", feature = "both"))]
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
#[cfg(any(feature = "access-point", feature = "both"))]
use oer_protocols_ieee80211_core_datapath::engine::{BssFacts, EmptyBssKeyRoom, EmptyBssRoom};
#[cfg(not(feature = "access-point"))]
use oer_protocols_ieee80211_core_datapath::engine::{EmptyGroupRoom, GroupWord};
use oer_protocols_ieee80211_core_datapath::{
    engine::{EmptyKeyRoom, Frame, NewKey, RoomOf},
    queues::TxList,
};
use oer_protocols_ieee80211_core_roles_ap::machine::AP_FRAME_CAPACITY;
use oer_protocols_ieee80211_wire::{
    beacon::{AP_BEACON_CAPACITY, AP_PROBE_RESPONSE_CAPACITY},
    data::DataHeaderTemplate,
    phy::{HtMcs, SpatialStreams},
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    MacSeen, OwnRing, PortEnds, Receive, RingRest,
    link::PortLink,
    server::TaskServer,
    staged::Staging,
    transmit::{CONTENDER_QUEUES, TX_QUEUES, TxAir, TxLaid},
    wifi::{Port, PortParts, PortTypes, ReceiveSide, RxSide, TxSide},
};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    radio::ieee80211::{
        dma::{
            longest_mpdu,
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
            transmit::{TxRoom, TxTable},
        },
        registers::{Chip, WifiRxDmaRegisters},
    },
    system::cycles::CycleCounter,
};
use oer_soc_espressif_family_interrupt_table::Closed;
use oer_soc_espressif_family_platform_runtime::{Name, name};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place as LongPlace};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Book, Chain};

use crate::ends::Net;
use crate::image::OfPort;
use crate::role::{Engine, Layout, PEERS};

/// The ring's descriptors, the staging places and a reserve of three: the product's geometry, one
/// MPDU a buffer.
pub(crate) const RING: usize = 32;
pub(crate) const STAGING: usize = 21;
/// The receive side's buffers.
const RECEIVED: usize = 56;
/// The transmit side's.
pub(crate) const BUFFERS: usize = 8;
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

oer_portable_memory_dma::arena! {
    /// The port's buffers, of both sides.
    pub(crate) PortBuffers: window DmaWindow, count 64, size 1_664, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "port_probe_buffers", for OfBuffers;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "port_probe_rx_table", for OfRxTable;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static TX_TABLE: TxTable<BUFFERS> = zeroed in block "port_probe_tx_table", for OfTxTable;
}

/// Where a loan of the port's comes home.
pub(crate) struct Lent;
static HOME: HandleSet<PortBuffers> = HandleSet::new();
/// The spares.
static SPARES: HandleSet<PortBuffers> = HandleSet::new();
impl Home for Lent {
    type Brand = PortBuffers;
    const SET: &'static HandleSet<PortBuffers> = &HOME;
    /// Nothing lends a unit here: a dropped loan is the port's at its next round.
    fn came() {}
}

pub(crate) type Ring = RxRing<PortBuffers, PLACE, RING, WifiRxDmaRegisters>;
type Served = OwnRing<PortBuffers, PLACE, RING, Chip>;
/// The ring is served by the port's own task: the simpler of the two servers. What a level of its
/// own buys is measured by the probe of the data path.
type Server = TaskServer<Served, LONG_OCTETS>;
pub(crate) type RxParts = RxSide<'static, Lent, Server, PLACE, LONG_OCTETS, DOWN, LONG, STAGING>;
type Queue = TxList<PEERS>;
/// The port's lists: the engine's.
const QUEUES: usize = Queue::COUNT;
pub(crate) type TxParts<'p, 'id> =
    TxSide<'p, 'id, Caps, Queue, Frame, PortBuffers, PLACE, BUFFERS, MPDU, QUEUES>;
pub(crate) type Air<'id> = TxAir<'id, Caps, Chain<Queue>>;
/// A frame's room.
pub(crate) type TxBuffer = TxRoom<PortBuffers, PLACE, MPDU>;
pub(crate) type TxBook = Book<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
/// The port's parts, which every installation's port borrows.
pub(crate) type ProbeParts<'e> = PortParts<'e, Types<'e>, RxParts>;
pub(crate) type ProbePort<'e, 'p, 'id> = Port<'p, 'e, 'id, Types<'e>, TxParts<'p, 'id>, RxParts>;

/// What the port is made over.
pub(crate) struct Types<'e>(PhantomData<&'e ()>);
impl<'e> PortTypes for Types<'e> {
    type Caps = Caps;
    type Layout = Layout;
    type Counter = CycleCounter;
    type Clock = crate::LevelClock;
    type Mac = Chip;
    type Line = Closed<'e, crate::image::WifiIrq, 0>;
    type Notify = crate::image::RadioNotify;
    type Platform = crate::radio::Sources;
}

/// What an access point asks to receive: its BSS and the Probe Requests that it answers.
pub(crate) const ACCESS_POINT_RECEIVES: ReceiveFilter =
    ReceiveRule::BSS_MEMBER.union(ReceiveRule::ProbeRequests.set());

/// What the probe's rates and rules are checked against: singles at non-HT rates.
pub(crate) struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: None,
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Unsupported,
            spatial_streams: SpatialStreams::ONE,
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<BUFFERS>(),
            formats: PhyFormat::Ht.set(),
            max_length: &AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>())),
        },
        max_mpdu_length: MpduOctets::constant::<MPDU>(),
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        // SOURCE(esp32s31): HW_WIFIMAC_ACCESS_POINT_GETS_PROBE_REQUESTS_20261225.
        access_point_receive_filters: ACCESS_POINT_RECEIVES,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: oer_soc_espressif_esp32s31_drivers_radio_ieee80211::RX_AMSDU_IN_AMPDU,
        edca_max_aifsn: U8::constant::<15>(),
        edca_max_cw_exponent: U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

type OfRing = OfPort;
static RING_PLACE: Place<OfRing, MaybeUninit<Ring>> = Place::new(MaybeUninit::uninit());
type OfStaging = Next<OfRing>;
static STAGES: Place<OfStaging, Staging<Lent, LONG_OCTETS, STAGING>> = Place::new(Staging::new());
type OfDown = Next<OfStaging>;
static DOWN_QUEUE: Place<
    OfDown,
    AffineSpscQueue<Down<'static, Handle<PortBuffers>, LONG_OCTETS>, DOWN>,
> = Place::new(AffineSpscQueue::new());
type OfLong = Next<OfDown>;
static LONG_QUEUE: Place<OfLong, AffineSpscQueue<LongPlace<'static, LONG_OCTETS>, LONG>> =
    Place::new(AffineSpscQueue::new());
type OfPlaces = Next<OfLong>;
static LONG_PLACES: Place<OfPlaces, [[u8; LONG_OCTETS]; LONG]> =
    Place::new([[0; LONG_OCTETS]; LONG]);
type OfBook = Next<OfPlaces>;
static BOOK: Place<OfBook, MaybeUninit<TxBook>> = Place::new(MaybeUninit::uninit());
type OfRest = Next<OfBook>;
static REST: Place<OfRest, MaybeUninit<RingParts>> = Place::new(MaybeUninit::uninit());
type OfPowers = Next<OfRest>;
static POWERS: Place<OfPowers, MaybeUninit<TxPowerTable>> = Place::new(MaybeUninit::uninit());

type OfGround = Next<OfPowers>;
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
/// Where the port's parts lie: their type names the lines that the program lends.
static PORT: Place<OfPortGround, Ground<PORT_OCTETS>> = Place::new(zeroed());
pub(crate) const PORT_OCTETS: usize = size_of::<ProbeParts<'static>>();
type OfAirGround = Next<OfPortGround>;
/// Where what each queue carries lies.
static AIR: Place<OfAirGround, Ground<AIR_OCTETS>> = Place::new(zeroed());
pub(crate) const AIR_OCTETS: usize = size_of::<Air<'static>>();
/// The network that the engine serves.
static NET: Place<OfNet, MaybeUninit<Net>> = Place::new(MaybeUninit::uninit());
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

/// The ring at rest.
pub(crate) type RingAtRest = RingRest<PortBuffers, PLACE, RING, Chip>;
/// Its server at rest.
pub(crate) type ServerAtRest = <RxParts as ReceiveSide>::Resting;

/// What the port is built over, taken at the program's start, so that nothing behind it can miss a place.
pub(crate) struct Memory {
    pub(crate) seen: MacSeen,
    pub(crate) link: PortLink<crate::image::RadioNotify>,
    /// The ring at rest, and its server.
    pub(crate) ring: RingAtRest,
    pub(crate) at: ServerAtRest,
    pub(crate) rx: RxParts,
    pub(crate) book: &'static mut TxBook,
    /// The transmit descriptors, which become the installation on the port's task over the arena.
    pub(crate) table: Placed<TxTable<BUFFERS>>,
    pub(crate) arena: Arena<PortBuffers, PLACE>,
    pub(crate) powers: &'static mut MaybeUninit<TxPowerTable>,
    pub(crate) ground: &'static mut Ground<ENGINE_OCTETS>,
    pub(crate) port: &'static mut Ground<PORT_OCTETS>,
    pub(crate) air: &'static mut Ground<AIR_OCTETS>,
    pub(crate) net: &'static mut MaybeUninit<Net>,
    pub(crate) key: EmptyKeyRoom,
    pub(crate) words: Words,
}

impl Memory {
    /// Every place of the port's, with the walker's registers, what the MAC's handler latches, the
    /// session's link and the settles' counter.
    ///
    /// # Errors
    /// The arena has fewer buffers than the ring, or the queue fewer cells than long places: by
    /// its name.
    pub(crate) fn take(
        rights: Places<OfPort>,
        walker: WifiRxDmaRegisters,
        seen: MacSeen,
        link: PortLink<crate::image::RadioNotify>,
        cycles: CycleCounter,
    ) -> Result<Self, Name<32>> {
        let (ring, rights) = rights.next();
        let (stages, rights) = rights.next();
        let (down, rights) = rights.next();
        let (long, rights) = rights.next();
        let (places, rights) = rights.next();
        let (book, rights) = rights.next();
        let (rest, rights) = rights.next();
        let (powers, rights) = rights.next();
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
        let (air, _left) = rights.next();
        let words = Words {
            #[cfg(any(feature = "access-point", feature = "both"))]
            bss: BSS.take(_bss),
            #[cfg(any(feature = "access-point", feature = "both"))]
            bss_key: BSS_KEY.take(_bss_key),
            #[cfg(not(feature = "access-point"))]
            group: GROUP_KEY.take(_group),
        };
        let (arena, mut fresh) = Arena::<PortBuffers, PLACE>::claim(buffers);
        let handles = first_of(&mut fresh).ok_or(name!("rx-ring"; 32))?;
        let book = Book::place(BOOK.take(book), CONTENDER_QUEUES);
        for (at, room) in Index::every().zip(fresh.by_ref()) {
            book.give(at, TxRoom::of(arena.whole(room)));
        }
        // The rest are the ring's spares.
        for spare in fresh {
            SPARES.put(spare);
        }
        let (down_tx, down_rx) = DOWN_QUEUE.take(down).split();
        let (places_up, places_rx) = LONG_QUEUE.take(long).split();
        for place in LONG_PLACES.take(places) {
            if places_up.try_send(place).is_err() {
                return Err(name!("rx-long"; 32));
            }
        }
        Ok(Self {
            seen,
            link,
            ring: RingRest {
                parts: Occupied::fill(
                    REST.take(rest),
                    RxRingParts {
                        table: RxTable::new(RX_TABLE.share(rx_table)),
                        walker,
                        arena,
                        ring: handles,
                    },
                ),
                place: RING_PLACE.take(ring),
                cycles,
            },
            at: Ends {
                down: down_tx,
                spares: &SPARES,
                places: places_rx,
            },
            rx: RxSide::new::<BUFFERS>(
                arena,
                STAGES.take(stages),
                Receive::new(
                    TaskServer::new(),
                    PortEnds {
                        down: down_rx,
                        spares: &SPARES,
                        places: places_up,
                    },
                ),
            ),
            book,
            table: TX_TABLE.take(tx_table),
            arena,
            powers: POWERS.take(powers),
            ground: GROUND.take(ground),
            port: PORT.take(port),
            air: AIR.take(air),
            net: NET.take(net),
            key: KEY.take(key),
            words,
        })
    }
}

/// The first `N` of `items`, or none when there are fewer.
fn first_of<T, const N: usize>(items: impl Iterator<Item = T>) -> Option<[T; N]> {
    let mut first = heapless::Vec::<T, N>::new();
    for item in items.take(N) {
        first.push(item).ok()?;
    }
    first.into_array().ok()
}
