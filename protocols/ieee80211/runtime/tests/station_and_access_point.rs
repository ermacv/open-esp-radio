//! The two tasks of a radio with a station and an access point, and an application beside them: each is polled when
//! its own waker was woken and never else, so a wake that nobody gives shows as a rest that does not end.
//!
//! The level is over the model port, on whose air are the station's network and the test's clients.

use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::task::Wake;

use embassy_futures::join::join;
use oer_portable_crypto_contracts_engine::curve::{Completion, Engine, Operation};
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Circulating, Circulation, Grant};
use oer_portable_memory_placement::{Ground, Next, Once, Own, Right, Rights, own_series};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{Install, PhyRate, PortPools, RxMeta};
use oer_protocols_ieee80211_core_arbiter::ArbiterPolicy;
use oer_protocols_ieee80211_core_controller::access_point::Started;
use oer_protocols_ieee80211_core_controller::both::Each;
use oer_protocols_ieee80211_core_controller::clients::Clients;
use oer_protocols_ieee80211_core_controller::retry::Attempts;
use oer_protocols_ieee80211_core_controller::station::{Connected, StationPolicy};
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BothAddresses, BssEndWord, BssTickets, BssWord, ClientEndWord, ClientWord,
    EndWord, EngineOfBoth, FragmentContext, FrameEnd, InterfacePolicy, QueryWord, ReceivePolicy,
    STATION_COMMANDS, StationTickets, StationWord, Turn, WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPointPermits, BssPermits, ClientRooms, ClientTickets,
};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApClientLimit, ApProfile, ApSecurity};
use oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity;
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, LaneTickets, OfClient};
use oer_protocols_ieee80211_runtime::access_point_alone::{
    self, ExchangesAtOnce, Handles, NetworkStands,
};
use oer_protocols_ieee80211_runtime::curve;
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_runtime::handles::{self, Station, StationWatch};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Between, BothEnds, Up};
use oer_protocols_ieee80211_runtime::program::RadioStopDesk;
use oer_protocols_ieee80211_runtime::station::{self, StationTicket};
use oer_protocols_ieee80211_runtime::station_alone::application::{self, LinkStands};
use oer_protocols_ieee80211_runtime::station_and_access_point::{
    self, AccessPointOf, Answers, ArbiterOf, AtRest, Composed, ControllerOf, Ends, Grounds, Lent,
    Policies, Program, StationOf,
};
use oer_protocols_ieee80211_runtime::{radio, secret};
use oer_protocols_ieee80211_testing_model::engines::software;
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelBlock,
    ModelCaps, ModelLent, ModelMeta, ModelPort, Programmed, StationAccessPointModel,
};
use oer_protocols_ieee80211_testing_radios::both::PEERS;
use oer_protocols_ieee80211_testing_radios::both::{
    ACCESS_POINT, CLIENTS, OWN_SSID, access_point_configuration, channels,
};
use oer_protocols_ieee80211_testing_radios::engine::{MSDU, Nobody};
use oer_protocols_ieee80211_testing_radios::network::{Air, NETWORK_ON, Network, OWN, client};
use oer_protocols_ieee80211_testing_radios::stand::{
    BEHIND_A_LINK, Draws, FOREVER, PortOn, PowerSave, STEADY, UNITS, WINDOW, channel,
    configuration, leaked, ms, port_on, profile, retry,
};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::branded;

own_series! { Lives; Together; Stopped; Untouched; }
type OfRadio<T> = Right<Own<T>>;
type OfStation<T> = Right<Next<Next<Next<Next<Next<Next<Own<T>>>>>>>>;
type OfBss<T> = Right<Next<Own<T>>>;
type OfClients<T> = Right<Next<Next<Own<T>>>>;
type OfQueries<T> = Right<Next<Next<Next<Own<T>>>>>;
type OfWatches<T> = Right<Next<Next<Next<Next<Own<T>>>>>>;
type OfUnits<T> = Right<Next<Next<Next<Next<Next<Own<T>>>>>>>;

type Port<'id> =
    ModelPort<'id, StationAccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>;
type Tickets<T> = LaneTickets<OfBss<T>, OfClients<T>, OfQueries<T>, OfWatches<T>, CLIENTS>;
type DataEngine<'e, 'id, T> = EngineOfBoth<
    'e,
    'id,
    Port<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
    StationTicket<OfStation<T>>,
    Tickets<T>,
