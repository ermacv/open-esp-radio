//! The port whole, over the journal of register accesses: the conformance suite's cases of what it
//! writes, reads and answers. The MAC's queues and its receive walker are models over that
//! journal: the walker writes what lands into the buffers of the port's own ring, by its descriptors.
//! The radio's session ([`session`]) answers the port's questions over a modelled MAC.

extern crate std;

use core::cell::{Cell, RefCell};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::Waker;
use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::registers::status;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, PortRates, Protection, SingleAt, SinglePpdu,
};
use oer_protocols_ieee80211_wire::he::BssColor;
use std::boxed::Box;
use std::rc::Rc;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::receive::{RxRingParts, RxTable, WalkerEdge};
use oer_ip_espressif_wifi_mac_block::{TxPowerEntry, TxPowerIndex, TxPowerPair};
use oer_ip_espressif_wifi_mac_model::transmit::QueueIs;
use oer_ip_espressif_wifi_mac_model::walker::RingMemory;
use oer_ip_espressif_wifi_mac_model::{Air, Fate};
use oer_portable_machine_model::{Direction, Region};
use oer_portable_memory_dma::arena::ArenaPlace;
use oer_portable_memory_dma::{DmaWindow as _, placed::SharedPlaced};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch, Lending};
use oer_portable_memory_placement::OfOneTest;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Set;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, FormatWidths, PhyFormat, RateSupport,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChannelWidth, Contention, Delivery, Elsewhere, Exchange as _, FrameRoom as _,
    Ieee80211Capabilities, InterfaceProtection, Joins, LowerMacCapabilities, MpduOctets, PortKey,
    PortPools, Ppdu, RadioPort, ReceiveRule, RegulatedChannel, RemainingLifetime, RetuneCause,
    RetuneFailure, RetunePoll, Round, RuleNow, RulePlace, Running, Seal, Sent, SignalMetadata,
    SingleEnd, SingleResponse, StartFailed, StartFailure, StartPoll, Starting, StationReceive,
    StopFrom, StopPoll, StopRight, Stopped, SupportedChannel, SupportedFilter, TsfIs, TsfNow,
    TsfPlace, TxOutcome, UnitOffset, life::left_as_it_stands,
};
use oer_protocols_ieee80211_testing_conformance as suite;
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, StationAccessPointModel, StationModel,
};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_radio_contracts_installation::{Mint, branded};
use oer_protocols_radio_regulatory::{Mbm, MilliBel, QuarterDbm};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacDelayEntropy;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::BookPlace;

use super::*;
use crate::{OwnRing, PortEnds, RingRest, mac_hand_over};
use asks::Asks;
use oer_soc_espressif_esp32s31_hal::layouts::{
    WifiRxControlPrefix, WifiRxDmaDescriptor, WifiRxDmaDescriptorControl,
};
use session::{Log, Mac, Model, OfNow, Session};

pub(crate) mod asks;
mod session;
mod whose;
use crate::capabilities::CAPS;
use crate::received::{HEADER, tests::LATE};
use crate::server::TaskServer;
use crate::transmit::CONTENDER_QUEUES;
use crate::transmit::tests::suite::{self as device, FRAMES, OverTheDevice, Queue, Seat};
use crate::transmit::tests::{BYTES as TX_BYTES, KEY, RATE};
use suite::transmit::Record;

const SIZE: usize = 192;
/// The ring takes what comes before the MAC tells of a unit, eight addressed frames: its tail takes
/// none and one descriptor is held.
const RING: usize = 10;
const STAGING: usize = 3;
/// Where the MAC finds the arena, and the ring's descriptors.
const ARENA_AT: u32 = DmaWindow::RANGE.start + 0x1000;
const TABLE_AT: u32 = ARENA_AT + 0x1_0000;
/// The ring's buffers, one a staging place and one in reserve, and the transmit side's.
const COUNT: usize = RING + STAGING + 1 + FRAMES;
const PLACE: usize = COUNT * SIZE;
/// A long place: a frame over two buffers, of which there are two.
const LONG: usize = 2 * SIZE;
const LONGS: usize = 2;
const DOWN: usize = STAGING + 1 + LONGS;

/// The set of these tests' image: the port's without HE, with their buffers.
struct Caps;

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
            formats: PhyFormat::Ht.set(),
            ..CAPS.ampdu
        },
        max_mpdu_length: MpduOctets::constant::<TX_BYTES>(),
        ..CAPS
    };
}

/// The names of the port under test.
struct Types<L>(core::marker::PhantomData<L>);

impl<L: Layout> PortTypes for Types<L> {
    type Caps = Caps;
    type Layout = L;
    type Counter = OfNow;
    type Clock = &'static VirtualClock;
    type Mac = Mac;
    type Line = TestLine;
    type Notify = Asks;
    type Platform = Sources;
    type Targets = Ceiling;
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt = RxUnitsPerInterrupt::Eight;
}

/// A platform that answers the same of everything.
struct Sources;

/// The rate that the bootstrap measures on one of the boards, by its period.
const SLOW_CLOCK: oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod =
    match oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod::of(
        oer_portable_values_counter::Hertz::constant::<150_380>(),
    ) {
        Some(period) => period,
        None => panic!("the word holds its period"),
    };

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        3
    }
}

/// Targets above every ceiling: each entry has the ceiling itself, so that a table names the one
/// that it was made under.
struct Ceiling;

impl PowerTargets for Ceiling {
    fn pair(&self, _: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair {
        TxPowerPair {
            primary: TxPowerIndex::new(ceiling.get()),
            alternate: TxPowerIndex::new(ceiling.get()),
        }
    }
}

/// What the board and the owner permit.
const LIMITS: PowerLimits = PowerLimits {
    antenna_gain: MilliBel::new(300),
    chip_maximum: Mbm::new(2500),
    owner_cap: None,
};

/// The stores of the handler's line, each with the count of the MAC's accesses before it.
type LineStores = Rc<RefCell<Vec<(LineStore, usize)>>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineStore {
    Opened,
    Closed,
}

/// The handler's line of the tests, closed.
struct TestLine {
    stores: LineStores,
    session: Rc<Session>,
}

/// The line, open: let go, it closes.
struct TestOpen(Option<TestLine>);

impl TestLine {
    fn store(&self, store: LineStore) {
        let accesses = self.session.log().accesses().len();
        self.stores.borrow_mut().push((store, accesses));
    }
}

impl ClosedLine for TestLine {
    type Open = TestOpen;
    fn open(self) -> TestOpen {
        self.store(LineStore::Opened);
        TestOpen(Some(self))
    }
}

impl OpenLine for TestOpen {
    type Closed = TestLine;
    fn again(&self) {
        if let Some(line) = &self.0 {
            line.store(LineStore::Opened);
        }
    }
    fn close(mut self) -> TestLine {
        let line = self.0.take().expect("an open line has its right");
        line.store(LineStore::Closed);
        line
    }
}

impl Drop for TestOpen {
    fn drop(&mut self) {
        if let Some(line) = &self.0 {
            line.store(LineStore::Closed);
        }
    }
}

/// The ring as the port has it, over the MAC of these tests, whose registers are a run's own.
struct SuiteRing<H: Dma> {
    ring: OwnRing<H::Brand, PLACE, RING, Mac, OfNow>,
    session: Rc<Session>,
}

/// It at rest.
struct SuiteRest<H: Dma> {
    ring: RingRest<H::Brand, PLACE, RING, Mac, OfNow>,
    session: Rc<Session>,
}

/// The header of a frame of `octets`, open, as the MAC writes it.
fn header(octets: usize) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    let [s0, s1] = ((octets + 4) as u16).to_le_bytes();
    let [d0, d1] = ((octets + 8) as u16).to_le_bytes();
    *header.last_chunk_mut().unwrap() = [s0, s1, d0, d1, 0, 0, 0, 0];
    header
}

/// The header of a frame that the MAC opened, of which `octets` are left, and whose PPDU began at
/// `began`.
fn opened(octets: usize, began: Reading<MacTime>) -> [u8; HEADER] {
    const MIC: usize = 8;
    let mut header = header(octets);
    let [s0, s1] = ((octets + MIC + 4) as u16).to_le_bytes();
    let tail: &mut [u8; 8] = header.last_chunk_mut().unwrap();
    (tail[0], tail[1]) = (s0, s1);
    // Where the time lies is the layout's to say.
    (0..WifiRxControlPrefix::SIZE - 3)
        .find_map(|at| {
            let mut timed = header;
            timed[at..at + 4].copy_from_slice(&began.count().to_le_bytes());
            let read = WifiRxControlPrefix::new(timed.first_chunk().unwrap());
            (read.timestamp().value() == began.count()).then_some(timed)
        })
        .expect("a header has its PPDU's time")
}

