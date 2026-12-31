//! The cases of a station on one hart: a program with a socket, the network's service, the bridge, the engine of a
//! station and the chip's port, whole.
//!
//! **The order is one hart's.** The data's level lies above the network and is due as something wakes it: the MAC's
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

use crate::port::Nobody;
use core::num::NonZeroU16;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, QueueNotify, generation};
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
    BackoffDraw, BackoffSource, InterfaceProtection, InterfaceRights, LinkMetric, PhyRate,
    ReceiveRule as Rule, Signal, Station, StationReceive, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_contracts_lower_mac::{StopRight, Stopped, SupportedChannel};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, EngineOfStation, FragmentContext, InterfacePolicy, Lending, NamePlace, NewLink,
    OneShare, Part, PeerPlace, ReceivePolicy, ReceiveRule, StationLink, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::network::BelowTheLevel;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer as GrantAnswer, First, Gives, GivesPlaces, GrantWay, Receives, Room, Sends,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, HtLimits, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioCommand, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::heard::RadioUnits;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::station_alone::level::{self, Around, Reads, Up};
use oer_protocols_ieee80211_runtime::{radio, station};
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
    Answer, Asked, Bringer, EthernetFrameView, FramePort, FrameSource, Holding, Keep, Lent,
    LinkSnapshot, PortWakes, Priority, Slot, Taken, Way as Raises,
};
use oer_protocols_network_core::{
    Age, Arrival, Away, BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions,
    ConnectionStorage, CopyPlaces, Group, Interface, Ipv4, KeepAlive, Mtu, NetworkClaim,
    PrefixLength, Remote, Secret, TcpTerms, with_local_network,
};
use oer_protocols_network_runtime::{
    Birth, Born, Datagrams, Listen, LongestTurn, MemoryPolicy, Opening, Plan, RoomOf, SeatStorage,
    Service, Share, Sizes, Socket, SocketLanes, StopLane, Waiting, WithTcp, born,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::ip::{DsField, Dscp, IpProtocol, Ipv4Fields};
use oer_protocols_network_wire::transport::Ports;
use oer_protocols_network_wire::udp_frame::{UDP_FRAME_HEADERS, UdpFrameTemplate};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ResetMac;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{
    Answers, Lent as Lent2, NeedsMac, RunLink,
};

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
type Engine<'r, 'p, 'id, T> = EngineOfStation<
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
    station::StationTicket<T>,
>;
type OfStation<'r, 'p, 'id> =
    Part<'r, 'id, ChipPort<'p, 'id>, Station, OneRate, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>;
/// The data's level is due.
static DUE: AtomicBool = AtomicBool::new(false);

/// What wakes the data's level.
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

/// The network's port, whose calls the data's level cuts into.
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

/// What wakes the data's level for its network, as a composition joins the two.
struct NoDraw;
impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The time of a case, as the level reads it.
struct Moves<'a>(&'a Cell<Instant>);
impl Clock for Moves<'_> {
    fn now(&self) -> Instant {
        self.0.get()
    }
}
impl Timer for Moves<'_> {
    fn wait_until(&self, _: Instant) -> impl Future<Output = ()> {
        pending()
    }
}

/// Tells of each pass.
struct Rounds<'a>(&'a Cell<u32>);
impl<P, E, V> Reads<P, E, V> for Rounds<'_> {
    fn read(&mut self, _: &P, _: &mut E, _: &mut V, _: &mut Context<'_>) {
        mark(3);
        self.0.set(self.0.get() + 1);
    }
}

