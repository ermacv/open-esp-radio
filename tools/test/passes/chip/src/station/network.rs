//! The cases of a station on one hart: a program with a socket, the network's service, the bridge, the engine of a
//! station and the chip's port, whole.
//!
//! **The order is one hart's.** The radio's level lies above the network and is due as something wakes it: the MAC's
//! interrupt, or the network's end of the bridge. The network calls its port through [`Cut`], which runs the level
//! behind each call that made it due, in the middle of the network's turn, as the hart's software line would. What the
//! entry of the level costs is the executor's and not in it. The network's service runs as something woke it, and its
//! program behind it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::future::{Future, pending};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};

use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_power::Dbm;
use oer_protocols_bridges_ieee80211_ethernet::{
    Interface as Between, Lanes, Marks, Port, Radio, RadioEnd as _,
};
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, GateNow, InterfaceProtection, InterfaceRights, LinkMetric, PhyRate,
    ReceiveRule as Rule, Running, RxMetadata, Signal, Station, StationReceive, SupportedFilter,
    TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, EngineData, EngineOfStation, FragmentContext, InterfacePolicy, Lending, NamePlace,
    NewLink, OneShare, Part, PeerPlace, ReceivePolicy, ReceiveRule, Rest, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::BelowTheLevel;
use oer_protocols_ieee80211_core_datapath::plane::{BssData, HtLimits, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate, PpduBandwidth};
use oer_protocols_ieee80211_wire::qos::{Tid, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, EthernetFrame, EthernetFrameView, FramePort, FrameSource, Holding,
    Keep, Lent, LinkSnapshot, PortWakes, Priority, Slot, Taken, Way as Raises,
};
use oer_protocols_network_core::{
    Age, Arrival, Away, BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions,
    ConnectionStorage, CopyPlaces, Group, Interface, Ipv4, KeepAlive, Mtu, NetworkClaim,
    PrefixLength, Remote, Secret, TcpTerms, with_local_network,
};
use oer_protocols_network_runtime::{
    Birth, Born, Datagrams, LendingLanes, LendingSocket, Listen, LongestTurn, MemoryPolicy,
    Opening, Plan, Received, RoomOf, SeatStorage, Service, Share, Sizes, Socket, SocketLanes,
    StopLane, Waiting, WithTcp, born,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::ip::{DsField, Dscp, IpProtocol, Ipv4Fields};
use oer_protocols_network_wire::transport::Ports;
use oer_protocols_network_wire::udp_frame::{UDP_FRAME_HEADERS, UdpFrameTemplate};

use crate::cases::{MSDU, PEERS};
use crate::numbers::{
    ACCESS_POINT, AGREEMENTS, BUFFERS, CHAIN, COPIES, GROUPS, LENT, STAGING, STATION, UNITS, WINDOW,
};
use crate::port::{ChipPort, MPDU, PortLent, PortRoom};
use crate::says::{airs, asked, cases, interrupts, lands, mark, over};

const SIZE: usize = 1500;
/// The station image's: a socket's datagrams, those of them whose blocks it holds ready, and its commands.
const DATAGRAMS: usize = 2 * CHAIN;
const AHEAD: usize = DATAGRAMS / 8 * 3;
const CREDITS: usize = DATAGRAMS - AHEAD;
const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const PEER_IP: [u8; 4] = [192, 0, 2, 2];
const SERVED: u16 = 7;
/// The octets of a datagram that fills an Ethernet's packet.
const WHOLE: usize = 1472;
/// The goes before the count begins, and those that are counted.
const WARM: u16 = 24;
const COUNTED: u16 = 16;

/// The plan of the station's image.
struct Shape;
impl Plan<1> for Shape {
    const SEATS: [Share; 1] = [Share::new(32, 32, 8).unwrap()];
    const WAITING: Waiting = Waiting::new(1, 1).unwrap();
    const DATAGRAMS: usize = DATAGRAMS + CHAIN + COPIES;
}
const NONE: Dscp = Dscp::new(0).unwrap();
impl Birth<1> for Shape {
    const LISTEN: Listen = Listen {
        port: SERVED,
        waiting: 1,
        options: ConnectionOptions {
            dscp: NONE,
            coalesce: Coalesce::Never,
            user_timeout: Duration::from_secs(60),
            closed_window: ClosedWindow::Forever,
            keep_alive: KeepAlive::Never,
        },
    };
    const SOCKET: Datagrams = Datagrams {
        port: SERVED,
        dscp: NONE,
    };
}

type Storage<'t, B> = ConnectionStorage<
    't,
    't,
    B,
    SIZE,
    { Shape::PLACES },
    { Shape::GIVEN },
    { Shape::WINDOW },
    { Shape::SEGMENTS },
    2,
    1,
>;
type Net<'t, B, P> = Service<'t, B, SIZE, 1, CREDITS, DATAGRAMS, 4, P, WithTcp>;
type Udp<'t, B> = Socket<'t, 't, B, SIZE, DATAGRAMS, CREDITS>;

type NetLanes<'t, B> = Lanes<
    PortRoom,
    PortLent,
    Away<'t, B, SIZE>,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    BelowTheLevel,
>;
type NetRadio<'t, B> = Radio<
    't,
    PortRoom,
    PortLent,
    Away<'t, B, SIZE>,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    BelowTheLevel,
>;
type NetPort<'t, B> = Port<
    't,
    PortRoom,
    PortLent,
    Away<'t, B, SIZE>,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    BelowTheLevel,
>;
type Engine<'r, 'p, 'id> = EngineOfStation<
    'r,
    'id,
    ChipPort<'p, 'id>,
    OneRate,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
>;
type OfStation<'r, 'p, 'id> =
    Part<'r, 'id, ChipPort<'p, 'id>, Station, OneRate, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>;
type Section<'t, 'p, 'id, 'n, B> =
    Turn<'t, ChipPort<'p, 'id>, (NetRadio<'n, B>, (), Controller, NoDraw)>;

