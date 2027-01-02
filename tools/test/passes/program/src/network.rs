//! The network's cases: its service as the station's image has it (`hil/images/station/src/place.rs`), one socket of 64
//! datagrams beside the two connections of TCP and the server's seat, over a port that lends so many buffers a turn of
//! the service. A program gives so many whole datagrams or segments at once, or reads as many, and the go is over as the
//! service waits. The executor, the bridge to a radio and the address by DHCP are not in it.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::future::{Future, pending};
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};

use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, CopyReason, EthernetFrame, EthernetFrameView, FrameLengthError,
    FramePort, FrameSource, Holding, Keep, Lent, LinkSnapshot, LinkState, More, NoPlace, PortWakes,
    Priorities, Priority, Reaches, Slot, Taken, Way,
};
use oer_protocols_network_core::{
    Age, BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage, Group,
    Interface, Ipv4, KeepAlive, Mtu, NetworkClaim, PrefixLength, Remote, Secret, TcpTerms,
    with_local_network,
};
use oer_protocols_network_runtime::{
    Birth, Born, Datagrams, Listen, LongestTurn, MemoryPolicy, Opening, Plan, RoomOf, Said,
    SeatStorage, Service, Share, Sizes, Socket, SocketLanes, StopLane, Waiting, WithTcp, born,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::ip::Dscp;

use crate::cases::{COUNTED, WARM, mark};

mod peer;
use peer::Peer;

const SIZE: usize = 1500;
const DATAGRAMS: usize = 64;
const CREDITS: usize = DATAGRAMS;
const RECEIVED: usize = DATAGRAMS;
const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const PEER_IP: [u8; 4] = [192, 0, 2, 2];
/// The octets of a datagram that fills an Ethernet's packet.
const WHOLE: usize = 1472;

/// The octets of a whole segment's text.
const TEXT: usize = 1460;
/// The port that is served, over UDP and over TCP.
const SERVED: u16 = 7;

/// The plan of the station's image.
struct Shares;
impl Plan<1> for Shares {
    const SEATS: [Share; 1] = [Share::new(32, 32, 8).unwrap()];
    const WAITING: Waiting = Waiting::new(1, 1).unwrap();
    const DATAGRAMS: usize = DATAGRAMS + 4;
}

const NONE: Dscp = Dscp::new(0).unwrap();
impl Birth<1> for Shares {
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
    { Shares::PLACES },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
    2,
    1,
>;
type Lanes<'t, B> = SocketLanes<'t, 't, B, SIZE, RECEIVED, CREDITS>;
type Net<'t, B> = Service<'t, B, SIZE, 1, CREDITS, RECEIVED, 4, Wire, WithTcp>;
type Udp<'t, B> = Socket<'t, 't, B, SIZE, RECEIVED, CREDITS>;

/// What the bridge to a radio says of a buffer of a station's: it reaches everyone, and is for one priority. A port
/// that says [`Asked::ANY`] spares the network a walk which the radio's does not.
const ASKED: Asked = Asked {
    reaches: Reaches::Everyone,
    priorities: Priorities::NONE.with(Priority::BEST_EFFORT),
};

/// The port: a wire whose peer answers what asks for its address.
struct Wire {
    /// Something waits, by the network's word, since a buffer was lent last.
    raised: bool,
    buffer: Vec<u8>,
    /// What comes, which a case adds to while the service has the wire.
    incoming: Rc<RefCell<VecDeque<Vec<u8>>>>,
    /// The last frame of a datagram that the network wrote.
    last: Rc<RefCell<Vec<u8>>>,
    /// The frames with a whole segment that went.
    whole: Rc<Cell<usize>>,
    /// The buffers that it lends a turn, and those of this turn that are left.
    a_turn: usize,
    left: usize,
}

/// No buffer of the wire's is kept.
struct Held;
impl EthernetFrame for Held {
    fn view(&mut self) -> Result<EthernetFrameView<'_>, FrameLengthError> {
        Err(FrameLengthError::OutsideStorage)
    }
}

impl FramePort for Wire {
    const STATIONS: usize = 0;
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }
    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }
    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.raised = true;
        Way::Raised(ASKED)
    }
    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        if !self.raised || self.left == 0 {
            return Lent::None;
        }
        self.left -= 1;
        self.raised = false;
        match write(ASKED, &mut Slot::new(&mut self.buffer)) {
            Answer::Unused => {}
            Answer::Written { frame, more } => {
                self.raised = more != More::NONE;
                if frame.octets() > TEXT {
                    self.whole.set(self.whole.get() + 1);
                }
                match EthernetHeader::parse(&self.buffer).map(|(header, _)| header.ether_type) {
                    Ok(EtherType::ARP) => self.incoming.borrow_mut().push_back(answer()),
                    Ok(EtherType::IPV4) if self.last.borrow().is_empty() => {
                        self.last.borrow_mut().extend_from_slice(&self.buffer);
                    }
                    _ => {}
                }
            }
        }
        Lent::One
    }
}
/// The peer's address, told.
fn answer() -> Vec<u8> {
    let mut frame = EthernetHeader {
        destination: Eui48::new(LOCAL),
        source: Eui48::new(PEER),
        ether_type: EtherType::ARP,
    }
    .to_bytes()
    .to_vec();
    let mut packet = [0; arp::PACKET_LEN];
    let _ = Arp {
        operation: Operation::Reply,
        sender_hardware: Eui48::new(PEER),
        sender_protocol: Ipv4Address::new(PEER_IP),
        target_hardware: Eui48::new(LOCAL),
        target_protocol: Ipv4Address::new(OUR_IP),
    }
    .write(&mut packet);
    frame.extend_from_slice(&packet);
    frame
}