/// The bridge's end with its wakes, as the composition joins them.
struct Joined<'a, 't, B>(&'a mut NetRadio<'t, B>);
impl<'t, B: Brand + 't> NetworkWake for Joined<'_, 't, B> {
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
impl<'t, B: Brand + 't> Receives<PortLent, PEERS> for Joined<'_, 't, B> {
    fn round_begins(&mut self) {
        self.0.round_begins();
    }
    type Cell<'n>
        = <NetRadio<'t, B> as Receives<PortLent, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <NetRadio<'t, B> as Receives<PortLent, PEERS>>::Places<'n>
    where
        Self: 'n;
    fn room(&self, peer: Peer<PEERS>) -> Room {
        Receives::<PortLent, PEERS>::room(&*self.0, peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        Receives::<PortLent, PEERS>::give(&mut *self.0, peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        Receives::<PortLent, PEERS>::places(&mut *self.0, peer, most)
    }
}
impl<'t, B: Brand + 't> Sends<PortRoom, PEERS, MSDU> for Joined<'_, 't, B> {
    const BUFFERS: usize = LENT;
    type Stands = BelowTheLevel;
    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.0.left(peer);
    }
    fn raised(&mut self) -> QueueSet<PEERS> {
        self.0.raised()
    }
    type Way<'n>
        = <NetRadio<'t, B> as Sends<PortRoom, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;
    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        Sends::<PortRoom, PEERS, MSDU>::way(&mut *self.0, peer)
    }
    fn answer(&mut self) -> Option<GrantAnswer<PortRoom, PEERS, MSDU>> {
        self.0.answer()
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
    /// As [`Self::Behind`], but the first is lost and comes as the last.
    Hole(u16),
    /// So many datagrams that a program gives at once, until the air has ended each of them.
    Sent(u16),
    /// So many datagrams more of a program that gives all that it has a credit for: the air ends a chain only as
    /// nothing more can be given, so the network waits for room all the while.
    Kept(u16),
    /// Nobody has anything: the level is woken by itself, or by the MAC.
    Nothing(bool),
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

type Whole<'a> = (
    &'a mut Answers<NeedsMac, Lent2, Nobody>,
    &'a mut RunLink<Nobody>,
    ResetMac,
);
type OfTheLife<'id> = (
    Stopped<'id>,
    StopRight<'id>,
    InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>,
    TransmitGate<'id>,
);

/// The case that the evaluator asks for.
pub(crate) fn enters<'id>(
    port: &mut ChipPort<'_, 'id>,
    life: OfTheLife<'id>,
    session: Whole<'_>,
    channel: SupportedChannel<crate::port::Caps>,
) -> ! {
    let (way, _) = asked(&WAYS);
    with_local_network(|right| {
        let all = pin!(generation(async |radio| {
            generation(async |of_station| {
                generation(async |units| {
                    station(
                        right,
                        port,
                        life,
                        session,
                        channel,
                        (radio, of_station, units),
                        way,
                    );
                })
                .await
            })
            .await
        }));
        let _ = all.poll(&mut Context::from_waker(Waker::noop()));
    });
    over()
}