/// The radio's level is due.
static DUE: AtomicBool = AtomicBool::new(false);

/// The socket of the program: a datagram comes to it in a block, or is lent where it lies.
enum Program<'t, B, H> {
    InBlocks(Udp<'t, B>),
    Lent(LendingSocket<'t, 't, B, SIZE, DATAGRAMS, CREDITS, H>),
}

impl<'t, B: Brand, H: EthernetFrame> Program<'t, B, H> {
    /// What it sends by.
    fn socket(&mut self) -> &mut Udp<'t, B> {
        match self {
            Self::InBlocks(socket) => socket,
            Self::Lent(socket) => socket.socket(),
        }
    }

    /// Read the next datagram, look how long it is, and let it go; none where none came.
    fn reads(&mut self) -> Option<usize> {
        match self {
            Self::InBlocks(socket) => socket.try_receive().map(|arrival| match arrival {
                Arrival::Datagram(datagram) => datagram.block.octets().len(),
                Arrival::Undelivered(_) => panic!("each of ours arrived"),
            }),
            Self::Lent(socket) => socket.try_receive().map(|received| match received {
                Received::Lent(mut lent) => lent.data().map_or(0, <[u8]>::len),
                Received::Copied(_) | Received::Undelivered(_) => panic!("each is lent"),
            }),
        }
    }
}

/// What wakes the radio's level.
struct OfRadio;
impl QueueNotify for OfRadio {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        mark(4);
        DUE.store(true, Ordering::SeqCst);
    }
}

/// What wakes the network's task.
struct OfNetwork(AtomicWaker);
impl QueueNotify for OfNetwork {
    fn register(&self, cx: &mut Context<'_>) {
        QueueNotify::register(&self.0, cx);
    }
    fn notify(&self) {
        mark(5);
        QueueNotify::notify(&self.0);
    }
}

