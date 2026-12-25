//! The port whole, over the journal of register accesses: the conformance suite's cases of what it
//! writes, reads and answers. The MAC's queues are the HAL's model, the ring is a script of what
//! landed, and the radio's life, which the port does not have yet, is this file's: a start opens a
//! modelled MAC, a stop halts it and resets its block.

extern crate std;

use core::cell::RefCell;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::Waker;
use std::boxed::Box;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked};
use oer_portable_memory_dma::arena::{ArenaPlace, Handle};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch, LatchRaise};
use oer_portable_memory_placement::OfOneTest;
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChannelWidth, Contention, Delivery, Elsewhere, Exchange as _, FrameRoom as _, Joins, PortKey,
    PortPools, Ppdu, RadioPort, RemainingLifetime, Retired, RetuneFailure, RetunePoll, Retuning,
    Seal, Sent, SingleEnd, SingleResponse, StartFailed, StartFailure, StartPoll, StationReceive,
    StopPoll, StopRight, TsfIs, TsfNow, TsfPlace, TxOutcome, TxResponse, UnitOffset,
};
use oer_protocols_ieee80211_testing_conformance as suite;
use oer_protocols_ieee80211_testing_model::{AccessPointModel, ModelCaps, StationModel};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_radio_contracts_installation::{Mint, branded};
use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEnabled;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::channel::model::{
    BusyFor, MacActivityModel,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{
    MacParts, with_mac_parts,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::tx_model::{
    MacTransmitQueues, QueueIs,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    JournalPlacement, RadioMemories,
};
use oer_soc_espressif_esp32s31_hal::system::owner::MacPowerInterruptRegisters;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{
    Down, Ends, FrameBytes, Served as KeptServed, Stop,
};
use oer_soc_espressif_family_radio_ieee80211_receive_list::Anomaly;

use super::*;
use crate::link::{Asks, SessionAsks};
use crate::received::HEADER;
use crate::run::PowerEvents;
use crate::server::TaskServer;
use crate::transmit::CONTENDER_QUEUES;
use crate::transmit::tests::suite::{self as device, FRAMES, OverTheDevice, Queue, Seat};
use crate::transmit::tests::{BYTES as TX_BYTES, KEY, RATE, Single, single};
use suite::transmit::Record;

const SIZE: usize = 192;
/// The ring takes what the longest case lands before a round.
const RING: usize = 6;
const STAGING: usize = 3;
/// The ring's buffers, one a staging place and one in reserve, and the transmit side's.
const COUNT: usize = RING + STAGING + 1 + FRAMES;
const PLACE: usize = COUNT * SIZE;
/// A long place, which these cases join nothing into.
const LONG: usize = HEADER + 128;
const DOWN: usize = STAGING + 2;

type Model = MacTransmitQueues<MacActivityModel<AsWritten>>;
type Log = JournalLog<Model, Unmarked>;
type Mac = JournalPlacement<'static, Model, Unmarked>;

/// The names of the port under test.
struct Types<L>(core::marker::PhantomData<L>);

impl<L: Layout> PortTypes for Types<L> {
    type Caps = ModelCaps;
    type Layout = L;
    type Counter = &'static Log;
    type Clock = &'static VirtualClock;
    type Mac = Mac;
    type Line = TestLine;
    type Power = MacPowerInterruptRegisters<Mac>;
}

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
    log: &'static Log,
}

/// The line, open: let go, it closes.
struct TestOpen(Option<TestLine>);

impl TestLine {
    fn store(&self, store: LineStore) {
        let accesses = self.log.accesses().len();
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

/// What the hardware of a receive does, as the tests tell it.
#[derive(Default)]
struct Landing {
    /// What landed and is not served.
    frames: VecDeque<Vec<u8>>,
    /// The headers of the units that were served and are not staged, in their order.
    headers: VecDeque<[u8; HEADER]>,
    anomaly: bool,
    services: u32,
}

/// The ring, of buffers of its own and what landed.
struct TestRing<H: Dma> {
    arena: Arena<H::Brand, PLACE>,
    buffers: VecDeque<Handle<H::Brand>>,
    landing: Rc<RefCell<Landing>>,
    walker: WifiRxDmaRegisters<Mac>,
}

/// The header of a frame of `octets`, open, as the MAC writes it.
fn header(octets: usize) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    let [s0, s1] = ((octets + 4) as u16).to_le_bytes();
    let [d0, d1] = ((octets + 8) as u16).to_le_bytes();
    *header.last_chunk_mut().unwrap() = [s0, s1, d0, d1, 0, 0, 0, 0];
    header
}

impl<H: Dma> KeeperRing for TestRing<H> {
    type Enabled = ();
    type Edge = WalkerEdge;
    type Spares = HandleSet<H::Brand>;
    type Control = u32;
    const DESCRIPTORS: usize = RING;

    fn stop(&mut self, (): ()) -> WalkerEdge {
        WalkerEdge::of_modelled_ring(&mut self.walker)
    }

    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, HandleSet<H::Brand>, L, LONGEST, DOWN, PLACES>,
    ) -> crate::Service<u32> {
        let mut landing = self.landing.borrow_mut();
        landing.services += 1;
        let mut rebound = 0;
        let mut end = Ok(());
        let stop = loop {
            if landing.anomaly {
                end = Err(Anomaly::Length { word: 0xbad });
                break Stop::Walked;
            }
            if landing.frames.is_empty() {
                break Stop::Walked;
            }
            let Ok(permit) = ends.down.try_reserve() else {
                break Stop::DownFull;
            };
            let Some(spare) = ends.spares.pick() else {
                break Stop::NoSpare;
            };
            let frame = landing.frames.pop_front().unwrap();
            let mut buffer = self
                .buffers
                .pop_front()
                .expect("the ring is full of buffers");
            self.buffers.push_back(spare);
            self.arena.bytes_mut(&mut buffer)[..frame.len()].copy_from_slice(&frame);
            landing.headers.push_back(header(frame.len()));
            let len = FrameBytes::new(frame.len().next_multiple_of(4));
            permit.send(Down::Rebound { buffer, len });
            rebound += 1;
        };
        crate::Service {
            served: KeptServed {
                rebound,
                joined: 0,
                longer: 0,
                stop,
            },
            end,
        }
    }
}

type Server<H> = TaskServer<TestRing<H>, LONG>;
type Side<H> = RxSide<'static, H, Server<H>, PLACE, LONG, DOWN, 1, STAGING>;
type At<H> = <Side<H> as ReceiveSide>::Resting;

/// What the radio's life holds while it is stopped, and what a test tells it.
struct Life<H: Dma> {
    /// The MAC's registers: a run's own, since the block's reset leaves nothing of the last.
    log: &'static Log,
    memories: RadioMemories,
    /// Whether a stop keeps the registers, for a test that keeps the queues' model.
    keeps: bool,
    radio: Option<RadioDomain<Mac>>,
    at: Option<At<H>>,
    buffers: VecDeque<Handle<H::Brand>>,
    powers: &'static TxPowerTable,
    fails: bool,
    held: bool,
    waits: Option<Waker>,
    /// What was done to the handler's line, over every run.
    lines: LineStores,
}

impl<H: Dma> Life<H> {
    fn registers() -> (&'static Log, RadioMemories) {
        let activity = MacActivityModel::new(BusyFor::Time(Duration::from_micros(3)), AsWritten);
        let mut log = Log::new(MacTransmitQueues::new(activity));
        let memories = RadioMemories::new(&mut log, 0);
        (Box::leak(Box::new(log)), memories)
    }

    /// Whether the life waits, whoever polled told when it goes on.
    fn waits(&mut self, cx: &Context<'_>) -> bool {
        if self.held {
            self.waits = Some(cx.waker().clone());
        }
        self.held
    }
}

/// The receive side, whose headers are told by the ring and not read below a buffer's floor, where
/// the hardware alone writes. Beside it the radio's life.
struct Told<H: Dma> {
    side: Side<H>,
    landing: Rc<RefCell<Landing>>,
    life: Life<H>,
}

impl<H: Dma> ReceiveSide for Told<H> {
    type Ring = TestRing<H>;
    type Hart = ();
    type Resting = At<H>;
    type Serving = <Side<H> as ReceiveSide>::Serving;
    type Held = Held<H>;
    type Lent = Loan<H, PLACE>;
    const STAGING: usize = STAGING;
    const UNITS: RingUnits = <Side<H> as ReceiveSide>::UNITS;

    fn start(&mut self, at: At<H>, ring: (TestRing<H>, ()), hart: &()) -> Self::Serving {
        self.side.start(at, ring, hart)
    }
    async fn stop(&mut self, served: Self::Serving, hart: &()) -> Ended<At<H>, TestRing<H>> {
        self.side.stop(served, hart).await
    }
    fn at_reset(&mut self) {
        self.side.at_reset();
    }
    fn needs_stop(&mut self, served: &mut Self::Serving) -> Signal {
        self.side.needs_stop(served)
    }
    fn has_work(&mut self, served: Option<&mut Self::Serving>) -> Signal {
        self.side.has_work(served)
    }
    fn home(&mut self) -> Result<PlacesHome<'_>, usize> {
        self.side.home()
    }
    fn open(&mut self) -> usize {
        self.side.open()
    }
    fn service(
        &mut self,
        served: Option<&mut Self::Serving>,
        reception: &impl Reception,
        hart: &(),
    ) -> (StagedPlaces, Emptied) {
        let landing = &self.landing;
        self.side.service_by(served, hart, |arena, staging, ends| {
            staging.stage_by(arena, ends, reception, |_| {
                let mut landing = landing.borrow_mut();
                landing.headers.pop_front().expect("a unit has a header")
            })
        })
    }
    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Held<H>>> {
        self.side.take(place)
    }
    fn unit(&self, place: Index<PLACES>) -> &Staged<RxMeta> {
        self.side.unit(place)
    }
    fn held<'s>(&'s self, held: &'s Held<H>) -> &'s [u8] {
        self.side.held(held)
    }
    fn joined(&self, place: Index<PLACES>) -> &[u8] {
        self.side.joined(place)
    }
    fn lend(&mut self, place: Index<PLACES>, held: Held<H>) -> Loan<H, PLACE> {
        self.side.lend(place, held)
    }
    fn close(&mut self, served: Option<&Self::Serving>, back: PlaceSet, hart: &()) -> Rest {
        self.side.close(served, back, hart)
    }
}

