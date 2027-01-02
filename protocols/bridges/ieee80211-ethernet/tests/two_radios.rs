//! Two whole radios of ours over one air, a station and an access point, each with a network of ours behind its
//! engine: from both starts until the keys are erased and every buffer and block is home. The controllers, the
//! engines, the installations' machines, the bridges and the networks are those of an image; the ports are models,
//! and the time is virtual.

use core::num::NonZeroU16;
use oer_protocols_network_core::NoTcp;
use std::cell::{Cell, RefCell};
use std::future::{Future, poll_fn};
use std::mem::MaybeUninit;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::{Lanes, Marks, RadioEnd as _};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::Signal;
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, OnItsOwnHart, Receives, Room, Sends,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_ieee80211_testing_radios::engine::{Behind, MSDU};
use oer_protocols_ieee80211_testing_radios::ether::{self, End, Trouble, Went};
use oer_protocols_ieee80211_testing_radios::network::{Network, OWN};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Own, Pace, Plan, PowerSave, STEADY, Shown, Told, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use oer_protocols_network_contracts_ethernet::CopyPlace;
use oer_protocols_network_core::{
    Age, Arrival, Away, BlockStorage, Brand, CopyPlaces, Interface, Ipv4, LeaseTable, LeaseTime,
    Link, Mtu, NetworkClaim, PrefixLength, Probe, Remote, Server, Servers, Serving, ServingMtu,
    Terms, claim, with_local_network,
};
use oer_protocols_network_runtime::{
    ConfigurationWatch, LongestTurn, MemoryPolicy, Opening, RoomOf, Service, Socket, SocketLanes,
    StopLane, Watch,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;

const SIZE: usize = 1500;
const BLOCKS: usize = 24;
/// The buffers that either engine lends at once.
const LENT: usize = 8;
const UNITS: usize = 2;
const COPIES: usize = 2;
const fn lane(peers: usize) -> usize {
    LENT + peers + UNITS + COPIES + 1
}
const STATION_LANE: usize = lane(both::PEERS);
const ACCESS_POINT_LANE: usize = lane(own::PEERS);

type Radio<'p, C, const PEERS: usize, const LANE: usize> = bridge::Radio<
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
    OnItsOwnHart,
>;
type Port<'p, C, const PEERS: usize, const LANE: usize> = bridge::Port<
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
    OnItsOwnHart,
>;
type Net<'n, B, const PEERS: usize, const LANE: usize> = Service<
    'n,
    B,
    SIZE,
    2,
    4,
    4,
    4,
    Port<'n, Away<'n, B, SIZE>, PEERS, LANE>,
    NoTcp,
    (),
    (),
    Server<'n>,
>;
type OurSocket<'n, B> = Socket<'n, 'n, B, SIZE, 4, 4>;

const SERVER_IP: [u8; 4] = [192, 0, 2, 1];
const FIRST_IP: [u8; 4] = [192, 0, 2, 100];
const PORT: u16 = 5000;
const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const AGE: Age = Age::new(Duration::from_secs(60)).unwrap();
/// How far apart the datagrams of an application are, and how long each is.
const APART: Duration = Duration::from_millis(100);
const OCTETS: usize = 100;

static POLICY: RetryPolicy = retry(Attempts::Endless);

/// Whether the network's task was woken.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A datagram by its number, and when it was given or came.
type Counted = (u8, Instant);

/// What a network's task and its applications showed, and what the data's level tells the task.
#[derive(Debug, Default)]
struct Notes {
    leased: Cell<Option<Ipv4Address>>,
    given: RefCell<Vec<Counted>>,
    came: RefCell<Vec<Counted>>,
    stopped: Cell<bool>,
    binding_ends: Cell<bool>,
    /// All that it had of its pool is home.
    rests: Cell<bool>,
}

/// Our network behind an engine: the bridge's end on the data's level, and the network's task, which has its turn
/// as a pass begins.
struct Ours<'n, C, const PEERS: usize, const LANE: usize> {
    radio: &'n mut Radio<'n, C, PEERS, LANE>,
    task: Pin<Box<dyn Future<Output = ()> + 'n>>,
    clock: &'n VirtualClock,
    notes: &'n Notes,
    stop: Box<dyn Fn() + 'n>,
    woken: Arc<Woken>,
    says: Signal,
    /// The radio is taken down, and every place that it copied into went home.
    copies: Copies,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Copies {
    Live,
    End,
    Home,
}

impl<'net, C, const PEERS: usize, const LANE: usize> Behind<PEERS> for Ours<'net, C, PEERS, LANE>
where
    C: CopyPlace,
{
    fn is_now(&mut self, now: Instant) {
        if self.clock.now() < now {
            self.clock.advance_to(now);
        }
        let waker = Waker::from(Arc::clone(&self.woken));
        for turn in 0.. {
            assert!(turn < 100, "a network that never waits");
            if !self.woken.0.swap(false, Ordering::SeqCst) {
                break;
            }
            let mut cx = Context::from_waker(&waker);
            assert!(self.task.as_mut().poll(&mut cx).is_pending());
        }
        if self.notes.stopped.take() {
            self.says = Signal::Raised;
        }
        if self.copies == Copies::End {
            let mut cx = Context::from_waker(Waker::noop());
            if self.radio.poll_end_copies(&mut cx).is_ready() {
                self.copies = Copies::Home;
            }
        }
    }

    fn deadline(&self) -> Option<Instant> {
        if self.woken.0.load(Ordering::SeqCst) {
            return Some(self.clock.now());
        }
        self.clock.next_deadline()
    }

    fn stops(&mut self) {
        (self.stop)();
    }

    fn stopped(&mut self) -> Signal {
        core::mem::take(&mut self.says)
    }

    fn binding_ends(&mut self) {
        self.notes.binding_ends.set(true);
        self.woken.0.store(true, Ordering::SeqCst);
        self.copies = Copies::End;
    }
}

impl<'net, C, const PEERS: usize, const LANE: usize> NetworkWake for Ours<'net, C, PEERS, LANE>
where
    C: CopyPlace,
{
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |ready: Poll<()>| match ready {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.radio.poll_sends(cx)),
            receives: signal(self.radio.poll_receives(cx)),
        }
    }
}