impl<H: Dma> KeeperRing for SuiteRing<H> {
    type Enabled = crate::ring::Enabled<Mac>;
    type Edge = WalkerEdge<<Mac as RadioPlaces>::WifiMac>;
    type Spares = HandleSet<H::Brand>;
    type Control = WifiRxDmaDescriptorControl;
    const DESCRIPTORS: usize = RING;

    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge {
        self.ring.stop(enabled)
    }

    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, HandleSet<H::Brand>, L, LONGEST, DOWN, PLACES>,
    ) -> crate::Service<WifiRxDmaDescriptorControl> {
        let services = &self.session.services;
        services.set(services.get() + 1);
        let service = self.ring.serve(ends);
        if let Some(unit) = self.session.behind.take() {
            assert_eq!(
                self.session.receiver().air(&unit, Air::Addressed),
                Fate::Stored
            );
            self.session
                .interrupts()
                .raise(status::RX_ASSOCIATED_AUXILIARY_5_MASK);
            asks::enters(self.session.events());
        }
        service
    }
}

impl<H: Dma> PublishedRing for SuiteRing<H> {
    type Mac = Mac;
    type Rest = SuiteRest<H>;

    fn walker(rest: &mut SuiteRest<H>) -> &mut WifiRxDmaRegisters<Mac> {
        rest.ring.parts.walker = rest.session.walker();
        &mut rest.ring.parts.walker
    }
    fn publish<const LONGEST: usize, Q>(
        rest: SuiteRest<H>,
        mac: &mut OpenMac<Mac, Q>,
    ) -> (Self, crate::ring::Enabled<Mac>) {
        let SuiteRest { ring, session } = rest;
        let (ring, enabled) = OwnRing::publish::<LONGEST, Q>(ring, mac);
        (Self { ring, session }, enabled)
    }
    fn release(self, mac: &ResetMac<Mac>) -> SuiteRest<H> {
        let Self { ring, session } = self;
        let ring = ring.release(mac);
        SuiteRest { ring, session }
    }
}

type Server<H> = TaskServer<SuiteRing<H>, LONG>;
type Side<H> = RxSide<'static, H, Server<H>, PLACE, LONG, DOWN, LONGS, STAGING>;
type At<H> = <Side<H> as ReceiveSide>::Resting;

/// The receive side, whose server may end late.
struct Lingering<H: Dma> {
    side: Side<H>,
    /// Whether a stopped server's end is waited for.
    lingers: Rc<Cell<bool>>,
}

/// The end of a server that lingers.
type Lingers<H> = Ended<At<H>, SuiteRing<H>>;

impl<H: Dma> ReceiveSide for Lingering<H> {
    type Ring = SuiteRing<H>;
    type Hart = ();
    type Resting = At<H>;
    type Serving = <Side<H> as ReceiveSide>::Serving;
    type Stops = Lingers<H>;
    type Held = HeldUnit<H, LONG>;
    type Lent = LentUnit<H, PLACE, LONG>;
    const STAGING: usize = STAGING;
    const UNITS: RingUnits = <Side<H> as ReceiveSide>::UNITS;

    fn publish<Q>(
        &self,
        rest: SuiteRest<H>,
        mac: &mut OpenMac<Mac, Q>,
    ) -> (SuiteRing<H>, crate::ring::Enabled<Mac>) {
        self.side.publish(rest, mac)
    }
    fn start(
        &mut self,
        at: At<H>,
        ring: (SuiteRing<H>, crate::ring::Enabled<Mac>),
        hart: &(),
    ) -> Self::Serving {
        self.side.start(at, ring, hart)
    }
    fn stop(
        &mut self,
        served: Self::Serving,
        hart: &(),
    ) -> Ending<Ended<At<H>, SuiteRing<H>>, Lingers<H>> {
        match self.side.stop(served, hart) {
            Ending::Ended(ended) if self.lingers.get() => Ending::Waits(ended),
            Ending::Ended(ended) => Ending::Ended(ended),
            Ending::Waits(never) => match never {},
        }
    }
    fn poll_ended(
        &mut self,
        stops: Lingers<H>,
        (): &(),
        _: &mut Context<'_>,
    ) -> Result<Ended<At<H>, SuiteRing<H>>, Lingers<H>> {
        match self.lingers.get() {
            true => Err(stops),
            false => Ok(stops),
        }
    }
    fn at_reset(&mut self) {
        self.side.at_reset();
    }
    fn needs_stop(&mut self, served: &mut Self::Serving) -> Signal {
        self.side.needs_stop(served)
    }
    fn came(&mut self, served: &mut Self::Serving) {
        self.side.came(served);
    }
    fn has_work(&mut self, served: Option<&mut Self::Serving>, cx: &Context<'_>) -> Signal {
        self.side.has_work(served, cx)
    }
    fn waits_home(&self, cx: &Context<'_>) {
        self.side.waits_home(cx);
    }
    fn home(&mut self) -> Result<PlacesHome<'_>, usize> {
        self.side.home()
    }
    fn stands(&mut self, served: &mut Self::Serving) -> Signal {
        self.side.stands(served)
    }
    fn open(&mut self, served: Option<&mut Self::Serving>, hart: &()) -> usize {
        self.side.open(served, hart)
    }
    fn joined_units(&self) -> JoinedUnits {
        self.side.joined_units()
    }
    fn service(
        &mut self,
        served: &mut Self::Serving,
        reception: &impl Reception,
        hart: &(),
        staged: &mut StagedPlaces,
    ) -> Emptied {
        self.side.service(served, reception, hart, staged)
    }
    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<HeldUnit<H, LONG>>> {
        self.side.take(place)
    }
    fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta> {
        self.side.unit(place)
    }
    fn held<'s>(&'s self, place: Index<PLACES>, held: &'s HeldUnit<H, LONG>) -> &'s [u8] {
        self.side.held(place, held)
    }
    fn lend(&mut self, place: Index<PLACES>, held: HeldUnit<H, LONG>) -> LentUnit<H, PLACE, LONG> {
        self.side.lend(place, held)
    }
    fn close(&mut self, served: Option<&mut Self::Serving>, back: PlaceSet, hart: &()) -> Rest {
        self.side.close(served, back, hart)
    }
}

type Transmit<'p, B> = TxSide<'p, Queue, Record, B, PLACE, FRAMES, TX_BYTES, 4>;
type TestParts<H, L> = PortParts<Types<L>, Lingering<H>>;
type TestPort<'p, 'id, H, L> =
    Port<'p, 'id, Types<L>, Transmit<'p, <H as Home>::Brand>, Lingering<H>>;

/// The home of an arena in the MAC's window.
trait Dma: Home<Brand: Brand<Window = DmaWindow>> {}
impl<H: Home<Brand: Brand<Window = DmaWindow>>> Dma for H {}

/// The place of what each queue carries.
type OnAir = TxAir<Chain<Queue>, FRAMES>;

/// What outlives an installation: the port's parts, the buffers' side of its transmit path, and the
/// hardware under them.
struct Bench<H: Dma, L: Layout + 'static> {
    parts: Occupied<'static, TestParts<H, L>>,
    book: &'static mut device::SuiteBook<H::Brand, PLACE>,
    transmit: Occupied<'static, device::SuiteInstallation<H::Brand, PLACE>>,
    session: Rc<Session>,
    lines: LineStores,
    lingers: Rc<Cell<bool>>,
    clock: &'static VirtualClock,
}

/// The port under the suite, with what its hardware does.
struct Stand<'p, 'id, H: Dma, L: Layout> {
    port: TestPort<'p, 'id, H, L>,
    session: Rc<Session>,
    /// What was done to the handler's line, over every run.
    lines: LineStores,
    lingers: Rc<Cell<bool>>,
    clock: &'static VirtualClock,
    /// What may go wrong now.
    wrongs: Vec<Wrong>,
    /// How many frames arrived.
    landed: u8,
    /// The frame that runs, and when it began.
    runs: Option<(Vec<u8>, Reading<MacTime>)>,
    /// Whether the air keeps its chains.
    holds: Holds,
    /// The queues whose chains are on the air.
    on: Vec<oer_ip_espressif_wifi_mac_block::MacTxQueueIndex>,
    rooms: Vec<Room<TxRoom<H::Brand, PLACE, TX_BYTES>, FRAMES>>,
    blocks: Vec<Block<TxRoom<H::Brand, PLACE, TX_BYTES>, FRAMES>>,
}