impl PortWakes for Wire {
    fn register(&mut self, _: &mut Context<'_>) -> Poll<()> {
        let more = self.raised && self.left == 0;
        self.left = self.a_turn;
        if self.incoming.borrow().is_empty() && !more {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl FrameSource for Wire {
    const BRINGER: Bringer = Bringer::TakesTheHart;
    type Held = Held;
    type CopyPlace = NoPlace;
    fn take_places(&mut self, _: impl FnMut() -> Option<NoPlace>) {}
    fn poll_home(&mut self, _: &mut Context<'_>, _: impl FnMut(NoPlace)) -> Poll<()> {
        Poll::Ready(())
    }
    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Held, NoPlace> {
        let Some(frame) = self.incoming.borrow_mut().pop_front() else {
            return Taken::Empty;
        };
        if let Ok((header, payload)) = EthernetHeader::parse(&frame) {
            let _ = read(
                EthernetFrameView {
                    destination: header.destination,
                    source: header.source,
                    ether_type: header.ether_type,
                    payload,
                },
                Holding::Copied(CopyReason::Format),
            );
        }
        Taken::Read
    }
    fn link(&self) -> LinkSnapshot {
        LinkSnapshot {
            state: LinkState::Up,
            epoch: 1,
            changes: 0,
        }
    }
}

/// The time of a case, which stands.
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

/// Whether the service was woken.
struct Flag(AtomicBool);
impl alloc::task::Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `at_once` whole datagrams of a program's at a time, over a port that lends `a_turn` buffers a turn.
pub(crate) fn run(at_once: usize, a_turn: usize) {
    with_local_network(|right| network(right, at_once, a_turn, Goes::Out));
}

/// `at_once` whole datagrams for a program at a time, each read and let go.
pub(crate) fn hears(at_once: usize) {
    with_local_network(|right| network(right, at_once, at_once, Goes::In));
}

/// `at_once` whole segments of a stream at a time, `goes` their way.
pub(crate) fn streams(at_once: usize, goes: Stream) {
    with_local_network(|right| network(right, at_once, DATAGRAMS, Goes::Stream(goes)));
}

/// Which way the datagrams of a case go.
#[derive(Clone, Copy)]
enum Goes {
    Out,
    In,
    /// None goes: the case is of the server's one connection.
    Stream(Stream),
}

/// What is counted of a stream.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Stream {
    /// A program's texts, a segment each, until the service waits. What acknowledges them comes behind the go.
    Out,
    /// The one acknowledgement of so many.
    Acknowledged,
    /// Those of the peer that lie at the port, each read by a program and let go. The network acknowledges every
    /// other one.
    In,
}

/// What `future` has by now.
fn by_now<T>(cx: &mut Context<'_>, future: impl Future<Output = T>) -> Option<T> {
    match pin!(future).poll(cx) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// `frame` as its receiver would send it back: each pair of addresses and of ports is swapped, which no sum tells.
fn back(mut frame: Vec<u8>) -> Vec<u8> {
    // The stations, the addresses of a header without options, and the ports.
    for (at, long) in [(0, 6), (26, 4), (34, 2)] {
        if let Some(pair) = frame.get_mut(at..at + 2 * long) {
            pair.rotate_left(long);
        }
    }
    frame
}

fn network<'t, B: Brand + 't>(right: NetworkClaim<B>, at_once: usize, a_turn: usize, goes: Goes) {
    let table = Box::leak(Box::new(Storage::<'t, B>::uninit()));
    let terms = TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60))
        .ok()
        .unwrap();
    let blocks = Box::leak(Box::new(
        BlockStorage::<'t, SIZE, { Shares::POOL }>::uninit(),
    ));
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, Shares, SIZE, 1> = born(right, blocks, table, terms, Secret::new([1, 2]));
    let ipv4 = Ipv4::new(
        Ipv4Address::new(OUR_IP),
        PrefixLength::constant::<24>(),
        None,
    )
    .ok()
    .unwrap();
    let interface = Interface::new(
        Eui48::new(LOCAL),
        ipv4,
        Mtu::ETHERNET,
        Age::new(Duration::from_secs(5)).unwrap(),
    );
    let (_stop, stop) = Box::leak(Box::new(StopLane::empty())).split();
    let (seats, [mut server]) = seats.open(SeatStorage::<'t, 't, B, SIZE, 1>::place(Box::leak(
        Box::new_uninit(),
    )));
    let lanes = Lanes::<'t, B>::place(Box::leak(Box::new_uninit()));
    let room: &'t mut RoomOf<Net<'t, B>> = Box::leak(Box::default());
    let (mut service, mut udp): (_, Udp<'t, B>) = Service::place_with::<Shares, 1>(
        room,
        Opening {
            brand,
            pool,
            interface,
            groups: &mut [],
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
    let (incoming, last) = (
        Rc::<RefCell<VecDeque<_>>>::default(),
        Rc::<RefCell<_>>::default(),
    );
    let whole = Rc::<Cell<usize>>::default();
    let mut wire = Wire {
        raised: false,
        buffer: vec![0; 1600],
        incoming: incoming.clone(),
        last: last.clone(),
        whole: whole.clone(),
        a_turn,
        left: a_turn,
    };
    let flag = Arc::new(Flag(AtomicBool::new(true)));
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    udp.reserve_ahead(16);
    let to = Remote {
        address: Ipv4Address::new(PEER_IP),
        port: 9,
    };
    let mut events = ();
    let mut serves = pin!(service.run(&mut wire, &Still, &mut events));
    macro_rules! rests {
        () => {
            while flag.0.swap(false, Ordering::Relaxed) {
                let _ = serves.as_mut().poll(&mut cx);
            }
        };
    }
    rests!();
    if let Goes::Stream(counted) = goes {
        macro_rules! comes {
            ($frame:expr) => {
                incoming.borrow_mut().push_back($frame);
                flag.0.store(true, Ordering::Relaxed);
            };
        }
        let marks = |of: u32, this: bool| {
            if this {
                mark(of);
            }
        };
        // The server asks for who comes, and somebody does.
        let mut accepts = pin!(server.accept());
        let Poll::Pending = accepts.as_mut().poll(&mut cx) else {
            panic!("nobody came yet");
        };
        flag.0.store(true, Ordering::Relaxed);
        rests!();
        let (mut peer, syn) = Peer::opens();
        last.borrow_mut().clear();
        comes!(syn);
        rests!();
        peer.is_answered(&last.borrow());
        comes!(peer.acknowledges());
        rests!();
        let Poll::Ready(Ok(mut connection)) = accepts.as_mut().poll(&mut cx) else {
            panic!("it is open");
        };
        let (mut writer, mut reader) = connection.halves();
        rests!();
        for go in 1..=WARM + COUNTED {
            let counts = go > WARM;
            if counted == Stream::In {
                for _ in 0..at_once {
                    comes!(peer.says());
                }
                marks(1, counts);
                let mut left = at_once * TEXT;
                while left != 0 {
                    rests!();
                    match by_now(&mut cx, reader.received()) {
                        Some(Said::Text(text)) => left -= text.octets().len(),
                        None if flag.0.load(Ordering::Relaxed) => {}
                        _ => panic!("the peer said more"),
                    }
                }
                rests!();
                marks(2, counts);
                continue;
            }
            marks(1, counts && counted == Stream::Out);
            let mut left = at_once;
            while left != 0 {
                // The service grants blocks a turn.
                let Some(Ok(mut room)) = by_now(&mut cx, writer.reserve()) else {
                    if !flag.0.load(Ordering::Relaxed) {
                        panic!("the peer acknowledged the last go's");
                    }
                    rests!();
                    continue;
                };
                left -= 1;
                if room.set_length(TEXT).is_err() || room.send().is_err() {
                    panic!("the stream goes on");
                }
            }
            rests!();
            marks(2, counts && counted == Stream::Out);
            // A young stream sends fewer at once than it has, until its peer acknowledged some.
            let mut left = at_once;
            loop {
                let went = whole.take();
                if went == 0 || counts && went != at_once {
                    panic!("they go at once");
                }
                peer.reads(went);
                comes!(peer.acknowledges());
                left -= went;
                if left == 0 {
                    break;
                }
                rests!();
            }
            marks(1, counts && counted == Stream::Acknowledged);
            rests!();
            marks(2, counts && counted == Stream::Acknowledged);
        }
        return;
    }
    if let Goes::In = goes {
        // One that goes out shows what one that comes looks like.
        while last.borrow().is_empty() {
            if let Ok(Some(mut block)) = udp.try_reserve() {
                let _ = block.set_length(WHOLE);
                drop(udp.send(to, block));
            }
            flag.0.store(true, Ordering::Relaxed);
            rests!();
        }
        udp.reserve_ahead(1);
        let frame = back(last.take());
        for go in 1..=WARM + COUNTED {
            incoming
                .borrow_mut()
                .extend((0..at_once).map(|_| frame.clone()));
            flag.0.store(true, Ordering::Relaxed);
            if go > WARM {
                mark(1);
            }
            let mut left = at_once;
            rests!();
            while left != 0 {
                if udp.try_receive().is_none() {
                    panic!("it came");
                }
                left -= 1;
            }
            rests!();
            if go > WARM {
                mark(2);
            }
        }
        return;
    }
    for go in 1..=WARM + COUNTED {
        // Blocks lie ready before the count begins, as in a steady flow.
        while udp.try_reserve().is_ok_and(|block| block.is_none()) {
            flag.0.store(true, Ordering::Relaxed);
            rests!();
        }
        if go > WARM {
            mark(1);
        }
        let mut left = at_once;
        while left != 0 {
            let Ok(Some(mut block)) = udp.try_reserve() else {
                rests!();
                continue;
            };
            let _ = block.set_length(WHOLE);
            if udp.send(to, block).is_err() {
                panic!("it has a credit");
            }
            left -= 1;
        }
        rests!();
        if go > WARM {
            mark(2);
        }
    }
}