/// The network's port, whose calls the radio's level cuts into.
struct Cut<'a, P, L> {
    port: P,
    level: &'a RefCell<L>,
    /// Frames that land behind the first that the network takes.
    meanwhile: &'a RefCell<Vec<Vec<u8>>>,
}

/// The level runs, if it is due, whoever has the hart.
fn runs<L: FnMut()>(level: &RefCell<L>) {
    if DUE.swap(false, Ordering::SeqCst) {
        (level.borrow_mut())();
    }
}

/// `frames` land, and the MAC tells of them once.
fn arrive(frames: &[Vec<u8>]) {
    for frame in frames {
        lands(frame);
    }
    interrupts();
    DUE.store(true, Ordering::SeqCst);
}

impl<P, L: FnMut()> Cut<'_, P, L> {
    fn cut(&self) {
        if DUE.load(Ordering::SeqCst) {
            mark(7);
            runs(self.level);
            mark(6);
        }
    }
}

impl<P: FramePort, L: FnMut()> FramePort for Cut<'_, P, L> {
    fn priority(dscp: Dscp) -> Priority {
        P::priority(dscp)
    }
    fn sleeps(&self, station: Eui48) -> Duration {
        self.port.sleeps(station)
    }
    fn raise(&mut self, destination: Eui48, priority: Priority) -> Raises {
        let way = self.port.raise(destination, priority);
        self.cut();
        way
    }
    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let lent = self.port.lend(write);
        self.cut();
        lent
    }
    fn flush(&mut self) {
        self.port.flush();
        self.cut();
    }
}

impl<P: PortWakes, L: FnMut()> PortWakes for Cut<'_, P, L> {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let came = self.port.register(cx);
        self.cut();
        came
    }
}

impl<P: FrameSource, L: FnMut()> FrameSource for Cut<'_, P, L> {
    const BRINGER: Bringer = P::BRINGER;
    type Held = P::Held;
    type CopyPlace = P::CopyPlace;
    fn take_places(&mut self, places: impl FnMut() -> Option<P::CopyPlace>) {
        self.port.take_places(places);
        self.cut();
    }
    fn poll_home(&mut self, cx: &mut Context<'_>, home: impl FnMut(P::CopyPlace)) -> Poll<()> {
        self.port.poll_home(cx, home)
    }
    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<P::Held, P::CopyPlace> {
        let taken = self.port.take_frame(read);
        let meanwhile = self.meanwhile.take();
        if !meanwhile.is_empty() {
            arrive(&meanwhile);
        }
        self.cut();
        taken
    }
    fn link(&self) -> LinkSnapshot {
        self.port.link()
    }
}

/// What wakes the radio's level for its network, as a composition joins the two.
struct Wakes<'a, 't, B>(&'a mut NetRadio<'t, B>);

impl<'t, B: Brand + 't> NetworkWake for Wakes<'_, 't, B> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |polled: Poll<()>| match polled {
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

/// A controller that hears nothing here.
struct Controller(Desk);
impl<'id, L: AsRef<[u8]>, M: RxMetadata> Told<'id, L, M, PEERS> for Controller {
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

/// The time of the network, which stands.
struct Still;
impl Clock for Still {
    fn now(&self) -> Instant {
        Instant::from_micros(1_000_000)
    }
}
impl Timer for Still {
    fn wait_until(&self, _: Instant) -> impl Future<Output = ()> {
        pending()
    }
}

/// Whether a task was woken.
struct Flag(AtomicBool);
impl alloc::task::Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The units that one interrupt tells of, at the most.
const TOLD: usize = 8;

/// What one go of a case is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    /// So many datagrams of the access point's, which one interrupt tells of, until a program read them.
    Received(u16),
    /// As many, and as many again that land as the network takes the first of them.
    Meanwhile(u16),
    /// So many datagrams, [`TOLD`] an interrupt, that all land before the network has its turn, and more than there
    /// are places: until a program read them.
    Behind(u16),
    /// As [`Way::Received`], and the program reads each where the radio put it.
    Lent(u16),
    /// So many datagrams that a program gives at once, until the air has ended each of them.
    Sent(u16),
}

fn address(octets: [u8; 6]) -> IndividualAddress {
    match IndividualAddress::new(Eui48::new(octets)) {
        Some(address) => address,
        None => panic!("an individual address"),
    }
}

/// A frame of the access point's, numbered `sequence` of TID 0, with `msdu` of `ether_type`.
fn from_access_point(sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
    // QoS Data from the distribution system.
    let mut frame = vec![0x88, 0x02, 0, 0];
    for address in [STATION, ACCESS_POINT, ACCESS_POINT] {
        frame.extend(address);
    }
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0, 0]);
    frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
    frame.extend(ether_type.octets());
    frame.extend(msdu);
    frame
}

