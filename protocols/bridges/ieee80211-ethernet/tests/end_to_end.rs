//! A datagram's whole way: from a socket through the network's core, its port and the lanes to the
//! data engine and the model of a radio, and its answer back. Each side runs on its own waker
//! alone, as on two levels, so a wake that is lost ends the test.

use core::future::{Future, poll_fn};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_core_datapath::network::{BelowTheLevel, OnItsOwnHart, Stands};
use oer_protocols_ieee80211_core_datapath::plane::LinkRates;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Wake;

use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::{Interface, Lanes, Marks, RadioEnd as _};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow, InterfaceProtection, PhyRate,
    PortPools, RadioPort, RegulatedChannel, RxMeta, RxMetadata, Signal, StartPoll,
    Station as StationRole, StationReceive, SupportedChannel, TxPort as _,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, EngineData, EngineOfStation, FragmentContext, InterfacePolicy, NewLink, Part,
    PeerPlace, ReceivePolicy, ReceiveRule, Rest, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, PeerLink};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_contracts_ethernet::{
    Answer as FrameAnswer, Asked, CopyPlace, FramePort as _, FrameSource as _, Holding, Keep, Lent,
    LinkState, More, PortWakes as _, Priority, Slot, Taken, Way,
};
use oer_protocols_network_core::{
    Age, Arrival, Away, BlockStorage, CopyPlaces, Interface as Address, Ipv4, Mtu, NoTcp, Outcome,
    PrefixLength, Remote, claim, with_local_network,
};
use oer_protocols_network_runtime::{
    LongestTurn, MemoryPolicy, Opening, RoomOf, Sent, Service, SocketLanes, StopLane,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::ip::{Dscp, IpProtocol, Ipv4Fields, Ipv4Header};
use oer_protocols_radio_contracts_installation::Mint;

type Model<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The buffers that the engine lends at once.
const LENT: usize = 4;
type Engine<'r, 'id> = EngineOfStation<
    'r,
    'id,
    Model<'id>,
    OneRate,
    LENT,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
>;
type Station<'r, 'id> = Part<
    'r,
    'id,
    Model<'id>,
    StationRole,
    OneRate,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
>;
const UNITS: usize = 2;
const COPIES: usize = 2;
const LANE: usize = LENT + 1 + UNITS + COPIES + 1;
/// The lanes and their ends, of a network that copies into places `C`.
type Between<C, H> =
    Lanes<ModelRoom, ModelLent, C, 1, MSDU, LENT, UNITS, COPIES, LANE, AtomicWaker, AtomicWaker, H>;
type Radio<'p, C, H = OnItsOwnHart> = bridge::Radio<
    'p,
    ModelRoom,
    ModelLent,
    C,
    1,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    H,
>;
type Port<'p, C, H = OnItsOwnHart> = bridge::Port<
    'p,
    ModelRoom,
    ModelLent,
    C,
    1,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    H,
>;

/// A place of a network that is played by hand, by its name.
#[derive(Debug)]
struct Place(u8, [u8; 60]);

impl CopyPlace for Place {
    const OCTETS: usize = 60;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.1
    }
}

const SIZE: usize = 1500;
const BLOCKS: usize = 16;
type Net<'n, 'p, B> = Service<'n, B, SIZE, 2, 4, 4, 2, Port<'p, Away<'n, B, SIZE>>>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const PEER_IP: [u8; 4] = [192, 0, 2, 2];
const PORT: u16 = 5000;
const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const NOW: Instant = Instant::from_micros(1);

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

fn channel() -> Channel {
    Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()
}

/// What wakes the data's level for its network, as a composition joins the two.
struct Wakes<'a, 'p, C, H>(&'a mut Radio<'p, C, H>);

impl<C: CopyPlace, H: Stands> NetworkWake for Wakes<'_, '_, C, H> {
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

/// What a section is lent here.
type Section<'t, 'p, 'id, C, H> = Turn<'t, Model<'id>, (Radio<'p, C, H>, (), Controller, NoDraw)>;

/// What a section is lent, of `$radio` over `$port`.
macro_rules! turn {
    ($radio:expr, $port:expr) => {
        Section {
            port: &mut $port,
            network: &mut *$radio,
            events: &mut (),
            told: &mut Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())),
            draws: &mut NoDraw,
            now: NOW,
        }
    };
}

/// The station has its access point's link.
macro_rules! links {
    ($engine:expr, $radio:expr, $port:expr) => {{
        let Some(mut data) = $engine.interface::<Station<'_, '_>>() else {
            panic!("the data flows");
        };
        let PeerPlace::Free(place) = data.access_point() else {
            panic!("no link is there");
        };
        let mut turn = turn!($radio, $port);
        let _ = place.link(link(PeerQos::NonQos), Carrying::Carrying, &mut turn);
    }};
}

/// The access point's link ends.
macro_rules! unlinks {
    ($engine:expr, $radio:expr, $port:expr) => {{
        let Some(mut data) = $engine.interface::<Station<'_, '_>>() else {
            panic!("the data flows");
        };
        let PeerPlace::Linked(place) = data.access_point() else {
            panic!("the link is there");
        };
        let _ = place.unlink(&mut turn!($radio, $port));
    }};
}

