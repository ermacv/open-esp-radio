//! What a radio's level does for a datagram on one hart, where a program sends to one client of an access point or to
//! several at once: the product's engine, bridge and network, the order of an image on one hart, and an air that is played.

use core::cell::{Cell, RefCell};
use core::future::{Future, poll_fn};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Wake;

use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Index;
use oer_portable_values_power::Dbm;
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::{Interface, Lanes, Marks, RadioEnd as _};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow,
    InterfaceProtection, LinkMetric, PhyRate, PortPools, RadioPort, ReceiveRule as Rule,
    RegulatedChannel, RxMeta, RxMetadata, Signal, StartPoll, SupportedChannel, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, Client, EngineData, EngineOfAccessPoint, FragmentContext, InterfacePolicy, Lending,
    NamePlace, Part, PeerPlace, ReceivePolicy, ReceiveRule, Rest, Told, Turn, TwoShares,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::BelowTheLevel;
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Air, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom,
};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate, PpduBandwidth};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, EthernetFrameView, FramePort, FrameSource, Holding, Keep, Lent,
    LinkSnapshot, PortWakes, Priority, Slot, Taken, Way,
};
use oer_protocols_network_core::{
    Age, Away, BlockStorage, CopyPlaces, Interface as Address, Ipv4, Mtu, NoTcp, PrefixLength,
    Remote, claim, with_local_network,
};
use oer_protocols_network_runtime::{
    LongestTurn, MemoryPolicy, Observer, Opening, RoomOf, Service, SocketLanes, StopLane,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;
use oer_protocols_radio_contracts_installation::Mint;

const CLIENTS: usize = 15;
const PEERS: usize = CLIENTS + 1;
/// One for each client and one more; a network with fewer does not build.
const NEIGHBORS: usize = CLIENTS + 1;
/// The numbers of an image: a chain on the air and one that is gathered, and a few of the engine's own; what the network
/// fills at once; what it has of received units and of places; its socket.
const CHAIN: usize = 32;
const BUFFERS: usize = 2 * CHAIN + 6;
const LENT: usize = CHAIN + 4;
const UNITS: usize = 4;
const COPIES: usize = 4;
const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
const DATAGRAMS: usize = 2 * CHAIN;
const AHEAD: usize = DATAGRAMS / 8 * 3;
const CREDITS: usize = DATAGRAMS - AHEAD;
const SIZE: usize = 1500;
const BLOCKS: usize = DATAGRAMS + 2 * CHAIN;

const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type Model<'id> =
    ModelPort<'id, AccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>, BUFFERS>;
type Engine<'r, 'id> = EngineOfAccessPoint<
    'r,
    'id,
    Model<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    LENT,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    BUFFERS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
>;
type OfAccessPoint<'r, 'id> = Part<
    'r,
    'id,
    Model<'id>,
    AccessPoint,
    OneRate,
    CLIENTS,
    0,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
>;
type Between<C> = Lanes<
    ModelRoom,
    ModelLent,
    C,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    BelowTheLevel,
>;
type Radio<'p, C> = bridge::Radio<
    'p,
    ModelRoom,
    ModelLent,
    C,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    BelowTheLevel,
>;
type Port<'p, C> = bridge::Port<
    'p,
    ModelRoom,
    ModelLent,
    C,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    BelowTheLevel,
>;
type Net<'n, B, P> = Service<'n, B, SIZE, 1, CREDITS, DATAGRAMS, NEIGHBORS, P>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const PORT: u16 = 7;
const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const NOW: Instant = Instant::from_micros(1);
const UP0: WmmUserPriority = WmmUserPriority::UP0;
const BEST: WmmAccessCategory = WmmAccessCategory::BestEffort;
/// A rate at which a chain of 32 whole frames goes.
const HT: HtRate = HtRate::new(
    HtMcs::new(6).unwrap(),
    PpduBandwidth::Mhz20,
    HtGuardInterval::Normal,
)
.unwrap();

const fn client_address(client: u8) -> [u8; 6] {
    [2, 0, 0, 0, 1, client]
}

const fn client_ip(client: u8) -> [u8; 4] {
    [192, 0, 2, 10 + client]
}

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

fn channel() -> Channel {
    Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()
}

/// What wakes the data's level for its network, as a composition joins the two.
struct Wakes<'a, 'p, C>(&'a mut Radio<'p, C>);

impl<C: oer_protocols_network_contracts_ethernet::CopyPlace> NetworkWake for Wakes<'_, '_, C> {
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

struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

type Desk = UnitDesk<(), 1>;

/// A controller that hears nothing in this test.
struct Controller(Desk);

impl<'id, L: AsRef<[u8]>, M: RxMetadata, const PEERS: usize> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.0
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.0
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        self.0.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.0.back(stranger.read());
    }
}