/// Its request for an agreement of TID 0 from the number 1 on.
fn addba() -> Vec<u8> {
    let mut frame = vec![0xd0, 0x00, 0, 0];
    for address in [STATION, ACCESS_POINT, ACCESS_POINT] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    let Some(first) = SequenceNumber::new(1) else {
        panic!("a sequence number");
    };
    frame.extend(encode_addba_request(
        DialogToken::new(5),
        Tid::constant::<0>(),
        BlockAckWindow::constant::<{ WINDOW as u16 }>(),
        BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
        first,
    ));
    frame
}

/// The peer's address, told.
fn arp_answer() -> Vec<u8> {
    let mut packet = vec![0; arp::PACKET_LEN];
    let arp = Arp {
        operation: Operation::Reply,
        sender_hardware: Eui48::new(ACCESS_POINT),
        sender_protocol: Ipv4Address::new(PEER_IP),
        target_hardware: Eui48::new(STATION),
        target_protocol: Ipv4Address::new(OUR_IP),
    };
    if arp.write(&mut packet).is_err() {
        panic!("the packet has its room");
    }
    packet
}

/// A whole datagram of the peer's for the socket, behind its Ethernet header.
fn datagram() -> Vec<u8> {
    let template = UdpFrameTemplate::new(
        &EthernetHeader {
            destination: Eui48::new(STATION),
            source: Eui48::new(ACCESS_POINT),
            ether_type: EtherType::IPV4,
        },
        &Ipv4Fields {
            services: DsField::from_bytes([0]),
            total_length: 0,
            identification: 0,
            time_to_live: 64,
            protocol: IpProtocol::UDP,
            source: Ipv4Address::new(PEER_IP),
            destination: Ipv4Address::new(OUR_IP),
        },
        Ports {
            source: 9,
            destination: SERVED,
        },
    );
    let mut frame = vec![5; UDP_FRAME_HEADERS + WHOLE];
    let Some((head, text)) = frame.split_first_chunk_mut::<UDP_FRAME_HEADERS>() else {
        panic!("the headers are there");
    };
    let Ok(sum) = template.write(head, WHOLE, 1) else {
        panic!("the lengths fit");
    };
    UdpFrameTemplate::close(head, sum.with(text));
    frame.split_off(14)
}

/// An HT rate at which a whole chain of whole frames lasts 3 ms.
const HT: HtRate = {
    let Some(mcs) = HtMcs::new(7) else {
        panic!("MCS 7");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz40, HtGuardInterval::Short) {
        Some(rate) => rate,
        None => panic!("HT has 40 MHz"),
    }
};

type OfThePort<'id> = (
    InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>,
    TransmitGate<'id>,
);

/// The case that the evaluator asks for.
pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    rights: OfThePort<'id>,
    running: Running<'id>,
) -> ! {
    let (way, _) = asked(&WAYS);
    with_local_network(|right| station(right, port, rights, running, way));
    over()
}