/// The data's level works until nothing is left, and hears of what comes by `$cx`.
macro_rules! pass {
    ($engine:expr, $radio:expr, $port:expr, $cx:expr) => {{
        let mut owed = Rest::Event;
        loop {
            let came = Came::poll(&mut $port, &mut Wakes(&mut *$radio), $cx, NOW);
            if came.is_empty() && owed == Rest::Event {
                break;
            }
            let mut turn = turn!($radio, $port);
            owed = data::turn(&mut $engine, owed, came, &mut turn);
        }
    }};
}

/// The next round, whatever brings it: it takes the loans that came home, for which none is made.
macro_rules! next_round {
    ($engine:expr, $radio:expr, $port:expr) => {{
        let mut turn = turn!($radio, $port);
        let _ = $engine.received(&mut turn);
    }};
}

/// The link of a station to its access point, open.
fn link(qos: PeerQos) -> StationLink<ModelCaps> {
    StationLink {
        bss: BssData::unknown(),
        rates: LinkRates {
            peer: OneRate::peer().unwrap(),
            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
        },
        link: NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_access_point(
                    OwnAddress::new(address(OWN)),
                    Bssid::new(address(ACCESS_POINT)).unwrap(),
                    qos,
                ),
                retry: None,
                ht: None,
                windows: [None; 8],
                management: FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            first: SequenceNumber::ZERO,
        },
    }
}

/// The octets behind a data frame's MAC header and LLC/SNAP, and the EtherType. A frame of ours has
/// no QoS Control.
fn msdu(mpdu: &[u8]) -> (u16, &[u8]) {
    assert_eq!(mpdu[..2], [0x08, 0x01], "a data frame to the access point");
    assert_eq!(mpdu[24..30], [0xaa, 0xaa, 3, 0, 0, 0]);
    (u16::from_be_bytes([mpdu[30], mpdu[31]]), &mpdu[32..])
}

/// A data frame of the access point's, numbered `sequence`, with each of `msdus` in it.
fn from_the_air(sequence: u16, ether_type: u16, msdus: &[Vec<u8>]) -> Vec<u8> {
    let snap = |frame: &mut Vec<u8>| {
        frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend(ether_type.to_be_bytes());
    };
    let several = msdus.len() > 1;
    let mut frame = vec![if several { 0x88 } else { 0x08 }, 0x02, 0, 0];
    frame.extend(OWN);
    frame.extend(ACCESS_POINT);
    frame.extend(ACCESS_POINT);
    frame.extend((sequence << 4).to_le_bytes());
    if !several {
        snap(&mut frame);
        frame.extend(&msdus[0]);
        return frame;
    }
    // QoS Control: an A-MSDU is present.
    frame.extend([0x80, 0]);
    for (at, msdu) in msdus.iter().enumerate() {
        frame.extend(OWN);
        frame.extend(ACCESS_POINT);
        frame.extend((8 + msdu.len() as u16).to_be_bytes());
        snap(&mut frame);
        frame.extend(msdu);
        if at + 1 < msdus.len() {
            frame.resize(frame.len() + (14 + 8 + msdu.len()).wrapping_neg() % 4, 0);
        }
    }
    frame
}

/// The answer to an ARP request of ours.
fn arp_answer() -> Vec<u8> {
    let mut reply = vec![0, 1, 8, 0, 6, 4, 0, 2];
    reply.extend(ACCESS_POINT);
    reply.extend(PEER_IP);
    reply.extend(OWN);
    reply.extend(OUR_IP);
    reply
}

/// A datagram of the peer's to our socket, without a UDP checksum.
fn datagram(data: &[u8]) -> Vec<u8> {
    let length = 8 + data.len() as u16;
    let header = Ipv4Fields {
        services: Dscp::default().field(),
        total_length: 20 + length,
        identification: 1,
        time_to_live: 64,
        protocol: IpProtocol::UDP,
        source: Ipv4Address::new(PEER_IP),
        destination: Ipv4Address::new(OUR_IP),
    };
    let mut packet = header.to_bytes().to_vec();
    assert!(Checksum::new().with(&packet).verifies());
    for field in [7, PORT, length, 0] {
        packet.extend(field.to_be_bytes());
    }
    packet.extend(data);
    packet
}