type Transmit<'p, 'id, B> =
    TxSide<'p, 'id, ModelCaps, Queue, Record, B, PLACE, FRAMES, TX_BYTES, 4>;
type TestPort<'p, 'id, H, L> =
    Port<'static, 'id, Types<L>, Transmit<'p, 'id, <H as Home>::Brand>, Told<H>>;

/// The home of an arena in the MAC's window.
trait Dma: Home<Brand: Brand<Window = DmaWindow>> {}
impl<H: Home<Brand: Brand<Window = DmaWindow>>> Dma for H {}

/// The place of what each queue carries.
type Air<'id> = TxAir<'id, ModelCaps, Chain<Queue>>;

/// The radio's life of these tests over the port's own calls.
impl<'id, H: Dma, L: Layout> RadioPort<'id> for TestPort<'_, 'id, H, L> {
    type Channel = Channel;
    type Released<'a>
        = ()
    where
        Self: 'a;

    fn start(&mut self, stopped: Stopped<'id>, channel: Channel, _: Instant) -> Starting<'id> {
        self.channel = channel;
        self.begin(stopped)
    }

    fn poll_start(
        &mut self,
        starting: Starting<'id>,
        cx: &mut Context<'_>,
        _: Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>> {
        let life = &mut self.rx.life;
        if life.waits(cx) {
            return Ok(StartPoll::Pending(starting));
        }
        let parts = with_mac_parts(life.log, life.memories, |parts| parts)
            .expect("each memory holds its block's window");
        let MacParts {
            radio,
            access,
            walker,
            power,
        } = parts;
        if core::mem::take(&mut life.fails) {
            let mac = ResetMac::for_journal(access);
            self.needs.answered();
            return Err(StartFailed {
                stopped: self
                    .rights
                    .start_failed(starting, crate::life::NotRunning::Reset(&mac)),
                cause: StartFailure::Bound,
            });
        }
        life.radio = Some(radio);
        let ring = TestRing {
            arena: self.rx.side.arena,
            buffers: core::mem::take(&mut life.buffers),
            landing: Rc::clone(&self.rx.landing),
            walker,
        };
        let power = Masked::take(Box::leak(Box::new(power))).publish(PowerEvents::StationTbtt);
        let begun = Begun {
            mac: MacRun::start(
                OpenMac::for_journal(access),
                power,
                &WalkerEnabled::of_modelled_ring(),
            ),
            ring: (ring, ()),
            at: life.at.take().expect("the server rests"),
            line: TestLine {
                stores: Rc::clone(&life.lines),
                log: life.log,
            },
            powers: life.powers,
            channel: self.channel,
        };
        let (running, live) = Port::start(self, starting, begun);
        Ok(StartPoll::Running(running, live))
    }

    fn retune(
        &mut self,
        running: Running<'id>,
        live: LiveRunning<'id>,
        channel: Channel,
        _: Instant,
    ) -> Retuning<'id> {
        self.channel = channel;
        self.rights.retune(running, live)
    }

    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        _: &mut Context<'_>,
        _: Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>> {
        let (running, live) = self.rights.retuned(retuning);
        Ok(RetunePoll::Running(running, live))
    }

    fn stop(&mut self, _: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id> {
        Port::stop(self, from)
    }

    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        cx: &mut Context<'_>,
        _: Instant,
    ) -> StopPoll<'id> {
        if self.rx.life.waits(cx) {
            return StopPoll::Pending(stopping);
        }
        let halted = match pin!(self.halt()).poll(cx) {
            Poll::Ready(halted) => halted,
            Poll::Pending => panic!("the port's own server ends at once"),
        };
        let life = &mut self.rx.life;
        let (log, memories) = match life.keeps {
            true => (life.log, life.memories),
            false => Life::<H>::registers(),
        };
        let mac = match halted {
            Some(Halted { mac, at, ring, .. }) => {
                life.at = Some(at);
                life.buffers = ring.buffers;
                let mut landing = self.rx.landing.borrow_mut();
                landing.frames.clear();
                landing.headers.clear();
                landing.anomaly = false;
                let radio = life.radio.as_mut().expect("the MAC was lent by it");
                WifiOn::for_journal(radio).reset_halted(mac, PhyChannelWidth::Mhz20)
            }
            None => {
                let parts = with_mac_parts(log, memories, |parts| parts)
                    .expect("each memory holds its block's window");
                ResetMac::for_journal(parts.access)
            }
        };
        (life.log, life.memories) = (log, memories);
        StopPoll::Stopped(self.at_reset(stopping, &mac))
    }