fn station<'id, B: Brand, R, S, U>(
    right: NetworkClaim<B>,
    port: &mut ChipPort<'_, 'id>,
    (stopped, release, rights, gate): OfTheLife<'id>,
    (asks, run, mac): Whole<'_>,
    channel: SupportedChannel<crate::port::Caps>,
    grants: (Grant<R>, Grant<S>, Grant<U>),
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
    let mut engine: Occupied<'_, Engine<'_, '_, '_, S>> = Engine::place(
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
    let mut lanes = (Circulation::new(), Circulation::new(), Circulation::new());
    let radio_ends = lanes.0.split(grants.0);
    let station_ends = lanes.1.split(grants.1);
    let unit_ends = lanes.2.split(grants.2);
    let mut radio_lane = radio::RadioEnd {
        commands: radio_ends.receive,
        ends: radio_ends.raise,
    };
    let mut controller = radio::ControllerEnd {
        commands: radio_ends.send,
        ends: radio_ends.take,
    };
    let mut station_lane = station::RadioEnd {
        commands: station_ends.receive,
        ends: station_ends.raise,
    };
    let mut told = Up::new(RadioUnits {
        desk: UnitDesk::new::<0, 2>(unit_ends.tickets, Shares::constant::<1, 1, 1>()),
        units: unit_ends.send,
        read: unit_ends.take,
    });
    let (mut machine, mut mover, mut keeper) = (
        MaybeUninit::uninit(),
        MaybeUninit::uninit(),
        MaybeUninit::uninit(),
    );
    let (machine, live) = MachineOf::<ChipPort<'_, 'id>>::place(&mut machine, stopped, release);
    let mut level = radio::Level {
        keeper: Keeper::place(&mut keeper, live),
        mover: Mover::place(&mut mover),
        machine,
        lane: &mut radio_lane,
    };
    let rounds = Cell::new(0_u32);
    let mut net_radio = Joined(radio);
    let timer = Moves(&now);
    let (mut events, mut draws, mut reads) = ((), NoDraw, Rounds(&rounds));
    macro_rules! serve {
        () => {
            level::serve(
                &mut level,
                &mut station_lane,
                &mut engine,
                Around {
                    port: &mut *port,
                    network: &mut net_radio,
                    events: &mut events,
                    draws: &mut draws,
                    reads: &mut reads,
                },
                &mut told,
                (&Nobody, &Nobody),
                &timer,
            )
        };
    }
    {
        let RadioTickets {
            asks: asked,
            runs: running,
        } = RadioTickets::of(radio_ends.tickets);
        controller.send(RadioCommand::Run {
            asks: asked,
            runs: running,
            on: channel,
        });
        let mut lent = Some(mac);
        let mut cx = Context::from_waker(Waker::noop());
        let mut starts = pin!(serve!());
        loop {
            now.set(now.get().saturating_add(Duration::from_micros(10)));
            let _ = starts.as_mut().poll(&mut cx);
            if let Poll::Ready(reply) = pin!(asks.next()).poll(&mut cx) {
                let Some(mac) = lent.take() else {
                    panic!("one run asks for one MAC");
                };
                reply.give(Ok(mac));
            }
            if let Poll::Ready(reply) = pin!(run.channel.next()).poll(&mut cx) {
                reply.give(Ok(None));
            }
            if controller.take().is_some() {
                break;
            }
        }
    }
    macro_rules! turn {
        () => {
            Turn::<ChipPort<'_, 'id>, (Joined<'_, '_, B>, (), Up<'_, U, _, _, PEERS, 1>, NoDraw)> {
                port: &mut *port,
                network: &mut net_radio,
                events: &mut (),
                told: &mut told,
                draws: &mut NoDraw,
                now: now.get(),
            }
        };
    }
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

    // The data's level as the product serves it: a wake is a poll.
    let mut served = core::mem::ManuallyDrop::new(Box::pin(serve!()));
    let level = RefCell::new(|| {
        let mut cx = Context::from_waker(Waker::noop());
        if served.as_mut().poll(&mut cx).is_ready() {
            panic!("the installation is not released");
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
    let table = Box::leak(Box::new(Storage::<'t, B>::uninit()));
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
    let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
    let room: &mut RoomOf<Net<'t, B, Cut<'p, &'t mut NetPort<'t, B>, L>>> =
        Box::leak(Box::default());
    let (mut service, mut udp): (_, Udp<'t, B>) = Service::place_with::<Shape, 1>(
        room,
        Opening {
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
        },
        Group::shared(),
        lanes,
    );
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
    let mut turns = 4;
    macro_rules! airs {
        () => {
            loop {
                for _ in 0..turns {
                    airs();
                    interrupts();
                    DUE.store(true, Ordering::SeqCst);
                    rests!();
                }
                break;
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
        let credit = pin!(udp.credit()).poll(&mut Context::from_waker(Waker::noop()));
        if credit.is_pending() {
            return false;
        }
        let Ok(Some(mut block)) = udp.try_reserve() else {
            return false;
        };
        if block.set_length(WHOLE).is_err() || udp.send(to, block).is_err() {
            panic!("it has a credit");
        }
        true
    };
    while !sends(&mut udp) {
        flag.0.store(true, Ordering::SeqCst);
        rests!();
    }
    rests!();
    airs!();
    arrive(&[next(EtherType::ARP, &arp_answer())]);
    rests!();
    airs!();
    let text = datagram();
    if let Way::Sent(_) | Way::Kept(_) = way {
        udp.reserve_ahead(AHEAD);
        rests!();
    }
    turns = 1;
    for go in 1..=WARM + COUNTED {
        now.set(now.get().saturating_add(Duration::from_millis(1)));
        match way {
            Way::Received(at_once)
            | Way::Meanwhile(at_once)
            | Way::Behind(at_once)
            | Way::Hole(at_once) => {
                let mut frames = |count| -> Vec<_> {
                    (0..count).map(|_| next(EtherType::IPV4, &text)).collect()
                };
                let mut first = frames(at_once);
                if let Way::Hole(_) = way {
                    first.rotate_left(1);
                }
                let mut left = at_once;
                if let Way::Meanwhile(_) = way {
                    meanwhile.replace(frames(at_once));
                    left += at_once;
                }
                if go > WARM {
                    mark(1);
                }
                match way {
                    Way::Behind(_) | Way::Hole(_) => {
                        for told in first.chunks(TOLD) {
                            arrive(told);
                            runs(level);
                        }
                    }
                    Way::Received(_)
                    | Way::Meanwhile(_)
                    | Way::Sent(_)
                    | Way::Kept(_)
                    | Way::Nothing(_) => {
                        arrive(&first);
                    }
                }
                rests!();
                while let Some(arrival) = udp.try_receive() {
                    let Arrival::Datagram(datagram) = arrival else {
                        panic!("each of ours arrived");
                    };
                    if datagram.block.octets().len() != WHOLE {
                        panic!("a datagram is whole");
                    }
                    left -= 1;
                    drop(datagram);
                    rests!();
                }
                if left != 0 {
                    panic!("a program reads all that came");
                }
            }
            Way::Nothing(mac) => {
                if go > WARM {
                    mark(1);
                }
                if mac {
                    interrupts();
                }
                DUE.store(true, Ordering::SeqCst);
                rests!();
            }
            Way::Sent(at_once) => {
                if go > WARM {
                    mark(1);
                }
                let mut left = at_once;
                while left != 0 {
                    if sends(&mut udp) {
                        left -= 1;
                    } else {
                        rests!();
                    }
                }
                rests!();
                airs!();
            }
            Way::Kept(more) => {
                if go > WARM {
                    mark(1);
                }
                let mut left = more;
                while left != 0 {
                    if sends(&mut udp) {
                        left -= 1;
                        continue;
                    }
                    rests!();
                    if sends(&mut udp) {
                        left -= 1;
                        continue;
                    }
                    let before = rounds.get();
                    airs();
                    interrupts();
                    DUE.store(true, Ordering::SeqCst);
                    rests!();
                    if rounds.get() == before {
                        panic!("the air ends what is published");
                    }
                }
            }
        }
        if go > WARM {
            mark(2);
        }
    }
}

cases! {
    station_nothing_by_itself: Way::Nothing(false), 1, 1_u16;
    station_nothing_by_the_mac: Way::Nothing(true), 1, 1_u16;
    station_received_1: Way::Received(1), 1, 1_u16;
    station_received_4_at_once: Way::Received(4), 1, 4_u16;
    station_sent_1: Way::Sent(1), 1, 1_u16;
    station_received_8_and_8_meanwhile: Way::Meanwhile(8), 1, 16_u16;
    station_received_24_behind: Way::Behind(24), 1, 24_u16;
    station_received_24_behind_a_hole: Way::Hole(24), 1, 24_u16;
    station_sent_32_more: Way::Kept(32), 1, 32_u16;
}