/// Whether its task was woken.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Woken {
    fn new() -> (Arc<Self>, Waker) {
        let woken = Arc::new(Self(AtomicBool::new(true)));
        (woken.clone(), Waker::from(woken))
    }

    fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

/// The network's port, whose calls the data's level cuts into: it stands above the network on its hart, so what wakes it
/// has it run behind that very call.
struct Cut<'a, P> {
    port: P,
    /// The buffers that came back unused.
    unused: &'a Cell<usize>,
    level: &'a dyn Fn(),
}

impl<P: FramePort> FramePort for Cut<'_, P> {
    const STATIONS: usize = P::STATIONS;
    fn priority(dscp: Dscp) -> Priority {
        P::priority(dscp)
    }
    fn sleeps(&self, station: Eui48) -> Duration {
        self.port.sleeps(station)
    }
    fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        let way = self.port.raise(destination, priority);
        (self.level)();
        way
    }
    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let lent = self.port.lend(|asked, slot| {
            let answer = write(asked, slot);
            if matches!(answer, Answer::Unused) {
                self.unused.set(self.unused.get() + 1);
            }
            answer
        });
        (self.level)();
        lent
    }
    fn flush(&mut self) {
        self.port.flush();
        (self.level)();
    }
}

impl<P: PortWakes> PortWakes for Cut<'_, P> {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let came = self.port.register(cx);
        (self.level)();
        came
    }
}

impl<P: FrameSource> FrameSource for Cut<'_, P> {
    const BRINGER: Bringer = P::BRINGER;
    type Held = P::Held;
    type CopyPlace = P::CopyPlace;
    fn take_places(&mut self, places: impl FnMut() -> Option<P::CopyPlace>) {
        self.port.take_places(places);
        (self.level)();
    }
    fn poll_home(&mut self, cx: &mut Context<'_>, home: impl FnMut(P::CopyPlace)) -> Poll<()> {
        self.port.poll_home(cx, home)
    }
    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<P::Held, P::CopyPlace> {
        let taken = self.port.take_frame(read);
        (self.level)();
        taken
    }
    fn link(&self) -> LinkSnapshot {
        self.port.link()
    }
}

/// Whom the program sends to, each as soon as one of its own is done with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum To {
    /// One client, by all of the socket's commands.
    One,
    /// One client, by two halves of them.
    OneByHalves,
    /// Two clients, by a half each.
    Two,
    /// Each of them, by its share.
    All,
}

/// What the level did, and what went.
#[derive(Debug)]
struct Shown {
    /// The datagrams of the run that were counted.
    datagrams: usize,
    /// How often the level ran, and its turns over the data.
    entries: usize,
    turns: usize,
    /// The buffers that came back unused.
    unused: usize,
    /// The requests for an address.
    asked: usize,
    /// The chains by their length.
    chains: BTreeMap<usize, usize>,
}

/// The ends of one destination's commands that are waited for, one in four.
const EACH: u32 = 4;