    fn poll_units_home(&mut self, _: &mut Context<'_>) -> Poll<UnitsHome<'id>> {
        self.units_home().map_or(Poll::Pending, Poll::Ready)
    }

    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.rights.retire(stopped, units)
    }

    fn release(&mut self, retired: Retired<'id>, right: StopRight<'id>) {
        self.rights.release(retired, right);
    }
}

/// The port under the suite, with what its hardware does.
struct Stand<'q, 'p, 'id, H: Dma, L: Layout> {
    port: Occupied<'q, TestPort<'p, 'id, H, L>>,
    landing: Rc<RefCell<Landing>>,
    clock: &'static VirtualClock,
    handler: LatchRaise<MacInterruptSeenSet>,
    asks: LatchRaise<Asks>,
    /// What may go wrong now.
    wrongs: Vec<Wrong>,
    /// Whether the air keeps its chains.
    holds: bool,
    /// The queues whose chains are on the air.
    on: Vec<oer_ip_espressif_wifi_mac_block::MacTxQueueIndex>,
    rooms: Vec<Room<TxRoom<H::Brand, PLACE, TX_BYTES>, FRAMES>>,
    blocks: Vec<Block<TxRoom<H::Brand, PLACE, TX_BYTES>, FRAMES>>,
}

impl<'q, 'p, 'id, H: Dma, L: Layout> Stand<'q, 'p, 'id, H, L>
where
    H::Brand: Brand<Place = ArenaPlace<H::Brand, PLACE>, Right: OfOneTest>,
{
    /// The port of a stopped radio, over parts of its own.
    fn new(
        key: PortKey<'id>,
        place: &'q mut MaybeUninit<TestPort<'p, 'id, H, L>>,
        air: &'p mut MaybeUninit<Air<'id>>,
    ) -> Self {
        let (arena, mut fresh) = Arena::claim(<H::Brand as Brand>::Right::right());
        let buffers = fresh.by_ref().take(RING).collect();
        let spares: &'static HandleSet<H::Brand> = Box::leak(Box::default());
        fresh
            .by_ref()
            .take(STAGING + 1)
            .for_each(|handle| spares.put(handle));
        let rooms = fresh.map(|handle| TxRoom::of(arena.whole(handle)));
        let book = Box::leak(Box::new(MaybeUninit::uninit()));
        let (book, installation) = device::transmit_side(arena, rooms, book);
        let (down_tx, down) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        let (places, places_rx) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        assert!(places.try_send(Box::leak(Box::new([0; LONG]))).is_ok());
        let landing = Rc::<RefCell<Landing>>::default();
        let (log, memories) = Life::<H>::registers();
        let clock: &'static VirtualClock = Box::leak(Box::default());
        let life = Life {
            log,
            memories,
            keeps: false,
            radio: None,
            at: Some(Ends {
                down: down_tx,
                spares,
                places: places_rx,
            }),
            buffers,
            powers: Box::leak(Box::new(TxPowerTable::new(
                [oer_ip_espressif_wifi_mac_block::TxPowerPair {
                    primary: 0,
                    alternate: 0,
                }; oer_ip_espressif_wifi_mac_block::TX_POWER_ENTRY_COUNT],
            ))),
            fails: false,
            held: false,
            waits: None,
            lines: LineStores::default(),
        };
        let side = RxSide::new::<FRAMES>(
            arena,
            Box::leak(Box::new(Staging::new())),
            Receive::new(
                TaskServer::new(),
                PortEnds {
                    down,
                    spares,
                    places,
                },
            ),
        );
        let (handler, seen) = Box::leak(Box::new(Latch::new())).split();
        let (_, fatal) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        let (asks, asked) = Box::leak(Box::new(Latch::new())).split();
        Self {
            port: Port::build(
                place,
                Rights::new(key),
                (
                    TxSide {
                        book,
                        installation,
                        air: TxAir::build(air),
                    },
                    Told {
                        side,
                        landing: Rc::clone(&landing),
                        life,
                    },
                ),
                (MacSeen { seen, fatal }, StopNeeded::of(asked)),
                (log, clock, ()),
                channel(),
            ),
            landing,
            clock,
            handler,
            asks,
            wrongs: [Wrong::Walk, Wrong::Fatal, Wrong::Phy].to_vec(),
            holds: false,
            on: Vec::new(),
            rooms: Vec::new(),
            blocks: Vec::new(),
        }
    }
}