impl<'net, C, const PEERS: usize, const LANE: usize> Receives<ModelLent, PEERS>
    for Ours<'net, C, PEERS, LANE>
where
    C: CopyPlace,
{
    fn round_begins(&mut self) {
        self.radio.round_begins();
    }
    type Cell<'n>
        = <Radio<'net, C, PEERS, LANE> as Receives<ModelLent, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <Radio<'net, C, PEERS, LANE> as Receives<ModelLent, PEERS>>::Places<'n>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> Room {
        Receives::<ModelLent, PEERS>::room(&*self.radio, peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        Receives::<ModelLent, PEERS>::give(&mut *self.radio, peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        Receives::<ModelLent, PEERS>::places(&mut *self.radio, peer, most)
    }
}

impl<'net, C, const PEERS: usize, const LANE: usize> Sends<ModelRoom, PEERS, MSDU>
    for Ours<'net, C, PEERS, LANE>
where
    C: CopyPlace,
{
    const BUFFERS: usize = LENT;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.radio.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.radio.left(peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.radio.raised(into);
    }
    type Way<'n>
        = <Radio<'net, C, PEERS, LANE> as Sends<ModelRoom, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        Sends::<ModelRoom, PEERS, MSDU>::way(&mut *self.radio, peer)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        self.radio.answer()
    }
}

/// An application that gives a datagram to the other side every [`APART`], and keeps what comes: a station's
/// begins when it has an address, and an access point's when somebody spoke to it.
async fn talks<B: Brand>(
    mut socket: OurSocket<'_, B>,
    mut remote: Option<Remote>,
    mut watch: Watch<'_>,
    clock: &VirtualClock,
    notes: &Notes,
) {
    if remote.is_some() {
        while notes.leased.get().is_none() {
            let Some(said) = watch.changed().await else {
                return;
            };
            notes.leased.set(said.ipv4().map(|own| own.address()));
        }
    }
    let mut next = clock.now();
    loop {
        let came = {
            let mut receives = pin!(socket.receive());
            let mut waits = pin!(clock.wait_until(next));
            poll_fn(|cx| match receives.as_mut().poll(cx) {
                Poll::Ready(came) => Poll::Ready(Some(came)),
                Poll::Pending => waits.as_mut().poll(cx).map(|()| None),
            })
            .await
        };
        match came {
            Some(Ok(Arrival::Datagram(datagram))) => {
                let octets = datagram.block.octets();
                let number = octets[0];
                assert_eq!(octets, [number; OCTETS], "it comes as it was given");
                notes.came.borrow_mut().push((number, clock.now()));
                remote.get_or_insert(datagram.remote);
                continue;
            }
            Some(Ok(Arrival::Undelivered(why))) => panic!("{why:?}"),
            Some(Err(_)) => return,
            None => next = next.saturating_add(APART),
        }
        let Some(remote) = remote else { continue };
        let number = u8::try_from(notes.given.borrow().len()).unwrap();
        let Ok(mut block) = socket.reserve().await else {
            return;
        };
        block.fill(&[number; OCTETS]).unwrap();
        if socket.credit().await.is_err() {
            return;
        }
        notes.given.borrow_mut().push((number, clock.now()));
        // What becomes of it the other side shows.
        let Ok(sent) = socket.send(remote, block) else {
            panic!("a credit is there");
        };
        drop(sent);
    }
}