impl<H: Dma, L: Layout + 'static> Bench<H, L>
where
    H::Brand: Brand<Place = ArenaPlace<H::Brand, PLACE>, Right: OfOneTest>,
{
    /// The parts of a stopped radio.
    fn new() -> Self {
        let (arena, fresh) = Arena::claim_at(<H::Brand as Brand>::Right::right(), ARENA_AT);
        let mut fresh = fresh.into_iter();
        let buffers: Vec<_> = fresh.by_ref().take(RING).collect();
        let table = Box::leak(Box::new([const { WifiRxDmaDescriptor::zeroed() }; RING]));
        let (table, descriptors) = SharedPlaced::host_beside(table, TABLE_AT);
        let spares: &'static HandleSet<H::Brand> = Box::leak(Box::default());
        fresh
            .by_ref()
            .take(STAGING + 1)
            .for_each(|handle| spares.put(handle));
        let rooms = fresh.map(|handle| TxRoom::of(arena.whole(handle)));
        let book = Box::leak(Box::new(BookPlace::EMPTY));
        let (book, installation) = device::transmit_side(arena, rooms, book);
        let (down_tx, down) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        let stores = [(); LONGS].map(|()| &mut *Box::leak(Box::new([0; LONG])));
        let (places, long) = Box::leak(Box::new(Lending::new())).of(stores);
        let (session, link) = Session::new(Rc::new(RingMemory {
            descriptors,
            at: TABLE_AT,
            device: arena.device(),
        }));
        let (lines, lingers) = (LineStores::default(), Rc::<Cell<bool>>::default());
        let clock: &'static VirtualClock = Box::leak(Box::default());
        let rest = RestParts {
            ring: SuiteRest {
                ring: RingRest::new(
                    Occupied::fill(
                        Box::leak(Box::new(MaybeUninit::uninit())),
                        RxRingParts {
                            table: RxTable::new(table),
                            walker: session.walker(),
                            arena,
                            ring: buffers
                                .try_into()
                                .unwrap_or_else(|_| panic!("a buffer a descriptor")),
                        },
                    ),
                    oer_portable_memory_placement::Uncached::host(Box::leak(Box::new(
                        MaybeUninit::uninit(),
                    ))),
                    session.counter(),
                ),
                session: Rc::clone(&session),
            },
            at: Ends {
                down: down_tx,
                spares,
                places,
            },
            line: TestLine {
                stores: Rc::clone(&lines),
                session: Rc::clone(&session),
            },
        };
        let cold = Cold {
            platform: Sources,
            mac: MacColdStartConfig {
                addresses: oer_ip_espressif_wifi_mac_block::Addresses {
                    station: MacAddress::new([2, 0, 0, 0, 0, 1]),
                    access_point: MacAddress::new([2, 0, 0, 0, 0, 2]),
                },
                slow_clock: SLOW_CLOCK,
            },
            ready_within: READY_WITHIN,
        };
        let side = RxSide::new::<FRAMES>(
            arena,
            oer_portable_memory_placement::Uncached::host(Box::leak(Box::new(Staging::new()))),
            Receive::new(TaskServer::new(), PortEnds { down, spares, long }),
        );
        let (raise, seen) = mac_hand_over(
            Box::leak(Box::new(Latch::new())),
            Box::leak(Box::new(AffineSpscQueue::new())),
            Asks,
            Asks,
        );
        asks::listens(raise, session.events());
        Self {
            parts: PortParts::build(
                oer_portable_memory_placement::Uncached::host(Box::leak(Box::new(
                    MaybeUninit::uninit(),
                ))),
                (
                    Lingering {
                        side,
                        lingers: Rc::clone(&lingers),
                    },
                    rest,
                ),
                (cold, Ceiling, LIMITS),
                (seen, link),
                (session.counter(), clock, ()),
                channel(),
            ),
            book,
            transmit: installation,
            session,
            lines,
            lingers,
            clock,
        }
    }
}

impl<'p, 'id, H: Dma, L: Layout + 'static> Stand<'p, 'id, H, L> {
    /// The port of the installation of `key` over `bench`.
    fn over(
        key: PortKey<'id>,
        bench: &'p mut Bench<H, L>,
        air: &'p mut MaybeUninit<OnAir>,
    ) -> Self {
        let Bench {
            parts,
            book,
            transmit,
            session,
            lines,
            lingers,
            clock,
        } = bench;
        let tx = TxSide {
            book,
            installation: transmit,
            air: TxAir::build(air),
        };
        Self {
            port: Port::over(Rights::new(key), tx, parts),
            session: Rc::clone(session),
            lines: Rc::clone(lines),
            lingers: Rc::clone(lingers),
            clock,
            wrongs: [Wrong::Walk, Wrong::Fatal, Wrong::Phy].to_vec(),
            // Some events before its turn.
            landed: 0,
            runs: None,
            holds: Holds::Nothing,
            on: Vec::new(),
            rooms: Vec::new(),
            blocks: Vec::new(),
        }
    }
}

/// What the air does with a started chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holds {
    /// It goes and ends.
    Nothing,
    /// It goes and does not end.
    Air,
    /// It waits.
    Medium,
}

/// How long the MAC's ready edge may take.
const READY_WITHIN: Duration = Duration::from_millis(1);

fn channel() -> SupportedChannel<Caps> {
    numbered(6)
}

fn numbered(number: u8) -> SupportedChannel<Caps> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel))
        .unwrap();
    SupportedChannel::new(permitted).unwrap()
}

impl<H: Dma, L: Layout> Stand<'_, '_, H, L> {
    fn queues(&self) -> &'static Model {
        self.session.log().answers()
    }

    /// A run has the registers of the last, for a test that keeps the queues' model.
    fn keeps_registers(&mut self) {
        self.session.keeps.set(true);
    }

    /// The words that hold something, but the MAC's local time, which no code of ours sets.
    fn words(&self) -> Vec<((Region, u32), u32)> {
        let memories = self.session.log().memories();
        let words = memories.into_iter().flat_map(|(region, words)| {
            let at = (0..).step_by(4).zip(words);
            at.map(move |(offset, word)| ((region, offset), word))
        });
        let time = oer_soc_espressif_esp32s31_testing_models::regions::modem_pwr::REGION;
        let time = (
            time,
            oer_ip_espressif_modem_pwr_block::registers::counter::OFFSET as u32,
        );
        words
            .filter(|(at, word)| *word != 0 && *at != time)
            .collect()
    }

    /// The MAC raises `causes`: its handler enters while its line is open and a cause is enabled.
    fn rises(&self, causes: u32) {
        let bank = self.session.interrupts();
        bank.raise(causes);
        let open = matches!(self.lines.borrow().last(), Some((LineStore::Opened, _)));
        if open && bank.is_up() {
            asks::enters(self.session.events());
        }
    }

    /// What the MAC writes of a frame of `bytes`: `header`, then the frame, up to a whole word.
    fn unit(&mut self, bytes: &[u8], mut header: [u8; HEADER]) -> Vec<u8> {
        self.landed = self.landed.wrapping_add(1);
        // Others in each: nobody reads them.
        header[LATE].fill(self.landed);
        let mut unit = [&header[..], bytes].concat();
        unit.resize(unit.len().next_multiple_of(4), 0);
        unit
    }

    /// A frame of `bytes` arrives, addressed to an interface, and the MAC tells it if it stored it.
    fn arrives(&mut self, bytes: &[u8], header: [u8; HEADER]) {
        let unit = self.unit(bytes, header);
        if self.session.receiver().air(&unit, Air::Addressed) == Fate::Stored {
            for causes in self.session.interrupts().begins().lands_last() {
                self.rises(causes);
            }
        }
        assert_eq!(
            self.session.receiver().refused(),
            [],
            "the ring lends what it links"
        );
    }

    /// The MAC's counter goes on by a tick, which is a microsecond of the run: where it stands now.
    fn ticks(&mut self) -> Reading<MacTime> {
        let time = self.session.log().time();
        time.advance(oer_portable_machine_model::RunDuration::from_micros(1));
        Reading::new(self.session.air().local_time(time.now()))
    }

    /// What was started goes on the air, which ends it unless it is held.
    fn air(&mut self) {
        let queues = self.queues();
        for started in queues.started() {
            if self.holds != Holds::Medium {
                queues.take_on_air(started.queue);
                self.on.push(started.queue);
            }
        }
        if self.holds == Holds::Nothing {
            for queue in core::mem::take(&mut self.on) {
                queues.end(queue);
                self.rises(status::TX_COMPLETE_MASK);
            }
        }
    }
}

/// A publication of one single, as it is.
struct One<'c>(SinglePpdu<'c, Caps>);