/// `$act` over a station's engine whose data flows, over the model of a radio with an open gate and
/// no link yet, and the two ends of its network's lanes.
macro_rules! on_radio {
    (|$engine:ident, $radio:ident, $port:ident, $model:ident| $act:block) => {
        on_radio!(OnItsOwnHart, |$engine, $radio, $port, $model| $act)
    };
    ($stands:ty, |$engine:ident, $radio:ident, $port:ident, $model:ident| $act:block) => {{
        let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(channel()))
            .unwrap();
        let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
        let test = pin!(left_as_it_stands(
            async |mint: Mint<'_, PortPools<StationModel>>| {
                let install = mint.into_pools();
                let mut $model = Model::new(install.key, on);
                let mut cx = Context::from_waker(Waker::noop());
                let starting = $model.start(install.stopped, on, NOW);
                let Ok(StartPoll::Running(running)) = $model.poll_start(starting, &mut cx, NOW)
                else {
                    panic!("the model starts at once");
                };
                let mut slot = MaybeUninit::uninit();
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut $engine = Engine::place(
                    &mut slot,
                    (
                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                            section: 2,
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
                            rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                        },
                    ),
                    install.data,
                    install.gate,
                    &mut fragments,
                );
                let lanes: &mut Between<_, $stands> = Box::leak(Box::new(Lanes::new(
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                    AtomicWaker::new(),
                )));
                let places = Box::leak(Box::new((MaybeUninit::uninit(), MaybeUninit::uninit())));
                let ($radio, $port) = lanes.split(
                    Box::leak(Box::new(Marks::new())),
                    (&mut places.0, &mut places.1),
                    Interface::Station,
                );

                let EngineData::Rested(rested) = $engine.data() else {
                    panic!("the data rests");
                };
                let ((), _) = rested.flows(&running).interface::<Station<'_, '_>>().gate(
                    &mut turn!($radio, $model),
                    |gate, port| {
                        let GateNow::Shut(shut) = gate else {
                            panic!("the gate is shut");
                        };
                        let _open = shut.open(port, &running);
                    },
                );
                let Some(mut data) = $engine.interface::<Station<'_, '_>>() else {
                    panic!("the data flows");
                };
                let ReceiveRule::Off(off) = data.rule() else {
                    panic!("no rule is set");
                };
                off.set(
                    &StationReceive::OtherBssManagement,
                    InterfaceProtection::Open,
                    &mut $model,
                );

                $act
            }
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Future::poll(test, &mut cx).is_ready());
    }};
}

/// How the network's future lives.
#[derive(Clone, Copy, Debug)]
enum Runs {
    /// Once.
    Whole,
    /// Dropped at each of its waits, and begun again.
    Anew,
}

/// What the peer answers a datagram with.
#[derive(Clone, Copy, Debug)]
enum Answers {
    OneByOne,
    /// Several in one unit.
    Together,
    /// One by one, each over several buffers of the port's, which it joins and cannot lend.
    Joined,
}

/// What happens to the radio while buffers of it are on their way to the network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Meanwhile {
    Nothing,
    /// The station's link ends and comes again.
    Relinked,
    /// The network stops for good, and its port is taken down.
    Stopped,
    /// The network ends once all came, and runs again over the same port, whose radio goes on.
    Ended,
}