/// A network of ours of `interface` in the brand of `right`, whose application asks `remote` or waits for one.
fn network<'n, B: Brand + 'n, const PEERS: usize, const LANE: usize>(
    right: NetworkClaim<B>,
    interface: Interface<Server<'n>>,
    of: bridge::Interface,
    remote: Option<Remote>,
    notes: &'n Notes,
) -> Ours<'n, Away<'n, B, SIZE>, PEERS, LANE> {
    let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::starting_at(Instant::EPOCH)));
    let waker = AtomicWaker::new;
    let lanes = Box::leak(Box::new(Lanes::new(
        waker(),
        waker(),
        waker(),
        waker(),
        waker(),
        waker(),
    )));
    let places = Box::leak(Box::new((MaybeUninit::uninit(), MaybeUninit::uninit())));
    let (radio, port) = lanes.split(
        Box::leak(Box::new(Marks::new())),
        (&mut places.0, &mut places.1),
        of,
    );
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
    let (pool, brand) = claim(right, memory);
    let (pool, [group, copies]) = pool.groups([BLOCKS, COPIES]);
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let opening = Opening {
        brand,
        pool: pool.plain(),
        interface,
        tcp: NoTcp,
        memory: MemoryPolicy::KEEP,
        turn: LongestTurn::CHAIN,
        stop: stopping,
        producer: (),
        diagnostics: (),
        seats: (),
        names: (),
    };
    let room: &'n mut RoomOf<Net<'n, B, PEERS, LANE>> = Box::leak(Box::default());
    let mut service = Service::place(room, opening);
    service.copy_into(copies, PLACES);
    let watch = service.watch(Box::leak(Box::new(ConfigurationWatch::new())));
    let resting = SocketLanes::place(Box::leak(Box::new_uninit()));
    let socket = service.bind(PORT, Dscp::default(), group, resting);
    let mut application = Box::pin(talks(socket.ok().unwrap(), remote, watch, clock, notes));
    let task = Box::pin(async move {
        let mut serves = Box::pin(async {
            service.run(port, clock, &mut ()).await;
            notes.stopped.set(true);
            // The binding lives until the radio's side ends it.
            poll_fn(|_| match notes.binding_ends.get() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            })
            .await;
            service.recall(port).await;
            service.end();
            service.rests().await;
            assert_eq!(service.pool().outstanding(), 0, "every block is home");
            notes.rests.set(true);
        });
        let (mut served, mut ended) = (false, false);
        poll_fn(|cx| {
            served = served || serves.as_mut().poll(cx).is_ready();
            if !ended && application.as_mut().poll(cx).is_ready() {
                ended = true;
            }
            Poll::<()>::Pending
        })
        .await;
    });
    Ours {
        radio,
        task,
        clock,
        notes,
        stop: Box::new(move || stop.try_send(()).expect("it is stopped once")),
        woken: Arc::new(Woken(AtomicBool::new(true))),
        says: Signal::Quiet,
        copies: Copies::Live,
    }
}

/// What a run showed of both sides.
struct Shows {
    station: (Shown, Notes),
    access_point: (Shown, Notes),
    went: Vec<Went>,
}