impl<'c> Publish<'c, Record, Caps> for One<'c> {
    fn first(
        &mut self,
        _: &Record,
        _: Option<&Record>,
    ) -> Option<Ppdu<SinglePpdu<'c, Caps>, AggregatePpdu<'c, Caps>>> {
        Some(Ppdu::Single(self.0))
    }
    fn joins(&mut self, _: &Record) -> Joins {
        Joins::No
    }
    fn protection(&mut self) -> Protection {
        Protection::None
    }
    fn key(&mut self, _: &Record) -> ChainKey {
        KEY
    }
    fn contention(&mut self) -> Contention<Caps> {
        suite::transmit::a_contention()
    }
    fn lifetime<'r>(
        &mut self,
        _: &'r Record,
        _: impl Iterator<Item = &'r Record>,
    ) -> RemainingLifetime {
        suite::transmit::a_lifetime()
    }
}

/// A settlement that every frame leaves.
struct Leave(WmmAccessCategory, suite::Acknowledged);

impl Settlement<Record> for Leave {
    fn frame(&mut self, _: &mut Record) -> Delivery {
        Delivery::Leaves
    }
    fn left(&mut self, record: &mut Record) {
        let _ = self.frame(record);
    }

    fn retry(&mut self, _: &Record, _: &mut [u8]) {}
}

/// What of the port's hardware may do what it must not.
#[derive(Clone, Copy, Debug)]
enum Wrong {
    /// The receive walk.
    Walk,
    /// The MAC's fatal assertion.
    Fatal,
    /// The PHY, which the session tells of.
    Phy,
}

type Writes = Vec<oer_portable_machine_model::Access>;

/// The words that hold something, by their memory and offset.
type Words = std::collections::BTreeMap<(&'static str, u32), u32>;

/// `words` with their memories by name, which have an order.
fn named(words: Vec<((Region, u32), u32)>) -> Words {
    let named = words.into_iter();
    named
        .map(|((region, offset), word)| ((region.name(), offset), word))
        .collect()
}

impl<'p, 'id, H: Dma, L: Layout> suite::Harness<'id, L> for Stand<'p, 'id, H, L> {
    type Port = TestPort<'p, 'id, H, L>;
    type Record = Writes;
    type State = Words;
    type Programmed = oer_portable_machine_model::Access;
    type InterfaceState = Words;

    fn port(&mut self) -> &mut Self::Port {
        self.air();
        &mut self.port
    }
    fn task(&mut self) -> Waker {
        Asks::waker()
    }
    fn asked(&mut self) -> suite::Asked {
        Asks::taken()
    }
    fn channel(&self) -> SupportedChannel<Caps> {
        channel()
    }
    fn land(&mut self, bytes: &[u8]) {
        self.arrives(bytes, header(bytes.len()));
    }
    fn land_long(&mut self, bytes: &[u8]) {
        assert!(HEADER + bytes.len() > SIZE, "it takes several");
        self.land(bytes);
    }
    fn land_sealed(&mut self, bytes: &[u8]) {
        // The header that it is served with says that no MIC was checked.
        self.land(bytes);
    }
    fn begin_frame(&mut self, bytes: &[u8]) {
        self.runs = Some((bytes.to_vec(), self.ticks()));
    }
    fn end_frame(&mut self) {
        let _ = self.ticks();
        let (bytes, began) = self.runs.take().expect("a frame runs");
        // One that ran as the radio stopped lands in no ring.
        if self.port.parts.radio.run().is_some() {
            let header = opened(bytes.len(), began);
            self.arrives(&bytes, header);
        }
    }
    type Anomaly = Wrong;
    fn anomalies(&self) -> Vec<Wrong> {
        self.wrongs.clone()
    }
    fn raise(&mut self, anomaly: Wrong) {
        match anomaly {
            Wrong::Walk => {
                let unit = self.unit(&[0; 24], header(24));
                self.session.receiver().air_with_a_wrong_length(&unit);
                self.rises(status::RX_ASSOCIATED_AUXILIARY_5_MASK);
            }
            Wrong::Fatal => self.rises(status::FATAL_ASSERTION_MASK),
            Wrong::Phy => self.session.needs_stop(),
        }
    }
    fn hold_busy(&mut self) {
        self.session.stays_busy();
    }
    fn fail_start(&mut self) {
        self.session.detuned.set(true);
    }
    fn fail_retune(&mut self) {
        self.session.detuned.set(true);
    }
    fn hold_life(&mut self) {
        self.session.held.set(true);
    }
    fn release_life(&mut self) {
        self.session.held.set(false);
        self.session.answers();
    }
    fn wait_until(&mut self, _: Instant) {}
    fn hold_air(&mut self) {
        self.holds = Holds::Air;
    }
    fn hold_medium(&mut self) {
        self.holds = Holds::Medium;
    }
    fn release_air(&mut self) {
        self.holds = Holds::Nothing;
        self.air();
    }
    fn send<I: InterfaceRole>(&mut self, category: WmmAccessCategory) {
        let room = self
            .port
            .lend(category, FrontLength::ZERO)
            .unwrap_or_else(|_| panic!("a buffer is free"));
        let laid = self.port.lay::<I, ()>(room, |_, _| {
            Ok(Laying {
                seal: Seal::Open,
                record: Record::laid(1),
                length: Length::constant::<24>(),
            })
        });
        assert_eq!(laid, Ok(()));
        let published = self.port.on_channel(|port, on| {
            let single = SingleAt::Acked(on.rate(RATE).expect("the port sends it"));
            port.publish(category, &mut One(single.in_bss(BssColor::ZERO)))
        });
        assert_eq!(published, Published::Sent);
        self.air();
    }
    fn settle(&mut self) -> Option<(WmmAccessCategory, suite::Acknowledged)> {
        self.air();
        let left = self.port.settle(
            |_| None,
            |category, sent| {
                Leave(
                    category,
                    match sent {
                        Sent::Single {
                            outcome: TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Ack(_))),
                            ..
                        } => suite::Acknowledged::Yes,
                        Sent::Single {
                            outcome: TxOutcome::Indeterminate(_),
                            ..
                        } => suite::Acknowledged::Unknown,
                        Sent::Single {
                            outcome: TxOutcome::Withdrawn,
                            ..
                        } => suite::Acknowledged::Withdrawn,
                        _ => suite::Acknowledged::No,
                    },
                )
            },
        );
        left.map(|Leave(category, acknowledged)| (category, acknowledged))
    }
    fn lend(&mut self, what: suite::Lent) {
        match what {
            suite::Lent::Room => {
                let room = self.port.lend(WmmAccessCategory::Voice, FrontLength::ZERO);
                self.rooms
                    .push(room.unwrap_or_else(|_| panic!("a buffer is free")));
            }
            suite::Lent::Block => {
                let block = self.port.lend_block();
                self.blocks
                    .push(block.unwrap_or_else(|_| panic!("a buffer is free")));
            }
        }
    }
    fn written(&mut self) {
        for block in self.blocks.drain(..) {
            self.port.block_unused(block);
        }
        for room in self.rooms.drain(..) {
            self.port.unused(room);
        }
    }
    fn chains_on(&self, category: WmmAccessCategory) -> usize {
        let queue = CONTENDER_QUEUES
            .categories
            .at(category)
            .read(&oer_ip_espressif_wifi_mac_block::MacTxQueueIndex::ALL);
        usize::from(self.queues().is(queue) != QueueIs::Idle)
    }
    fn record(&self) -> Writes {
        self.session
            .log()
            .accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .collect()
    }
    /// The words that do not hold what a running chip begins with, Wi-Fi's level being the session's: a memory comes to be with the first block over
    /// it, and its words as they began are nothing that a run left.
    fn state(&self) -> Words {
        let mut words = self.words();
        words.retain(|((region, offset), word)| {
            let facts = oer_soc_espressif_esp32s31_testing_models::facts::of(*region);
            *word
                != facts.map_or(0, |facts| {
                    facts.of_a_running_chip(oer_portable_values_address_space::Offset::new(*offset))
                })
        });
        named(words)
    }
    fn interface_record<I: InterfaceRole>(&self) -> Vec<Self::Programmed> {
        let log = self.session.log();
        let accesses = log.accesses();
        // The bits of each word that are the interface's, by its place.
        let bits: std::collections::BTreeMap<_, _> = log
            .memories()
            .into_iter()
            .flat_map(|(region, words)| {
                let offsets = (0..words.len()).map(|index| 4 * index);
                offsets.filter_map(move |offset| {
                    let at = oer_portable_values_address_space::Offset::of_usize(offset)?;
                    let place = oer_portable_machine_model::Place::at(region, at);
                    Some((place, whose::bits(I::ROLE, region, offset)))
                })
            })
            .collect();
        accesses
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .filter(|access| bits.get(&access.place()).is_some_and(|bits| *bits != 0))
            .collect()
    }
    fn interface_state<I: InterfaceRole>(&self) -> Words {
        whose::state(I::ROLE, self.words(), &self.session.log().accesses())
    }
    fn shut_gate_use(&self) -> suite::GateUse {
        // The port keeps no gate of its own.
        suite::GateUse::WhileShut
    }
}