>;

/// The types of a radio over the model.
struct Model<T>(core::marker::PhantomData<T>);
impl<T: Once> Composed for Model<T> {
    type Caps = ModelCaps;
    type Block = ModelBlock;
    type Unit = ModelLent;
    type Meta = ModelMeta;
    type Down = Down;
    type OfRadio = OfRadio<T>;
    type OfStation = OfStation<T>;
    type OfBss = OfBss<T>;
    type OfClients = OfClients<T>;
    type OfQueries = OfQueries<T>;
    type OfWatches = OfWatches<T>;
    type OfUnits = OfUnits<T>;
}

/// What was asked of whoever has what is under the port.
#[derive(Clone, Copy)]
struct Down;

/// The waker of one task.
struct Task(AtomicBool);

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The rests between two deadlines are few, and the script is short: more polls than these are no rest.
const POLLS: usize = 20_000;

/// Poll the first of `tasks` to its end beside the others, which have none, the time going on where all
/// rest.
fn runs<'f>(clock: &VirtualClock, tasks: &mut [Pin<&mut (dyn Future<Output = ()> + 'f)>]) {
    let wakes: Vec<_> = tasks
        .iter()
        .map(|_| Arc::new(Task(AtomicBool::new(true))))
        .collect();
    for _ in 0..POLLS {
        let mut rests = true;
        for (at, (future, wake)) in tasks.iter_mut().zip(&wakes).enumerate() {
            if !wake.0.swap(false, Ordering::SeqCst) {
                continue;
            }
            rests = false;
            let waker = Waker::from(Arc::clone(wake));
            let polled = future.as_mut().poll(&mut Context::from_waker(&waker));
            match polled {
                Poll::Ready(()) if at == 0 => return,
                Poll::Ready(()) => panic!("task {at} has no end"),
                Poll::Pending => {}
            }
        }
        if rests {
            let next = clock.advance_to_next_deadline();
            assert!(next.is_some(), "everybody rests for good");
        }
    }
    panic!("the application does not come to its end");
}

/// What the test has beside the data's level.
struct World {
    /// What the clients said and the port did not hear yet.
    says: RefCell<Vec<Vec<u8>>>,
    /// What went, but for beacons: the first octet, and the last of whom it was for.
    went: RefCell<Vec<(u8, u8)>>,
    /// The air that the station's network is on.
    air: RefCell<Air>,
    /// How many installations ended.
    over: Cell<usize>,
}

type RolesEnds<'p, T> = BothEnds<
    station::RadioEnd<'p, OfStation<T>, ModelBlock, ModelCaps>,
    access_point::RadioEnd<
        'p,
        OfBss<T>,
        OfClients<T>,
        OfQueries<T>,
        OfWatches<T>,
        ModelBlock,
        ModelCaps,
        CLIENTS,
    >,
>;

struct Radio<'p, T> {
    lane: radio::RadioEnd<'p, OfRadio<T>, PortOn>,
    roles: RolesEnds<'p, T>,
    up: Up<'p, OfUnits<T>, ModelLent, ModelMeta, PEERS, UNITS>,
}

/// Whose loop the level's task is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum By {
    /// The product's, on an air that nobody speaks on.
    Product,
    /// The test's, around the product's pass, with the test's clients on the air.
    Test,
}