fn channel() -> Channel {
    Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap()
}

impl<H: Dma, L: Layout> Stand<'_, '_, '_, H, L> {
    fn queues(&self) -> &'static MacTransmitQueues<MacActivityModel<AsWritten>> {
        self.port.rx.life.log.answers()
    }

    /// What was started goes on the air, which ends it unless it is held.
    fn air(&mut self) {
        let queues = self.queues();
        for started in queues.started() {
            queues.take_on_air(started.queue);
            self.on.push(started.queue);
        }
        if !self.holds {
            for queue in self.on.drain(..) {
                queues.end(queue);
            }
        }
    }
}

/// A publication of one single, as it is.
struct One<'id>(Single<'id>);

impl<'id, A> Publish<Record, Single<'id>, A, ModelCaps> for One<'id> {
    fn first(&mut self, _: &Record, _: Option<&Record>) -> Option<Ppdu<Single<'id>, A>> {
        Some(Ppdu::Single(self.0))
    }
    fn joins(&mut self, _: &Record) -> Joins {
        Joins::No
    }
    fn key(&mut self, _: &Record) -> ChainKey {
        KEY
    }
    fn contention(&mut self) -> Contention<ModelCaps> {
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
    fn lost(&mut self, _: &mut Record) {}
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

type Writes = Vec<(u32, u32)>;

impl<'p, 'id, H: Dma, L: Layout> suite::Harness<'id, L> for Stand<'_, 'p, 'id, H, L> {
    type Port = TestPort<'p, 'id, H, L>;
    type Record = Writes;
    type State = Vec<Vec<u32>>;
    type Programmed = ();
    type InterfaceState = ();

    fn port(&mut self) -> &mut Self::Port {
        self.air();
        &mut self.port
    }
    fn channel(&self) -> Channel {
        channel()
    }
    fn land(&mut self, bytes: &[u8]) {
        let mut landing = self.landing.borrow_mut();
        if landing.frames.len() < RING {
            landing.frames.push_back(bytes.to_vec());
        }
    }
    /// A frame that runs as the radio stops lands in no ring.
    fn land_sealed(&mut self, bytes: &[u8]) {
        // The header that it is served with says that no MIC was checked.
        self.land(bytes);
    }
    fn begin_frame(&mut self, _: &[u8]) {}
    fn end_frame(&mut self) {}
    type Anomaly = Wrong;
    fn anomalies(&self) -> Vec<Wrong> {
        self.wrongs.clone()
    }
    fn raise(&mut self, anomaly: Wrong) {
        match anomaly {
            Wrong::Walk => self.landing.borrow_mut().anomaly = true,
            Wrong::Fatal => self.handler.raise(MacInterruptSeen::FatalAssertion.set()),
            Wrong::Phy => self.asks.raise(SessionAsks::Stop.set()),
        }
    }
    fn hold_busy(&mut self) {}
    fn fail_start(&mut self) {
        self.port.rx.life.fails = true;
    }
    fn hold_life(&mut self) {
        self.port.rx.life.held = true;
    }
    fn release_life(&mut self) {
        let life = &mut self.port.rx.life;
        life.held = false;
        if let Some(waker) = life.waits.take() {
            waker.wake();
        }
    }
    fn wait_until(&mut self, _: Instant) {}
    fn hold_air(&mut self) {
        self.holds = true;
    }
    fn release_air(&mut self) {
        self.holds = false;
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
        let mut one = One(single(&*self.port, RATE, TxResponse::Ack, 1));
        assert_eq!(self.port.publish(category, &mut one), Published::Sent);
        self.air();
    }
    fn settle(&mut self) -> Option<(WmmAccessCategory, suite::Acknowledged)> {
        self.air();
        let left = self.port.settle(|category, sent| {
            Leave(
                category,
                match sent {
                    Sent::Single {
                        outcome:
                            TxOutcome::Ended(SingleEnd::Delivered {
                                response: SingleResponse::Ack(_),
                                ..
                            }),
                        ..
                    } => suite::Acknowledged::Yes,
                    Sent::Single {
                        outcome: TxOutcome::Indeterminate(_),
                        ..
                    } => suite::Acknowledged::Unknown,
                    _ => suite::Acknowledged::No,
                },
            )
        });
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
        self.port
            .rx
            .life
            .log
            .accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .map(|access| (access.offset.get(), access.value))
            .collect()
    }
    fn state(&self) -> Vec<Vec<u32>> {
        let memories = self.port.rx.life.log.memories();
        memories.into_iter().map(|(_, words)| words).collect()
    }
    fn interface_record<I: InterfaceRole>(&self) -> Vec<()> {
        Vec::new()
    }
    fn interface_state<I: InterfaceRole>(&self) {}
    fn shut_gate_use(&self) -> suite::GateUse {
        // The port keeps no gate of its own.
        suite::GateUse::WhileShut
    }
}

/// Run `body` with the port of a fresh installation over the brand of `H`.
fn installed<H: Dma, L: Layout>(
    body: impl for<'q, 'p, 'id> FnOnce(Stand<'q, 'p, 'id, H, L>, suite::Rights<'id, L>),
) where
    H::Brand: Brand<Place = ArenaPlace<H::Brand, PLACE>, Right: OfOneTest>,
{
    let asked = pin!(branded(async |mint: Mint<'_, PortPools<L>>, _grant| {
        let install = mint.into_pools();
        let (mut air, mut place) = (MaybeUninit::uninit(), MaybeUninit::uninit());
        body(
            Stand::new(install.key, &mut place, &mut air),
            suite::Rights {
                stopped: Some(install.stopped),
                right: install.right,
                data: Some(install.data),
                gate: install.gate,
            },
        );
    }));
    assert!(
        asked
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    );
}