/// `installation` polled to its end, which it reaches at once.
fn at_once<R>(installation: impl Future<Output = R>) -> R {
    let Poll::Ready(answer) = pin!(installation).poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("nothing of it waits");
    };
    answer
}

/// The port of an installation over `bench`, and its rights.
fn seated<'p, 'id, H: Dma, L: Layout + 'static>(
    mint: Mint<'id, PortPools<L>>,
    bench: &'p mut Bench<H, L>,
    air: &'p mut MaybeUninit<OnAir>,
) -> (Stand<'p, 'id, H, L>, suite::Rights<'id, L>) {
    let install = mint.into_pools();
    let rights = suite::Rights {
        stopped: Some(install.stopped),
        right: install.right,
        data: Some(install.data),
        gate: install.gate,
    };
    (Stand::over(install.key, bench, air), rights)
}

/// Run `body` with the port of a fresh installation over the brand of `H`.
fn installed<H: Dma, L: Layout + 'static>(
    body: impl for<'p, 'id> FnOnce(Stand<'p, 'id, H, L>, suite::Rights<'id, L>),
) where
    H::Brand: Brand<Place = ArenaPlace<H::Brand, PLACE>, Right: OfOneTest>,
{
    let mut bench = Bench::new();
    at_once(left_as_it_stands(async |mint: Mint<'_, PortPools<L>>| {
        let mut air = MaybeUninit::uninit();
        let (stand, rights) = seated(mint, &mut bench, &mut air);
        body(stand, rights);
    }));
}

/// A case of the suite over the port, of the layout `$layout`, with a brand of its own: a brand's
/// right comes once.
macro_rules! cases {
    ($($case:ident: $layout:ty, $block:literal, |$stand:ident, $rights:ident| $body:expr;)*) => {$(
        #[test]
        fn $case() {
            home! { AtHome, $block }
            installed::<AtHome, $layout>(|mut $stand, $rights| $body);
        }
    )*};
}

/// The home of an arena of its own for a test, `$home`, its buffers in the block `$block`.
macro_rules! home {
    ($home:ident, $block:literal) => {
            oer_portable_memory_placement::own_series! { Series; }
            oer_portable_memory_dma::arena! {
                Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 22, size 192, floor 56,
                    placed by oer_soc_espressif_esp32s31_hal::dma_static in block $block,
                    for oer_portable_memory_placement::Own<Series>;
            }
            struct $home;
            impl Home for $home {
                type Brand = Rx;
                const SET: oer_portable_memory_placement::UncachedRef<HandleSet<Rx>> = {
                    static SET: HandleSet<Rx> = HandleSet::new();
                    oer_portable_memory_placement::UncachedRef::host(&SET)
                };
            }
    };
}

/// Two installations one behind the other over the same parts, each to its release: the second's run
/// writes what the first's did, and the parts are as they were.
#[test]
fn a_second_installation_is_as_the_first() {
    home! { AtHome, "wifi_test_installations" }
    let mut bench = Bench::<AtHome, StationModel>::new();
    let [first, second] = [(); 2].map(|()| {
        at_once(branded::<PortPools<StationModel>, _>(
            async |mint, _grant| {
                let mut air = MaybeUninit::uninit();
                let (mut stand, rights) = seated(mint, &mut bench, &mut air);
                let before = suite::Harness::state(&stand);
                let (record, released) = suite::an_installation_whole(&mut stand, rights);
                let after = suite::Harness::state(&stand);
                (released, (before, record, after))
            },
        ))
    });
    assert!(!first.1.is_empty(), "a run writes");
    assert_eq!(
        first.0, first.2,
        "an installation leaves the state before it"
    );
    assert_eq!(first, second);
}

/// An installation that is made, lends its first block, is looked at twice and is released, no run of its asked
/// for: no register is read or written and the handler's line stays as it is. So it may be made while
/// whoever has the radio takes that down.
#[test]
fn an_installation_without_a_run_touches_no_register() {
    home! { AtHome, "wifi_test_no_run" }
    let mut bench = Bench::<AtHome, StationModel>::new();
    let session = Rc::clone(&bench.session);
    let lines = Rc::clone(&bench.lines);
    for _ in 0..2 {
        let (accesses, stores) = (session.log().accesses().len(), lines.borrow().len());
        at_once(branded::<PortPools<StationModel>, _>(
            async |mint, _grant| {
                let mut air = MaybeUninit::uninit();
                let (mut stand, rights) = seated(mint, &mut bench, &mut air);
                let block = stand.port.lend_block().expect("every buffer is home");
                for _ in 0..2 {
                    let mut cx = Context::from_waker(Waker::noop());
                    let facts = stand.port.poll_facts(&mut cx, stand.clock.now());
                    assert!(facts.is_empty(), "nothing waits");
                }
                stand.port.block_unused(block);
                (suite::retire_whole(&mut stand, rights), ())
            },
        ));
        assert_eq!(session.log().accesses().len(), accesses);
        assert_eq!(lines.borrow().len(), stores);
    }
}

mod life;

/// The rule of a station outside a BSS.
fn scan() -> Option<StationReceive<Caps>> {
    Some(StationReceive::OtherBssManagement)
}

fn address() -> IndividualAddress {
    station(1)
}

fn station(last: u8) -> IndividualAddress {
    IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, last])).unwrap()
}

/// The rule of a member of the BSS at another address.
fn bss() -> StationReceive<Caps> {
    StationReceive::Bss {
        bssid: station(9),
        filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER).unwrap(),
    }
}

/// A station of one network and the access point of another.
fn two() -> suite::TwoInterfaces<Caps> {
    suite::TwoInterfaces {
        station: station(1),
        station_rule: bss(),
        // The address that the port gives its access point.
        access_point: station(2),
        access_point_rule: oer_protocols_ieee80211_contracts_lower_mac::AccessPointReceive {
            filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER).unwrap(),
        },
        client: station(3),
    }
}

/// The running port as the seat of the suite's transmit cases, whose air is theirs.
struct Seated<'p, 'id, H: Dma> {
    stand: Stand<'p, 'id, H, StationModel>,
    right: StopRight<'id>,
    running: Option<Running<'id>>,
}

impl<'p, 'id, H: Dma> Seated<'p, 'id, H> {
    fn new(
        stand: Stand<'p, 'id, H, StationModel>,
        rights: suite::Rights<'id, StationModel>,
    ) -> Self {
        let mut seated = Self {
            stand,
            right: rights.right,
            running: None,
        };
        seated.start(rights.stopped.expect("the radio is stopped"));
        seated
    }

    fn start(&mut self, stopped: Stopped<'id>) {
        let port = &mut self.stand.port;
        let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
        let mut cx = Context::from_waker(Waker::noop());
        let Ok(StartPoll::Running(running)) = port.poll_start(starting, &mut cx, Instant::EPOCH)
        else {
            panic!("the start runs the radio");
        };
        self.running = Some(running);
    }
}

impl<'p, 'id, H: Dma> Seat for Seated<'p, 'id, H> {
    type Caps = Caps;
    type Port = TestPort<'p, 'id, H, StationModel>;
    fn port(&mut self) -> &mut Self::Port {
        &mut self.stand.port
    }
    fn chain(&self, head: u32) -> Vec<Vec<u8>> {
        let tx = &self.stand.port.tx;
        device::chain(tx.installation, tx.book, head)
    }
    /// The radio stops, and runs again for the next case.
    fn stop(&mut self) {
        let running = self.running.take().expect("the radio runs");
        let port = &mut self.stand.port;
        let stopping = RadioPort::stop(port, &mut self.right, StopFrom::Running(running));
        let mut cx = Context::from_waker(Waker::noop());
        let StopPoll::Stopped(stopped) = port.poll_stop(stopping, &mut cx, Instant::EPOCH) else {
            panic!("the stop ends");
        };
        self.start(stopped);
    }
}