/// `COUNT` datagrams go from a socket to the peer, and as many come back.
fn exchange(runs: Runs, answers: Answers, meanwhile: Meanwhile) {
    const COUNT: u8 = 12;
    with_local_network(|right| {
        on_radio!(|engine, radio, port, model| {
            let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
            clock.advance_to(NOW);
            let free = model.buffers_free().get();
            let mut cx = Context::from_waker(Waker::noop());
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
            let room: &mut RoomOf<Net<'_, '_, _>> = Box::leak(Box::default());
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
            let mut lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
            let (radio_woken, radio_waker) = Woken::new();
            let mut linked = false;
            let mut heard = 0;
            let mut sequence = 0;
            let rounds = if meanwhile == Meanwhile::Ended { 3 } else { 1 };
            for round in 1..=rounds {
                let mut socket = service
                    .bind(PORT, Dscp::default(), group, lanes)
                    .ok()
                    .unwrap();

                {
                    let mut application = pin!(async {
                        let remote = Remote {
                            address: Ipv4Address::new(PEER_IP),
                            port: 7,
                        };
                        let mut sent = Vec::new();
                        for number in 0..COUNT {
                            let mut block = socket.reserve().await.unwrap();
                            block.fill(&[number; 100]).unwrap();
                            socket.credit().await.unwrap();
                            sent.push(socket.send(remote, block).ok().unwrap());
                            if number % 4 == 3 {
                                for mut one in sent.drain(..) {
                                    one.finished().await;
                                    assert_eq!(
                                        one.take().ok(),
                                        Some(Sent::Ended(Outcome::Accepted))
                                    );
                                }
                                for expected in number - 3..=number {
                                    let Ok(Arrival::Datagram(datagram)) = socket.receive().await
                                    else {
                                        panic!("an answer comes");
                                    };
                                    assert_eq!(datagram.block.octets(), [expected; 60]);
                                    drop(datagram.block);
                                }
                            }
                        }
                    });
                    let mut events = ();
                    {
                        let mut network = pin!(async {
                            match runs {
                                Runs::Whole => service.run(port, clock, &mut events).await,
                                Runs::Anew => {
                                    poll_fn(|cx| {
                                        pin!(service.run(port, clock, &mut events)).poll(cx)
                                    })
                                    .await;
                                }
                            }
                        });
                        let (network_woken, network_waker) = Woken::new();
                        let (used, waker) = Woken::new();
                        // How often it happens.
                        let mut again = 4;
                        let mut back = Vec::new();
                        let mut ended = false;
                        for _ in 0..10_000 {
                            if used.take() && !ended {
                                let mut cx = Context::from_waker(&waker);
                                ended = application.as_mut().poll(&mut cx).is_ready();
                            }
                            if network_woken.take() {
                                let mut cx = Context::from_waker(&network_waker);
                                assert!(network.as_mut().poll(&mut cx).is_pending());
                            }
                            if !radio_woken.take() {
                                if ended && !network_woken.0.load(Ordering::SeqCst) {
                                    break;
                                }
                                assert!(
                                    network_woken.0.load(Ordering::SeqCst)
                                        || used.0.load(Ordering::SeqCst)
                                        || !linked,
                                    "{runs:?}, {answers:?}: nobody was woken"
                                );
                                if !linked {
                                    // The network waits, its request raised, until its station has an
                                    // access point.
                                    linked = true;
                                    links!(engine, radio, model);
                                    radio_woken.0.store(true, Ordering::SeqCst);
                                }
                                continue;
                            }
                            let mut cx = Context::from_waker(&radio_waker);
                            pass!(engine, radio, model, &mut cx);
                            if model.buffers_free().get() < free && again > 0 {
                                again -= 1;
                                match meanwhile {
                                    Meanwhile::Nothing | Meanwhile::Ended => {}
                                    Meanwhile::Relinked => {
                                        unlinks!(engine, radio, model);
                                        links!(engine, radio, model);
                                        radio_woken.0.store(true, Ordering::SeqCst);
                                    }
                                    Meanwhile::Stopped => break,
                                }
                            }
                            // The peer hears what went, and answers.
                            let went: Vec<_> = model.published()[heard..]
                                .iter()
                                .map(|frame| frame.frames[0].clone())
                                .collect();
                            heard += went.len();
                            for mpdu in went {
                                let (ether_type, payload) = msdu(&mpdu);
                                if ether_type == 0x0806 {
                                    sequence += 1;
                                    let answer =
                                        from_the_air(sequence, ether_type, &[arp_answer()]);
                                    model.land(&answer, RxMeta::unavailable(channel()));
                                    continue;
                                }
                                let packet = Ipv4Header::parse(payload).unwrap();
                                back.push(datagram(&[packet.payload()[8]; 60]));
                                let units: Vec<_> = match answers {
                                    Answers::OneByOne | Answers::Joined => vec![back.split_off(0)],
                                    Answers::Together if back.len() == 4 => vec![back.split_off(0)],
                                    Answers::Together => vec![],
                                };
                                for msdus in units {
                                    sequence += 1;
                                    let unit = from_the_air(sequence, ether_type, &msdus);
                                    let meta = RxMeta::unavailable(channel());
                                    match answers {
                                        Answers::Joined => {
                                            model.keep_joined();
                                            model.land_joined(&unit, meta);
                                        }
                                        Answers::OneByOne | Answers::Together => {
                                            model.land(&unit, meta)
                                        }
                                    }
                                }
                            }
                        }
                        if meanwhile != Meanwhile::Stopped {
                            assert!(ended, "{runs:?}, {answers:?}: it took too long");
                        }
                    }
                }
                if round == rounds {
                    break;
                }
                drop(socket);
                let had = service.pool().held(copies);
                assert_ne!(had, 0, "the port has its places");
                service.end();
                // The applications have nothing, whatever the port has.
                assert!(pin!(service.rests()).poll(&mut cx).is_ready());
                assert_eq!(service.pool().held(copies), had);
                lanes = service.take_lanes().unwrap();
            }
            if meanwhile == Meanwhile::Stopped {
                assert!(model.buffers_free().get() < free);
                {
                    let mut recall = pin!(service.recall(port));
                    assert!(recall.as_mut().poll(&mut cx).is_pending());
                    assert!(radio_woken.take(), "the radio hears of its buffers");
                    pass!(engine, radio, model, &mut cx);
                    assert!(
                        recall.as_mut().poll(&mut cx).is_ready(),
                        "the radio gave the places back"
                    );
                }
                service.end();
                assert_eq!(service.pool().held(copies), 0);
            }
            assert_eq!(model.buffers_free().get(), free);
            next_round!(engine, radio, model);
            assert_eq!(model.places_held(), 0);
        });
    });
}

#[test]
fn a_datagram_goes_to_the_air_and_its_answer_comes_back() {
    for answers in [Answers::OneByOne, Answers::Together, Answers::Joined] {
        exchange(Runs::Whole, answers, Meanwhile::Nothing);
    }
}

/// Whatever the network was doing, no buffer and no frame is in the future that is dropped.
#[test]
fn a_network_that_is_dropped_at_each_wait_loses_nothing() {
    for answers in [Answers::OneByOne, Answers::Together, Answers::Joined] {
        exchange(Runs::Anew, answers, Meanwhile::Nothing);
    }
}

/// What was lent for a link that ended is written for no other, and what waited goes over the next.
#[test]
fn a_link_that_ends_while_its_buffers_are_out_loses_nothing() {
    for runs in [Runs::Whole, Runs::Anew] {
        exchange(runs, Answers::OneByOne, Meanwhile::Relinked);
    }
}

/// A network that ended leaves its port the places to copy into, and the next run over the same
/// live port copies as the first did.
#[test]
fn the_next_run_over_the_same_port_copies_as_the_first() {
    for runs in [Runs::Whole, Runs::Anew] {
        exchange(runs, Answers::Joined, Meanwhile::Ended);
    }
}

#[test]
fn a_network_that_stopped_gives_the_buffers_back() {
    exchange(Runs::Whole, Answers::OneByOne, Meanwhile::Stopped);
}

/// The next turn of a network's that is played by hand, as its port registers it.
fn look<H: Stands>(port: &mut Port<'_, Place, H>) -> Poll<()> {
    port.register(&mut Context::from_waker(Waker::noop()))
}