/// A case of the suite over the port, of the layout `$layout`, with a brand of its own: a brand's
/// right comes once.
macro_rules! cases {
    ($($case:ident: $layout:ty, $block:literal, |$stand:ident, $rights:ident| $body:expr;)*) => {$(
        #[test]
        fn $case() {
            oer_portable_memory_placement::own_series! { Series; }
            oer_portable_memory_dma::arena! {
                Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 18, size 192, floor 56,
                    placed by oer_soc_espressif_esp32s31_hal::dma_static in block $block,
                    for oer_portable_memory_placement::Own<Series>;
            }
            struct AtHome;
            impl Home for AtHome {
                type Brand = Rx;
                const SET: &'static HandleSet<Rx> = {
                    static SET: HandleSet<Rx> = HandleSet::new();
                    &SET
                };
                fn came() {}
            }
            installed::<AtHome, $layout>(|mut $stand, $rights| $body);
        }
    )*};
}

/// The rule of a station outside a BSS.
fn scan() -> Option<StationReceive<ModelCaps>> {
    Some(StationReceive::OtherBssManagement)
}

fn address() -> IndividualAddress {
    IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1])).unwrap()
}

/// The running port as the seat of the suite's transmit cases, whose air is theirs.
struct Seated<'q, 'p, 'id, H: Dma> {
    stand: Stand<'q, 'p, 'id, H, StationModel>,
    right: StopRight<'id>,
    running: Option<Running<'id>>,
}