cases! {
    every_right_is_in_exactly_one_place: StationModel, "wifi_test_rights",
        |stand, rights| suite::every_right_is_in_exactly_one_place(&mut stand, rights);
    the_hardware_holds_what_it_is_given: StationModel, "wifi_test_holds",
        |stand, rights| suite::the_hardware_holds_what_it_is_given(&mut stand, rights);
    a_clients_key_goes_alone: AccessPointModel<2>, "wifi_test_clients",
        |stand, rights| suite::a_clients_key_goes_alone(&mut stand, rights);
    a_second_run_is_as_the_first: StationModel, "wifi_test_second",
        |stand, rights| suite::a_second_run_is_as_the_first(&mut stand, rights);
    a_stop_ends_everything_on_the_air: StationModel, "wifi_test_air",
        |stand, rights| suite::a_stop_ends_everything_on_the_air(&mut stand, rights);
    a_closing_gate_takes_back_what_waits_for_the_air: StationModel, "wifi_test_waiting",
        |stand, rights| {
            suite::a_closing_gate_takes_back_what_waits_for_the_air(&mut stand, rights);
        };
    the_gates_closing_waits_for_the_air: StationModel, "wifi_test_gate",
        |stand, rights| suite::the_gates_closing_waits_for_the_air(&mut stand, rights);
    a_retune_begins_under_a_gate_the_port_shut: StationModel, "wifi_test_retune",
        |stand, rights| suite::a_retune_begins_under_a_gate_the_port_shut(&mut stand, rights);
    the_indication_holds_until_the_stop: StationModel, "wifi_test_indication",
        |stand, rights| suite::the_indication_holds_until_the_stop(&mut stand, rights);
    a_failed_start_answers_its_indication: StationModel, "wifi_test_failed",
        |stand, rights| {
            // No ring is walked before the radio runs, and the handler's line opens as its last step.
            stand.wrongs = [Wrong::Phy].to_vec();
            suite::a_failed_start_answers_its_indication(&mut stand, rights);
        };
    what_an_anomaly_leaves_is_given_or_quiet: StationModel, "wifi_test_leaves",
        |stand, rights| suite::what_an_anomaly_leaves_is_given_or_quiet(&mut stand, rights);
    a_stop_takes_every_place_in_any_state: StationModel, "wifi_test_places",
        |stand, rights| suite::a_stop_takes_every_place_in_any_state(
            &mut stand, rights, address(), StationReceive::OtherBssManagement);
    a_stop_begins_from_each_of_its_places: StationModel, "wifi_test_begins",
        |stand, rights| suite::a_stop_begins_from_each_of_its_places(&mut stand, rights);
    a_start_a_move_and_a_stop_ask_before_they_go_on: StationModel, "wifi_test_life_wakes",
        |stand, rights| {
            suite::a_start_a_move_and_a_stop_ask_before_they_go_on(&mut stand, rights);
        };
    the_receive_rule_is_a_right: StationModel, "wifi_test_rule_right",
        |stand, rights| suite::the_receive_rule_is_a_right(
            &mut stand, rights, address(), bss(), StationReceive::OtherBssManagement);
    one_stops_while_the_other_runs: StationAccessPointModel<2>, "wifi_test_two",
        |stand, rights| suite::one_stops_while_the_other_runs(&mut stand, rights, two());
    what_rises_asks_whoever_polled_last_to_run: StationModel, "wifi_test_asks",
        |stand, rights| suite::what_rises_asks_whoever_polled_last_to_run(&mut stand, rights);
    a_deadline_ends_as_it_comes: StationModel, "wifi_test_deadline",
        |stand, rights| suite::a_deadline_ends_as_it_comes(&mut stand, rights);
    the_transmit_side_passes_the_suite: StationModel, "wifi_test_transmit",
        |stand, rights| {
            stand.keeps_registers();
            let queues = stand.queues();
            let seat = Seated::new(stand, rights);
            suite::transmit::every_case(&mut OverTheDevice::new(seat, queues));
        };
    a_round_is_handed_what_a_rule_admits: StationModel, "wifi_test_rule",
        |stand, rights| suite::a_round_is_handed_what_a_rule_admits(&mut stand, rights, scan());
    the_ring_holds_no_more_than_the_port_says: StationModel, "wifi_test_ring",
        |stand, rights| suite::the_ring_holds_no_more_than_the_port_says(&mut stand, rights);
    a_run_hands_nothing_of_the_last_ones: StationModel, "wifi_test_last",
        |stand, rights| suite::a_run_hands_nothing_of_the_last_ones(&mut stand, rights);
    the_receive_fact_stands_while_a_round_has_work: StationModel, "wifi_test_fact",
        |stand, rights| suite::the_receive_fact_stands_while_a_round_has_work(&mut stand, rights);
    a_loan_that_frees_the_only_place_is_told: StationModel, "wifi_test_only_place",
        |stand, rights| suite::a_loan_that_frees_the_only_place_is_told(&mut stand, rights);
    a_loan_that_nobody_waits_for_asks_nobody: StationModel, "wifi_test_nobody_waits",
        |stand, rights| suite::a_loan_that_nobody_waits_for_asks_nobody(&mut stand, rights);
    a_loan_that_a_stop_waits_for_is_told: StationModel, "wifi_test_stop_waits",
        |stand, rights| suite::a_loan_that_a_stop_waits_for_is_told(&mut stand, rights);
    // The ring's units take every spare while the network holds what it was lent.
    a_ring_without_a_spare_goes_on_as_a_loan_comes_home: StationModel, "wifi_test_no_spare",
        |stand, rights| {
            suite::a_ring_that_stands_goes_on_as_a_loan_comes_home(&mut stand, rights, RING - 2);
        };
    a_unit_that_found_no_free_place_is_told_behind_the_round: StationModel, "wifi_test_no_place",
        |stand, rights| {
            suite::a_unit_that_found_no_free_place_is_told_behind_the_round(&mut stand, rights);
        };
    a_unit_that_lands_behind_the_walk_is_found_by_the_next_look: StationModel, "wifi_test_behind",
        |stand, rights| {
            let unit = stand.unit(&[0x08; 24], header(24));
            *stand.session.behind.borrow_mut() = Some(unit);
            let mut seated = Seated::new(stand, rights);
            let services = seated.stand.session.services.get();
            let mut looks = || {
                let mut cx = Context::from_waker(Waker::noop());
                let port = &mut seated.stand.port;
                (port.poll_facts(&mut cx, Instant::EPOCH).rx, seated.stand.session.services.get() - services)
            };
            assert_eq!(looks(), (Signal::Quiet, 1), "the walk that a start owes was before it");
            assert_eq!(looks(), (Signal::Raised, 2), "its word is behind that walk");
            assert_eq!(looks(), (Signal::Raised, 2), "nothing came since, and it is down");
        };
    the_transmit_fact_stands_until_the_settlement: StationModel, "wifi_test_tx_fact",
        |stand, rights| suite::the_transmit_fact_stands_until_the_settlement(&mut stand, rights);
    what_lands_is_handed_as_it_landed: StationModel, "wifi_test_lands",
        |stand, rights| suite::what_lands_is_handed_as_it_landed(&mut stand, rights);
    a_unit_is_in_one_place: StationModel, "wifi_test_unit",
        |stand, rights| suite::a_unit_is_in_one_place(&mut stand, rights);
    a_frame_of_several_buffers_is_handed_joined: StationModel, "wifi_test_joined",
        |stand, rights| suite::a_frame_of_several_buffers_is_handed_joined(
            &mut stand, rights, 200, LONGS);
    a_ring_that_stands_for_a_joined_unit_goes_on: StationModel, "wifi_test_stands_long",
        |stand, rights| suite::a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home(
            &mut stand, rights, 200, LONGS);
    the_last_joined_unit_is_not_for_the_network: StationModel, "wifi_test_last",
        |stand, rights| suite::the_last_joined_unit_is_not_for_the_network(
            &mut stand, rights, 200, LONGS);
    a_dropped_unit_keeps_its_place_until_the_stop: StationModel, "wifi_test_dropped",
        |stand, rights| suite::a_dropped_unit_keeps_its_place_until_the_stop(&mut stand, rights);
    a_buffer_being_written_keeps_the_memory_out: StationModel, "wifi_test_written",
        |stand, rights| suite::a_buffer_being_written_keeps_the_memory_out(&mut stand, rights);
    a_unit_says_whether_its_key_is_still_there: StationModel, "wifi_test_key",
        |stand, rights| suite::a_unit_says_whether_its_key_is_still_there(&mut stand, rights);
    a_sealed_frame_is_not_said_to_be_verified: StationModel, "wifi_test_sealed",
        |stand, rights| suite::a_sealed_frame_is_not_said_to_be_verified(&mut stand, rights);
    a_round_services_the_ring_once: StationModel, "wifi_test_once",
        |stand, rights| suite::a_round_services_the_ring_once(
            &mut stand, rights, STAGING, |stand| stand.session.services.get());
    the_line_opens_last_and_closes_first: StationModel, "wifi_test_line",
        |stand, rights| {
            stand.keeps_registers();
            the_line_over_two_runs(stand, rights);
        };
    an_unclassifiable_frame_goes_back_at_its_staging: StationModel, "wifi_test_unread",
        |stand, rights| suite::an_unclassifiable_frame_goes_back_at_its_staging(
            &mut stand, rights, |stand| stand.port.parts.rx.side.staging.returned().unread);
}