/// The data's level: one installation behind the other.
async fn data_level<T: Once>(
    level: Radio<'_, T>,
    world: &World,
    (told, controller): (&AtomicWaker, &AtomicWaker),
    clock: &VirtualClock,
    by: By,
) {
    let Radio {
        mut lane,
        mut roles,
        mut up,
    } = level;
    for installation in 0.. {
        up.take_read();
        assert!(up.desk().is_whole(), "it begins with every ticket");
        let (lane, roles, up) = (&mut lane, &mut roles, &mut up);
        let installed = pin!(branded::<PortPools<StationAccessPointModel<CLIENTS>>, _>(
            async move |mint, _grant| {
                let install: Install<'_, _> = mint.into_pools();
                // The roles have their blocks for the program's life, five of this port's too.
                let mut port = Port::new(install.key, port_on(1)).behind(installation, 5);
                let [own, ours] = [OWN, ACCESS_POINT]
                    .map(|address| IndividualAddress::new(Eui48::new(address)).unwrap());
                let addresses = BothAddresses::new(own, ours).unwrap();
                let interface = || InterfacePolicy {
                    bss: BssData::unknown(),
                    rts: RtsThreshold::Off,
                    agreements: BankShare::new(u8::try_from(MODEL_AGREEMENTS).unwrap()),
                    rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                };
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut place = MaybeUninit::uninit();
                let mut engine = DataEngine::<'_, '_, T>::place(
                    &mut place,
                    (
                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                            section: 4,
                            left_free: 4,
                        },
                    ),
                    ReceivePolicy {
                        late: ms(10),
                        first: ms(60),
                        gap: NonZeroDuration::constant::<100_000>(),
                        reassembly: ms(500),
                    },
                    (addresses, interface(), interface()),
                    install.data,
                    install.gate,
                    &mut fragments,
                );
                let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
                let mut keeper = MaybeUninit::uninit();
                let (machine, live) =
                    MachineOf::<Port<'_>>::place(&mut machine, install.stopped, install.right);
                let mut level = radio::Level {
                    keeper: Keeper::place(&mut keeper, live),
                    mover: Mover::<PortOn>::place(&mut mover),
                    machine,
                    lane,
                };
                if by == By::Product {
                    let released = level::serve(
                        &mut level,
                        roles,
                        &mut engine,
                        Around {
                            port: &mut port,
                            network: &mut Nobody,
                            events: &mut (),
                            draws: &mut Nobody,
                            reads: &mut (),
                        },
                        up,
                        (told, controller),
                        &clock,
                    )
                    .await;
                    world.over.set(world.over.get() + 1);
                    return (released, ());
                }
                let mut between = Between::FIRST;
                loop {
                    let passed = poll_fn(|cx| {
                        told.register(cx.waker());
                        up.take_read();
                        let now = clock.now();
                        port.set_clock(now);
                        let came = Came::poll(&mut port, &mut Nobody, cx, now);
                        let mut turn = Turn::<
                            Port<'_>,
                            (Nobody, (), Up<'_, OfUnits<T>, _, _, PEERS, UNITS>, Nobody),
                        > {
                            port: &mut port,
                            network: &mut Nobody,
                            events: &mut (),
                            told: up,
                            draws: &mut Nobody,
                            now,
                        };
                        Poll::Ready(level::pass(
                            &mut level,
                            roles,
                            &mut engine,
                            between,
                            came,
                            &mut turn,
                            cx,
                        ))
                    })
                    .await;
                    if passed.controller.is_raised() || up.gave().is_raised() {
                        controller.wake();
                    }
                    if let Some(released) = passed.released {
                        world.over.set(world.over.get() + 1);
                        return (released, ());
                    }
                    between = passed.between;
                    let went = core::mem::take(port.published_mut());
                    let on = tuned(&port).map(channel);
                    for frame in went.iter().flat_map(|publication| &publication.frames) {
                        let on = on.expect("a frame goes on a channel");
                        if frame[0] != BEACON {
                            world.went.borrow_mut().push((frame[0], frame[9]));
                        }
                        if let Some(answer) = world.air.borrow_mut().hears(clock.now(), on, frame) {
                            port.land(&answer, RxMeta::unavailable(on));
                        }
                    }
                    let says = world.says.take();
                    for frame in &says {
                        port.land(frame, RxMeta::unavailable(on.expect("it serves")));
                    }
                    if passed.acted.is_raised() || !says.is_empty() || !went.is_empty() {
                        continue;
                    }
                    let network = &mut Nobody;
                    let mut came = pin!(data::wait(
                        &engine,
                        &mut port,
                        network,
                        between.data,
                        &clock
                    ));
                    let mut moves = pin!(async {
                        match between.until {
                            Some(at) => clock.wait_until(at).await,
                            None => core::future::pending().await,
                        }
                    });
                    // What the clients say meanwhile lands behind a wake of this task.
                    let mut woken = false;
                    poll_fn(|cx| {
                        told.register(cx.waker());
                        if core::mem::replace(&mut woken, true) || came.as_mut().poll(cx).is_ready()
                        {
                            return Poll::Ready(());
                        }
                        moves.as_mut().poll(cx)
                    })
                    .await;
                }
            }
        ));
        installed.await;
    }
}