/// A program that sends `to` for so many chains.
fn sends(to: To, chains: usize) -> Shown {
    let shown = Cell::new(None);
    with_local_network(|right| {
        let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(channel()))
            .unwrap();
        let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
        let test = pin!(left_as_it_stands(
            async |mint: Mint<'_, PortPools<AccessPointModel<CLIENTS>>>| {
                let install = mint.into_pools();
                let mut model = Box::new(Model::new(install.key, on));
                let mut cx = Context::from_waker(Waker::noop());
                let starting = model.start(install.stopped, on, NOW);
                let Ok(StartPoll::Running(running)) = model.poll_start(starting, &mut cx, NOW)
                else {
                    panic!("the model starts at once");
                };
                let mut slot = Box::new(MaybeUninit::uninit());
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut engine: oer_portable_memory_placement::Occupied<'_, Engine<'_, '_>> =
                    Engine::place(
                        &mut slot,
                        (
                            TwoShares,
                            Lending {
                                section: 16,
                                left_free: 4,
                            },
                        ),
                        ReceivePolicy {
                            late: Duration::from_millis(10),
                            first: Duration::from_millis(60),
                            gap: NonZeroDuration::constant::<100_000>(),
                            reassembly: Duration::from_millis(500),
                        },
                        (
                            address(OWN),
                            InterfacePolicy {
                                bss: BssData::unknown(),
                                rts: RtsThreshold::Off,
                                agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                                rates: PhyRate::Ht(HT),
                            },
                        ),
                        install.data,
                        install.gate,
                        &mut fragments,
                    );
                let lanes: &mut Between<_> = Box::leak(Box::new(Lanes::new(
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                )));
                let places = Box::leak(Box::new((MaybeUninit::uninit(), MaybeUninit::uninit())));
                let (radio, port): (&mut Radio<'_, Away<'_, _, SIZE>>, &mut Port<'_, _>) = lanes
                    .split(
                        Box::leak(Box::new(Marks::new())),
                        (&mut places.0, &mut places.1),
                        Interface::AccessPoint,
                    );
                let mut told =
                    Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>()));
                macro_rules! turn {
                    () => {
                        Turn::<Model<'_>, (Radio<'_, _>, (), Controller, NoDraw)> {
                            port: &mut *model,
                            network: &mut *radio,
                            events: &mut (),
                            told: &mut told,
                            draws: &mut NoDraw,
                            now: NOW,
                        }
                    };
                }
                let EngineData::Rested(rested) = engine.data() else {
                    panic!("the data rests");
                };
                let ((), _) = rested
                    .flows(&running)
                    .interface::<OfAccessPoint<'_, '_>>()
                    .gate(&mut turn!(), |gate, port| {
                        let GateNow::Shut(shut) = gate else {
                            panic!("the gate is shut");
                        };
                        let _open = shut.open(port, &running);
                    });
                let Some(mut data) = engine.interface::<OfAccessPoint<'_, '_>>() else {
                    panic!("the data flows");
                };
                let ReceiveRule::Off(off) = data.rule() else {
                    panic!("no rule is set");
                };
                off.set(
                    &AccessPointReceive {
                        filter: SupportedFilter::new(Rule::BSS_MEMBER).unwrap(),
                    },
                    InterfaceProtection::Open,
                    &mut *model,
                );
                for client in 0..CLIENTS as u8 {
                    let at = Client::of_index(Index::new(usize::from(client)).unwrap());
                    let mut data = engine.access_point().unwrap();
                    let PeerPlace::Free(place) = data.client(at) else {
                        panic!("no client is there");
                    };
                    let link = ClientLink {
                        link: PeerLink {
                            ends: DataLinkEnds::to_client(
                                address(client_address(client)),
                                address(OWN),
                                PeerQos::Qos,
                            ),
                            retry: Some(AggregateRetry { attempts: 2 }),
                            ht: Some(HtLimits {
                                spacing: MinimumMpduStartSpacing::NoRestriction,
                                max_length: PsduOctets::new(65_535),
                            }),
                            windows: [None; 8],
                            management: FrameProtection::Unprotected,
                            sleeps: Duration::ZERO,
                        },
                        rates: LinkRates {
                            peer: OneRate::peer().unwrap(),
                            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
                        },
                    };
                    let _ = place.link(link, Carrying::Carrying, &mut turn!());
                    let PeerPlace::Linked(mut linked) = data.client(at) else {
                        panic!("the client is linked");
                    };
                    let NamePlace::Unnamed(tids) = linked.naming() else {
                        panic!("no TID is named");
                    };
                    assert!(tids.name(UP0, &mut turn!()).is_ok());
                    let NamePlace::Named(tid) = linked.naming() else {
                        panic!("nothing of the TID is on its way");
                    };
                    let _ = tid.tx_agreement(BlockAckWindow::constant::<32>(), &mut turn!());
                }

                let (due, level_waker) = Woken::new();
                let (entries, turns) = (Cell::new(0_usize), Cell::new(0_usize));
                // The chain on the air ends as the level runs next.
                let ends = Cell::new(false);
                // What came from the air, and the chains that went.
                let lands = RefCell::new(VecDeque::<Vec<u8>>::new());
                let mut asks = (0..CLIENTS as u8).map(arp_request);
                let went = RefCell::new(Vec::<Vec<Vec<u8>>>::new());
                let level = RefCell::new(|| {
                    let mut cx = Context::from_waker(&level_waker);
                    entries.set(entries.get() + 1);
                    for frame in lands.borrow_mut().drain(..) {
                        model.land(&frame, RxMeta::unavailable(channel()));
                    }
                    let mut owed = Rest::Event;
                    if ends.replace(false) {
                        model.set_air(BEST, Air::Ack);
                    }
                    loop {
                        let came = Came::poll(&mut *model, &mut Wakes(&mut *radio), &mut cx, NOW);
                        model.set_air(BEST, Air::Hold);
                        if came.is_empty() && owed == Rest::Event {
                            break;
                        }
                        turns.set(turns.get() + 1);
                        owed = data::turn(&mut engine, owed, came, &mut turn!());
                    }
                    for chain in model.published_mut().drain(..) {
                        went.borrow_mut().push(chain.frames);
                    }
                });
                let unused = Cell::new(0);
                let runs = || {
                    while due.take() {
                        (level.borrow_mut())();
                    }
                };

                let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
                clock.advance_to(NOW);
                let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
                let (pool, brand) = claim(right, memory);
                let (pool, [group, copies]) = pool.groups([BLOCKS, COPIES]);
                let pool = pool.plain();
                let interface = Address::new(
                    Eui48::new(OWN),
                    Ipv4::new(
                        Ipv4Address::new(OUR_IP),
                        PrefixLength::constant::<24>(),
                        None,
                    )
                    .unwrap(),
                    Mtu::ETHERNET,
                    Age::new(Duration::from_secs(60)).unwrap(),
                );
                let (_stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
                let room: &mut RoomOf<Net<'_, _, Cut<'_, &mut Port<'_, _>>>> =
                    Box::leak(Box::default());
                let mut service = Service::place(
                    room,
                    Opening {
                        brand,
                        pool,
                        interface,
                        groups: &mut [],
                        tcp: NoTcp,
                        memory: MemoryPolicy::KEEP,
                        turn: LongestTurn::CHAIN,
                        stop: stopping,
                        producer: (),
                        diagnostics: (),
                        seats: (),
                        names: (),
                    },
                );
                service.copy_into(copies, PLACES);
                let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
                let mut socket = service
                    .bind(PORT, Dscp::default(), group, lanes)
                    .ok()
                    .unwrap();
                let hosts: &[u8] = match to {
                    To::One => &[0],
                    To::OneByHalves => &[0, 0],
                    To::Two => &[0, 1],
                    To::All => &core::array::from_fn::<_, CLIENTS, _>(|client| client as u8),
                };
                let most = (CREDITS / hosts.len() / EACH as usize).max(1);
                let mut application = pin!(async {
                    socket.reserve_ahead(AHEAD);
                    let mut sent = vec![0_u32; hosts.len()];
                    let mut under_way: Vec<VecDeque<Observer<'_>>> =
                        hosts.iter().map(|_| VecDeque::new()).collect();
                    loop {
                        let mut full = 0;
                        for (at, host) in hosts.iter().enumerate() {
                            let waits = &mut under_way[at];
                            if waits.len() == most {
                                let ended = poll_fn(|cx| {
                                    let oldest = waits.front_mut().unwrap();
                                    Poll::Ready(pin!(oldest.finished()).poll(cx).is_ready())
                                });
                                if !ended.await {
                                    full += 1;
                                    continue;
                                }
                                waits.pop_front();
                            }
                            socket.credit().await.unwrap();
                            let mut block = socket.reserve().await.unwrap();
                            block.fill(&[*host; 64]).unwrap();
                            let remote = Remote {
                                address: Ipv4Address::new(client_ip(*host)),
                                port: 9,
                            };
                            let ends = socket.send(remote, block).ok().unwrap();
                            if sent[at].is_multiple_of(EACH) {
                                waits.push_back(ends);
                            }
                            sent[at] += 1;
                        }
                        if full == hosts.len() {
                            // Each was asked, and wakes this task.
                            let mut asked = false;
                            poll_fn(|_| match core::mem::replace(&mut asked, true) {
                                true => Poll::Ready(()),
                                false => Poll::Pending,
                            })
                            .await;
                        }
                    }
                });
                let mut port = Cut {
                    port,
                    unused: &unused,
                    level: &runs,
                };
                let mut events = ();
                let mut network = pin!(service.run(&mut port, clock, &mut events));
                let (network_woken, network_waker) = Woken::new();
                let (used, waker) = Woken::new();
                let mut idle = 0;
                // The requests for an address go first, and the first chains are of a start.
                const WARM: usize = 4 * CLIENTS;
                let mut counts = (0, 0);
                for step in 0.. {
                    assert!(
                        step < 100_000,
                        "no end: {} chains went",
                        went.borrow().len()
                    );
                    runs();
                    if network_woken.take() {
                        let mut cx = Context::from_waker(&network_waker);
                        assert!(network.as_mut().poll(&mut cx).is_pending());
                        continue;
                    }
                    if used.take() {
                        let mut cx = Context::from_waker(&waker);
                        let pending: Poll<()> = application.as_mut().poll(&mut cx);
                        assert!(pending.is_pending());
                        continue;
                    }
                    // Nobody has anything to do: the next client asks for our address, and behind all of them the air ends its
                    // chain.
                    if let Some(frame) = asks.next() {
                        lands.borrow_mut().push_back(frame);
                        due.0.store(true, Ordering::SeqCst);
                        continue;
                    }
                    idle += 1;
                    assert!(
                        idle <= 2_000,
                        "nothing goes: {} chains went",
                        went.borrow().len()
                    );
                    let went = went.borrow();
                    let heard = went.len();
                    if heard >= WARM && counts == (0, 0) {
                        counts = (entries.get(), turns.get());
                    }
                    if heard >= WARM + chains {
                        break;
                    }
                    drop(went);
                    ends.set(true);
                    due.0.store(true, Ordering::SeqCst);
                }
                let went = went.borrow();
                let mut by_length = BTreeMap::new();
                for chain in &went[WARM..] {
                    *by_length.entry(chain.len()).or_default() += 1;
                }
                shown.set(Some(Shown {
                    datagrams: went[WARM..].iter().map(Vec::len).sum(),
                    entries: entries.get() - counts.0,
                    turns: turns.get() - counts.1,
                    unused: unused.get(),
                    asked: went[WARM..]
                        .iter()
                        .flatten()
                        .filter(|frame| is_arp(frame))
                        .count(),
                    chains: by_length,
                }));
            }
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Future::poll(test, &mut cx).is_ready());
    });
    shown.take().unwrap()
}

