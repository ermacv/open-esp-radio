//! What a radio's whole on one hart is made of whoever's it is, a station's or an access point's: the network's service
//! with a program's socket, both ends of the bridge, the order of the hart, and the goes of a case. The engine and its
//! links are each program's own.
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
use core::future::Future;
use core::num::NonZeroU16;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};
use oer_hil_plan::radio::{self as plan, AHEAD, CREDITS, DATAGRAMS, PLACES, SIZE, Shares};
use oer_hil_plan::{CONNECTIONS, ECHO, TERMS};
use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_bridges_ieee80211_ethernet::{Lanes, Port, Radio, RadioEnd};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, BackoffSource, Signal};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::BelowTheLevel;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer as GrantAnswer, First, Gives, GivesPlaces, GrantWay, Receives, Room, Sends,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::level::Reads;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, EthernetFrameView, FramePort, FrameSource, Holding, Keep, Lent,
    LinkSnapshot, PortWakes, Priority, Slot, Taken, Way as Raises,
};
use oer_protocols_network_core::{
    Arrival, Away, BlockStorage, Brand, ConnectionStorage, Group, Interface, NetworkClaim, Remote,
    Secret, Serves,
};
use oer_protocols_network_runtime::{
    Born, Connection, LongestTurn, MemoryPolicy, Opening, RoomOf, Said, SeatStorage, Service,
    Sizes, Socket, SocketLanes, StopLane, WithTcp, born,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::ip::Dscp;
use oer_soc_espressif_esp32s31_ieee80211::{COPIES, LENT, MSDU, UNITS};
use oer_tools_test_passes_told as told;

use crate::port::{PortLent, PortRoom, it_is};
use crate::role::PEERS;
use crate::says::{self, Air, airs, fact, interrupts, lands, mark};

const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
pub(crate) const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const SERVED: u16 = ECHO;

type Storage<'t, B> = ConnectionStorage<
    't,
    't,
    B,
    SIZE,
    CONNECTIONS,
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
    2,
    1,
>;
/// The image's, and of a radio of both roles one more, as its image has: a network's port counts the other's link too.
const NEIGHBORS: usize = if plan::NEIGHBORS > PEERS {
    plan::NEIGHBORS
} else {
    PEERS
};
type Net<'t, B, P, S> =
    Service<'t, B, SIZE, 1, CREDITS, DATAGRAMS, NEIGHBORS, P, WithTcp, (), (), S>;
type Udp<'t, B> = Socket<'t, 't, B, SIZE, DATAGRAMS, CREDITS>;

pub(crate) type NetLanes<'t, B> = Lanes<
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
pub(crate) type NetRadio<'t, B> = Radio<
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
pub(crate) type NetPort<'t, B> = Port<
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
/// The data's level is due.
pub(crate) static DUE: AtomicBool = AtomicBool::new(false);

/// What wakes the data's level.
pub(crate) struct OfRadio;
impl QueueNotify for OfRadio {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        mark(4);
        DUE.store(true, Ordering::SeqCst);
    }
}

/// What wakes the network's task.
pub(crate) struct OfNetwork(pub(crate) AtomicWaker);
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
pub(crate) struct Cut<'a, P, L> {
    pub(crate) port: P,
    pub(crate) level: &'a RefCell<L>,
    /// Whether the application is told what happens as the network takes the next frame.
    pub(crate) meanwhile: &'a Cell<bool>,
}

/// The level runs, if it is due, whoever has the hart.
pub(crate) fn runs<L: FnMut()>(level: &RefCell<L>) {
    if DUE.swap(false, Ordering::SeqCst) {
        (level.borrow_mut())();
    }
}

/// `frames` land, and the MAC tells of them once.
pub(crate) fn arrive(frames: &[Vec<u8>]) {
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
    const STATIONS: usize = P::STATIONS;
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
        if self.meanwhile.replace(false) {
            while says::told(told::LANDS_MEANWHILE) != 0 {
                interrupts();
                DUE.store(true, Ordering::SeqCst);
                self.cut();
            }
        }
        self.cut();
        taken
    }
    fn link(&self) -> LinkSnapshot {
        self.port.link()
    }
}