fn station<'id, B: Brand>(
    right: NetworkClaim<B>,
    port: &mut ChipPort<'_, 'id>,
    (rights, gate): OfThePort<'id>,
    running: Running<'id>,
    way: Way,
) {
    // The network's memory lives as long as what it borrows of this frame.
    let lanes: &mut NetLanes<'_, B> = Box::leak(Box::new(Lanes::new(
        OfNetwork(AtomicWaker::new()),
        OfNetwork(AtomicWaker::new()),
        OfRadio,
        OfRadio,
        OfRadio,
        OfRadio,
    )));
    let (radio, net): (&mut NetRadio<'_, B>, &mut NetPort<'_, B>) = lanes.split(
        Box::leak(Box::new(Marks::new())),
        (
            Box::leak(Box::new(MaybeUninit::uninit())),
            Box::leak(Box::new(MaybeUninit::uninit())),
        ),
        Between::Station,
    );
    let now = Cell::new(Instant::from_micros(1));
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: Occupied<'_, Engine<'_, '_, '_>> = Engine::place(
        &mut room,
        (
            OneShare,
            Lending {
                section: 16,
                left_free: 4,
            },
        ),
        ReceivePolicy {
            late: Duration::from_millis(20),
            first: Duration::from_millis(60),
            gap: NonZeroDuration::constant::<100_000>(),
            reassembly: Duration::from_millis(500),
        },
        (
            address(STATION),
            InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements: BankShare::new(AGREEMENTS as u8),
                rates: PhyRate::Ht(HT),
            },
        ),
        rights,
        gate,
        &mut fragments,
    );
    let mut told = Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>()));
    macro_rules! turn {
        () => {
            Section {
                port: &mut *port,
                network: &mut *radio,
                events: &mut (),
                told: &mut told,
                draws: &mut NoDraw,
                now: now.get(),
            }
        };
    }
    let EngineData::Rested(rested) = engine.data() else {
        panic!("the data rests");
    };
    let ((), _) = rested
        .flows(&running)
        .interface::<OfStation<'_, '_, '_>>()
        .gate(&mut turn!(), |gate, port| {
            let GateNow::Shut(shut) = gate else {
                panic!("the gate is shut");
            };
            let _open = shut.open(port, &running);
        });
    let (Some(bssid), Some(filter)) = (
        Bssid::new(address(ACCESS_POINT)),
        SupportedFilter::new(Rule::BSS_MEMBER),
    ) else {
        panic!("the access point has an address, and the model filters so");
    };
    let Some(mut data) = engine.interface::<OfStation<'_, '_, '_>>() else {
        panic!("the data flows");
    };
    let ReceiveRule::Off(off) = data.rule() else {
        panic!("no rule is set");
    };
    off.set(
        &StationReceive::Bss {
            bssid: address(ACCESS_POINT),
            filter,
        },
        InterfaceProtection::Open,
        &mut *port,
    );
    let PeerPlace::Free(place) = data.access_point() else {
        panic!("no link is there");
    };
    let Some(peer) = OneRate::peer() else {
        panic!("a rate");
    };
    let link = StationLink {
        bss: BssData::unknown(),
        rates: LinkRates {
            peer,
            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
        },
        link: NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_access_point(
                    OwnAddress::new(address(STATION)),
                    bssid,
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
            first: SequenceNumber::ZERO,
        },
    };
    let _ = place.link(link, Carrying::Carrying, &mut turn!());
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
    };
    let NamePlace::Unnamed(tids) = linked.naming() else {
        panic!("no TID is named");
    };
    if tids.name(WmmUserPriority::UP0, &mut turn!()).is_err() {
        panic!("a link with QoS has TIDs");
    }
    let NamePlace::Named(tid) = linked.naming() else {
        panic!("nothing of the TID is on its way");
    };
    let _ = tid.tx_agreement(BlockAckWindow::constant::<{ CHAIN as u16 }>(), &mut turn!());

    // The radio's level until nothing is left, and how many rounds it had.
    let rounds = Cell::new(0_u32);
    let level = RefCell::new(|| {
        let mut cx = Context::from_waker(Waker::noop());
        let mut owed = Rest::Event;
        loop {
            let came = Came::poll(&mut *port, &mut Wakes(&mut *radio), &mut cx, now.get());
            if came.is_empty() && owed == Rest::Event {
                break;
            }
            if came.port.needs_stop.is_raised() {
                panic!("the port asks for its stop");
            }
            mark(3);
            rounds.set(rounds.get() + 1);
            owed = data::turn(&mut engine, owed, came, &mut turn!());
        }
    });
    let meanwhile = RefCell::new(Vec::new());
    let mut cut = Cut {
        port: net,
        level: &level,
        meanwhile: &meanwhile,
    };
    plays(right, &mut cut, (&level, &meanwhile), (&now, &rounds), way);
}