/// The channel that `port` was tuned to last.
fn tuned(port: &Port<'_>) -> Option<u8> {
    let mut programmed = port.record().iter().rev();
    programmed.find_map(|programmed| match programmed {
        Programmed::Channel(channel) => Some(channel.number()),
        _ => None,
    })
}

const BEACON: u8 = 0x80;

/// Answer each question for what is under the port, and count them.
async fn under_the_port(mut asked: Answering<'_, Down, ()>, downs: &Cell<usize>) {
    loop {
        asked.next().await.give(());
        downs.set(downs.get() + 1);
    }
}

/// The software's curve.
struct Software;

impl Engine for Software {
    fn start<'e, A>(
        &'e mut self,
        operation: Operation<'_, A>,
    ) -> impl Future<Output = Completion<A>> + use<'e, A> {
        core::future::ready(oer_portable_crypto_software_curve::run(operation))
    }
}

type StationIn = StationOf<'static, 'static, 'static, Model<Lives>>;
type AccessPointIn = AccessPointOf<'static, 'static, Model<Lives>, CLIENTS, 1>;
type ControllerIn = ControllerOf<'static, 'static, 'static, 'static, Model<Lives>, CLIENTS, 1>;

/// What a script has of the test beside its questions.
struct Beside<'w> {
    world: &'w World,
    level: &'w AtomicWaker,
    clock: &'w VirtualClock,
}

impl Beside<'_> {
    /// So long nothing is asked.
    async fn rests(&self, long: Duration) {
        self.clock
            .wait_until(self.clock.now().saturating_add(long))
            .await;
    }

    /// A client says this on the air, and it is answered.
    async fn says(&self, frame: Vec<u8>) {
        self.world.says.borrow_mut().push(frame);
        self.level.wake();
        let next = self.clock.now().saturating_add(ms(2));
        self.clock.wait_until(next).await;
    }

    async fn joins(&self, client: u8) {
        self.says(client::authenticates(client)).await;
        self.says(client::associates(client)).await;
    }
}

/// What the application has: each role's handle with its watches, and the radio's.
struct Has<'d, 't> {
    station: Station<'d, ModelCaps>,
    watch: StationWatch<'d>,
    own: Handles<'d, 't, CLIENTS>,
    radio: handles::Radio<'d>,
}

impl Has<'_, '_> {
    /// Ask for both at once, and for the radio's stop behind them where `stops` says so: what each came to.
    async fn both(&mut self, stops: bool) -> (Connected, Started) {
        let (network, ours) = (profile(true, Network::Open, 0), own_network());
        let roles = join(
            self.station.connect(&network),
            self.own.access_point.serve(&ours),
        );
        let stop = async {
            if stops {
                assert_eq!(self.radio.stop().await, Ok(()));
            }
        };
        let ((linked, serves), ()) = join(roles, stop).await;
        (linked.expect("it is taken"), serves.expect("it is taken"))
    }

    async fn links(&mut self) {
        let network = profile(true, Network::Open, 0);
        let came = self.station.connect(&network).await;
        assert!(matches!(came, Ok(Connected::Linked(_))), "{came:?}");
    }

    async fn serves(&mut self) {
        let came = self.own.access_point.serve(&own_network()).await;
        assert!(matches!(came, Ok(Started::Serves(_))), "{came:?}");
    }

    async fn stops(&mut self) {
        assert_eq!(self.radio.stop().await, Ok(()));
    }

    async fn link(&mut self) -> LinkStands {
        self.watch.changed().await.expect("the task lives").link
    }

    async fn network(&mut self) -> NetworkStands {
        let word = self.own.network.changed().await;
        word.expect("the task lives")
    }

    /// How many clients there are, and how many came and went.
    async fn clients(&mut self) -> (usize, (u32, u32)) {
        let table = self.own.clients.changed().await;
        let table = table.expect("the task lives");
        (table.iter().count(), table.passed())
    }
}