/// What a lent buffer gets: one octet of payload to everybody, and nothing waits behind it.
fn write(_: Asked, slot: &mut Slot<'_>) -> FrameAnswer {
    let octets = slot.octets();
    octets[..14].copy_from_slice(&[255, 255, 255, 255, 255, 255, 2, 0, 0, 0, 0, 1, 8, 0]);
    octets[14] = 7;
    FrameAnswer::Written {
        frame: slot.filled(15).unwrap(),
        more: More::NONE,
    }
}

/// The first octet of the next frame and how it is held; the reader keeps it if it can.
fn take<H: Stands>(
    port: &mut Port<'_, Place, H>,
) -> Option<(u8, Holding, Taken<bridge::Kept<ModelLent, 1>, Place>)> {
    let mut seen = None;
    let taken = port.take_frame(|frame, holding| {
        seen = Some((frame.payload[0], holding));
        Keep::Keep
    });
    let (octet, holding) = seen?;
    Some((octet, holding, taken))
}

/// A buffer that lay in the lane as its link ended gets no frame: the link that came since has its
/// own.
#[test]
fn a_buffer_of_a_link_that_ended_gets_no_frame() {
    on_radio!(|engine, radio, port, model| {
        let free = model.buffers_free().get();
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        for ended in [false, true] {
            assert!(matches!(
                port.raise(Eui48::BROADCAST, Priority::BEST_EFFORT),
                Way::Raised(_)
            ));
            pass!(engine, radio, model, &mut cx);
            assert_eq!(model.buffers_free().get(), free - 1, "one is lent");
            if ended {
                unlinks!(engine, radio, model);
                links!(engine, radio, model);
                // The network reads both changes with the buffer still in its port.
                for _ in 0..2 {
                    assert!(look(port).is_ready());
                    pass!(engine, radio, model, &mut cx);
                }
                assert_eq!(port.link().state, LinkState::Up);
            }
            let lent = port.lend(write);
            assert_eq!(lent, if ended { Lent::None } else { Lent::One });
            port.flush();
            pass!(engine, radio, model, &mut cx);
            assert_eq!(model.buffers_free().get(), free);
            assert_eq!(model.published().len(), 1);
        }
    });
}

/// A frame alone, the air free: one buffer is lent for it, and it goes in the section that hears of its
/// answer. Nothing waits for a second frame, and the radio hears of nothing before the network tells.
#[test]
fn a_frame_alone_goes_in_the_section_that_hears_of_it() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        pass!(engine, radio, model, &mut cx);
        let _way = port.raise(Eui48::BROADCAST, Priority::BEST_EFFORT);
        pass!(engine, radio, model, &mut cx);
        assert_eq!(port.lend(write), Lent::One);
        assert_eq!(port.lend(write), Lent::None, "one was lent for it");
        assert!(model.published().is_empty());
        port.flush();
        let came = Came::poll(&mut model, &mut Wakes(&mut *radio), &mut cx, NOW);
        assert!(!came.is_empty());
        let _ = data::turn(&mut engine, Rest::Event, came, &mut turn!(radio, model));
        assert_eq!(model.published().len(), 1);
    });
}

/// The network says "more" over a link that has just ended, and reads neither its end nor the link
/// that begins. The engine takes the word for the new link and lends for it: that buffer is no
/// link's that the network knows, and comes back.
#[test]
fn a_buffer_for_a_link_that_the_network_has_not_read_comes_back() {
    on_radio!(|engine, radio, port, model| {
        let free = model.buffers_free().get();
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        let _way = port.raise(Eui48::BROADCAST, Priority::BEST_EFFORT);
        pass!(engine, radio, model, &mut cx);
        assert!(look(port).is_ready(), "the buffer is the port's");
        unlinks!(engine, radio, model);
        let lent = port.lend(|asked, slot| match write(asked, slot) {
            FrameAnswer::Written { frame, .. } => FrameAnswer::Written {
                frame,
                more: More::of(1),
            },
            unused @ FrameAnswer::Unused => unused,
        });
        assert_eq!(lent, Lent::One);
        port.flush();
        links!(engine, radio, model);
        assert_eq!(model.buffers_free().get(), free - 1, "one for the new link");
        for _ in 0..2 {
            assert_eq!(port.lend(write), Lent::None);
            pass!(engine, radio, model, &mut cx);
        }
        assert_eq!(model.buffers_free().get(), free);
        assert!(model.published().is_empty(), "nothing goes over either");
        // What waits is raised for the link that is there now.
        assert!(look(port).is_ready());
        let _way = port.raise(Eui48::BROADCAST, Priority::BEST_EFFORT);
        pass!(engine, radio, model, &mut cx);
        assert_eq!(port.lend(write), Lent::One);
        port.flush();
        pass!(engine, radio, model, &mut cx);
        assert_eq!(model.published().len(), 1);
    });
}