/// Whether `frame` is ARP's, behind a header with QoS or without.
fn is_arp(frame: &[u8]) -> bool {
    const SNAP: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 8, 6];
    frame[24..].starts_with(&SNAP) || frame[26..].starts_with(&SNAP)
}

/// `client` asks for our address, and tells its own by that.
fn arp_request(client: u8) -> Vec<u8> {
    // QoS Data to the distribution system.
    let mut request = vec![0x88, 0x01, 0, 0];
    for address in [OWN, client_address(client), OWN] {
        request.extend(address);
    }
    request.extend([0x10, 0, 0, 0]);
    request.extend([0xaa, 0xaa, 3, 0, 0, 0, 8, 6]);
    request.extend([0, 1, 8, 0, 6, 4, 0, 1]);
    request.extend(client_address(client));
    request.extend(client_ip(client));
    request.extend([0; 6]);
    request.extend(OUR_IP);
    request
}

/// A thousand datagrams wake the level no more than twice as often for two clients as for one, and no buffer that is lent
/// for a client comes back unused: the port is told of what waits for that client alone.
#[test]
fn two_clients_wake_the_level_twice_as_often_as_one_at_the_most() {
    let of_a_thousand = |shown: &Shown| shown.entries * 1000 / shown.datagrams;
    let (one, two) = (sends(To::One, 100), sends(To::Two, 100));
    for shown in [&one, &sends(To::OneByHalves, 100), &two] {
        assert_eq!(shown.chains, BTreeMap::from([(CHAIN, 100)]));
        assert!(of_a_thousand(shown) <= 2 * of_a_thousand(&one), "{shown:?}");
        assert_eq!(shown.unused, 0, "{shown:?}");
    }
    assert!(two.turns <= 2 * one.turns, "{two:?} for {one:?}");
}

/// As many clients as an image has, each sent to by its share: none is asked for its address again, for the network has a
/// place for each, and no buffer comes back unused.
#[test]
fn fifteen_clients_are_sent_to_and_nothing_is_lent_in_vain() {
    let shown = sends(To::All, 100);
    assert_eq!((shown.asked, shown.unused), (0, 0), "{shown:?}");
}