/// What wakes the data's level for its network, as a composition joins the two.
pub(crate) struct NoDraw;
impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The time of a level, or of the network. It stands but where a case lets it pass.
pub(crate) struct CaseTime {
    now: Cell<Instant>,
    /// What it waits for, until that is come.
    waits: Cell<Option<Instant>>,
}
impl CaseTime {
    pub(crate) const fn from(now: Instant) -> Self {
        Self {
            now: Cell::new(now),
            waits: Cell::new(None),
        }
    }
    pub(crate) const fn get(&self) -> Instant {
        self.now.get()
    }
    /// `more` passes: whether what was waited for is come.
    pub(crate) fn passes(&self, more: Duration) -> bool {
        self.now.set(self.now.get().saturating_add(more));
        let is_come = self.waits.get().is_some_and(|at| at <= self.now.get());
        if is_come {
            self.waits.set(None);
        }
        is_come
    }
}
impl Clock for CaseTime {
    fn now(&self) -> Instant {
        self.now.get()
    }
}
impl Timer for CaseTime {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        Wait { time: self, at }
    }
}

/// A wait until `at`, which ends with its future: of one that is let go nothing is due any more.
struct Wait<'t> {
    time: &'t CaseTime,
    at: Instant,
}
impl Future for Wait<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.time.now.get() >= self.at {
            return Poll::Ready(());
        }
        let first = self.time.waits.get().map_or(self.at, |at| at.min(self.at));
        self.time.waits.set(Some(first));
        Poll::Pending
    }
}
impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if self.time.waits.get() == Some(self.at) {
            self.time.waits.set(None);
        }
    }
}

/// Tells of each pass.
pub(crate) struct Rounds;
impl<P, E, V> Reads<P, E, V> for Rounds {
    fn read(&mut self, _: &P, _: &mut E, _: &mut V, _: &mut Context<'_>) {
        mark(3);
    }
}

/// The bridge's end with its wakes, as the composition joins them.
pub(crate) struct Joined<'a, R>(pub(crate) &'a mut R);
impl<R: RadioEnd<PortRoom, PortLent, PEERS, MSDU>> NetworkWake for Joined<'_, R> {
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
impl<R: Receives<PortLent, PEERS>> Receives<PortLent, PEERS> for Joined<'_, R> {
    fn round_begins(&mut self) {
        self.0.round_begins();
    }
    type Cell<'n>
        = <R as Receives<PortLent, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <R as Receives<PortLent, PEERS>>::Places<'n>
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
impl<R: Sends<PortRoom, PEERS, MSDU>> Sends<PortRoom, PEERS, MSDU> for Joined<'_, R> {
    const BUFFERS: usize = R::BUFFERS;
    type Stands = R::Stands;
    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.0.left(peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.0.raised(into);
    }
    type Way<'n>
        = <R as Sends<PortRoom, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;
    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        Sends::<PortRoom, PEERS, MSDU>::way(&mut *self.0, peer)
    }
    fn answer(&mut self) -> Option<GrantAnswer<PortRoom, PEERS, MSDU>> {
        self.0.answer()
    }
}