/// Four units come where two have a cell. The network keeps what it reads, so none comes home. The
/// radio hears of the cells once, as the network has read all there was, and one round brings both
/// that waited.
#[test]
fn a_lane_that_was_read_wakes_a_radio_whose_units_wait() {
    on_radio!(|engine, radio, port, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        links!(engine, radio, model);
        // It reads of the link, and says so.
        assert!(take(port).is_none());
        for number in 1..=4_u8 {
            let unit = from_the_air(number.into(), 0x0806, &[vec![number; 40]]);
            model.land(&unit, RxMeta::unavailable(channel()));
        }
        pass!(engine, radio, model, &mut cx);
        woken.take();
        let first = take(port).unwrap();
        assert!(matches!(first, (1, Holding::Lendable, Taken::Kept(_))));
        let second = take(port).unwrap();
        assert!(!woken.take(), "the network reads on");
        assert!(take(port).is_none());
        assert!(woken.take(), "it has read all there was");
        pass!(engine, radio, model, &mut cx);
        let rest = [take(port).unwrap(), take(port).unwrap()];
        assert_eq!([second.0, rest[0].0, rest[1].0], [2, 3, 4]);
        // Nothing waits any more: the cells that are freed wake nobody.
        woken.take();
        assert!(take(port).is_none());
        assert!(!woken.take());
        assert_eq!(model.places_held(), 4);
    });
}

/// The network below the level reads a part and stands. The places that it gives meanwhile wake nobody, for the units
/// that wait are to have cells; as it reads the rest the level is told, and one pass brings all that waited, a part of
/// it copied.
#[test]
fn a_network_that_takes_a_part_and_stands_leaves_nobody_asleep() {
    on_radio!(BelowTheLevel, |engine, radio, port, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        links!(engine, radio, model);
        assert!(take(port).is_none());
        for number in 1..=5_u8 {
            let unit = from_the_air(number.into(), 0x0806, &[vec![number; 40]]);
            model.land(&unit, RxMeta::unavailable(channel()));
        }
        pass!(engine, radio, model, &mut cx);
        woken.take();
        assert_eq!(take(port).map(|(octet, ..)| octet), Some(1));
        assert_eq!(give(port, &[1]), [1]);
        assert!(!woken.take(), "nobody asked for a place alone");
        assert_eq!(take(port).map(|(octet, ..)| octet), Some(2));
        assert!(take(port).is_none());
        assert!(woken.take(), "it has read all there was");
        pass!(engine, radio, model, &mut cx);
        let lent = [take(port), take(port)].map(|taken| taken.map(|(octet, ..)| octet));
        assert_eq!(lent, [Some(3), Some(4)]);
        assert_eq!(copied(port).1, [5; 40]);
    });
}

/// The engine is told what was read: a buffer is lent on behind every unit that came before it,
/// and before none that came later.
#[test]
fn a_buffer_keeps_its_place_among_the_units() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        for (number, first) in [(1, "the unit"), (2, "the buffer")] {
            let unit = from_the_air(number, 0x0806, &[vec![1; 40]]);
            if first == "the unit" {
                model.land(&unit, RxMeta::unavailable(channel()));
                pass!(engine, radio, model, &mut cx);
            }
            let _way = port.raise(Eui48::BROADCAST, Priority::BEST_EFFORT);
            pass!(engine, radio, model, &mut cx);
            if first == "the unit" {
                assert_eq!(port.lend(write), Lent::None);
                assert!(look(port).is_ready(), "a unit is there");
                assert!(take(port).is_some());
                assert_eq!(port.lend(write), Lent::One);
            } else {
                model.land(&unit, RxMeta::unavailable(channel()));
                pass!(engine, radio, model, &mut cx);
                assert!(take(port).is_some());
                assert!(look(port).is_ready(), "a buffer is there");
                assert_eq!(port.lend(write), Lent::One);
            }
            assert!(look(port).is_pending());
            port.flush();
            pass!(engine, radio, model, &mut cx);
        }
        assert_eq!(model.published().len(), 2);
    });
}

/// The MSDUs of an A-MSDU are shown one after another, each to copy, and the unit goes home behind
/// the last.
#[test]
fn a_unit_of_several_goes_home_behind_its_last() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        let unit = from_the_air(1, 0x0806, &[vec![1; 40], vec![2; 41], vec![3; 42]]);
        model.land(&unit, RxMeta::unavailable(channel()));
        pass!(engine, radio, model, &mut cx);
        for number in 1..=3 {
            assert_eq!(model.places_held(), 1);
            let shown = take(port).unwrap();
            assert!(matches!(shown, (_, Holding::Copied(_), Taken::Read)));
            assert_eq!(shown.0, number);
            pass!(engine, radio, model, &mut cx);
        }
        next_round!(engine, radio, model);
        assert_eq!(model.places_held(), 0);
        assert!(take(port).is_none());
    });
}

/// Give the radio places `names`, as many as the port asks for: those that it took.
fn give<H: Stands>(port: &mut Port<'_, Place, H>, names: &[u8]) -> Vec<u8> {
    let mut left = names.iter();
    let mut given = Vec::new();
    port.take_places(|| {
        let name = *left.next()?;
        given.push(name);
        Some(Place(name, [0; 60]))
    });
    given
}

/// The next frame that was copied: which place it lies in, and its octets.
fn copied<H: Stands>(port: &mut Port<'_, Place, H>) -> (u8, Vec<u8>) {
    match port.take_frame(|_, _| panic!("it was copied")) {
        Taken::Copied(frame) => {
            assert_eq!(frame.source, Eui48::new(ACCESS_POINT));
            assert_eq!(frame.ether_type.octets(), [8, 6]);
            (
                frame.place.0,
                frame.place.1[..frame.length.octets()].to_vec(),
            )
        }
        other => panic!("{other:?}"),
    }
}