/// The handler's line over two runs: it opens behind every store of a start, opens again behind an
/// entry that saw nothing, stays as it is behind the second in a row, whose answer is the stop, and
/// closes before the stop's first store, the MAC's two banks behind it. A port let go closes it.
fn the_line_over_two_runs<'id, H: Dma>(
    stand: Stand<'_, 'id, H, StationModel>,
    rights: suite::Rights<'id, StationModel>,
) {
    let mut seated = Seated::new(stand, rights);
    let lines = Rc::clone(&seated.stand.lines);
    let stores = || core::mem::take(&mut *lines.borrow_mut());
    for _ in 0..2 {
        let log = seated.stand.session.log();
        let started = log.accesses().len();
        assert_eq!(stores(), [(LineStore::Opened, started)]);
        let mut hears = |causes: u32| {
            seated.stand.session.interrupts().raise(causes);
            asks::enters(seated.stand.session.events());
            let mut cx = Context::from_waker(Waker::noop());
            let port = &mut seated.stand.port;
            let needs = port.poll_facts(&mut cx, Instant::EPOCH).needs_stop;
            (
                needs,
                stores().iter().map(|store| store.0).collect::<Vec<_>>(),
            )
        };
        let opened = [LineStore::Opened].to_vec();
        const NOTHING: u32 = 0;
        assert_eq!(hears(NOTHING), (Signal::Quiet, opened.clone()));
        assert_eq!(
            hears(status::RX_ASSOCIATED_AUXILIARY_5_MASK),
            (Signal::Quiet, Vec::new())
        );
        assert_eq!(hears(NOTHING), (Signal::Quiet, opened));
        assert_eq!(hears(NOTHING), (Signal::Raised, Vec::new()));
        // Its stop, and the next run's start.
        let before = log.accesses().len();
        let running = seated.running.take().expect("the radio runs");
        let port = &mut seated.stand.port;
        let stopping = RadioPort::stop(port, &mut seated.right, StopFrom::Running(running));
        let mut cx = Context::from_waker(Waker::noop());
        let halted = port.poll_stop(stopping, &mut cx, Instant::EPOCH);
        let StopPoll::Stopped(stopped) = halted else {
            panic!("the stop ends");
        };
        assert!(
            matches!(stores().as_slice(), [(LineStore::Closed, at)] if *at == before),
            "closed before the stop's first access"
        );
        seated.start(stopped);
    }
}

/// What `body` writes in `log`.
fn writes_of(log: &Log, body: impl FnOnce()) -> Vec<oer_portable_machine_model::Access> {
    let from = log.accesses().len();
    body();
    let accesses = log.accesses();
    let done = accesses[from..].iter();
    done.filter(|access| access.direction == Direction::Write)
        .copied()
        .collect()
}

cases! {
    // Each write is the HAL's own transaction, and the zero is the clock's instant behind it.
    the_access_points_tsf_counts_from_the_ports_clock: AccessPointModel<1>, "wifi_test_tsf",
        |stand, rights| {
            let mut cx = Context::from_waker(Waker::noop());
            let log = stand.session.log();
            let port = &mut stand.port;
            let stopped = rights.stopped.expect("the radio is stopped");
            let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
            let started = port.poll_start(starting, &mut cx, Instant::EPOCH);
            assert!(matches!(started, Ok(StartPoll::Running(..))));
            stand.clock.advance(Duration::from_micros(1_234)).unwrap();
            let mut place = TsfPlace::new(rights.data.expect("the rights are home").tsf);
            let (other, _) = Session::new(Rc::new(session::Nowhere));
            let steps = other.log();
            let mut mac = other.access();
            for _ in 0..2 {
                let TsfNow::Stopped(stands) = place.now() else {
                    panic!("the TSF is stopped");
                };
                assert_eq!(
                    writes_of(log, || {
                        let _runs = stands.start(port);
                    }),
                    writes_of(steps, || mac.power_words().reset_and_start_softap_tsf()),
                );
                assert_eq!(place.is(), TsfIs::Running(stand.clock.now()));
                stand.clock.advance(Duration::from_millis(5)).unwrap();
                let TsfNow::Running(runs) = place.now() else {
                    panic!("the TSF runs");
                };
                assert_eq!(
                    writes_of(log, || {
                        let _stands = runs.stop(port);
                    }),
                    writes_of(steps, || mac.power_words().stop_softap_tsf()),
                );
            }
        };
}

cases! {
    // The word is read as it stands, by each round; a stopped radio's, which is not clocked, by none.
    a_frame_is_heard_over_the_noise_of_its_round: StationModel, "wifi_test_noise",
        |stand, rights| {
            // SOURCE: ROM_REV0_PHY_READ_NOISE_FLOOR: sixteenths of a dB below zero, of twelve bits.
            const CODE_OF_ZERO: u32 = 4_096;
            let beacon = [
                &[0x80, 0, 0, 0][..], &[0xff; 6], &[2, 0, 0, 0, 0, 9], &[2, 0, 0, 0, 0, 9], &[0; 14],
            ]
            .concat();
            let mut rule = RulePlace::new(rights.data.expect("the rights are home").receive);
            let mut right = rights.right;
            let running = started(&mut stand.port, rights.stopped.expect("the radio is stopped"));
            let RuleNow::Off(off) = rule.now() else {
                panic!("the rule is off");
            };
            let rules = scan().unwrap();
            let _set = off.set(&mut stand.port, address(), &rules, InterfaceProtection::Open);
            for floor in [96, 91] {
                let code = oer_portable_values_bounded::bits::U32::new(CODE_OF_ZERO - 16 * floor);
                stand.session.air().hears(code.expect("of twelve bits"));
                suite::Harness::land(&mut stand, &beacon);
                let mut round = Round::open(&mut stand.port, Instant::EPOCH);
                let unit = round.staged().expect("the beacon is handed");
                let meta = *round.unit(&unit).meta;
                assert_eq!(u32::from(meta.link_metric().snr().db().unsigned_abs()), floor);
                round.release(unit);
                let _ = round.close();
            }
            let stopping = stand.port.stop(&mut right, StopFrom::Running(running));
            let mut cx = Context::from_waker(Waker::noop());
            let ended = stand.port.poll_stop(stopping, &mut cx, Instant::EPOCH);
            assert!(matches!(ended, StopPoll::Stopped(_)));
            let log = stand.session.log();
            let before = log.accesses().len();
            let mut round = Round::open(&mut stand.port, Instant::EPOCH);
            assert!(round.staged().is_none());
            let _ = round.close();
            assert_eq!(log.accesses().len(), before, "nothing of a stopped radio is read");
        };
}

/// What of an A-MPDU came.
#[derive(Clone, Copy, Debug)]
enum Came {
    /// So many units, each.
    All(usize),
    /// So many, and one behind them that was lost.
    ButTheLast(usize),
}

/// How many units of a PPDU that `came` the port hands, and how often it was asked to run for them:
/// it looks only when it is asked, and nothing comes behind the PPDU.
fn handed_of<H: Dma>(stand: &mut Stand<'_, '_, H, StationModel>, came: Came) -> (Vec<u8>, usize) {
    /// The frame's octet that says which one it is: of its body.
    const WHICH: usize = 30;
    let (units, last) = match came {
        Came::All(units) => (units, units.checked_sub(1)),
        Came::ButTheLast(units) => (units, None),
    };
    let (mut handed, mut asked) = (Vec::new(), 0);
    let mut told = |stand: &mut Stand<'_, '_, H, StationModel>, causes: u32| {
        stand.rises(causes);
        if Asks::taken() == suite::Asked::Nothing {
            return;
        }
        asked += 1;
        let waker = Asks::waker();
        let mut cx = Context::from_waker(&waker);
        while stand.port.poll_facts(&mut cx, Instant::EPOCH).rx == Signal::Raised {
            let mut round = Round::open(&mut stand.port, Instant::EPOCH);
            while let Some(unit) = round.staged() {
                handed.push(round.unit(&unit).bytes[WHICH]);
                round.release(unit);
            }
            let _ = round.close();
        }
        // What the rounds themselves asked for is done.
        let _ = Asks::taken();
    };
    let mut ppdu = Some(stand.session.interrupts().begins());
    for at in 0..units {
        let mut frame = [
            &[0x08, 0x02, 0, 0][..],
            &[2, 0, 0, 0, 0, 1],
            &[2, 0, 0, 0, 0, 9],
            &[2, 0, 0, 0, 0, 9],
            &[0; 26],
        ]
        .concat();
        frame[WHICH] = at as u8;
        let unit = stand.unit(&frame, header(frame.len()));
        assert_eq!(
            stand.session.receiver().air(&unit, Air::Addressed),
            Fate::Stored
        );
        if last == Some(at) {
            let ppdu = ppdu.take().expect("it is received");
            for causes in ppdu.lands_last() {
                told(stand, causes);
            }
        } else {
            let causes = ppdu.as_mut().expect("it is received").lands();
            told(stand, causes);
        }
    }
    if let Some(ppdu) = ppdu {
        told(stand, ppdu.ends_without_its_last());
    }
    (handed, asked)
}