/// Our station by the script `joins` and our access point by `serves`, a network behind each, over one air with
/// `trouble` of one frame.
fn meets(
    network_is: Network,
    (joins, serves): (&[Do], &[Do]),
    trouble: Option<(usize, Trouble)>,
) -> Shows {
    let plan = |script, ether| Plan {
        by: By::Engine,
        script,
        policy: &POLICY,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network: network_is,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        // Both have QoS and ask for agreements.
        talks: 1,
        power_save: PowerSave::Awake,
    };
    let terms = Terms::<2>::new(Serving {
        address: Ipv4::new(
            Ipv4Address::new(SERVER_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        first: Ipv4Address::new(FIRST_IP),
        router: None,
        servers: Servers::default(),
        lease: LeaseTime::from_secs(600).unwrap(),
        offer: Duration::from_secs(30),
        kept: Duration::from_secs(20),
        declined: Duration::from_secs(60),
        probe: Probe::Wait(Duration::from_millis(500)),
        link: Link::OthersMayServe,
    })
    .unwrap();
    let mut table = LeaseTable::new(terms);
    let (of_station, of_access_point) = (Notes::default(), Notes::default());
    let (station, access_point, went) = with_local_network(|first| {
        with_local_network(|second| {
            let leases = Interface::dhcp(Eui48::new(OWN), Mtu::ETHERNET, AGE, 5);
            let remote = Remote {
                address: Ipv4Address::new(SERVER_IP),
                port: PORT,
            };
            let station = network::<_, _, STATION_LANE>(
                first,
                leases,
                bridge::Interface::Station,
                Some(remote),
                &of_station,
            );
            let serving = Interface::serving(
                Eui48::new(both::ACCESS_POINT),
                ServingMtu::ETHERNET,
                AGE,
                table.server(),
            );
            let access_point = network::<_, _, ACCESS_POINT_LANE>(
                second,
                serving,
                bridge::Interface::AccessPoint,
                None,
                &of_access_point,
            );
            ether::meet(
                trouble,
                async |end: End| both::lives(&plan(joins, end), station).await,
                async |end: End| own::lives(&plan(serves, end), access_point).await,
            )
        })
    });
    Shows {
        station: (station, of_station),
        access_point: (access_point, of_access_point),
        went,
    }
}

/// The station joins, looks for other networks under its link, has its port stop, comes back and shuts down. It is
/// away from its channel for some 22 ms from 6.49 s on, and a datagram of the access point's is given at 6.5 s.
const JOINS: &[Do] = &[
    Do::Connect,
    Do::Waits(4_990),
    Do::Scan,
    Do::Waits(3_000),
    Do::Stops,
    Do::Waits(5_000),
    Do::ShutDown,
];
/// Our network is there all the while, and shuts down behind its client.
const SERVES: &[Do] = &[Do::Start, Do::Waits(20_000), Do::ShutDown];

const LLC_EAPOL: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
/// The bits of a Frame Control field's second octet: IEEE Std 802.11-2024, 9.2.4.1.1.
const POWER_MANAGEMENT: u8 = 0x10;
const PROTECTED: u8 = 0x40;

/// The first octet of a data frame, a QoS Data and a QoS Null: 9.2.4.1.3.
const DATA: u8 = 0x08;
const QOS_DATA: u8 = 0x88;
const QOS_NULL: u8 = 0xc8;

/// Who sent each unprotected EAPOL frame, all of them QoS Data.
fn handshakes(went: &[Went]) -> Vec<usize> {
    let of = |header: usize, went: &Went| {
        went.frame[1] & PROTECTED == 0 && went.frame.get(header..header + 8) == Some(&LLC_EAPOL)
    };
    let plain = |went: &&Went| went.frame[0] == DATA && of(24, went);
    assert!(went.iter().find(plain).is_none(), "both sides have QoS");
    let sent = went
        .iter()
        .filter(|went| went.frame[0] == QOS_DATA && of(26, went));
    sent.map(|went| went.from).collect()
}

/// Each number of `came` was given, once and in its order, and none is missing but for those given in `gap`.
fn arrives(given: &[Counted], came: &[Counted], gap: std::ops::Range<Instant>) {
    assert!(came.is_sorted_by(|one, next| one.0 < next.0), "{came:?}");
    let last = came.last().expect("something came").0;
    for (number, at) in given.iter().filter(|(number, _)| *number <= last) {
        let arrived = came.iter().any(|(came, _)| came == number);
        assert!(arrived || gap.contains(at), "{number} of {at:?}");
    }
}

/// Both ends whole: no key in either port, every block, place and buffer home.
fn is_over(shows: &Shows) {
    for (shown, notes) in [&shows.station, &shows.access_point] {
        assert_eq!(shown.told.last(), Some(&Told::Retired));
        assert_eq!(shown.keys, 0);
        assert!(!shown.on && notes.rests.get());
    }
}

/// From both starts until the keys are erased: the station joins and leases, datagrams go both ways, also through a
/// search under the link and behind a link that came back, and both shut down.
#[test]
fn a_station_lives_from_its_start_until_its_keys_are_erased() {
    for network in [Network::Open, Network::Wpa2, Network::Wpa3] {
        let shows = meets(network, (JOINS, SERVES), None);
        is_over(&shows);
        let Shows {
            station: (station, of_station),
            access_point: (access_point, of_access_point),
            went,
        } = &shows;
        let [linked, scanned, interrupted, again, _] = station.told[..] else {
            panic!("{network:?} {:?}", station.told);
        };
        assert_eq!(
            [linked, scanned, again],
            [
                Told::Linked,
                Told::Scanned { whole: true },
                Told::LinkedAgain
            ]
        );
        assert!(matches!(interrupted, Told::Interrupted { .. }));
        let joined = Told::Own(Own::Joined(OWN[5]));
        let clients = [joined, joined, Told::Own(Own::Left(OWN[5]))];
        assert_eq!(access_point.told[1..4], clients, "{network:?}");
        assert_eq!(of_station.leased.get(), Some(Ipv4Address::new(FIRST_IP)));

        // What was given while the link was gone may be lost, and nothing else.
        let begins = Instant::from_micros(1);
        let [gone, back] = [2, 3].map(|at: usize| begins.saturating_add(station.at[at]));
        let margin = Duration::from_millis(1);
        let gap = gone..back.saturating_add(margin);
        for (from, to) in [(of_station, of_access_point), (of_access_point, of_station)] {
            let (given, came) = (from.given.borrow(), to.came.borrow());
            arrives(&given, &came, gap.clone());
            assert!(came.first().unwrap().1 < gone && back < came.last().unwrap().1);
        }

        // It says that it sleeps and that it is back, and what was given meanwhile waits for that.
        let nulls: Vec<_> = went
            .iter()
            .filter(|went| went.frame[0] == QOS_NULL)
            .map(|went| (went.from, went.frame[1] & POWER_MANAGEMENT != 0, went.at))
            .collect();
        let [(0, true, sleeps), (0, false, wakes)] = nulls[..] else {
            panic!("{network:?} {nulls:?}");
        };
        let given = of_access_point.given.borrow();
        let meanwhile = given.iter().find(|(_, at)| sleeps < *at && *at < wakes);
        let (number, _) = meanwhile.expect("one is given while it is away");
        let came = of_station.came.borrow();
        let (_, at) = came.iter().find(|(came, _)| came == number).unwrap();
        assert!(*at > wakes, "{network:?}");

        // Messages 1 to 4 of each link, whose data is sealed.
        let messages: &[usize] = match network {
            Network::Open => &[],
            Network::Wpa2
            | Network::Wpa2AndWpa3
            | Network::Overridden
            | Network::TransitionOver
            | Network::Wpa3 => &[1, 0, 1, 0, 1, 0, 1, 0],
        };
        let said = handshakes(went);
        if network != Network::Open {
            // Both protect their management frames, by WPA2 too. The access point says that the old link is gone,
            // takes the station and begins the handshake, all at once, and the station hears all three.
            assert_eq!(station.unheard, 0);
        }
        assert_eq!(said, messages, "{network:?}");
        let sealed = |went: &&Went| went.frame[0] == QOS_DATA && went.frame[1] & PROTECTED != 0;
        assert_eq!(
            went.iter().any(|went| sealed(&went)),
            network != Network::Open
        );
    }
}

/// One frame of either side is lost behind its acknowledgement, heard twice or late, from the first Probe Request
/// until the station has its lease: it has one all the same, datagrams go both ways, and both ends come home whole.
#[test]
fn a_frame_in_trouble_keeps_no_station_from_its_address() {
    let script: (&[Do], &[Do]) = (
        &[Do::Connect, Do::Waits(12_000), Do::ShutDown],
        &[Do::Start, Do::Waits(14_000), Do::ShutDown],
    );
    let undisturbed = meets(Network::Open, script, None);
    let (_, first) = undisturbed.station.1.given.borrow()[0];
    let frames = undisturbed
        .went
        .iter()
        .filter(|went| went.at <= first)
        .count();
    assert!(frames > 10, "{frames}");
    let mut later = 0;
    for which in 0..frames {
        for trouble in [
            Trouble::Lost,
            Trouble::Twice,
            Trouble::Late(Duration::from_millis(30)),
        ] {
            let shows = meets(Network::Open, script, Some((which, trouble)));
            is_over(&shows);
            let (of_station, of_access_point) = (&shows.station.1, &shows.access_point.1);
            let why = format!("{which} {trouble:?} {:?}", shows.station.0.told);
            assert_eq!(
                of_station.leased.get(),
                Some(Ipv4Address::new(FIRST_IP)),
                "{why}"
            );
            for notes in [of_station, of_access_point] {
                assert!(notes.came.borrow().len() > 10, "{why}");
            }
            later += usize::from(first < of_station.given.borrow()[0].1);
        }
    }
    assert!(later > frames / 2, "a frame in trouble costs time: {later}");
}