/// Lands a unit of `octets` that the port cannot lend.
macro_rules! lands_joined {
    ($model:expr, $sequence:expr, $octets:expr) => {
        $model.keep_joined();
        $model.land_joined(
            &from_the_air($sequence, 0x0806, &[$octets]),
            RxMeta::unavailable(channel()),
        )
    };
}

/// What cannot be lent is written in the network's own memory, in its order among what is lent. One
/// that is too long for it is dropped and counted, and its place stays.
#[test]
fn a_unit_that_cannot_be_lent_is_copied_in_its_order() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        assert_eq!(
            give(port, &[1, 2, 3]),
            [1, 2],
            "as many as it has cells for"
        );
        lands_joined!(model, 1, vec![9; 61]);
        lands_joined!(model, 2, vec![10; 50]);
        let lent = from_the_air(3, 0x0806, &[vec![11; 40]]);
        model.land(&lent, RxMeta::unavailable(channel()));
        lands_joined!(model, 4, vec![12; 60]);
        pass!(engine, radio, model, &mut cx);
        let (first, octets) = copied(port);
        assert_eq!(octets, [10; 50]);
        assert!(matches!(take(port), Some((11, Holding::Lendable, _))));
        let (second, octets) = copied(port);
        assert_eq!(octets, [12; 60]);
        assert_eq!(first + second, 3, "each in a place of its own");
        let counted = radio.counted();
        assert_eq!((counted.copied, counted.too_long), (2, 1));
        assert_eq!(radio.counted(), bridge::Counted::default());
        assert_eq!(give(port, &[4, 5, 6]), [4, 5]);
    });
}

/// The network stops for good with one place empty at the radio and a frame on its way in the
/// other: both come home, and it is ready at once from then on.
#[test]
fn a_stopped_network_gets_its_places_back() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        assert_eq!(give(port, &[1, 2]), [1, 2]);
        lands_joined!(model, 1, vec![9; 50]);
        pass!(engine, radio, model, &mut cx);
        let mut home = Vec::new();
        let ended = port.poll_home(&mut cx, |place: Place| home.push(place.0));
        assert!(ended.is_pending());
        assert_eq!(home.len(), 1, "the one that was written");
        assert_eq!(give(port, &[3]), [], "the radio gets none any more");
        pass!(engine, radio, model, &mut cx);
        let ended = port.poll_home(&mut cx, |place: Place| home.push(place.0));
        assert!(ended.is_ready());
        home.sort_unstable();
        assert_eq!(home, [1, 2]);
        assert!(
            port.poll_home(&mut cx, |_| panic!("none is out"))
                .is_ready()
        );
    });
}

/// The network stops with a unit of several read in part, which lies in its cell yet: it goes home with its
/// cell, and the unit behind it goes home too, not one twice and the other never.
#[test]
fn a_network_that_stops_within_a_unit_sends_it_home() {
    on_radio!(|engine, radio, port, model| {
        let mut cx = Context::from_waker(Waker::noop());
        links!(engine, radio, model);
        let unit = from_the_air(1, 0x0806, &[vec![1; 40], vec![2; 41]]);
        model.land(&unit, RxMeta::unavailable(channel()));
        pass!(engine, radio, model, &mut cx);
        assert_eq!(take(port).map(|shown| shown.0), Some(1));
        let behind = from_the_air(2, 0x0806, &[vec![3; 40], vec![4; 41]]);
        model.land(&behind, RxMeta::unavailable(channel()));
        pass!(engine, radio, model, &mut cx);
        let ended = port.poll_home(&mut cx, |_| panic!("no place is out"));
        assert!(ended.is_ready());
        next_round!(engine, radio, model);
        assert_eq!(model.places_held(), 0, "each went home once");
    });
}

/// The radio is taken down first: the network's next turns bring every place home, so its own end
/// waits for nothing.
#[test]
fn a_radio_that_is_taken_down_gives_the_places_back() {
    on_radio!(|engine, radio, port, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        assert_eq!(give(port, &[1, 2]), [1, 2]);
        pass!(engine, radio, model, &mut cx);
        woken.take();
        assert!(radio.poll_end_copies(&mut cx).is_pending());
        assert!(
            look(port).is_pending(),
            "the word is read, and asks for no turn"
        );
        assert!(woken.take(), "the radio hears that it was");
        assert!(radio.poll_end_copies(&mut cx).is_ready());
        assert!(look(port).is_ready());
        let mut home = Vec::new();
        for _ in 0..2 {
            let Taken::Returned(place) = port.take_frame(|_, _| Keep::Drop) else {
                panic!("a place came home");
            };
            home.push(place.0);
        }
        home.sort_unstable();
        assert_eq!(home, [1, 2]);
        assert_eq!(give(port, &[3]), []);
        assert!(
            port.poll_home(&mut cx, |_| panic!("none is out"))
                .is_ready()
        );
    });
}