/// Whether a task was woken.
struct Flag(AtomicBool);
impl alloc::task::Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// What `future` has by now.
fn by_now<T>(cx: &mut Context<'_>, future: impl Future<Output = T>) -> Option<T> {
    match pin!(future).poll(cx) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// `address` in two words.
fn words(address: [u8; 6]) -> [u32; 2] {
    let [a, b, c, d, e, f] = address;
    [
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([0, 0, e, f]),
    ]
}

/// The units that one interrupt tells of, at the most.
const TOLD: usize = oer_soc_espressif_esp32s31_ieee80211::TOLD as usize;

/// Whose radio it is: our address, the stations at its other end, and how each says what it says.
pub(crate) trait Whose {
    const OWN: [u8; 6];
    /// The addresses of the station `of`.
    fn station(of: u8) -> ([u8; 6], [u8; 4]);
    /// Its frame for `to`, numbered `sequence` of TID 0, with `msdu` of `ether_type`.
    fn frame(from: u8, to: [u8; 6], sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8>;
    /// Its request for an agreement of TID 0 from the number 1 on.
    fn addba(from: u8) -> Vec<u8>;
}

pub(crate) fn address(octets: [u8; 6]) -> IndividualAddress {
    match IndividualAddress::new(Eui48::new(octets)) {
        Some(address) => address,
        None => panic!("an individual address"),
    }
}

/// The station `of` asks for our address, and tells its own by that.
fn arp_request<W: Whose>(of: u8) -> Vec<u8> {
    let (hardware, protocol) = W::station(of);
    let mut packet = vec![0; arp::PACKET_LEN];
    let arp = Arp {
        operation: Operation::Request,
        sender_hardware: Eui48::new(hardware),
        sender_protocol: Ipv4Address::new(protocol),
        target_hardware: Eui48::ZERO,
        target_protocol: Ipv4Address::new(OUR_IP),
    };
    if arp.write(&mut packet).is_err() {
        panic!("the packet has its room");
    }
    packet
}

/// The network of `W`'s radio over `port` as `interface`, its program, and the case, with `linked` stations there.
pub(crate) fn plays<'t, 'p: 't, W: Whose, S: Serves + 't, B: Brand + 't, L: FnMut() + 't>(
    (right, interface): (NetworkClaim<B>, Interface<S>),
    port: &mut Cut<'p, &'t mut NetPort<'t, B>, L>,
    (level, meanwhile): (&RefCell<L>, &Cell<bool>),
    now: &CaseTime,
    linked: u8,
) {
    let table = Box::leak(Box::new(Storage::<'t, B>::uninit()));
    let blocks = Box::leak(Box::new(
        BlockStorage::<'t, SIZE, { Shares::POOL }>::uninit(),
    ));
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, Shares, SIZE, 1> = born(right, blocks, table, TERMS, Secret::new([1, 2]));
    let (_stop, stop) = Box::leak(Box::new(StopLane::empty())).split();
    let (seats, [mut server]) = seats.open(SeatStorage::<'t, 't, B, SIZE, 1>::place(Box::leak(
        Box::new_uninit(),
    )));
    let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
    let room: &mut RoomOf<Net<'t, B, Cut<'p, &'t mut NetPort<'t, B>, L>, S>> =
        Box::leak(Box::default());
    let (mut service, mut udp): (_, Udp<'t, B>) = Service::place_with::<Shares, 1>(
        room,
        Opening {
            brand,
            pool,
            interface,
            tcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop,
            producer: (),
            diagnostics: (),
            seats,
            names: (),
        },
        Group::shared(),
        lanes,
    );
    service.copy_into(Group::shared(), PLACES);

    let flag = Arc::new(Flag(AtomicBool::new(true)));
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    let mut events = ();
    let time = CaseTime::from(Instant::from_micros(1_000_000));
    let mut serves = pin!(service.run(port, &time, &mut events));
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
                if airs() == Air::Nothing {
                    break;
                }
                interrupts();
                DUE.store(true, Ordering::SeqCst);
                rests!();
            }
        };
    }
    let mut numbers = vec![0; usize::from(linked)];
    let mut next = |from: u8, to, ether_type, msdu: &[u8]| {
        let Some(number) = numbers.get_mut(usize::from(from)) else {
            panic!("it is linked");
        };
        *number += 1;
        W::frame(from, to, *number, ether_type, msdu)
    };
    DUE.store(true, Ordering::SeqCst);
    rests!();
    // Each asks for an agreement, and for our address, by which it tells its own.
    for station in 0..linked {
        arrive(&[W::addba(station)]);
        rests!();
        airs!();
        let asks = arp_request::<W>(station);
        arrive(&[next(station, W::OWN, EtherType::ARP, &asks)]);
        rests!();
        airs!();
    }
    let sends = |udp: &mut Udp<'t, B>, to: u8, octets: usize| {
        let credit = pin!(udp.credit()).poll(&mut Context::from_waker(Waker::noop()));
        if credit.is_pending() {
            return false;
        }
        let Ok(Some(mut block)) = udp.try_reserve() else {
            return false;
        };
        let address = if u32::from(to) == told::EVERYONE {
            Ipv4Address::BROADCAST
        } else {
            Ipv4Address::new(W::station(to).1)
        };
        let to = Remote { address, port: 9 };
        if block.set_length(octets).is_err() || udp.send(to, block).is_err() {
            panic!("it has a credit");
        }
        true
    };
    for (at, is) in [
        (told::TOLD_AT_ONCE, TOLD as u32),
        (told::OWN[0], words(W::OWN)[0]),
        (told::OWN[1], words(W::OWN)[1]),
        (told::STATION[0], words(W::station(0).0)[0]),
        (told::STATION[1], words(W::station(0).0)[1]),
        (told::OWN_IP, u32::from_be_bytes(OUR_IP)),
        (told::STATION_IP, u32::from_be_bytes(W::station(0).1)),
        (told::PORT, SERVED.into()),
        (told::UNREAD, DATAGRAMS as u32),
        (told::WRITTEN, Shares::GIVEN as u32),
        (told::WINDOW, Shares::WINDOW as u32),
    ] {
        fact(at, is);
    }
    if says::told(told::DOES_GIVE) != 0 {
        udp.reserve_ahead(AHEAD);
        rests!();
    }
    // A stream after the other, for the image has a seat for one.
    'streams: loop {
        rests!();
        let mut accepts = pin!(server.accept());
        // The connection, once it is taken.
        let mut stream: Option<Connection<'_, 't, 't, B, SIZE>> = None;
        loop {
            match says::told(0) {
                told::OVER => return,
                told::MARKS => mark(says::told(1)),
                told::LATER => {
                    let more = Duration::from_micros(says::told(1).into());
                    let is_due = now.passes(more);
                    it_is(now.get());
                    if is_due {
                        DUE.store(true, Ordering::SeqCst);
                    }
                    if time.passes(more) {
                        flag.0.store(true, Ordering::SeqCst);
                    }
                    rests!();
                }
                told::INTERRUPTED => {
                    interrupts();
                    DUE.store(true, Ordering::SeqCst);
                    match says::told(1) {
                        told::RESTS => rests!(),
                        told::LEVEL_ALONE => runs(level),
                        _ => panic!("the hart rests, or the level alone runs"),
                    }
                }
                told::GIVES => {
                    let [count, octets, first, among] = [1, 2, 3, 4].map(says::told);
                    let mut left = count;
                    while left != 0 {
                        let to = first + left % among;
                        if sends(&mut udp, to as u8, octets as usize) {
                            left -= 1;
                            continue;
                        }
                        rests!();
                        if sends(&mut udp, to as u8, octets as usize) {
                            left -= 1;
                            continue;
                        }
                        // All of its credit is out, and the air alone gives it back.
                        if airs() == Air::Nothing {
                            panic!("a chain is published");
                        }
                        interrupts();
                        DUE.store(true, Ordering::SeqCst);
                        rests!();
                    }
                    rests!();
                }
                told::READS => {
                    rests!();
                    // A task that waits for the next has all that is there before the network's has its turn.
                    let mut heard = 0;
                    loop {
                        let before = heard;
                        while let Some(arrival) = udp.try_receive() {
                            let Arrival::Datagram(datagram) = arrival else {
                                panic!("each of ours arrived");
                            };
                            heard += 1;
                            drop(datagram);
                        }
                        rests!();
                        if heard == before {
                            break;
                        }
                    }
                    fact(told::HEARD, heard);
                    if let Some(stream) = &mut stream {
                        let (_, mut reader) = stream.halves();
                        let mut octets = 0;
                        loop {
                            let before = octets;
                            while let Some(said) = by_now(&mut cx, reader.received()) {
                                match said {
                                    Said::Text(text) => octets += text.octets().len() as u32,
                                    Said::Finished => {}
                                    Said::Ended(_) => break,
                                    Said::Gone => panic!("the service is there"),
                                }
                            }
                            rests!();
                            if octets == before {
                                break;
                            }
                        }
                        fact(told::STREAMED, octets);
                    }
                }
                told::ACCEPTS => {
                    let taken = loop {
                        if let Poll::Ready(taken) = accepts.as_mut().poll(&mut cx) {
                            break taken;
                        }
                        if !flag.0.load(Ordering::SeqCst) {
                            panic!("somebody opened it");
                        }
                        rests!();
                    };
                    let Ok(taken) = taken else {
                        panic!("the service is there");
                    };
                    stream = Some(taken);
                    rests!();
                }
                told::WRITES => {
                    let [count, octets] = [1, 2].map(says::told);
                    let Some(stream) = &mut stream else {
                        panic!("it is open");
                    };
                    let (mut writer, _) = stream.halves();
                    let mut left = count;
                    while left != 0 {
                        // The service grants blocks a turn.
                        let Some(room) = by_now(&mut cx, writer.reserve()) else {
                            if !flag.0.load(Ordering::SeqCst) {
                                panic!("a stream has its room for so many");
                            }
                            rests!();
                            continue;
                        };
                        let Ok(mut room) = room else {
                            panic!("the stream goes on");
                        };
                        if room.set_length(octets as usize).is_err() || room.send().is_err() {
                            panic!("a block holds a segment");
                        }
                        left -= 1;
                    }
                    rests!();
                }
                told::ENDS => {
                    let Some(stream) = &mut stream else {
                        panic!("it is open");
                    };
                    stream.halves().0.finish();
                    rests!();
                }
                told::LETS_GO => {
                    let Some(stream) = &mut stream else {
                        panic!("it is open");
                    };
                    let (_, mut reader) = stream.halves();
                    loop {
                        match by_now(&mut cx, reader.received()) {
                            Some(Said::Ended(_)) => continue 'streams,
                            Some(Said::Finished) => {}
                            _ => panic!("it has its end, and nothing is unread"),
                        }
                    }
                }
                told::MEANWHILE => meanwhile.set(true),
                told::REST => rests!(),
                told::AIR => airs!(),
                told::NOTHING => {
                    DUE.store(true, Ordering::SeqCst);
                    rests!();
                }
                _ => panic!("the evaluator tells of a thing that there is"),
            }
        }
    }
}