/// Run `script` as the application of a radio whose level is `by`, its station's network on the air as `network` says: how
/// many installations ended, and how often all under the port went down.
fn both_of<T: Once>(
    by: By,
    network: Network,
    script: impl AsyncFnOnce(Has<'_, '_>, Beside<'_>),
) -> (usize, usize) {
    let radio_lane = &mut radio::RadioLane::<OfRadio<T>, PortOn>::new();
    let station_lane = &mut Circulation::<
        StationWord<ModelBlock, ModelCaps>,
        EndWord<ModelBlock, ModelCaps>,
        STATION_COMMANDS,
    >::new();
    let bss_lane = &mut Circulation::<
        BssWord<ModelBlock, ModelCaps, CLIENTS>,
        BssEndWord<ModelBlock, ModelCaps>,
        BSS_COMMANDS,
    >::new();
    let client_lane = &mut Circulation::<
        OfClient<ClientWord, CLIENTS>,
        OfClient<ClientEndWord, CLIENTS>,
        CLIENTS,
    >::new();
    let query_lane = &mut Circulation::<
        OfClient<QueryWord, CLIENTS>,
        OfClient<FrameEnd, CLIENTS>,
        CLIENTS,
    >::new();
    let watch_lane =
        &mut Circulation::<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>::new(
        );
    let unit_lane = &mut UnitLane::<ModelLent, ModelMeta, PEERS, UNITS>::new();
    let mut place = Clients::nobody();
    let (station_desk, table) = (
        &mut application::Desk::new(),
        &mut access_point_alone::Desk::new(),
    );
    let stop = &mut RadioStopDesk::new();
    let permits = &mut MaybeUninit::uninit();
    let (curves, down) = (
        &mut (Exchange::new(), Exchange::new(), Exchange::new()),
        &mut Exchange::new(),
    );
    let (of_radio, rights) = Rights::<Own<T>>::of_one_test().next();
    let (of_bss, rights) = rights.next();
    let (of_clients, rights) = rights.next();
    let (of_queries, rights) = rights.next();
    let (of_watches, rights) = rights.next();
    let (of_units, rights) = rights.next();
    let (of_station, _) = rights.next();
    let radio = radio_lane.split(Grant::of(of_radio));
    let its = station_lane.split(Grant::of(of_station));
    macro_rules! ends {
        ($lane:expr, $of:expr) => {{
            let Circulating {
                send,
                receive,
                raise,
                take,
                tickets,
            } = $lane.split(Grant::of($of));
            (
                access_point::Receives {
                    commands: receive,
                    ends: raise,
                },
                access_point::Sends {
                    commands: send,
                    ends: take,
                },
                tickets,
            )
        }};
    }
    let (bss, bss_up, bss_tickets) = ends!(bss_lane, of_bss);
    let (clients, clients_up, words) = ends!(client_lane, of_clients);
    let (queries, queries_up, asks_of) = ends!(query_lane, of_queries);
    let (watches, watches_up, sees) = ends!(watch_lane, of_watches);
    let units = unit_lane.split(Grant::of(of_units));
    let up = Up::new(RadioUnits {
        desk: UnitDesk::new::<WINDOW, MODEL_PLACES>(units.tickets, Shares::constant::<2, 3, 4>()),
        units: units.send,
        read: units.take,
    });
    let secrets = &mut secret::Desk::new();
    let (application::Handles { station, watch }, its_answers) = station_desk.split();
    let (own, own_answers) = table.split(&mut place);
    let (stop, mut stops) = stop.split();
    let has = Has {
        station,
        watch,
        own,
        radio: handles::Radio::new(stop),
    };
    let (its_curve, asked_its) = curves.0.split();
    let (own_curve, asked_own) = curves.1.split();
    let (ask_token, token) = curves.2.split();
    let (ask_down, asked_down) = down.split();
    let (_asker, secret_answers) = secrets.split();

    let clock = VirtualClock::new();
    let (level_told, controller_told) = (AtomicWaker::new(), AtomicWaker::new());
    let world = World {
        says: RefCell::default(),
        went: RefCell::default(),
        air: RefCell::new(Air::new(network, Duration::ZERO)),
        over: Cell::new(0),
    };
    let downs = Cell::new(0);
    {
        let level = pin!(data_level(
            Radio {
                lane: radio::RadioEnd {
                    commands: radio.receive,
                    ends: radio.raise,
                },
                roles: BothEnds {
                    station: station::RadioEnd {
                        commands: its.receive,
                        ends: its.raise,
                    },
                    access_point: access_point::RadioEnd {
                        bss,
                        clients,
                        queries,
                        watches,
                    },
                },
                up,
            },
            &world,
            (&level_told, &controller_told),
            &clock,
            by,
        ));
        let policy = ArbiterPolicy {
            absence: ms(20),
            quiet: Duration::ZERO,
            lead: Duration::ZERO,
            ..ArbiterPolicy::DEFAULT
        };
        let [one, its_on, own] = channels();
        let once: &'static _ = Box::leak(Box::new(retry(Attempts::AtMost(NonZeroU16::MIN))));
        let policies = Policies {
            arbiter: policy
                .beside(BeaconInterval::new(TimeUnits::new(100)).unwrap())
                .unwrap(),
            station: StationPolicy {
                retry: once,
                behind_a_link: BEHIND_A_LINK,
            },
            retry: once,
            on: own,
            radio: &STEADY,
        };
        // No size of them hangs on the test's name.
        let grounds = Grounds {
            arbiter: &mut Ground::<{ size_of::<ArbiterOf<'static, Model<Lives>>>() }>::new(),
            station: &mut Ground::<{ size_of::<StationIn>() }>::new(),
            access_point: &mut Ground::<{ size_of::<AccessPointIn>() }>::new(),
            controller: &mut Ground::<{ size_of::<ControllerIn>() }>::new(),
        };
        let controller = pin!(async {
            match station_and_access_point::serve(
                Program::<Model<T>, PEERS, CLIENTS, UNITS> {
                    ends: &mut Ends {
                        radio: radio::ControllerEnd {
                            commands: radio.send,
                            ends: radio.take,
                        },
                        station: station::ControllerEnd {
                            commands: its.send,
                            ends: its.take,
                        },
                        access_point: access_point::ControllerEnd {
                            bss: bss_up,
                            clients: clients_up,
                            queries: queries_up,
                            watches: watches_up,
                        },
                        units: ControllerUnits {
                            units: units.receive,
                            read: units.raise,
                        },
                    },
                    rest: AtRest {
                        radio: RadioTickets::of(radio.tickets),
                        station: application::Rest {
                            station: StationTickets::of(its.tickets),
                            block: ModelBlock::of_nobody(),
                            link: leaked(),
                            pairwise: leaked(),
                            group: leaked(),
                            curve: its_curve,
                        },
                        access_point: AccessPointPermits::place(
                            permits,
                            BssPermits {
                                tickets: BssTickets::of(bss_tickets),
                                blocks: core::array::from_fn(|_| ModelBlock::of_nobody()),
                                bss: leaked(),
                                key: leaked(),
                                curve: own_curve,
                            },
                            ClientTickets {
                                words,
                                queries: asks_of,
                                watches: sees,
                            },
                            ClientRooms {
                                links: core::array::from_fn(|_| leaked()),
                                keys: core::array::from_fn(|_| leaked()),
                            },
                        ),
                        under_the_port: ask_down,
                    },
                    answers: &mut Answers {
                        station: its_answers,
                        access_point: own_answers,
                    },
                    stop: &mut stops,
                    secrets: (secret_answers, ask_token),
                    making: Box::leak(Box::new(MaybeUninit::uninit())),
                    book: Box::leak(Box::new(MaybeUninit::uninit())),
                    rounds: RoundsATurn::new(NonZeroU16::new(16).unwrap()),
                    down: Down,
                },
                grounds,
                (
                    Each {
                        station: || configuration([one, its_on], FOREVER, 0, PowerSave::Awake),
                        access_point: || access_point_configuration(ACCESS_POINT, 0),
                    },
                    &policies,
                ),
                Lent {
                    engines: &mut software(),
                    random: &mut Draws::Same,
                    events: &mut (),
                    drops: Each {
                        station: &mut (),
                        access_point: &mut (),
                    },
                },
                (&controller_told, &level_told),
                &&clock,
                Each {
                    station: GroupCapacity::<2>::new(),
                    access_point: ExchangesAtOnce::<1>,
                },
            )
            .await {}
        });
        let under = pin!(under_the_port(asked_down, &downs));
        let curve = pin!(async {
            curve::serve(&mut Software, &mut (asked_its, (asked_own, (token, ())))).await;
        });
        let beside = Beside {
            world: &world,
            level: &level_told,
            clock: &clock,
        };
        let script = pin!(script(has, beside));
        runs(&clock, &mut [script, level, controller, under, curve]);
    }
    (world.over.get(), downs.get())
}

fn own_network() -> ApProfile<CLIENTS> {
    ApProfile {
        ssid: Ssid::new(OWN_SSID).unwrap(),
        security: ApSecurity::Open,
        dtim_period: DtimPeriod::new(1).unwrap(),
        limit: ApClientLimit::ALL,
    }
}

/// Twice from two networks to all under the port taken down by the radio's one stop: both are asked for at once, and
/// neither question is lost beside the other. Ours serves on the channel of the station's network, and a client comes.
#[test]
fn two_questions_that_come_together_are_both_answered_and_a_second_start_is_as_the_first() {
    let over = both_of::<Lives>(By::Test, Network::Open, async |mut has, beside| {
        for run in 1..=2 {
            let (linked, serves) = has.both(false).await;
            let Connected::Linked(link) = linked else {
                panic!("{linked:?}");
            };
            assert_eq!(link.channel, channel(NETWORK_ON));
            assert!(matches!(serves, Started::Serves(_)), "{serves:?}");
            let on = channel(NETWORK_ON);
            assert_eq!(has.network().await, NetworkStands::Serves(on));
            beside.joins(3).await;
            assert_eq!(has.clients().await, (1, (run, run - 1)));

            has.stops().await;
            assert_eq!(has.link().await, LinkStands::None);
            assert_eq!(has.network().await, NetworkStands::None);
            assert_eq!(has.clients().await, (0, (run, run)));
        }
    });
    assert_eq!(over, (2, 2));
}

/// What a role ends is its own: a halt leaves the link, a Disconnect leaves our network and its client, and neither stops
/// the radio, which both roles ended leave to be asked again.
#[test]
fn the_end_of_a_role_stops_no_radio_and_no_other_role() {
    let over = both_of::<Together>(By::Test, Network::Open, async |mut has, beside| {
        has.links().await;
        has.serves().await;
        assert_eq!(has.own.access_point.halt().await, Ok(()));
        beside.rests(ms(300)).await;
        assert!(matches!(has.link().await, LinkStands::Linked(_)));

        has.serves().await;
        beside.joins(3).await;
        assert_eq!(has.station.disconnect().await, Ok(()));
        beside.rests(ms(300)).await;
        assert!(matches!(has.network().await, NetworkStands::Serves(_)));
        assert_eq!(has.clients().await.0, 1, "it stayed");

        assert_eq!(has.own.access_point.halt().await, Ok(()));
        has.links().await;
        assert_eq!(beside.world.over.get(), 0, "one installation was all of it");
    });
    assert_eq!(over, (0, 0));
}

/// While the radio stops no role begins anything: what is asked of either with the stop is of the next installation, and
/// makes its whole start. So it is of a radio that never started and of roles that run, which refuse nothing of it.
#[test]
fn a_stop_goes_before_what_is_asked_of_both_with_it() {
    let over = both_of::<Stopped>(By::Test, Network::Open, async |mut has, beside| {
        for run in 1..=3 {
            let (linked, serves) = has.both(true).await;
            assert!(matches!(linked, Connected::Linked(_)), "{linked:?}");
            assert!(matches!(serves, Started::Serves(_)), "{serves:?}");
            assert_eq!(beside.world.over.get(), run);
        }
    });
    assert_eq!(over, (3, 3));
}

/// The product's own loop starts, serves and stops, by its wakes alone. Nobody is on the air for the station.
#[test]
fn the_loop_of_the_level_serves_both() {
    let over = both_of::<Untouched>(By::Product, Network::Open, async |mut has, beside| {
        for _ in 0..3 {
            let (linked, serves) = has.both(false).await;
            assert!(matches!(linked, Connected::GivenUp(_)), "{linked:?}");
            assert!(matches!(serves, Started::Serves(_)), "{serves:?}");
            beside.rests(ms(250)).await;
            has.stops().await;
        }
    });
    assert_eq!(over, (3, 3));
}