impl<'q, 'p, 'id, H: Dma> Seated<'q, 'p, 'id, H> {
    fn new(
        stand: Stand<'q, 'p, 'id, H, StationModel>,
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
        let port = &mut *self.stand.port;
        let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
        let mut cx = Context::from_waker(Waker::noop());
        let Ok(StartPoll::Running(running, _live)) =
            port.poll_start(starting, &mut cx, Instant::EPOCH)
        else {
            panic!("the start runs the radio");
        };
        self.running = Some(running);
    }
}

impl<'p, 'id, H: Dma> Seat<'id> for Seated<'_, 'p, 'id, H> {
    type Port = TestPort<'p, 'id, H, StationModel>;
    type Rates = Self::Port;
    fn port(&mut self) -> &mut Self::Port {
        &mut self.stand.port
    }
    fn rates(&self) -> &Self::Port {
        &self.stand.port
    }
    fn chain(&self, head: u32) -> Vec<Vec<u8>> {
        let tx = &self.stand.port.tx;
        device::chain(&tx.installation, tx.book, head)
    }
    /// The radio stops, and runs again for the next case.
    fn stop(&mut self) {
        let running = self.running.take().expect("the radio runs");
        let port = &mut *self.stand.port;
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
    the_gates_closing_waits_for_the_air: StationModel, "wifi_test_gate",
        |stand, rights| suite::the_gates_closing_waits_for_the_air(&mut stand, rights);
    a_retune_begins_under_a_gate_the_port_shut: StationModel, "wifi_test_retune",
        |stand, rights| suite::a_retune_begins_under_a_gate_the_port_shut(&mut stand, rights);
    the_indication_holds_until_the_stop: StationModel, "wifi_test_indication",
        |stand, rights| suite::the_indication_holds_until_the_stop(&mut stand, rights);
    a_failed_start_answers_its_indication: StationModel, "wifi_test_failed",
        |stand, rights| {
            // No ring is walked before the radio runs.
            stand.wrongs = [Wrong::Fatal, Wrong::Phy].to_vec();
            suite::a_failed_start_answers_its_indication(&mut stand, rights);
        };
    what_an_anomaly_leaves_is_given_or_quiet: StationModel, "wifi_test_leaves",
        |stand, rights| suite::what_an_anomaly_leaves_is_given_or_quiet(&mut stand, rights);
    a_stop_takes_every_place_in_any_state: StationModel, "wifi_test_places",
        |stand, rights| suite::a_stop_takes_every_place_in_any_state(
            &mut stand, rights, address(), StationReceive::OtherBssManagement);
    the_transmit_side_passes_the_suite: StationModel, "wifi_test_transmit",
        |stand, rights| {
            stand.port.rx.life.keeps = true;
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
    the_transmit_fact_stands_until_the_settlement: StationModel, "wifi_test_tx_fact",
        |stand, rights| suite::the_transmit_fact_stands_until_the_settlement(&mut stand, rights);
    what_lands_is_handed_as_it_landed: StationModel, "wifi_test_lands",
        |stand, rights| suite::what_lands_is_handed_as_it_landed(&mut stand, rights);
    a_unit_is_in_one_place: StationModel, "wifi_test_unit",
        |stand, rights| suite::a_unit_is_in_one_place(&mut stand, rights);
    a_dropped_unit_keeps_its_place_until_the_stop: StationModel, "wifi_test_dropped",
        |stand, rights| suite::a_dropped_unit_keeps_its_place_until_the_stop(&mut stand, rights);
    a_buffer_being_written_keeps_the_memory_out: StationModel, "wifi_test_written",
        |stand, rights| suite::a_buffer_being_written_keeps_the_memory_out(&mut stand, rights);
    a_sealed_frame_is_not_said_to_be_verified: StationModel, "wifi_test_sealed",
        |stand, rights| suite::a_sealed_frame_is_not_said_to_be_verified(&mut stand, rights);
    a_round_services_the_ring_once: StationModel, "wifi_test_once",
        |stand, rights| suite::a_round_services_the_ring_once(
            &mut stand, rights, STAGING, |stand| stand.landing.borrow().services);
    the_line_opens_last_and_closes_first: StationModel, "wifi_test_line",
        |stand, rights| {
            stand.port.rx.life.keeps = true;
            the_line_over_two_runs(stand, rights);
        };
    an_unclassifiable_frame_goes_back_at_its_staging: StationModel, "wifi_test_unread",
        |stand, rights| suite::an_unclassifiable_frame_goes_back_at_its_staging(
            &mut stand, rights, |stand| stand.port.rx.side.staging.returned().unread);
}

/// The handler's line over two runs: it opens behind every store of a start, opens again behind an
/// entry that saw nothing, stays as it is behind the second in a row, whose answer is the stop, and
/// closes before the stop's first store, the MAC's two banks behind it. A port let go closes it.
fn the_line_over_two_runs<'id, H: Dma>(
    stand: Stand<'_, '_, 'id, H, StationModel>,
    rights: suite::Rights<'id, StationModel>,
) {
    let mut seated = Seated::new(stand, rights);
    let lines = Rc::clone(&seated.stand.port.rx.life.lines);
    let stores = || core::mem::take(&mut *lines.borrow_mut());
    for _ in 0..2 {
        let log = seated.stand.port.rx.life.log;
        let started = log.accesses().len();
        assert_eq!(stores(), [(LineStore::Opened, started)]);
        let mut hears = |seen: MacInterruptSeen| {
            seated.stand.handler.raise(seen.set());
            let mut cx = Context::from_waker(Waker::noop());
            let port = &mut seated.stand.port;
            let needs = port.poll_facts(&mut cx, Instant::EPOCH).needs_stop;
            (
                needs,
                stores().iter().map(|store| store.0).collect::<Vec<_>>(),
            )
        };
        let opened = [LineStore::Opened].to_vec();
        assert_eq!(
            hears(MacInterruptSeen::Nothing),
            (Signal::Quiet, opened.clone())
        );
        assert_eq!(
            hears(MacInterruptSeen::Auxiliary),
            (Signal::Quiet, Vec::new())
        );
        assert_eq!(hears(MacInterruptSeen::Nothing), (Signal::Quiet, opened));
        assert_eq!(
            hears(MacInterruptSeen::Nothing),
            (Signal::Raised, Vec::new())
        );
        // Its stop, and the next run's start.
        let before = log.accesses().len();
        let running = seated.running.take().expect("the radio runs");
        let port = &mut *seated.stand.port;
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
            let port = &mut *stand.port;
            let stopped = rights.stopped.expect("the radio is stopped");
            let starting = RadioPort::start(port, stopped, channel(), Instant::EPOCH);
            let started = port.poll_start(starting, &mut cx, Instant::EPOCH);
            assert!(matches!(started, Ok(StartPoll::Running(..))));
            let log = port.rx.life.log;
            stand.clock.advance(Duration::from_micros(1_234)).unwrap();
            let mut place = TsfPlace::new(rights.data.expect("the rights are home").tsf);
            let (steps, memories) = Life::<AtHome>::registers();
            let mut mac = with_mac_parts(steps, memories, |parts| parts.access)
                .expect("each memory holds its block's window");
            for _ in 0..2 {
                let TsfNow::Stopped(stands) = place.now() else {
                    panic!("the TSF is stopped");
                };
                assert_eq!(
                    writes_of(log, || {
                        let _runs = stands.start(port);
                    }),
                    writes_of(steps, || mac.wifi_mac_hal().reset_and_start_access_point_tsf()),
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
                    writes_of(steps, || mac.wifi_mac_hal().stop_access_point_tsf()),
                );
            }
        };
}

cases! {
    // The unit's buffer goes on as the room's, its payload where it was; the room's own comes home
    // as the unit's would have. A payload that lies elsewhere changes nothing.
    a_received_buffer_goes_on_as_a_rooms: StationModel, "wifi_test_exchange",
        |stand, _rights| {
            const FRONT: usize = 34;
            let port = &mut *stand.port;
            let arena = port.rx.side.arena;
            let spares = port.rx.side.receive.ends.spares;
            let resting = spares.resting();
            let mut came = spares.pick().expect("a spare");
            arena.bytes_mut(&mut came).fill(7);
            let mut unit: Loan<AtHome, PLACE> = arena.loan(arena.hold(came));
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
        engine::{EngineOfStation, Frame, InterfacePolicy, ReceivePolicy, RoomOf},
        queues::TxList,
    };
    use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_GROUPS};
    const PEERS: usize = 1;
    const QUEUES: usize = TxList::<PEERS>::COUNT;
    type On<'p, 'id, H> = Port<
        'static,
        'id,
        Types<StationModel>,
        TxSide<
            'p,
            'id,
            ModelCaps,
            TxList<PEERS>,
            Frame,
            <H as Home>::Brand,
            PLACE,
            FRAMES,
            TX_BYTES,
            QUEUES,
        >,
        Told<H>,
    >;
    /// The receive window leaves a staging place free.
    type Engine<'r, 'p, 'id, H> = EngineOfStation<
        'r,
        'id,
        On<'p, 'id, H>,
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
        of: (IndividualAddress, InterfacePolicy<ModelCaps>),
        rights: InterfaceRights<'id, Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS>,
        gate: TransmitGate<'id>,
    ) -> Occupied<'r, Engine<'r, 'p, 'id, H>> {
        Engine::place(room, 1, policy, of, rights, gate, &mut [])
    }
    let _ = placed::<Nowhere>;
    enum Nowhere {}
    oer_portable_memory_dma::arena! {
        Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 18, size 192, floor 56,
            placed by oer_soc_espressif_esp32s31_hal::dma_static in block "wifi_test_engine",
                for oer_portable_memory_placement::Program;
    }
    impl Home for Nowhere {
        type Brand = Rx;
        const SET: &'static HandleSet<Rx> = {
            static SET: HandleSet<Rx> = HandleSet::new();
            &SET
        };
        fn came() {}
    }
}