/// A unit that is copied at once or never finds no place and is refused, which the engine counts by
/// itself; a place that comes wakes the radio only for what waits.
#[test]
fn a_place_that_comes_wakes_a_radio_whose_unit_found_none() {
    on_radio!(|engine, radio, port, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        links!(engine, radio, model);
        assert!(look(port).is_ready());
        for number in 1..=3_u8 {
            let unit = from_the_air(number.into(), 0x0806, &[vec![number; 40]]);
            model.land(&unit, RxMeta::unavailable(channel()));
        }
        // Two are lent, and the third waits for a cell or a place.
        pass!(engine, radio, model, &mut cx);
        woken.take();
        assert_eq!(give(port, &[1]), [1]);
        assert!(woken.take());
        pass!(engine, radio, model, &mut cx);
        assert!(take(port).is_some() && take(port).is_some());
        assert_eq!(copied(port).1, [3; 40]);
        // Nothing was asked in vain since: another place wakes nobody.
        woken.take();
        assert_eq!(give(port, &[2, 3]), [2, 3]);
        pass!(engine, radio, model, &mut cx);
        lands_joined!(model, 4, vec![4; 40]);
        pass!(engine, radio, model, &mut cx);
        assert_eq!(copied(port).1, [4; 40]);
    });
}

/// Below the level too a unit that cannot be lent is woken by the place alone, though every cell is free.
#[test]
fn a_unit_that_waits_for_a_place_alone_is_woken_by_it() {
    on_radio!(BelowTheLevel, |engine, radio, port, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        links!(engine, radio, model);
        assert!(take(port).is_none());
        lands_joined!(model, 1, vec![1; 40]);
        pass!(engine, radio, model, &mut cx);
        assert!(take(port).is_none(), "it has no place yet");
        woken.take();
        assert_eq!(give(port, &[1]), [1]);
        assert!(woken.take());
        pass!(engine, radio, model, &mut cx);
        assert_eq!(copied(port).1, [1; 40]);
    });
}

/// What the radio copied since it has its places, and how much of it the network read.
#[derive(Clone, Copy, Debug)]
enum Midway {
    /// One frame is written and unread, and the other place lies empty at the radio.
    Written,
    /// Of an A-MSDU of two the second is longer than a place: the first is written, and its place stays.
    HalfRefused,
    /// An A-MSDU of three finds two places: both are written, and the third MSDU waits.
    InPart,
    /// The network read a frame, and its block is home, or the port's again.
    Read,
}

/// Whatever became of the frames that were copied, a pool whose port is taken down has every block: no place is
/// let go on its way.
#[test]
fn a_pool_has_every_block_behind_a_recall() {
    for midway in [
        Midway::Written,
        Midway::HalfRefused,
        Midway::InPart,
        Midway::Read,
    ] {
        with_local_network(|right| {
            on_radio!(|engine, radio, port, model| {
                let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
                clock.advance_to(NOW);
                let mut cx = Context::from_waker(Waker::noop());
                let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
                let (pool, brand) = claim(right, memory);
                let (pool, [copies]) = pool.groups([COPIES]);
                let address = Ipv4::new(
                    Ipv4Address::new(OUR_IP),
                    PrefixLength::constant::<24>(),
                    None,
                );
                let interface = Address::new(
                    Eui48::new(OWN),
                    address.unwrap(),
                    Mtu::ETHERNET,
                    Age::new(Duration::from_secs(60)).unwrap(),
                );
                let pool = pool.plain();
                let (_stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
                let room: &mut RoomOf<Net<'_, '_, _>> = Box::leak(Box::default());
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
                macro_rules! network_turns {
                    () => {{
                        let mut events = ();
                        let run = pin!(service.run(port, clock, &mut events));
                        assert!(run.poll(&mut cx).is_pending());
                    }};
                }
                links!(engine, radio, model);
                network_turns!();
                pass!(engine, radio, model, &mut cx);
                assert_eq!(service.pool().at_port(), COPIES, "the port has its places");

                let msdus = match midway {
                    Midway::Written | Midway::Read => vec![vec![9; 50]],
                    Midway::HalfRefused => vec![vec![9; 50], vec![9; SIZE + 1]],
                    Midway::InPart => vec![vec![9; 50]; COPIES + 1],
                };
                let unit = from_the_air(1, 0x0806, &msdus);
                model.keep_joined();
                model.land_joined(&unit, RxMeta::unavailable(channel()));
                pass!(engine, radio, model, &mut cx);
                let counted = radio.counted();
                assert_eq!(
                    (counted.copied, counted.too_long),
                    match midway {
                        Midway::Written | Midway::Read => (1, 0),
                        Midway::HalfRefused => (1, 1),
                        Midway::InPart => (2, 0),
                    },
                    "{midway:?}"
                );
                if let Midway::Read = midway {
                    network_turns!();
                }

                {
                    let mut recall = pin!(service.recall(port));
                    // Both places of the last are on their way up, and the radio has none to give back.
                    if !matches!(midway, Midway::InPart) {
                        assert!(recall.as_mut().poll(&mut cx).is_pending(), "{midway:?}");
                        pass!(engine, radio, model, &mut cx);
                    }
                    assert!(recall.as_mut().poll(&mut cx).is_ready(), "{midway:?}");
                }
                let pool = service.pool();
                assert_eq!((pool.at_port(), pool.outstanding()), (0, 0), "{midway:?}");
                assert_eq!(pool.free(), BLOCKS, "{midway:?}");
            });
        });
    }
}