/// The network of a station over `port`, its program, and the case.
fn plays<'t, 'p: 't, B: Brand + 't, L: FnMut() + 't>(
    right: NetworkClaim<B>,
    port: &mut Cut<'p, &'t mut NetPort<'t, B>, L>,
    (level, meanwhile): (&RefCell<L>, &RefCell<Vec<Vec<u8>>>),
    (now, rounds): (&Cell<Instant>, &Cell<u32>),
    way: Way,
) {
    let table = ConnectionStorage::place(Box::leak(Box::<Storage<'t, B>>::new_uninit()));
    let Ok(terms) = TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60)) else {
        panic!("an acknowledgement waits less than half a second");
    };
    let blocks = Box::leak(Box::new(BlockStorage::<'t, SIZE, { Shape::POOL }>::uninit()));
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, Shape, SIZE, 1> = born(right, blocks, table, terms, Secret::new([1, 2]));
    let (Ok(ipv4), Some(age), Some(places)) = (
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        ),
        Age::new(Duration::from_secs(5)),
        CopyPlaces::<SIZE>::new(Mtu::ETHERNET),
    ) else {
        panic!("the network's numbers fit");
    };
    let (_stop, stop) = Box::leak(Box::new(StopLane::empty())).split();
    let (seats, _server) = seats.open(SeatStorage::<'t, 't, B, SIZE, 1>::place(Box::leak(
        Box::new_uninit(),
    )));
    let room: &mut RoomOf<Net<'t, B, Cut<'p, &'t mut NetPort<'t, B>, L>>> =
        Box::leak(Box::default());
    let opening = Opening {
        brand,
        pool,
        interface: Interface::new(Eui48::new(STATION), ipv4, Mtu::ETHERNET, age),
        tcp,
        memory: MemoryPolicy::KEEP,
        turn: LongestTurn::CHAIN,
        stop,
        producer: (),
        diagnostics: (),
        seats,
    };
    let (mut service, mut program) = if let Way::Lent(_) = way {
        let mut service = Service::place(room, opening);
        let lanes = LendingLanes::place(Box::leak(Box::new_uninit()));
        if service.lend_from(UNITS, 0).is_err() {
            panic!("the network has so many units at once");
        }
        let Ok(socket) = service.bind_lending::<UNITS>(SERVED, NONE, Group::shared(), lanes) else {
            panic!("the only socket finds its place");
        };
        (service, Program::Lent(socket))
    } else {
        let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
        let (service, socket) =
            Service::place_with::<Shape, 1>(room, opening, Group::shared(), lanes);
        (service, Program::InBlocks(socket))
    };
    service.copy_into(Group::shared(), places);

    let flag = Arc::new(Flag(AtomicBool::new(true)));
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    let mut events = ();
    let mut serves = pin!(service.run(port, &Still, &mut events));
    // What is due goes first, and then what was woken, until nothing is left: a hart's order.
    macro_rules! rests {
        () => {
            loop {
                runs(level);
                if !flag.0.swap(false, Ordering::SeqCst) {
                    break;
                }
                mark(6);
                let _ = serves.as_mut().poll(&mut cx);
                mark(7);
            }
        };
    }
    // The air takes what is published and ends it, until nothing more comes of it.
    macro_rules! airs {
        () => {
            loop {
                let before = rounds.get();
                airs();
                interrupts();
                DUE.store(true, Ordering::SeqCst);
                rests!();
                if rounds.get() == before {
                    break;
                }
            }
        };
    }
    let mut sequence = 0;
    let mut next = |ether_type, msdu: &[u8]| {
        sequence += 1;
        from_access_point(sequence, ether_type, msdu)
    };
    DUE.store(true, Ordering::SeqCst);
    rests!();
    arrive(&[addba()]);
    rests!();
    airs!();
    // The peer's address is asked for by the first datagram, and told.
    let to = Remote {
        address: Ipv4Address::new(PEER_IP),
        port: 9,
    };
    let sends = |udp: &mut Udp<'t, B>| {
        let Ok(Some(mut block)) = udp.try_reserve() else {
            return false;
        };
        if block.set_length(WHOLE).is_err() || udp.send(to, block).is_err() {
            panic!("it has a credit");
        }
        true
    };
    while !sends(program.socket()) {
        flag.0.store(true, Ordering::SeqCst);
        rests!();
    }
    rests!();
    airs!();
    arrive(&[next(EtherType::ARP, &arp_answer())]);
    rests!();
    airs!();
    let text = datagram();
    if let Way::Sent(_) = way {
        program.socket().reserve_ahead(AHEAD);
        rests!();
    }
    for go in 1..=WARM + COUNTED {
        now.set(now.get().saturating_add(Duration::from_millis(1)));
        match way {
            Way::Received(at_once)
            | Way::Meanwhile(at_once)
            | Way::Behind(at_once)
            | Way::Lent(at_once) => {
                let mut frames = |count| -> Vec<_> {
                    (0..count).map(|_| next(EtherType::IPV4, &text)).collect()
                };
                let first = frames(at_once);
                let mut left = at_once;
                if let Way::Meanwhile(_) = way {
                    meanwhile.replace(frames(at_once));
                    left += at_once;
                }
                if go > WARM {
                    mark(1);
                }
                match way {
                    Way::Behind(_) => {
                        for told in first.chunks(TOLD) {
                            arrive(told);
                            runs(level);
                        }
                    }
                    Way::Received(_) | Way::Meanwhile(_) | Way::Lent(_) | Way::Sent(_) => {
                        arrive(&first);
                    }
                }
                rests!();
                while let Some(octets) = program.reads() {
                    if octets != WHOLE {
                        panic!("a datagram is whole");
                    }
                    left -= 1;
                    rests!();
                }
                if left != 0 {
                    panic!("a program reads all that came");
                }
            }
            Way::Sent(at_once) => {
                if go > WARM {
                    mark(1);
                }
                let mut left = at_once;
                while left != 0 {
                    if sends(program.socket()) {
                        left -= 1;
                    } else {
                        rests!();
                    }
                }
                rests!();
                airs!();
            }
        }
        if go > WARM {
            mark(2);
        }
    }
}

cases! {
    station_received_1: Way::Received(1), 1, 1_u16;
    station_received_4_at_once: Way::Received(4), 1, 4_u16;
    station_received_8_at_once: Way::Received(8), 1, 8_u16;
    station_received_8_and_8_meanwhile: Way::Meanwhile(8), 1, 16_u16;
    station_received_48_behind: Way::Behind(48), 1, 48_u16;
    station_lent_1: Way::Lent(1), 1, 1_u16;
    station_lent_4_at_once: Way::Lent(4), 1, 4_u16;
    station_lent_8_at_once: Way::Lent(8), 1, 8_u16;
    station_sent_1: Way::Sent(1), 1, 1_u16;
    station_sent_4_at_once: Way::Sent(4), 1, 4_u16;
    station_sent_32_at_once: Way::Sent(32), 1, 32_u16;
}