cases! {
    // The MAC tells of each eighth unit and of a PPDU's end, once, and nobody counts or waits: nothing
    // asks for a round behind the answer.
    every_unit_of_a_ppdu_is_handed_without_another_event: StationModel, "wifi_test_ppdu",
        |stand, rights| {
            let mut rule = RulePlace::new(rights.data.expect("the rights are home").receive);
            let mut right = rights.right;
            let running = started(&mut stand.port, rights.stopped.expect("the radio is stopped"));
            let RuleNow::Off(off) = rule.now() else {
                panic!("the rule is off");
            };
            let _set = off.set(&mut stand.port, address(), &bss(), InterfaceProtection::Open);
            // What the start asked for is done.
            assert!(Round::open(&mut stand.port, Instant::EPOCH).staged().is_none());
            let _ = Asks::taken();
            let cases = [
                (Came::All(8), 1),
                (Came::All(9), 2),
                (Came::All(7), 1),
                (Came::All(1), 1),
                (Came::ButTheLast(9), 2),
                (Came::ButTheLast(8), 1),
                (Came::ButTheLast(3), 1),
            ];
            for (came, asked) in cases {
                let (Came::All(units) | Came::ButTheLast(units)) = came;
                let each: Vec<u8> = (0..units as u8).collect();
                assert_eq!(handed_of(&mut stand, came), (each, asked), "{came:?}");
            }
            let stopping = stand.port.stop(&mut right, StopFrom::Running(running));
            let mut cx = Context::from_waker(Waker::noop());
            let ended = stand.port.poll_stop(stopping, &mut cx, Instant::EPOCH);
            assert!(matches!(ended, StopPoll::Stopped(_)));
        };
}

/// `port` started to its run.
fn started<'id, H: Dma>(
    port: &mut TestPort<'_, 'id, H, StationModel>,
    stopped: Stopped<'id>,
) -> Running<'id> {
    let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
    let mut cx = Context::from_waker(Waker::noop());
    match port.poll_start(starting, &mut cx, Instant::EPOCH) {
        Ok(StartPoll::Running(running)) => running,
        _ => panic!("the start runs the radio"),
    }
}

cases! {
    // Nobody wakes the port for a chain that the MAC says nothing of: it names the instant itself,
    // and says the fact at it.
    a_chain_that_only_waits_is_found_by_the_ports_clock: StationModel, "wifi_test_bound",
        |stand, rights| {
            let mut cx = Context::from_waker(Waker::noop());
            let stopped = rights.stopped.expect("the radio is stopped");
            let port = &mut stand.port;
            let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
            let started = port.poll_start(starting, &mut cx, Instant::EPOCH);
            assert!(matches!(started, Ok(StartPoll::Running(..))));
            suite::Harness::hold_medium(&mut stand);
            suite::Harness::send::<oer_protocols_ieee80211_contracts_lower_mac::owner::Station>(&mut stand, WmmAccessCategory::BestEffort);
            let due = stand.port.deadline().expect("the chain is bound");
            let before = stand.port.poll_facts(&mut cx, stand.clock.now());
            assert_eq!(before.tx, Signal::Quiet);
            let left = due.checked_duration_since(stand.clock.now()).expect("it is ahead");
            stand.clock.advance(left).unwrap();
            let at = stand.port.poll_facts(&mut cx, stand.clock.now());
            assert_eq!((at.tx, at.needs_stop), (Signal::Raised, Signal::Quiet));
            assert_eq!(
                suite::Harness::settle(&mut stand),
                Some((WmmAccessCategory::BestEffort, suite::Acknowledged::Withdrawn))
            );
            assert_eq!(stand.port.deadline(), None);
        };
}

cases! {
    // The unit's buffer goes on as the room's, its payload where it was; the room's own comes home
    // as the unit's would have. A payload that lies elsewhere changes nothing.
    a_received_buffer_goes_on_as_a_rooms: StationModel, "wifi_test_exchange",
        |stand, _rights| {
            const FRONT: usize = 34;
            let port = &mut stand.port;
            let arena = port.parts.rx.side.arena;
            let spares = port.parts.rx.side.receive.ends.spares;
            let resting = spares.resting();
            let mut came = spares.pick().expect("a spare");
            arena.bytes_mut(&mut came).fill(7);
            let mut unit: oer_portable_memory_dma::arena::Loan<AtHome, PLACE> = arena.loan(arena.hold(came));
            // As the engine lends it: from the frame on.
            unit.advance(8).expect("the room of an entry");
            let front = Length::constant::<FRONT>();
            let queue = WmmAccessCategory::BestEffort;
            let mut room = port.lend(queue, front).unwrap_or_else(|_| panic!("a buffer is free"));
            room.octets().fill(3);
            let at = |octets| UnitOffset::new(octets).unwrap();
            assert_eq!(room.exchange(&mut unit, at(FRONT + 1)), Err(Elsewhere));
            assert_eq!((room.octets()[FRONT], unit.bytes()[FRONT]), (3, 7), "nothing changed");
            assert_eq!(room.exchange(&mut unit, at(FRONT)), Ok(()));
            assert!(room.octets().iter().all(|octet| *octet == 7), "the unit's octets as they lay");
            assert_eq!(unit.bytes()[8..8 + TX_BYTES], [3; TX_BYTES], "the room's own");
            // Written on, it is the unit's no more.
            room.octets().fill(9);
            assert_eq!(unit.bytes()[8], 3);
            drop(unit);
            assert_eq!(AtHome::SET.resting(), 1, "a buffer came home");
            assert_eq!(spares.resting(), resting - 1);
            port.unused(room);
            assert!(port.tx.home().is_ok(), "and each room is the book's again");
        };
}

/// The port over the engine's queues and records is one that the engine runs on.
#[test]
fn an_engine_runs_on_the_port() {
    use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceRights, Station, TransmitGate};
    use oer_protocols_ieee80211_core_datapath::{
        engine::{EngineOfStation, Frame, PolicyOf, ReceivePolicy, RoomOf},
        queues::TxList,
    };
    use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
    use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_GROUPS};
    const PEERS: usize = 1;
    const QUEUES: usize = TxList::<PEERS>::COUNT;
    type On<'p, 'id, H> = Port<
        'p,
        'id,
        Types<StationModel>,
        TxSide<'p, TxList<PEERS>, Frame, <H as Home>::Brand, PLACE, FRAMES, TX_BYTES, QUEUES>,
        Lingering<H>,
    >;
    /// The receive window leaves a staging place free.
    type Engine<'r, 'p, 'id, H> = EngineOfStation<
        'r,
        'id,
        On<'p, 'id, H>,
        OneRate,
        4,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        100,
        TX_BYTES,
        FRAMES,
        STAGING,
        { STAGING - 1 },
    >;
    /// It is built in its place, over a port of a shorter life than the installation's.
    fn placed<'r, 'p, 'id: 'p, H: Dma>(
        room: &'r mut MaybeUninit<RoomOf<Engine<'r, 'p, 'id, H>>>,
        policy: ReceivePolicy,
        of: (IndividualAddress, PolicyOf<Caps, OneRate>),
        rights: InterfaceRights<'id, Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS>,
        gate: TransmitGate<'id>,
    ) -> Occupied<'r, Engine<'r, 'p, 'id, H>> {
        Engine::place(
            room,
            (
                oer_protocols_ieee80211_core_datapath::engine::OneShare,
                oer_protocols_ieee80211_core_datapath::engine::Lending {
                    section: 1,
                    left_free: 4,
                },
            ),
            policy,
            of,
            rights,
            gate,
            &mut [],
        )
    }
    let _ = placed::<Nowhere>;
    enum Nowhere {}
    oer_portable_memory_dma::arena! {
        Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 22, size 192, floor 56,
            placed by oer_soc_espressif_esp32s31_hal::dma_static in block "wifi_test_engine",
                for oer_portable_memory_placement::Program;
    }
    impl Home for Nowhere {
        type Brand = Rx;
        const SET: oer_portable_memory_placement::UncachedRef<HandleSet<Rx>> = {
            static SET: HandleSet<Rx> = HandleSet::new();
            oer_portable_memory_placement::UncachedRef::host(&SET)
        };
    }
}
